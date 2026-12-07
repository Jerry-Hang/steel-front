/// 钢铁前线 (Steel Front) - 构建脚本
/// 将 WGSL 着色器源代码编译为内联 SPIR-V 字节数组
use std::env;
use std::fs;
use std::path::Path;

// ⛔ 传统顶点着色器【已冻结维护】（2026-08-16）：仅作 WSLg/dzn 无 mesh 扩展回退，
// 不再新增功能。新功能一律走 MESH_SHADER_WGSL 网格着色器路径。
const VERTEX_SHADER_WGSL: &str = r#"
struct ViewProj {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    // lod_params = (lod_dist, fade_start, fade_end, 0)
    lod_params: vec4<f32>,
    // 🔴 144..256 被**网格路径**的 planes(96B) + cam_pos(16B) 占着。
    // 传统顶点路径不读它们，但**必须显式留位** —— 缓冲布局是按字节数算的，
    // 漏掉这段补充，下面的 prev_view_proj 就会落在偏移 144 上、读到平面数据
    // （而那样**不会报任何错**，只会给出完全错误的运动向量）。
    _mesh_reserved_a: vec4<f32>,
    _mesh_reserved_b: vec4<f32>,
    _mesh_reserved_c: vec4<f32>,
    _mesh_reserved_d: vec4<f32>,
    _mesh_reserved_e: vec4<f32>,
    _mesh_reserved_f: vec4<f32>,
    _mesh_reserved_g: vec4<f32>,
    /// 上一帧的 `proj * view`（偏移 256）。首帧等于当前矩阵 ⇒ 运动向量恒 0。
    prev_view_proj: mat4x4<f32>,
    /// x = MV 调试可视化开关（`RV3D_MV_DEBUG=1`）
    debug_params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: ViewProj;

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;

// 地形 draw 使用的保留 identity 实例索引（buffer 最后一个 slot），不参与 LOD 淡出
const TERRAIN_INSTANCE_INDEX: u32 = 65536u;
// 世界障碍 marker 起始槽（与 renderer.rs MARKER_SLOT_BASE 一致：65536 identity 之后）。
// 槽位 >= 该值的实例（marker/NPC/自发光）不采样地面贴图，走「材质编码」路径：
// flat_flag = 1（marker）/ 2（NPC）由片元着色器决定采样程序化皮肤纹理还是纯色
// （RV3D_SKIN_TEX=1 启用皮肤纹理，缺省 0 保持纯 tint 色，冒烟基线不变）。
const MARKER_INSTANCE_BASE: u32 = 65536u + 1u;
// NPC 士兵段实例起始槽（与 renderer.rs NPC_SLOT_BASE 一致：65536 identity + 8192 marker 之后）。
const NPC_INSTANCE_BASE: u32 = 65536u + 1u + 8192u; // marker 区 = MAX_MARKER_INSTANCES(8192)，与 renderer.rs 对齐（2026-09-01 建模重构：1024 装不下真城市；实测 CPU 剔除 4034 个 marker 只花 20µs，所以容量不是瓶颈，再翻一档到 8192。改容量必须同步改本行两处副本 + renderer.rs + 枪槽字面量，见 gun_slot_layout_is_pinned）
// NPC 圆柱段（四肢）/ 球体段（头）起始槽：与 renderer.rs NPC_CYL_SLOT_BASE/NPC_SPH_SLOT_BASE 一致（各区 3072）
const NPC_CYL_BASE: u32 = NPC_INSTANCE_BASE + 3072u;
const NPC_SPH_BASE: u32 = NPC_INSTANCE_BASE + 6144u;
// 槽位 >= 该值的实例为「自发光」实体（爆炸闪光等）：片元跳过光照与贴图混合，直出纯色。
// 必须与 renderer.rs 的 EMISSIVE_SLOT_BASE 同步（NPC 区 3×3072：
// 盒体段 + 圆柱段（四肢）+ 球体段（头），见 NPC_SLOT_BASE/NPC_CYL_SLOT_BASE/NPC_SPH_SLOT_BASE）。

const EMISSIVE_INSTANCE_BASE: u32 = NPC_INSTANCE_BASE + 9216u;
const PROP_ATLAS_INSTANCE_BASE: u32 = 83779u;

// 砌块皮肤的最小尺寸（米，取物体最长轴）。
//
// `marker_skin` 画的是**用 0.4×0.2m 的块砌出来的立面**（tile 1.6×0.8m = 4 砖 4 行）。
// 自 §22.4b 起皮肤按世界尺度采样，于是"面上出现横竖砂浆缝"就成了**一句关于材质的断言**：
// 观者看见缝就读作"这是砌出来的"。0.34m 直径、0.9m 高的花岗岩护柱被这样一断言立刻说谎
// —— 1.6m 宽的 tile 在它身上只剩**一道被任意切断的竖缝**，0.8m 的 tile 切成 4 道横缝，
// 合起来读作"刷了条纹的柱子"（实机取证 `mat_bollard_b.png`，十字准星正中）。
// 真实世界不会把砖砌进一根车削出来的石柱；反过来，3.4m 见方的花坛石台、55m 长的边界
// 围墙、6m 长的泽西护栏都该有砖。所以判据是**尺寸**，不是颜色：最长轴 < 1.5m 的 marker
// 不发砌块皮肤（仍保留 tint × 光照 × `weather_stain` 低频风化，不会变成死平面）。
//
// 1.5m 这个数按现表算出来：护柱 0.9 / 反光柱 0.7 / 消防栓 0.83 / 灯柱底座 0.72 /
// 灯罩球 0.85 全在下方，花坛石台 3.4 / 护栏 6.0 / 围墙 55 全在上方，中间没有别的件。
// 取**最长轴**（不是最短轴）是为了保护细长砌体：0.4m 高的压顶梁只要有 20m 长就仍是砖。
const MASONRY_MIN_SPAN: f32 = 1.5;

// marker 的最长世界轴长。实例矩阵 = 平移 × 逐轴缩放、无旋转（`renderer.rs::obstacle_model`
// 写成 `scale = half / template_half`），所以对角元就是每轴的"半尺寸 ÷ 模板半尺寸"。
// 模板半尺寸只有圆柱的 Y 轴是 0.5（单位圆柱 y∈[-0.5,0.5]），其余形状三轴恒为 1.0；
// 形状标签在 `tint.w`（语义见 `engine/geom.rs` 的 Shape::tag）。
fn marker_span(model: mat4x4<f32>, tint: vec4<f32>) -> f32 {
    let hy = select(1.0, 0.5, tint.w > 1.5 && tint.w < 2.5);
    return 2.0 * max(abs(model[0][0]), max(abs(model[1][1]) * hy, abs(model[2][2])));
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fade: f32,
    @location(3) world_pos: vec3<f32>,
    @location(4) view_dir: vec3<f32>,
    @location(5) @interpolate(flat) flat_flag: f32,
    /// 逐像素运动向量（UV 单位，当前帧 − 上一帧）。见 `vs_main` 里的计算与符号说明。
    @location(6) mv: vec2<f32>,
    /// MV 调试开关，**从顶点阶段传下来**（`flat` = 不插值）。
    /// 为什么不用 uniform：`FRAGMENT_SHADER_WGSL` 是**独立编译的模块**、里面没有
    /// `camera` 声明（见 `FRAGMENT_SHADER_WGSL` 顶部只有 binding 1/3/7/8/9）。
    @location(7) @interpolate(flat) mv_debug: f32,
    // 世界空间顶点法线（画质 M2）：零 = 无数据 ⇒ 片元回退屏幕导数面法线
    @location(8) normal: vec3<f32>,
}
@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal: vec3<f32>,
    @builtin(instance_index) instance_index: u32,
) -> VertexOutput {
    var output: VertexOutput;
    let inst = instances[instance_index];
    // 树冠（绿色 tint 的障碍 marker）顶点揉皱：伪随机扰动局部坐标 → 立方块变有机团块，
    // 配合片元杂色让树冠呈现体积感（2026-08-23 纸片树修复）
    var pos = position;
    if (instance_index >= MARKER_INSTANCE_BASE && instance_index < NPC_INSTANCE_BASE
        && inst.tint.g > inst.tint.r && inst.tint.g > inst.tint.b * 1.4) {
        let h = position.x * 12.9898 + position.y * 78.233 + position.z * 37.719
            + f32(instance_index % 97u) * 0.618;
        let n = fract(sin(h) * 43758.5453) - 0.5;
        pos = position + vec3<f32>(n, n * 0.7, n) * 0.38;
    }
    let world_pos = inst.model * vec4<f32>(pos, 1.0);
    output.position = camera.proj * camera.view * world_pos;
    output.world_pos = world_pos.xyz;
    // ---- 运动向量（2026-10-11，GSR2 阶段 ③）----
    // 用**当前帧的世界坐标**分别乘「上一帧」与「当前帧」的视图投影矩阵，两次 NDC 之差
    // 就是该点的屏幕位移。这是**相机运动**的正确算法。
    // ⚠️ **物体自身运动**（NPC / 道具 / 枪模）还需要该实例的上一帧模型矩阵 ——
    //    本步只做相机部分（覆盖地形 / 地面 / 建筑这些静态几何，占屏幕像素的绝大多数）；
    //    动态物体的 MV 是下一步，**在那之前它们的运动会表现为鬼影**。
    // 🔴 **显式重算当前帧的裁剪坐标，不要回读 `output.position`**（2026-10-11 实测修）：
    // `output.position` 是 `@builtin(position)`，而 naga 会对该 builtin 做
    // `ADJUST_COORDINATE_SPACE`（Y 翻转，见 AGENTS.md 里网格写入器那条同源记录）
    // ⇒ 回读拿到的**可能已经是翻转后的值**，与下面未翻转的 `prev_clip` 不同量纲。
    // 症状极具迷惑性：相机矩阵**逐帧精确相同**（诊断实测最大元素差 0.000000000），
    // 而 MV 却是个恒定的非零值 —— 看着像"相机在动"，其实是两边的坐标空间不一致。
    // 重算一次只多 4 个乘加，换来的是"两边用的是同一个变换链"。
    let cur_clip = camera.proj * camera.view * world_pos;
    let prev_clip = camera.prev_view_proj * world_pos;
    let cur_ndc = cur_clip.xy / cur_clip.w;
    let prev_ndc = prev_clip.xy / prev_clip.w;
    // NDC → UV：x 同向（×0.5），y **反向**（×−0.5）—— Vulkan 的 NDC y 向上、
    // 屏幕 UV y 向下，而本仓的 Y 翻转由着色器负责（铁律 B）。
    // 🔴 符号错了不会报任何错，只会让超分器往反方向补偿（画面变"双影"）
    //    ⇒ **必须**用 RV3D_MV_DEBUG=1 目视核对，别靠推理。
    output.mv = (cur_ndc - prev_ndc) * vec2<f32>(0.5, -0.5);
    // 调试开关从 uniform 读一次、随 varying 传下去（片元模块没有 `camera` 声明）
    output.mv_debug = camera.debug_params.x;
    // 相机世界位置：view = [R|t]，相机位置 = -R^T * t（刚体变换）
    let t = camera.view[3].xyz;
    let cam_pos = -(camera.view[0].xyz * t.x + camera.view[1].xyz * t.y + camera.view[2].xyz * t.z);
    // 片元光照使用：表面 → 相机方向。**故意不归一化**：cam 为常量、world_pos 为世界线性量，
    // 透视校正插值对线性量精确，片元 length() 即真实视距，省掉一个插值属性（雾需要它）。
    // 所有消费端本来就各自 normalize()，语义不变（mesh 路径 write_vertex 同步改）。
    output.view_dir = cam_pos - world_pos.xyz;
    // 法线：模型空间 → 世界空间（实例矩阵含旋转；零向量 = 无数据，别 normalize(0) 出 NaN）
    let nrm_w = (inst.model * vec4<f32>(normal, 0.0)).xyz;
    output.normal = select(vec3<f32>(0.0), normalize(nrm_w), length(nrm_w) > 1e-6);
    output.color = color * inst.tint.rgb;
    output.uv = uv;
    // 材质编码（片元着色器按值分路径）：
    //   0 = 地面/地形（world-space UV 采样地面材质）
    //   1 = marker 障碍（RV3D_SKIN_TEX=1 采样木板墙皮肤，缺省纯 tint 色）
    //   2 = NPC 士兵（RV3D_SKIN_TEX=1 采样迷彩军服皮肤，缺省纯阵营色）
    if (instance_index >= NPC_INSTANCE_BASE) {
        output.flat_flag = 2.0;
    } else if (instance_index >= MARKER_INSTANCE_BASE) {
        output.flat_flag = 1.0;
        // 太小、不可能是砌体的 marker 不吃皮肤（判据见上面 MASONRY_MIN_SPAN）。
        // 编码用 flat_flag 的**空闲子区间 1.05**：片元现有的每一条判据
        // （>0.5、>1.1&&<1.4、>1.5、<1.5）对 1.05 与 1.0 取值完全相同，唯一区别
        // 就是皮肤分支新增的那道闸 ⇒ 不新增插值属性、不动 mesh 管线的 workgroup 结构。
        if (marker_span(inst.model, inst.tint) < MASONRY_MIN_SPAN) {
            output.flat_flag = 1.05;
        }
    } else {
        output.flat_flag = 0.0;
    }
    // 外部建模网格（geom.rs Shape::Authored，tint.w = 6.0）→ flat_flag = 1.25。
    // 片元用这个**专属区间**（1.1, 1.4）识别"这是 Blender 建模的资产，别再给它做任何
    // 程序化立面加工"：窗带、玻璃分格+菲涅耳、树冠噪声、按每面 0..1 UV 采样的混凝土皮肤。
    // 取 1.25 而不是 1.0 是因为片元里 1.0 与 marker 完全同形、无法再区分；而 1.25 既落在
    // (0.5, 1.5) 的 marker 侧（不会误入 NPC 轮廓光或枪模直出），又与 1.0 有足够间隙。
    // 必须放在枪槽判断**之前**，让 83009 的 flat=3.0 始终能覆盖它。
    var authored_mesh = false;
    if (inst.tint.w > 5.5 && inst.tint.w < 6.5) {
        output.flat_flag = 1.25;
        authored_mesh = true;
    }
    // 枪模专用 identity 槽（renderer.rs GUN_INSTANCE_INDEX = 65536+1+8192+3072*3+64 = 83009）：
    // flat=3 = baked 顶点光照直出路径（2026-08-22：marker 改走实时光照后，枪模保持烘焙）。
    // ⚠ 这个字面量随 MAX_MARKER_INSTANCES 变化，改容量必须同步改这里两处 + renderer.rs
    //   的 gun_slot_layout_is_pinned 测试会兜住漏改。
    if (instance_index == 83009u) {
        output.flat_flag = 3.0;
        output.fade = 1.0;
    }
    // 自发光区间（EMISSIVE_BASE .. +64）；枪槽（+64 后一槽）在此区间之外（2026-08-27 修复：
    // 原 >= 使枪槽被当作自发光 → flag=1+fade=2 → 走光照路径被太阳光×7.7 刷成纯白）
    if (instance_index >= EMISSIVE_INSTANCE_BASE && instance_index < EMISSIVE_INSTANCE_BASE + 64u) {
        // 自发光实体：fade > 1 作为 emissive 信号（片元跳过光照/贴图混合，走体积光晕分支）。
        // fade 的取值进一步编码「火 / 烟」两种响应，编码来源是实例 tint.w
        // （0 = 火，>= 0.5 = 烟）；粒子种类由 main.rs 决定，片元以 3.0 为分界。
        output.flat_flag = 1.0;
        if (inst.tint.w >= 0.5) {
            output.fade = 3.5; // 烟
        } else {
            output.fade = 2.0; // 火
        }
    } else if (instance_index == TERRAIN_INSTANCE_INDEX) {
        output.fade = 1.0;
    } else {
        // 地面平面距离（不随相机高度变化，俯瞰全场时不误淡出）
        let center = inst.model[3].xyz;
        let dx = center.x - cam_pos.x;
        let dz = center.z - cam_pos.z;
        let dist = sqrt(dx * dx + dz * dz);
        output.fade = 1.0 - smoothstep(camera.lod_params.y, camera.lod_params.z, dist);
    }
    // 道具合并网格走 identity 实例矩阵，`inst.model[3].xyz` 恒为原点 → 上面那条会按
    // "离世界原点多远"来淡出整片道具，相机走到地图边缘时全城一起变透明。和地形/枪模
    // 一样，必须强制不淡出；距离相关的衰减本来就由雾负责。
    if (authored_mesh) {
        output.fade = 1.0;
    }
    if (authored_mesh && instance_index >= PROP_ATLAS_INSTANCE_BASE) {
        // 用 flat_flag 的 (1.26..1.3875) 编码图集槽位下标，省掉额外 varying（meshlet zero overhead）
        let slot = min(instance_index - PROP_ATLAS_INSTANCE_BASE, 255u);
        output.color = color;
        output.flat_flag = 1.26 + f32(slot) * 0.0005;
    }
    return output;
}
"#;

/// 士兵骨骼顶点着色器（只给士兵 GLB 专用管线用；不改 `VERTEX_SHADER_WGSL` / `assets/*.spv`）。
const SKIN_VERTEX_SHADER_WGSL: &str = r#"
struct ViewProj {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    lod_params: vec4<f32>,
    _mesh_reserved_a: vec4<f32>,
    _mesh_reserved_b: vec4<f32>,
    _mesh_reserved_c: vec4<f32>,
    _mesh_reserved_d: vec4<f32>,
    _mesh_reserved_e: vec4<f32>,
    _mesh_reserved_f: vec4<f32>,
    _mesh_reserved_g: vec4<f32>,
    prev_view_proj: mat4x4<f32>,
    debug_params: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: ViewProj;

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
@group(0) @binding(14) var<storage, read> joint_mats: array<mat4x4<f32>>;

const SOLDIER_SKIN_BASE: u32 = 83011u;
const MAX_SOLDIER_JOINTS: u32 = 64u;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fade: f32,
    @location(3) world_pos: vec3<f32>,
    @location(4) view_dir: vec3<f32>,
    @location(5) @interpolate(flat) flat_flag: f32,
    @location(6) mv: vec2<f32>,
    @location(7) @interpolate(flat) mv_debug: f32,
    @location(8) normal: vec3<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec3<f32>,
    @location(1) color: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) normal: vec3<f32>,
    @location(4) joints: vec4<u32>,
    @location(5) weights: vec4<f32>,
    @builtin(instance_index) instance_index: u32,
) -> VertexOutput {
    var output: VertexOutput;
    let inst = instances[instance_index];
    let slot = select(0u, instance_index - SOLDIER_SKIN_BASE, instance_index >= SOLDIER_SKIN_BASE);
    let base = slot * MAX_SOLDIER_JOINTS;
    let wsum = weights.x + weights.y + weights.z + weights.w;
    var skinned_pos = position;
    var skinned_nrm = normal;
    if (wsum > 0.000001) {
        let m0 = joint_mats[base + min(joints.x, MAX_SOLDIER_JOINTS - 1u)];
        let m1 = joint_mats[base + min(joints.y, MAX_SOLDIER_JOINTS - 1u)];
        let m2 = joint_mats[base + min(joints.z, MAX_SOLDIER_JOINTS - 1u)];
        let m3 = joint_mats[base + min(joints.w, MAX_SOLDIER_JOINTS - 1u)];
        let p4 = vec4<f32>(position, 1.0);
        let n4 = vec4<f32>(normal, 0.0);
        let sp = (m0 * p4) * weights.x
               + (m1 * p4) * weights.y
               + (m2 * p4) * weights.z
               + (m3 * p4) * weights.w;
        let sn = (m0 * n4).xyz * weights.x
               + (m1 * n4).xyz * weights.y
               + (m2 * n4).xyz * weights.z
               + (m3 * n4).xyz * weights.w;
        skinned_pos = sp.xyz;
        skinned_nrm = select(vec3<f32>(0.0), normalize(sn), length(sn) > 1e-6);
    }
    let world_pos = inst.model * vec4<f32>(skinned_pos, 1.0);
    output.position = camera.proj * camera.view * world_pos;
    output.world_pos = world_pos.xyz;
    let cur_clip = camera.proj * camera.view * world_pos;
    let prev_clip = camera.prev_view_proj * world_pos;
    let cur_ndc = cur_clip.xy / cur_clip.w;
    let prev_ndc = prev_clip.xy / prev_clip.w;
    output.mv = (cur_ndc - prev_ndc) * vec2<f32>(0.5, -0.5);
    output.mv_debug = camera.debug_params.x;
    let t = camera.view[3].xyz;
    let cam_pos = -(camera.view[0].xyz * t.x + camera.view[1].xyz * t.y + camera.view[2].xyz * t.z);
    output.view_dir = cam_pos - world_pos.xyz;
    let nrm_w = (inst.model * vec4<f32>(skinned_nrm, 0.0)).xyz;
    output.normal = select(vec3<f32>(0.0), normalize(nrm_w), length(nrm_w) > 1e-6);
    output.color = color * inst.tint.rgb;
    output.uv = uv;
    output.flat_flag = 1.25;
    output.fade = 1.0;
    return output;
}
"#;

/// 士兵骨骼阴影 depth-only 顶点着色器：复用主骨骼 `@binding(14)` 关节矩阵 SSBO 与同款骨骼公式，
/// 在不增加 CPU 蒙皮回写与每帧缓冲上传的前提下让动态阴影实时跟随骨骼姿势变形。
const SKIN_SHADOW_VERTEX_SHADER_WGSL: &str = r#"
struct ShadowVP {
    view_proj: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> shadow_vp: ShadowVP;

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
@group(0) @binding(14) var<storage, read> joint_mats: array<mat4x4<f32>>;

const SOLDIER_SKIN_BASE: u32 = 83011u;
const MAX_SOLDIER_JOINTS: u32 = 64u;

@vertex
fn shadow_main(
    @location(0) position: vec3<f32>,
    @location(4) joints: vec4<u32>,
    @location(5) weights: vec4<f32>,
    @builtin(instance_index) instance_index: u32,
) -> @builtin(position) vec4<f32> {
    let inst = instances[instance_index];
    let slot = select(0u, instance_index - SOLDIER_SKIN_BASE, instance_index >= SOLDIER_SKIN_BASE);
    let base = slot * MAX_SOLDIER_JOINTS;
    let wsum = weights.x + weights.y + weights.z + weights.w;
    var skinned_pos = position;
    if (wsum > 0.000001) {
        let m0 = joint_mats[base + min(joints.x, MAX_SOLDIER_JOINTS - 1u)];
        let m1 = joint_mats[base + min(joints.y, MAX_SOLDIER_JOINTS - 1u)];
        let m2 = joint_mats[base + min(joints.z, MAX_SOLDIER_JOINTS - 1u)];
        let m3 = joint_mats[base + min(joints.w, MAX_SOLDIER_JOINTS - 1u)];
        let p4 = vec4<f32>(position, 1.0);
        let sp = (m0 * p4) * weights.x
               + (m1 * p4) * weights.y
               + (m2 * p4) * weights.z
               + (m3 * p4) * weights.w;
        skinned_pos = sp.xyz;
    }
    return shadow_vp.view_proj * inst.model * vec4<f32>(skinned_pos, 1.0);
}
"#;

/// 片元着色器 - 接收颜色并输出
const FRAGMENT_SHADER_WGSL: &str = r#"
// 🔴 这份 `VertexOutput` 是**顶点着色器那份的副本**（两个 WGSL 字符串是分别编译的模块，
// 各自需要完整声明）。**两处必须逐字段一致** —— 不一致时 naga 会报 location 不匹配，
// 但**只在某一边真的被读取时才报** ⇒ 漏改一边可能长期不报错。
// 判据见 `tests_vk.rs::vertex_output_declarations_match`。
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fade: f32,
    @location(3) world_pos: vec3<f32>,
    @location(4) view_dir: vec3<f32>,
    @location(5) @interpolate(flat) flat_flag: f32,
    @location(6) mv: vec2<f32>,
    @location(7) @interpolate(flat) mv_debug: f32,
    // 世界空间顶点法线（画质 M2）：零 = 无数据 ⇒ 片元回退屏幕导数面法线
    @location(8) normal: vec3<f32>,
}

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;
const PROP_ATLAS_INSTANCE_BASE: u32 = 83779u;

@group(0) @binding(1) var texture_sampled: texture_2d<f32>;
@group(0) @binding(3) var texture_sampler: sampler;
// 高光贡献系数（2026-08-24：避免 evaluate_directional/point 两处魔法数字重复）
const SPEC_CONTRIB: f32 = 0.4;
// 程序化皮肤纹理（marker/NPC；RV3D_SKIN_TEX=1 时采样，缺省 0 纯色回退。
// 绑定号必须与 renderer.rs init_descriptors / update_texture_descriptor_sets 同步）
@group(0) @binding(7) var marker_skin_tex: texture_2d<f32>;
@group(0) @binding(8) var npc_skin_tex: texture_2d<f32>;
// 地面微细节层（procedural.rs::generate_default_ground_detail_texture，2m 一 tile）。
// 绑定号 9 是本 set layout 里的第一个空位（0..8 已被 camera/主纹理/instances/sampler/
// light UBO/shadow map/shadow sampler/两张皮肤占用）；采样器复用 binding 3 的
// texture_sampler（REPEAT + LINEAR/LINEAR mip + max_lod=mip_levels-1，正好够用）。
@group(0) @binding(9) var ground_detail_tex: texture_2d<f32>;
// 道具 albedo 图集（binding 12）：UV 非零的道具才采样，白图 = 原样（fail-safe）。
@group(0) @binding(12) var prop_atlas_tex: texture_2d<f32>;
// 建筑立面贴图（生成式；binding 13，必须与 renderer.rs::WALL_TEX_BINDING 同步）。
// 采样用**世界尺度的镜像平铺**：X 镜像（开间左右对称 ⇒ 看不出缝）、Y 直接平铺
//（接缝正好读作层间缝）。见 docs/GENERATED-TEXTURES.md。
@group(0) @binding(13) var wall_tex: texture_2d<f32>;
// 与 procedural.rs 的 GROUND_DETAIL_METRES / GROUND_DETAIL_SIZE 严格同步（改了必须两边改）
const GROUND_DETAIL_METRES: f32 = 2.0;
// 一个纹素的米数 = 2.0 / 256
const GROUND_DETAIL_TEXEL_M: f32 = 0.00390625;
// 纹素 → 亮度调制的增益。约定 **纹素 r = 调制值 / 2**（调制 1.0 → 128），这样
// 0..2 的调制能完整落进 8bit 而不被 clamp 掉上限（直接存 mod 的话凡是 >1 的
// 提亮部分全被削成 255，均值会掉到 1 以下，地面整体只会变暗不会变亮）。
// ⚠ 该纹理必须以 **UNORM（线性）view** 创建，不能沿用现有 SRGB 的那个 helper：
//   128 经 sRGB 解码是 0.214，乘 2 得 0.43 → 全场地面暗一半。
const GROUND_DETAIL_GAIN: f32 = 2.0;
// 阴影贴图（2026-08-11）：depth-only pass 渲光空间深度，片元 3x3 PCF 深度比较
@group(0) @binding(5) var shadow_map: texture_depth_2d;
@group(0) @binding(6) var shadow_sampler: sampler;
// 硬件 PCF 用的**比较采样器**（2026-10-11）：`textureSampleCompare` 一次调用内部做
// **2x2 双线性深度比较**，等价于旧实现 4 次手写 `textureSample` + `smoothstep`。
// 为什么不把 binding 6 直接改成比较采样器：调试视图 `RV3D_DEBUG_SHADOW=1` 的 G 通道要
// 读**原始深度**，而比较采样器只能给比较结果 —— 所以两个采样器并存，各司其职。
@group(0) @binding(11) var shadow_cmp: sampler_comparison;
// 动态阴影图（2026-09-26，binding 10）：第二张同尺寸阴影图，**只装每帧会动的投射者**
// （NPC/士兵），而 binding 5 那张只偶尔重画、装静态投射者（地形/地面场/marker/道具）。
// 绑定号必须与 renderer.rs 的 SHADOW_DYN_BINDING 同步（10 = ground_detail(9) 之后第一个空位）。
// 依据：实测只关静态投射者 ≈ 关掉整个阴影 pass，只关动态几乎不变 ⇒ 静态几何才是那 18% 的来源。
@group(0) @binding(10) var shadow_dyn_map: texture_depth_2d;

// ---- 光照 Uniform（默认全零 = 光照关闭，保持原混合渲染向后兼容）----
struct DirectionalLight {
    // xyz = 表面→光源方向, w = enabled(1.0/0.0)
    direction: vec4<f32>,
    // rgb = 颜色, w = 强度
    color_intensity: vec4<f32>,
}
struct PointLight {
    // xyz = 世界位置, w = enabled(1.0/0.0)
    position: vec4<f32>,
    // rgb = 颜色, w = 强度
    color_intensity: vec4<f32>,
    // x = constant, y = linear, z = quadratic, w = range
    attenuation: vec4<f32>,
}
struct ShadowInfo {
    // 光空间 view-proj（世界空间 → 光裁剪空间）
    light_view_proj: mat4x4<f32>,
    // x = depth_bias, y = normal_bias, z = enabled, w = 0
    bias: vec4<f32>,
    // x = shadow map 尺寸, y/z/w = 0
    config: vec4<f32>,
}
struct LightUniform {
    // x = lighting enabled, y = shadow enabled, z/w = 0
    flags: vec4<f32>,
    // rgb = 环境色, w = 环境强度
    ambient: vec4<f32>,
    directional: DirectionalLight,
    points: array<PointLight, 4>,
    shadow: ShadowInfo,
    // x = 阴雨开关(0/1), y = 地面湿润度(0..1), z = 秒(湿面流光), w = 功能位掩码
    weather: vec4<f32>,
    // 世界环境增量：x = fog_density - 1.0, y = exposure - 1.0（全零 = 默认 1.0）
    env_params: vec4<f32>,
    // 天空/远雾色调增量：rgb = sky_tint - 1.0（全零 = [1,1,1]）
    env_sky_tint: vec4<f32>,
}
@group(0) @binding(4) var<uniform> light_data: LightUniform;

// ---- 大气 / 色调 / 表面风化（2026-09-01 建模重构第 1 批）----
// 视距直接由未归一化的 view_dir 还原（见 vs_main / write_vertex 注释）。
fn view_distance(input: VertexOutput) -> f32 {
    return length(input.view_dir);
}

// 地平线雾色必须与 swapchain clear color 逐分量相同（renderer.rs 的
// record_command_buffer clear_values[0]，当前 [0.24, 0.36, 0.60]），否则远处几何
// 与天空之间出现一条硬边。改其中一处必须同步改另一处。
// 构建期注入（真源 = build.rs 的 SKY_HORIZON_XYZ；与天空地平线同色）
const FOG_TINT: vec3<f32> = vec3<f32>({FOG_TINT});

// 雾：70m 起、630m 满，上限 0.92 而非 1.0 —— 完全抹平会让最远处的楼群整体消失，
// 保留 8% 反差不只是好看，也是让玩家仍能读出天际线轮廓。
// 低太阳时雾/远景色与天空同源压暗：否则夜里远景仍是白天地平线色，天暗地亮。
fn fog_tint() -> vec3<f32> {
    if (light_data.flags.x < 0.5) {
        return FOG_TINT;
    }
    let sy = light_data.directional.direction.y;
    let dayk = mix(0.22, 1.0, smoothstep(0.0, 0.42, sy));
    let sky_tint = max(vec3<f32>(1.0) + light_data.env_sky_tint.xyz, vec3<f32>(0.0));
    return FOG_TINT * dayk * sky_tint;
}

fn fog_amount(d: f32) -> f32 {
    let dens = max(1.0 + light_data.env_params.x, 0.0);
    let t = clamp((d * dens - 70.0) / 560.0, 0.0, 1.0);
    return min(t * t * 0.92 * min(dens, 1.08), 0.98);
}

// 世界坐标格点哈希 → 值噪声。频率锚定在"米"上，与物体尺寸、与逐面 0..1 UV 都无关，
// 所以 24m 大立面和 0.3m 木箱得到相同的纹素密度。旧的逐面 0..1 UV 是"纸片感"的
// 主要来源之一：同一张皮肤图被拉伸到 80 倍尺度差的不同面上。
//
// ⚠ 必须是 u32 **位混淆**（与 mesh 路径 terrain_lattice_hash 同族）。旧实现是
// "乘常数取小数"：fract(127.1*i) = fract(0.1*i) 只跟 i 的个位数走 → 整数格点上以
// 10 为周期重复。fp32 复现（tools 外的一次性脚本）实测 i=0..29 只有 21 个不同值，
// 且 i 为 10 的倍数时两个分量同时归零 → 哈希恒等于 0.0。
// 后果不是"噪点不够好看"而是**画出具体的线**：细频格距 1/1.7=0.59m，周期 10 格
// = 5.9m，于是地面与立面上每隔 5.9m 就有一条被压暗 ~3.5% 的通长直格线，外加一批
// 恒零格点连成的暗斑。玩家报"整个画面大量线条"，其中一条就是这个（世界锚定、
// 与地面烘焙纹理无关，只在着色器里）。
fn lattice_hash(ix: i32, iz: i32) -> f32 {
    var h: u32 = u32(ix) * 0x1B873593u ^ u32(iz) * 0xCC9E2D51u;
    h = h ^ (h >> 16u);
    h = h * 0x7FEB352Du;
    h = h ^ (h >> 15u);
    h = h * 0x846CA68Bu;
    h = h ^ (h >> 16u);
    return f32(h & 0xFFFFu) / 65535.0;
}

fn vnoise2(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = lattice_hash(i.x, i.y);
    let b = lattice_hash(i.x + 1, i.y);
    let c = lattice_hash(i.x, i.y + 1);
    let d2 = lattice_hash(i.x + 1, i.y + 1);
    return mix(mix(a, b, u.x), mix(c, d2, u.x), u.y);
}

// 世界坐标各轴的屏幕足迹（米/像素，绝对值）。凡"按米定义频率"的着色项（风化斑驳、
// 窗带、玻璃分格、阴影核宽度）都必须用它来收敛或做盒式平均。
//
// ⚠ 不要用 fwidth(uv) 代替：marker/NPC 的 uv 是**逐面铺满 0..1** 的，同一个 foot
// 数值对 1m 木箱和对 30m 大楼意味着相差 30 倍的世界尺度。D11 窗带正是拿 uv 域的
// detail 去收敛一个世界域信号，结果大立面上要到一个像素盖 6.6m 才开始收，中间整段
// 都在亚像素采样 → 相机一移动就满楼爬莫尔线（缺陷单"移动时大量线条"的第二条）。
// fwidth 必须在一致控制流里取，所以这里无条件调用，调用方丢掉不用的分量。
fn world_derivatives(world_pos: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(abs(fwidth(world_pos.x)),
                     abs(fwidth(world_pos.y)),
                     abs(fwidth(world_pos.z)));
}

// 把"世界坐标里的 0/1 条带"在一个像素上**严格盒式平均**：返回条带 [lo,hi]（相位域内）
// 覆盖该像素的比例 ∈ [0,1]。phase = 像素中心相位，half = 一个像素在该相位域里的半宽。
// 为什么不是"把 smoothstep 边缘加宽"：那只是让边缘变软，像素盖满一整层时条带内部仍然
// 顶到 1.0，会把"26% 玻璃 + 74% 混凝土"整面画成纯玻璃 —— 越远越黑，等于自己再造一次黑洞。
fn band_coverage(phase: f32, half: f32, lo: f32, hi: f32) -> f32 {
    let a0 = phase - half;
    let a1 = phase + half;
    return clamp((min(hi, a1) - max(lo, a0)) / max(a1 - a0, 1e-5), 0.0, 1.0);
}

// 沿主平面的双频风化斑驳，幅度 ±7%。
//
// **收敛量必须用屏幕足迹 fwidth(world_pos)（米/像素），不能用视距。**
// 第一版我按视距 40..150m 衰减，实机截图里地面和墙面上全是白点麻点——掠射角下
// 同一个 40m 距离对应的像素可以覆盖 0.05m 也可以覆盖 3m，用距离当闸门必然放行
// 亚像素细节，混叠成 salt-and-pepper。这正是本项目 D12 已经记过的坑，我自己又踩了一遍。
// 细频在一个像素盖过 0.22m 时退场，粗频到 1.0m 才退场，两者都走光时返回 1.0（纯平涂，
// 但至少不闪）。除以权重和是为了只剩一个倍频时幅度不缩水。
//
// 足迹取**该主平面内两轴**的最大值（旧实现取三轴全局最大）：30m 高的墙只要竖直方向
// 跨 0.3m/像素，就会把与横向分辨率无关的细频整体关掉，楼脚一片平涂、楼腰突然有细节。
fn weather_stain(world_pos: vec3<f32>, nrm: vec3<f32>, deriv: vec3<f32>) -> f32 {
    let an = abs(nrm);
    var p = world_pos.xz;
    var px = max(deriv.x, deriv.z);
    if (an.x > an.y && an.x > an.z) {
        p = world_pos.zy;
        px = max(deriv.y, deriv.z);
    } else if (an.z > an.x && an.z > an.y) {
        p = world_pos.xy;
        px = max(deriv.x, deriv.y);
    }
    let fine_k = 1.0 - smoothstep(0.05, 0.22, px);
    let coarse_k = 1.0 - smoothstep(0.25, 1.0, px);
    let w = fine_k + coarse_k;
    if (w <= 0.001) {
        return 1.0;
    }
    let n = (vnoise2(p * 1.7) * fine_k + vnoise2(p * 0.31) * coarse_k) / w;
    return 1.0 + (n - 0.5) * 0.14;
}

/// Blinn-Phong 漫反射：max(dot(n, l), 0)
fn bp_diffuse(normal: vec3<f32>, light_dir: vec3<f32>) -> f32 {
    return max(dot(normal, light_dir), 0.0);
}

/// GGX / Trowbridge-Reitz 高光（画质 M2：把旧的 Blinn-Phong 换成物理基础的单瓣 BRDF）。
///
/// 粗糙度由旧的 `shininess` 反解：α = sqrt(2/(s+2)) —— s=32 时 α≈0.242，与旧高光尺寸接近，
/// 保证"换模型不换手感"；GGX 的长尾让掠射角的玻璃/金属更可信。可见性用 Smith-GGX 的
/// Schlick 近似；菲涅耳基准反射率并入 SPEC_CONTRIB，避免再乘 0.04 把高光压没。
fn pbr_specular(normal: vec3<f32>, light_dir: vec3<f32>, view_dir: vec3<f32>, shininess: f32) -> f32 {
    let ndl = max(dot(normal, light_dir), 0.0);
    if (ndl <= 0.0) {
        return 0.0;
    }
    let half_dir = normalize(light_dir + view_dir);
    let ndh = max(dot(normal, half_dir), 0.0);
    let ndv = max(dot(normal, view_dir), 1e-4);
    let a = sqrt(2.0 / (shininess + 2.0));
    let a2 = a * a;
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    let d_term = a2 / max(3.14159265 * d * d, 1e-6);
    let k = a * 0.5;
    let gv = ndv / (ndv * (1.0 - k) + k);
    let gl = ndl / (ndl * (1.0 - k) + k);
    return d_term * gv * gl;
}

/// 点光源衰减：1 / (c + l*d + q*d*d)，clamp 到 [0, 1]
fn point_attenuation(dist: f32, constant: f32, linear: f32, quadratic: f32) -> f32 {
    let denom = constant + linear * dist + quadratic * dist * dist;
    if (denom <= 0.0) {
        return 1.0;
    }
    return min(1.0, 1.0 / denom);
}

fn evaluate_directional(light: DirectionalLight, normal: vec3<f32>, view_dir: vec3<f32>, shininess: f32) -> vec3<f32> {
    if (light.direction.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let light_dir = normalize(light.direction.xyz);
    let diffuse = bp_diffuse(normal, light_dir);
    let spec = pbr_specular(normal, light_dir, view_dir, shininess);
    return light.color_intensity.xyz * light.color_intensity.w * (diffuse + SPEC_CONTRIB * spec);
}

fn evaluate_point(light: PointLight, world_pos: vec3<f32>, normal: vec3<f32>, view_dir: vec3<f32>, shininess: f32) -> vec3<f32> {
    if (light.position.w < 0.5) {
        return vec3<f32>(0.0);
    }
    let to_light = light.position.xyz - world_pos;
    let dist = length(to_light);
    if (light.attenuation.w > 0.0 && dist > light.attenuation.w) {
        return vec3<f32>(0.0);
    }
    let light_dir = to_light / dist;
    let diffuse = bp_diffuse(normal, light_dir);
    let spec = pbr_specular(normal, light_dir, view_dir, shininess);
    let atten = point_attenuation(dist, light.attenuation.x, light.attenuation.y, light.attenuation.z);
    return light.color_intensity.xyz * light.color_intensity.w * atten * (diffuse + SPEC_CONTRIB * spec);
}

// NaN-safe 屏幕空间面法线（2026-09-19）：相交缝（如树冠 blob 重叠处）会产生退化三角形，
// 叉积模长趋 0，normalize 出 NaN → 光照 NaN → 落盘钳成纯黑（树冠下仰视的"黑带"）。
// 退化判据用相对量 |cr|/(|dx||dy|) ≈ 两导数向量夹角正弦，不随面的像素尺度漂移；
// 退化面退回 vdir（朝相机的法线），给出合理灰而不是黑洞。fs_main 里原有的 valid_nrm 闸
// 只护了菲涅耳，主光照/皮肤/自发光仍会吃 NaN —— 本函数是三处共用的正解。
fn safe_face_normal(wp: vec3<f32>, vdir: vec3<f32>) -> vec3<f32> {
    let dx = dpdx(wp);
    let dy = dpdy(wp);
    let cr = cross(dx, dy);
    let l = length(cr);
    let dmax = max(length(dx), max(length(dy), 1e-9));
    let ok = l / (dmax * dmax) > 1e-3;
    // 🔴 **回退不能直接用视线方向**（2026-11-01 玩家三张截图定案）：
    //   圆柱/长条面片在掠射角下 dx 与 dy 几乎平行 ⇒ 叉积趋零 ⇒ 走回退分支。
    //   旧回退把 `vdir` 当法线，于是那一整片变成"视线方向照明"：**平面单色**，
    //   并且随俯仰整体变深/变浅；而"导数有效"与"回退"两种着色之间是一条
    //   **屏幕空间的硬边**（玩家看到的就是"以准星为界、抬头深低头浅"）。
    //   改为：退化时用**较强的那条屏幕导数**与视线方向叉乘得到面内法线 ——
    //   它与导数法线在临界处连续，不再出现整片翻转。
    let tdir = select(dx, dy, length(dy) > length(dx));
    let alt = cross(normalize(tdir + vec3<f32>(1e-6, 1e-6, 1e-6)), normalize(vdir));
    var n = select(normalize(alt + vec3<f32>(1e-9, 0.0, 0.0)), cr / max(l, 1e-9), ok);
    if (dot(n, vdir) < 0.0) {
        n = -n;
    }
    return n;
}

// 光照应用（地面与 marker/NPC 共用，2026-08-22）：屏幕导数法线 + 3x3 PCF 阴影 + 方向/点光。
// 障碍/建筑此前走“纯色直出”无面光照 → 一律同色剪影，纸片感；现在与地面同光源后，
// 顶面/迎光面/背光面自然分层，建筑/树/集装箱有立体明暗。
// 动态阴影图的 PCF 半径（纹素）。**2026-10-11 改为 0**（原为 1）。
// 理由：硬件 PCF 落地后静态图已降到 4 抽头，动态图仍是 4 抽头 ⇒ 8 次逐像素采样里
// 有一半花在**只装 NPC** 的那张图上。而 NPC 影子小、每帧都在动、边缘质量本来就不需要
// 和静态建筑影子同档 ⇒ 用 1 次采样（硬件 PCF 仍给 2x2 双线性比较，不是裸单点）。
// 🔴 改这里必须重新构建（build.rs 生成 .spv）；R=1 可一键回退到 4 抽头做 A/B。
const DYN_PCF_RADIUS: i32 = 0;

/// ACES 近似色调映射（Narkowicz 2015 拟合，画质 M5）。
///
/// 输入 = 场景线性辐射（本仓的光照/雾都在这个域里算），输出 = 显示域 [0,1]。
/// 作用：高光滚降到白而不是硬切（旧管线直接 clamp，过亮区一片死白、失去材质层次）。
/// 结构光/雾都在 tonemap **之前**混合，这样"雾化到地平线"与天空的颜色关系不变。
fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    // 系数由构建期从 Rust 常量注入（真源 = ACES_A..ACES_E；删掉注入会构建期断言失败）
    let a = {ACES_A};
    let b = {ACES_B};
    let c = {ACES_C};
    let d = {ACES_D};
    let e = {ACES_E};
    let y = (x * (a * x + b)) / (x * (c * x + d) + e);
    return clamp(y, vec3<f32>(0.0), vec3<f32>(1.0));
}

fn apply_lighting(input: VertexOutput, color: vec3<f32>) -> vec3<f32> {
    // 无坡度调用：relief 全 0 时下面的加法是恒等 ⇒ 与旧行为逐位一致。
    return apply_lighting_slope(input, color, vec2<f32>(0.0, 0.0));
}

/// 带**地表坡度**的光照版本（2026-10-31）：`slope` 是 (x, z) 方向的法线扰动。
///
/// 为什么单开一个入口：地面用**屏幕导数面法线**（`safe_face_normal`），顶点法线为 0 时
/// `input.normal` 那条分支不会走 ⇒ 想给沥青加起伏，只能在**法线算完之后**再扰动。
/// 放在这里，两种法线来源都能吃到，旧调用方零改动。
fn apply_lighting_slope(input: VertexOutput, color: vec3<f32>, slope: vec2<f32>) -> vec3<f32> {
    // 消融档 2：光照全关（默认档 0 不进这里）
    if (light_data.shadow.config.w >= 1.5 && light_data.shadow.config.w < 2.5) {
        return color;
    }
    // 🧪 诊断位 64（RV3D_BASE_ONLY=1）：只出基色，跳过光照/阴影/雾。
    // ⚠ 这里不能用 `feature_bits`（那是 fs_main 的局部量），直接读 UBO 的 weather.w。
    if ((u32(round(light_data.weather.w)) & 64u) != 0u) {
        return color;
    }
    if (light_data.flags.x < 0.5) {
        return color;
    }
    let view_dir = normalize(input.view_dir);
    var normal = safe_face_normal(input.world_pos, view_dir);
    // 画质 M2：有顶点法线的几何（GLB 道具/建筑，加载期生成）用插值法线 ⇒ 曲面平滑着色；
    // 没有则保持屏幕导数面法线（mesh 路径 marker/NPC 逐像素不变）。
    let vn_len = length(input.normal);
    if (vn_len > 1e-3) {
        normal = input.normal / vn_len;
        if (dot(normal, view_dir) < 0.0) {
            normal = -normal;
        }
    }
    // 地表坡度（细节图梯度）：长度 0 时是恒等，不影响任何旧路径。
    if (length(slope) > 1e-6) {
        normal = normalize(normal + vec3<f32>(slope.x, 0.0, slope.y));
    }
    let deriv = world_derivatives(input.world_pos);
    var shadow_factor = 0.0;
    var debug_outside = true;
    var d_avg = 0.0;
    var frag_depth = 0.0;
    // 逐像素抽头旋转角（2026-10-09）：静态图与动态图原来各算一遍**完全相同**的
    // sin/cos（同一个 floor(position.xy)），提到这里只算一次 —— 逐位等价。
    // 消融档 4：常量角（量「每像素随机角」把纹理取数打散的代价）
    // 消融档 5：角量化到 2x2 像素块（候选优化：保住打散效果、换回取数合并）
    var pcf_ang = 0.0;
    if (light_data.shadow.config.w < 3.5) {
        pcf_ang = fract(sin(dot(floor(input.position.xy),
            vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    } else if (light_data.shadow.config.w > 4.5) {
        // 量化到 2x2 像素块：块内 4 个 lane 用同一个方向 ⇒ 取数重新合并
        pcf_ang = fract(sin(dot(floor(input.position.xy * 0.5),
            vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    }
    let pcf_ca = cos(pcf_ang);
    let pcf_sa = sin(pcf_ang);
    if (light_data.flags.y >= 0.5 && light_data.shadow.bias.z >= 0.5
        && !(light_data.shadow.config.w > 0.5 && light_data.shadow.config.w < 1.5)) {
        // ---- 光空间帧尺度：从 light_view_proj 反解，零新增 uniform / 零新 pass ----
        // 正交光矩阵的 3x3 块 = diag(1/extent, 1/extent, 1/(near-far)) · 光相机单位基向量，
        // 因此**每一行的长度就是该轴的投影缩放**（基向量单位长，与旋转无关）。
        // 一次性脚本复现 glam 0.29.3 look_to_rh + orthographic_rh 逐位核对过：
        //   |行0| = 1/400 → extent = 400m；|行2| = 1/799 → 深度 1.0 = 799m（正交→线性）；
        //   -normalize(行2) = (-0.3885, 0.8742, -0.2914) = game.rs 的 sun.direction（指向太阳）；
        //   米/texel = 2*400/2048 = 0.390625。
        let lvp = light_data.shadow.light_view_proj;
        let row_x = vec3<f32>(lvp[0].x, lvp[1].x, lvp[2].x);
        let row_z = vec3<f32>(lvp[0].z, lvp[1].z, lvp[2].z);
        let extent_m = 1.0 / max(length(row_x), 1e-6);
        let depth_m = 1.0 / max(length(row_z), 1e-6);
        let map = max(light_data.shadow.config.x, 256.0);
        let texel = 1.0 / map;
        let m_per_texel = 2.0 * extent_m / map;
        let to_light = -normalize(row_z);
        // ---- bias：从"沿光轴 4 米"改成"texel 与斜率自适应的法线偏移" ----
        // 旧实现只有一个常量深度 bias = shadow.bias.x = 0.005，而本项目光空间深度是
        // **线性**的（正交，1.0 = far-near = 799m）→ 0.005 等价于沿光轴 4.0 米。
        // 受光面到遮挡物的光轴间距每离开墙根 1m 只涨 0.486m（= |L 的水平分量|），于是：
        //   · 高度 < 3.5m 的物体（木箱/油桶/沙袋/汽车/灯杆/整条窗带）对地面的间距
        //     不足 4m → **一个阴影都不剩**；
        //   · 9m 高的楼影全长 5.0m，靠楼根 1.9m 内被吃掉 → 影子整体脱离楼体漂在地上；
        //   · 0.30/0.44/0.62m 的立面进深台阶（窗带/层线/壁柱）不可能自阴影 → 楼体零层次。
        // 这三条合起来就是玩家原话："阴影像刻意贴在地面上的一张贴图" + "楼像纸片/不 3D"。
        // 新做法：① 采样点沿法线外推 push_m = (1.25 + 0.9·斜率)·texel，斜率封顶 1.6
        // （acne 只出现在掠光方向，按斜率给才不用一刀切压暗全场；不封顶的话背光面
        //  斜率→∞，横推 2m 反而把墙根的影子从地面上抹掉）；② 只留 0.12m 常量深度
        // bias 兜浮点余量；③ **bias.x 的语义改为"米"**并 clamp 到 ≤0.5m：现值 0.005
        // 旧语义是 4m、新语义是 5mm≈无，所以不改 Rust 侧数值就能立刻拿到正确行为
        // （要回退请改 lighting.rs::DEFAULT_SHADOW_DEPTH_BIAS，别再指望 shader 兼容旧单位）。
        let ndotl = clamp(dot(normal, to_light), 0.0, 1.0);
        let slope = min(sqrt(max(0.0, 1.0 - ndotl * ndotl)) / max(ndotl, 0.25), 1.6);
        let push_m = light_data.shadow.bias.y + m_per_texel * (1.25 + 0.9 * slope);
        let bias_d = (min(light_data.shadow.bias.x, 0.5) + 0.12) / depth_m;
        let sp = lvp * vec4<f32>(input.world_pos + normal * push_m, 1.0);
        let shadow_uv = vec2<f32>(sp.x * 0.5 + 0.5, 1.0 - (sp.y * 0.5 + 0.5));
        // glam ortho_rh（本版本）产出 [0,1] 深度，与 GPU 写入的阴影图同基准，
        // 禁止再乘 0.5+0.5（OpenGL [-1,1] 旧映射，二重偏移 +0.25 曾致全场误判阴影）。
        frag_depth = sp.z;
        if (shadow_uv.x >= 0.0 && shadow_uv.x <= 1.0
            && shadow_uv.y >= 0.0 && shadow_uv.y <= 1.0
            && sp.z >= 0.0 && sp.z <= 1.0) {
            debug_outside = false;
            // 核**对齐到 texel 中心**：不 snap 时核的相位随像素在世界里滑，同一个像素的
            // 9 次比较结果在 0/1 间随机翻 → 阴影边界每隔 0.39m 爬一条线，相机一动整片
            // 影子轮廓是"活的"（缺陷单"移动时大量线条"的第三条）。snap 后核相对 texel
            // 网格相位恒定，边界改由下面的分数深度测试连续过渡。
            let base_uv = (floor(shadow_uv * map) + vec2<f32>(0.5)) * texel;
            // 中心一次采样估"遮挡物→受光面"的光轴距离 → 接触处硬、远处半影张开。
            // 0.06 是把太阳张角放大约 6 倍的美术值（真实 0.53°→0.009，会硬得像刀切）。
            // 再按下限 = 一个像素覆盖的 shadow texel 数加宽：像素盖得下多个 texel 时，
            // 任何小于足迹的核都会重新量化成台阶（等价于必须按 mip 模糊）。
            let d_c = textureSample(shadow_map, shadow_sampler, base_uv);
            let gap_m = max(0.0, frag_depth - bias_d - d_c) * depth_m;
            let foot_m = max(deriv.x, max(deriv.y, deriv.z));
            let pen_m = clamp(0.06 * gap_m, 0.45, 4.0) + foot_m;
            // 核半径（uv 单位）：半影米数 → texel 数 → uv，钳在 [1.5, 5] texel
            let step_uv = clamp(pen_m / m_per_texel, 1.5, 5.0) * texel;
            // 深度方向的软过渡宽度：至少一个 texel，否则 NEAREST 读数的台阶又是硬跳变
            let w_d = max(pen_m, m_per_texel) / depth_m;
            var occluded = 0.0;
            // 🔴 逐像素旋转抽头核（2026-09-29 治"阴影内部棋盘格马赛克"）。
            // 上面把 base_uv snap 到纹素中心是治"移动时爬线"的，但它带来一个副作用：
            // 抽头偏移是 `step_uv = k·texel`（k 为整数/半整数），于是 9 个抽头与
            // 纹素网格**相位锁定**——同一个 shadow texel 覆盖的所有地面像素采到
            // **完全相同**的 9 个纹素，遮挡度逐 texel 常量 ⇒ 阴影内部被量化成
            // 0.39m 的方块马赛克（实机只在阴影内部可见、受光路面干净，正合此机制）。
            // 旋转角取**屏幕像素**的函数：屏幕像素随时间稳定 ⇒ 不引入闪噪，
            // 而相邻像素落在不同的纹素组合上 ⇒ 把方块打散成高频噪声，9 抽头平均即平滑。
            // 🔴 硬件 PCF（2026-10-11）：`textureSampleCompare` 一次调用 = 2x2 双线性深度比较
            // ⇒ 等价旧实现 4 次手写抽头，抽头数 **9 → 4**，逐像素采样量降到 4/9。
            // 实测依据（`6b80f92`）：**阴影 map pass 几乎不花时间**（23.4→23.7 fps），
            // 17~18ms 的阴影成本**全在这 18 次逐像素采样**上 ⇒ 只有砍采样数才有用。
            // 旋转保留：它解的是"抽头与纹素网格相位锁定"（否则出 0.39m 方块马赛克），
            // 与采样方式无关；且 2x2 核在 90° 旋转下仍是同一组纹素，角度表本来就取了 45° 步长。
            let ref_d = frag_depth - bias_d;
            let kca = pcf_ca;
            let ksa = pcf_sa;
            // 3 抽头（2026-10-11 第三刀）：中心 + 一对旋转对角。
            // 为什么敢砍到 3：硬件 PCF 每次调用内部已是 **2x2 双线性比较**（4 texel），
            // 3 次 = 12 texel 参与滤波，而旧实现 9 次手写比较只覆盖 9 texel 且是硬 0/1。
            // 中心那一下保证核覆盖采样点本身（少了它，核整体偏移会让阴影边界系统性位移）。
            occluded = occluded + textureSampleCompare(shadow_map, shadow_cmp, base_uv, ref_d);
            let d1x = kca - ksa;
            let d1y = ksa + kca;
            occluded = occluded + textureSampleCompare(shadow_map, shadow_cmp,
                base_uv + vec2<f32>(d1x, d1y) * step_uv, ref_d);
            occluded = occluded + textureSampleCompare(shadow_map, shadow_cmp,
                base_uv - vec2<f32>(d1x, d1y) * step_uv, ref_d);
            // 调试视图 G 通道：比较采样器读不到原始深度 ⇒ 改用中心那一次普通采样
            // （binding 6 的普通采样器仍在，`d_c` 就是它）。语义从"9 抽头均值"变成
            // "中心深度"，对"看 frag_depth 与图深度的常数偏移"这个用途反而更直接。
            d_avg = d_c;
            shadow_factor = occluded / 3.0;
        }
    }
    let shininess = 32.0;
    if light_data.shadow.config.y >= 0.5 {
        if (debug_outside) {
            return vec3<f32>(0.0, 0.0, 1.0);
        }
        return vec3<f32>(frag_depth, d_avg, 0.0);
    }
    // ---- 动态阴影图（第二张）：NPC/士兵每帧重画，静态图只偶尔重画 ----
    // 两张图的遮挡互相独立（各画各的投射者），所以结果取 max：任一张判定被遮就是被遮。
    // 放在 RV3D_DEBUG_SHADOW 的早退**之后**，所以调试视图仍然是"只看静态图"的原语义。
    // config.z = 动态图有效（renderer.rs::set_lights 每帧置位）。
    if (light_data.shadow.config.z >= 0.5 && light_data.flags.y >= 0.5
        && light_data.shadow.bias.z >= 0.5
        && !(light_data.shadow.config.w > 0.5 && light_data.shadow.config.w < 1.5)) {
        let lvp2 = light_data.shadow.light_view_proj;
        let row_x2 = vec3<f32>(lvp2[0].x, lvp2[1].x, lvp2[2].x);
        let row_z2 = vec3<f32>(lvp2[0].z, lvp2[1].z, lvp2[2].z);
        let extent_m2 = 1.0 / max(length(row_x2), 1e-6);
        let depth_m2 = 1.0 / max(length(row_z2), 1e-6);
        let map2 = max(light_data.shadow.config.x, 256.0);
        let texel2 = 1.0 / map2;
        let m_per_texel2 = 2.0 * extent_m2 / map2;
        let to_light2 = -normalize(row_z2);
        let ndotl2 = clamp(dot(normal, to_light2), 0.0, 1.0);
        let slope2 = min(sqrt(max(0.0, 1.0 - ndotl2 * ndotl2)) / max(ndotl2, 0.25), 1.6);
        let push_m2 = light_data.shadow.bias.y + m_per_texel2 * (1.25 + 0.9 * slope2);
        let bias_d2 = (min(light_data.shadow.bias.x, 0.5) + 0.12) / depth_m2;
        let sp2 = lvp2 * vec4<f32>(input.world_pos + normal * push_m2, 1.0);
        let uv2 = vec2<f32>(sp2.x * 0.5 + 0.5, 1.0 - (sp2.y * 0.5 + 0.5));
        if (uv2.x >= 0.0 && uv2.x <= 1.0 && uv2.y >= 0.0 && uv2.y <= 1.0
            && sp2.z >= 0.0 && sp2.z <= 1.0) {
            let base_uv2 = (floor(uv2 * map2) + vec2<f32>(0.5)) * texel2;
            let d_c2 = textureSample(shadow_dyn_map, shadow_sampler, base_uv2);
            let gap_m2 = max(0.0, sp2.z - bias_d2 - d_c2) * depth_m2;
            let foot_m2 = max(deriv.x, max(deriv.y, deriv.z));
            let pen_m2 = clamp(0.06 * gap_m2, 0.45, 4.0) + foot_m2;
            let step_uv2 = clamp(pen_m2 / max(m_per_texel2, 1e-6), 1.5, 5.0) * texel2;
            let w_d2 = max(pen_m2, m_per_texel2) / depth_m2;
            var occluded2 = 0.0;
            var taps2 = 0.0;
            // 🔴 与静态图同款：逐像素旋转抽头核，解掉抽头与纹素网格的相位锁定
            // （否则 NPC 影子内部出同样的 0.39m 方块马赛克）。角度取屏幕像素的函数，
            // 与静态图那份同源；两张图用同一个角，影子边缘的噪声才不会互相错位。
            let kca2 = pcf_ca;
            let ksa2 = pcf_sa;
            // 同静态图：硬件 PCF，步长 2 ⇒ 半径 1 的 3x3 退化成 2x2（4 抽头）。
            let ref_d2 = sp2.z - bias_d2;
            for (var dy2 = -DYN_PCF_RADIUS; dy2 <= DYN_PCF_RADIUS; dy2 = dy2 + 2) {
                for (var dx2 = -DYN_PCF_RADIUS; dx2 <= DYN_PCF_RADIUS; dx2 = dx2 + 2) {
                    let rx2 = f32(dx2) * kca2 - f32(dy2) * ksa2;
                    let ry2 = f32(dx2) * ksa2 + f32(dy2) * kca2;
                    occluded2 = occluded2 + textureSampleCompare(shadow_dyn_map, shadow_cmp,
                        base_uv2 + vec2<f32>(rx2, ry2) * step_uv2, ref_d2);
                    taps2 = taps2 + 1.0;
                }
            }
            shadow_factor = max(shadow_factor, occluded2 / max(taps2, 1.0));
        }
    }
    // 半球环境光：上方取天光（冷、满量），下方取地面反弹（暖、约 0.4 倍）。
    // 原来是单一常数环境项 → 檐下、凹角、物体底面与开阔面一样亮，所有东西像贴
    // 在背景上、没有"坐"在地上。分半球后接触面自然压暗，体积感立刻出来。
    //
    // 阴影必须**同时吃掉一部分天光**（sky_occ）：旧实现影子只乘方向光，阴影区的环境
    // 项与开阔地完全等亮 → 影子边缘一过就是一片均匀灰、没有厚度，这也是"贴图像"的一半。
    // 地面反弹不受头顶遮挡影响，所以只压天光那一支。
    let up = clamp(normal.y * 0.5 + 0.5, 0.0, 1.0);
    // 🔴 **0.35 → 0.15**（2026-12-04）：窄街整天在楼影里，而"阴影吃天光"这支原来吃掉 35%
    // ⇒ 街面被压到线性亮度 0.0137（≈sRGB 0.13，等于全黑），地面细节层全部失去可测效果。
    // 实测（同机位 900x560，只改这一个数）：路面 0.0137→0.0193(+41%)、草地 +36%；
    // 压死区抬起：p5 25→31(+24%)、p50 43→48(+11.6%)；**高光完全不动**：p95 227→227(0.0%)、
    // 亮部(>150)均值 202.1→202.1(0.0%)、天空 194.5→194.5(0.0%)；路面高频 3.33→3.73(+12%)。
    // 代价：受阴影侧立面落差变小 ⇒ 立面区 std 70.13→66.97(−4.5%)，是把压死的墙抬起来的必然结果
    // （亮部逐像素不变已证不是冲淡）。再探 0.05 时 p95 开始掉(227→226) ⇒ 停在 0.15。
    let sky_occ = 1.0 - 0.15 * shadow_factor;
    var radiance = light_data.ambient.rgb * light_data.ambient.w
        * mix(vec3<f32>(0.55, 0.47, 0.38), vec3<f32>(1.0, 1.02, 1.10) * sky_occ, up);
    radiance = radiance + evaluate_directional(light_data.directional, normal, view_dir, shininess) * (1.0 - shadow_factor);
    for (var i = 0u; i < 4u; i = i + 1u) {
        radiance = radiance + evaluate_point(light_data.points[i], input.world_pos, normal, view_dir, shininess);
    }
    // 原实现 min(radiance, 1) 硬截顶：太阳强度 1.5 时所有 NdotL > 0.5 的面全部饱和成
    // 同一个 1.0（水平屋顶与 30° 斜面完全同色），大面朝向梯度被抹平成一片"塑料"。
    // 改指数压缩：单调、永不截顶，越亮压缩越狠但顺序不变，朝向差异得以保留。
    // 🌤 **背光面的天光反弹**（2026-12-04，特征位 2048 / `RV3D_NO_SKY_BOUNCE=1` 关）。
    // 现状：背光楼面（n·L<0）只吃到环境光那 0.28 一档，实测整幅 p50 从 81 掉到 41、
    // 58.8% 像素 < 48 ⇒ 窗洞/层线/材质全部读不出来（这不是窗玻璃的问题，是**整体照度**）。
    // 真实世界里背光面靠"天空半球 + 对面楼的反弹"活着，方向性很弱但**色彩偏冷**。
    // 这里只给 `n·L < 0` 的面补一层冷色反弹，受光面与天空**逐像素不变**。
    // 实测（背光墙机位 800x500，只改这一个系数）：
    //   关 → 1.53：p5 16→26（**+62%**）、p50 41→53（+29%）、背光墙高频 16.18→17.97（**+11%**）；
    //   而 **p95 227→227（0.0%）**、亮部(>150)均值 207.7→207.7（**0.0%**）、
    //   天空 226.60→226.60（**逐位不变**）⇒ 只抬"压死的背光面"。
    // 中间档 0.85 只有 p5 16→23，1.53 才够（再往上没试，1.53 已接近 1:2 的照度差）。
    if ((u32(round(light_data.weather.w)) & 2048u) != 0u) {
        let to_sun = normalize(light_data.directional.direction.xyz);
        let nl = dot(normal, to_sun);
        let backlit = 1.0 - smoothstep(-0.20, 0.10, nl);
        if (backlit > 0.001) {
            // 冷色（天空蓝的补色方向）+ 一点竖直偏好：垂直面比朝下的面吃到更多天光。
            let up_pref = 0.55 + 0.45 * clamp(normal.y * 0.5 + 0.5, 0.0, 1.0);
            let bounce = vec3<f32>(0.30, 0.36, 0.46) * light_data.ambient.w;
            radiance = radiance + bounce * (backlit * up_pref * 1.53);
        }
    }
    let tone = vec3<f32>(1.0) - exp(-radiance * 1.55);
    return color * tone * weather_stain(input.world_pos, normal, deriv);
}

// ============================================================
// 立面图案（世界坐标定义 + 严格盒式平均；只在 marker 分支调用）
// ============================================================
// ⚠ FLOOR_H 必须等于 city.rs 的 FLOOR_H（3.15m）。层带/层线/壁柱/女儿墙全按它排布，
// 着色器里的"层相位"若与它不同步，暗带就会画在**看得见的**混凝土裙墙和层线上，而不是
// 画在已被真实窗带盒遮住的玻璃位置 → 整栋楼被切成一道亮一道黑的空框架。
// （旧值用 3.0m 周期：每层错 0.15m，20 层累积 3m ≈ 一整层，正好把暗带推到混凝土上。）
const FLOOR_H: f32 = 3.15;
// 幕墙分格宽度（米）：16m 宽的楼 ≈ 11 格；金属竖梃 0.055*2*1.45 ≈ 16cm
const GLASS_PANE_W: f32 = 1.45;
// city.rs::building 的窗带在本层里的标高区间（band_base = fy+0.62，band_top = fy+2.73）
const BAND_LO: f32 = 0.62;
const BAND_HI: f32 = 2.73;

// 沿墙横向的世界坐标 u + 该轴的米/像素足迹（两者必须同源，否则竖梃周期与收敛量不匹配）
fn facade_u(nrm: vec3<f32>, world_pos: vec3<f32>, deriv: vec3<f32>) -> vec2<f32> {
    // 法线主轴是 X → 该面由 (y,z) 张成 → 横向是 z；主轴是 Z → 横向是 x。
    // ⚠ 旧 D11 恰好选反（对 |n.x|>|n.z| 的面取 world_pos.x，而该面上 x 是**常数**）
    // → 竖梃项在每面墙上都退化成同一个常数 → 一根竖梃都画不出来，窗带读成通长的
    // 近黑横条（缺陷单第 1 条最直接的成因；它只影响带竖梃的那一项，所以一直没被查到这里）。
    let x_face = abs(nrm.x) > abs(nrm.z);
    return vec2<f32>(select(world_pos.x, world_pos.z, x_face),
                     select(deriv.x, deriv.z, x_face));
}

// 玻璃幕墙底色调制：逐层上亮下暗 + 金属竖梃 + 逐格随机（"这格卷帘放下了/那格开着灯"）。
// 均值刻意压在 ≈0.95：玻璃必须仍比混凝土墙暗一档，只是不再是一片死平的黑。
fn glass_shade(nrm: vec3<f32>, world_pos: vec3<f32>, deriv: vec3<f32>) -> f32 {
    let axes = facade_u(nrm, world_pos, deriv);
    let u = axes.x;
    let du = axes.y;
    // ① 逐层上亮下暗：同层玻璃顶部反射天顶、下沿望进室内深处。与真实窗带同锁相位，
    //    所以带体内（本层的 BAND_LO~BAND_HI）正好走完 1.28→0.74 这一趟渐变。
    let ph = fract(world_pos.y * (1.0 / FLOOR_H));
    let grad = mix(1.28, 0.74, smoothstep(BAND_LO / FLOOR_H, BAND_HI / FLOOR_H, ph));
    // ② 竖梃：金属框比玻璃亮，把"一整条玻璃"切成一格一格（没有它，窗带就是悬挑黑鳍片）。
    //    相位 +0.5 让梃落在 [0,1) 内部——否则盒式平均会在 fract 的接缝处算错。
    let pu = fract(u * (1.0 / GLASS_PANE_W) + 0.5);
    let half_u = clamp(du * (0.5 / GLASS_PANE_W), 1e-4, 0.5);
    let mull = band_coverage(pu, half_u, 0.5 - 0.055, 0.5 + 0.055);
    // ③ 逐格随机：格号 = (开间, 层)。这是**世界哈希**，一个像素盖不满一格时必须收敛，
    //    否则就是移动时的闪点。（旧实现用 fract(sin(dot(world_pos.xz))) 逐像素随机，
    //    且收敛量取自 fwidth(uv)——而 ICO/SPH 模板的所有顶点 uv 恒为 (0,0)，
    //    fwidth=0 → detail 恒等于 1 → 树冠噪声在**任何距离**都是满幅，见 fs_main 的
    //    is_canopy 分支（那条已改成世界值噪声 + 按米收敛）。）
    let near = 1.0 - smoothstep(0.10, 0.45, max(du, deriv.y));
    let pane_i = i32(floor(u * (1.0 / GLASS_PANE_W)));
    let floor_i = i32(floor(world_pos.y * (1.0 / FLOOR_H)));
    let rooms = mix(1.0, 0.62 + 0.50 * lattice_hash(pane_i, floor_i), near);
    return grad * rooms * (1.0 + 0.55 * mull);
}

// 中性混凝土立面上"窗洞"的暗化量 ∈ [0,1]。半宽上限 0.5 = 一整层：取到时结果恰好等于
// 一个完整周期的平均覆盖率，于是远处自然收敛到真实灰底而不是越远越黑（盒式平均自带）。
fn window_dark(nrm: vec3<f32>, world_pos: vec3<f32>, deriv: vec3<f32>) -> f32 {
    let axes = facade_u(nrm, world_pos, deriv);
    let half_y = clamp(deriv.y * (0.5 / FLOOR_H), 1e-4, 0.5);
    let ph = fract(world_pos.y * (1.0 / FLOOR_H));
    let win = band_coverage(ph, half_y, BAND_LO / FLOOR_H, BAND_HI / FLOOR_H);
    let pu = fract(axes.x * 0.5 + 0.5);
    let half_u = clamp(axes.y * 0.25, 1e-4, 0.5);
    let mull = band_coverage(pu, half_u, 0.5 - 0.07, 0.5 + 0.07);
    return win * (1.0 - 0.7 * mull);
}

// ---- 画质里程碑 1 用的世界尺度噪声（2026-10-21）----
fn sf_hash21(p: vec2<f32>) -> f32 {
    var q = fract(p * vec2<f32>(123.34, 456.21));
    q = q + dot(q, q + 45.32);
    return fract(q.x * q.y);
}
fn sf_vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = sf_hash21(i);
    let b = sf_hash21(i + vec2<f32>(1.0, 0.0));
    let c = sf_hash21(i + vec2<f32>(0.0, 1.0));
    let d = sf_hash21(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// 🌧 湿地面（2026-10-29）：阴雨时地面更暗 + 掠射角菲涅尔反光（湿面的亮边）。
//    只给地面/地形（flat_flag<=0.5）调用；建筑/道具不参与，否则整城像泡在水里。
fn wet_ground(col: vec3<f32>, input: VertexOutput) -> vec3<f32> {
    let wet = light_data.weather.y;
    if (wet <= 0.001) {
        return col;
    }
    let wv = normalize(-input.view_dir);
    // 不依赖 fs_main 里的局部 fnrm：直接用世界坐标的屏幕导数取面法线，再翻到朝向相机一侧。
    var wn = normalize(cross(dpdx(input.world_pos), dpdy(input.world_pos)));
    if (dot(wn, wv) < 0.0) {
        wn = -wn;
    }
    // 🔴 掠射角要**限幅**（2026-10-29 真机：远处平地整片发白）：
    // 平地法线≈+Y，掠射时 dot→0 ⇒ fres→1，再把雾色（很亮）乘 0.45 打上去，
    // 于是"地平线附近的地面"变成一大片白楔形。这里把 fres 夹到 0.35 并乘距离衰减。
    let ndv = clamp(dot(wn, wv), 0.0, 1.0);
    let fres = min(pow(1.0 - ndv, 4.0), 0.35);
    let dist_fade = 1.0 - smoothstep(25.0, 90.0, length(input.view_dir));
    // 极轻微的水面流动，避免反光像贴纸。
    let ripple = 0.92 + 0.08 * sin(light_data.weather.z * 1.7 + input.world_pos.x * 0.35
                                + input.world_pos.z * 0.27);
    return col * (1.0 - 0.18 * wet) + fog_tint() * (0.28 * fres * wet * ripple * dist_fade);
}

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    // 画面功能位掩码（weather.w）：1=地面分层、2=立面层线、4=枪体明暗。

    // 🔬 **诊断直出通道**（2026-12-04，位 1024 / `RV3D_DEBUG_VCOL=1`）。
    // 作用：把"到底是**基色**错还是**光照**错"一次切开 —— 查"窗洞读不出来"时，
    // 我连续两轮靠猜阈值写掩码（结果 0.01% / 0.13%，等于没生效），最后靠这条通道
    // 一眼看出：**窗玻璃的顶点色是纯黑、墙面是米色**，而两者的 `base`（贴上材质后）
    // 完全同色（线性亮度 0.186 vs 0.189）⇒ 任何按 `base` 写的判据都不可能区分玻璃。
    // 通道含义：R = flat_flag/3（1.25 ⇒ 0.42，可判 authored；1.69 之类就是别的路径），
    //           G = 1-|n.y|（0=水平面、1=竖直面），
    //           B = input.color 的亮度（窗玻璃≈0、墙面≈0.75）。
    // ⚠ 三个通道都是**线性值写到 sRGB 帧缓冲**，读图时别再信"看到的就是数"。
    {
        let bits = u32(round(light_data.weather.w));
        if ((bits & 1024u) != 0u) {
            let vdir_d = normalize(input.view_dir);
            let nrm_d = select(safe_face_normal(input.world_pos, vdir_d),
                               input.normal / max(length(input.normal), 1e-6),
                               length(input.normal) > 1e-3);
            return vec4<f32>(input.flat_flag / 3.0, 1.0 - abs(nrm_d.y),
                             dot(input.color, vec3<f32>(0.2126, 0.7152, 0.0722)), 1.0);
        }
    }
    let feature_bits = u32(round(light_data.weather.w));
    // ---- 运动向量调试可视化（RV3D_MV_DEBUG=1，2026-10-11）----
    // 这是**运动向量的验收工具**：MV 的符号 / 单位 / 是否恒 0，只能靠它看出来。
    //   0.5 灰 = 无运动；R>0.5 = 向后（或向右）；G>0.5 = 向下
    //   ⚠️ **放大 10 倍** —— 正常的逐像素 MV 通常远小于 1 个 UV 单位，不放大是一片灰。
    //   判据：相机静止 ⇒ 全屏均匀 0.5 灰；相机平移 ⇒ 均匀某一色；
    //         相机旋转 ⇒ 径向渐变（中心无位移、边缘位移最大）。
    if (input.mv_debug >= 0.5) {
        // 🔴 **比值编码**（2026-10-13 改）：R 放运动向量、G 放**已知参考 0.5**。
        //
        // 为什么不能直接读 R：实测这条输出链路带一个**状态相关的增益** ——
        // 同一个常量 `vec4(1.0, 0.5, 0.25, 1.0)` 在不同画面状态下被读成
        // 0.702× / 0.278× / 0.106×（菜单/HUD 的压暗叠加层）。
        // **任何"从颜色解码出的数值"在那个增益未知时都不成立。**
        //
        // 同像素里放一个已知参考，用比值解就与增益无关：
        //     R = s·(mv.x·10 + 0.5)，G = s·0.5
        //     ⇒ mv.x = (2·R/G − 0.5) / 10      （s 自动约掉）
        // B 同理放 mv.y 的参考（恒 1.0，用于交叉校验）。
        return vec4<f32>(
            input.mv.x * 10.0 + 0.5,
            0.5,
            input.mv.y * 10.0 + 0.5,
            1.0,
        );
    }
    // 消融档 3：片元直出常量色（量纯补充/几何下限；默认档 0 不进这里）
    if (light_data.shadow.config.w > 2.5 && light_data.shadow.config.w < 3.5) {
        return vec4<f32>(1.0, 0.0, 1.0, 1.0);
    }
    if (input.fade <= 0.02) {
        discard;
    }
    // 自发光（爆炸/枪口焰/烟雾粒子；顶点阶段用 fade 编码种类）。
    // 旧实现直出纯色 → 均匀缩放的球壳在屏幕上就是一张平面着色的多边形纸片（D8）。
    // 这里不引入 alpha 混合（主 pass 是全不透明管线），纯靠视相关径向衰减把亮度压向
    // 轮廓来伪造体积光晕：ndv = |N·V| 在球心≈1、轮廓≈0。
    if (input.fade > 1.0) {
        let edir = normalize(input.view_dir);
        let enorm = safe_face_normal(input.world_pos, edir);
        let ndv = abs(dot(enorm, edir));
        if (input.fade > 3.0) {
            // 烟：暗灰、中心略亮、边缘缓衰减，并吃一点环境光，避免变成纯黑洞
            let amb = light_data.ambient.rgb * light_data.ambient.w;
            return vec4<f32>(input.color * (0.40 + 0.60 * ndv) + amb * 0.35, 1.0);
        }
        // 火：中心过曝白热 + 向外快速衰减成 tint 本色边缘 → 有核有晕，不再是一张饼
        let core = pow(ndv, 2.2);
        let hot = pow(ndv, 7.0);
        return vec4<f32>(input.color * (0.22 + 1.55 * core) + vec3<f32>(1.0) * hot * 0.55, 1.0);
    }
    // 枪模（flat=3）：顶点色已含烘焙光照，直出（不再被实时光照二次处理）
    if (input.flat_flag > 2.5) {
        // 🔫 近景材质（2026-10-29）：枪模此前是**纯色平涂**（直接 return 顶点色），
        // 近看没有任何明暗层次 ⇒ 用户"看不出是个游戏"的一大来源。
        // 用顶点法线 + 主光做一次最便宜的 N·L，并加一圈很窄的边缘光。
        if ((feature_bits & 4u) != 0u) {
            let gn = normalize(input.normal);
            let gv = normalize(-input.view_dir);
            let gl = normalize(light_data.directional.direction.xyz);
            let ndl = clamp(dot(gn, gl), 0.0, 1.0);
            let rim = pow(1.0 - clamp(dot(gn, gv), 0.0, 1.0), 3.0);
            let base = input.color;
            // 0.45 + 0.50·N·L：不越过 1.0，避免枪身高光糊成白块（A/B 实测 0.62+0.55 会过曝）。
            let col = base * (0.45 + 0.50 * ndl)
                    + vec3<f32>(0.14, 0.15, 0.18) * (rim * 0.5);
            return vec4<f32>(col * input.fade, 1.0);
        }
        return vec4<f32>(input.color * input.fade, 1.0);
    }
    // marker/NPC 材质编码路径：flat_flag=1（marker）/ 2（NPC），按顶点 UV 采样
    // 程序化皮肤纹理（立方体每面 UV 铺满 0..1，与 procedural.rs 皮肤纹理逐面对齐）。
    // RV3D_SKIN_TEX=1（light_data.flags.z）启用；缺省 0 保持纯色路径（冒烟基线不变）。
    if (input.flat_flag > 0.5) {
        var base: vec3<f32> = input.color;
        // 世界足迹 + 面法线在这里**统一算一次**：原来 D11、NPC 轮廓分离各自
        // normalize(cross(dpdx,dpdy)) 一遍，且都在 if 分支里取导数（分支在面的边界上
        // 非一致控制流，fwidth 属未定义），统一提到分支外既省钱也更稳。
        let deriv = world_derivatives(input.world_pos);
        let dmax = max(deriv.x, max(deriv.y, deriv.z));
        let vdir = normalize(input.view_dir);
        let cr = cross(dpdx(input.world_pos), dpdy(input.world_pos));
        // 退化面（相交缝 sliver）的 cr 模长趋 0 → normalize 出 NaN，会穿透 valid_nrm
        // 的 smoothstep 把 base/光照全染 NaN → 落盘纯黑。与 safe_face_normal 同一相对判据。
        let crl = length(cr);
        // 画质 M2：有顶点法线就用它（透视校正插值 ⇒ 曲面平滑着色）；没有则回退到
        // 屏幕导数面法线（保证 mesh 路径的盒子/NPC 与旧行为逐像素一致）。
        let nrm_len = length(input.normal);
        let has_nrm = nrm_len > 1e-3;
        var fnrm = select(vdir, cr / max(crl, 1e-9), crl / max(dmax * dmax, 1e-9) > 1e-3);
        if (has_nrm) {
            fnrm = input.normal / nrm_len;
        }
        if (dot(fnrm, vdir) < 0.0) {
            fnrm = -fnrm;
        }
        // 退化法线判据：|cross| / |足迹|² ≈ 两条屏幕导数向量的夹角正弦。
        // 三角形轮廓/亚像素面上它趋 0 → 法线是纯噪声。玻璃的菲涅耳项若不加这道闸，
        // ndv 会随机取到 0 → fres=1 → **每栋楼的轮廓长出一圈亮边**（自己引入的走样）。
        let valid_nrm = select(
            smoothstep(0.03, 0.22, length(cr) / max(dmax * dmax, 1e-6)),
            1.0,
            has_nrm,
        );
        // D12：皮肤/迷彩是**逐面 0..1 UV** 域的信号，所以它的收敛量必须用 fwidth(uv)
        // （一个像素盖过面的 1.5% 就该收）。⚠ 这个 detail 不能拿去收敛任何"按米定义"
        // 的信号（窗带/玻璃分格/树冠斑驳）：面的物理尺寸从 0.3m 木箱到 30m 大楼差 100 倍，
        // 同一个 detail 值意味着差 100 倍的世界频率——那条纪律现在由 world_derivatives 承担。
        let foot = max(abs(fwidth(input.uv).x), abs(fwidth(input.uv).y));
        let detail = 1.0 - smoothstep(0.015, 0.22, foot);
        // 外部建模网格（vs_main 给 flat_flag = 1.25）：下面四条"给纯 tint 盒子补细节"的
        // 程序化效果一律跳过，只保留 base = 顶点色 → 光照 → 阴影 → 雾。
        // 不跳过的后果是实打实的：窗带按 FLOOR_H=3.15 画在 3.4m 楼层的 GLB 立面上、
        // 每层错位 0.25m 越往上漂越多；混凝土皮肤按"每面 0..1 UV"采样，而 GLB 是世界
        // 投影 UV，会把墙纹任意铺开。
        let authored = input.flat_flag > 1.1 && input.flat_flag < 1.4;
        // 玻璃判据（b > r*1.4）沿用 D2 不动；但必须提到皮肤分支**之外**：
        // 旧代码写在 if (flags.z >= 0.5) 里面，RV3D_SKIN_TEX=0 时这条路径整体不成立。
        let is_glass = !authored && input.flat_flag < 1.5 && input.color.b > input.color.r * 1.4;
        let is_canopy = !authored
            && input.flat_flag < 1.5
            && base.g > base.r && base.g > base.b * 1.4;
    // 🎨 **画质里程碑 1：程序化立面材质**（2026-10-21）。
    // authored GLB 建筑与 marker 柱/围墙原先只有顶点色：一面 30m 墙在屏幕上是一整块
    // 均匀色，是"纸片感"的最大来源。这里按**世界尺度**（米，不是逐面 UV）叠三种真实线索，
    // 并用屏幕足迹 `deriv` 收敛，保证远处不闪：
    //   ① 预制板缝：竖缝 3.6m、横缝 3.15m（= FLOOR_H），缝宽 3–4cm，暗 30%；
    //   ② 混凝土颗粒：7Hz 值噪声，±5% 亮度；
    //   ③ 竖向雨痕：1.7Hz 噪声 × 离地包络，最暗 18%。
    // 只在"近竖直 + 低饱和 + 非绿"的面生效 —— 树、玻璃、彩色面不碰。
    if (!is_glass && !is_canopy) {
        let an = abs(fnrm);
        let cmax = max(base.r, max(base.g, base.b));
        let cmin = min(base.r, min(base.g, base.b));
        let sat = (cmax - cmin) / max(cmax, 1e-3);
        let vertical = 1.0 - smoothstep(0.55, 0.80, an.y);
        if (vertical > 0.01 && sat < 0.30 && base.g <= base.r * 1.15) {
            let along = select(input.world_pos.x, input.world_pos.z, an.z > an.x);
            let foot_a = max(deriv.x, deriv.z);
            let foot_y = deriv.y;
            let dh = abs(fract(along / 3.6 + 0.5) - 0.5) * 3.6;
            let dv = abs(fract(input.world_pos.y / 3.15 + 0.5) - 0.5) * 3.15;
            let seam = max(
                1.0 - smoothstep(0.030, 0.030 + foot_a * 1.5, dh),
                1.0 - smoothstep(0.038, 0.038 + foot_y * 1.5, dv),
            );
            // 🔴 **高频项必须随距离收敛**（2026-11-27 修）：`grain` 是 7 Hz（≈14cm 颗粒），
            // 而它原来**完全没有距离淡出** —— 一个像素盖过好几格时值噪声退化成逐像素随机，
            // 整面墙读作"绒状/布纹/木板"，正是用户截图里那片墙。取证：把皮肤/道具图集/
            // 程序化贴图**全关**花纹仍在 ⇒ 根因在这条路径。
            // `fine`：3cm/像素时满幅，16cm/像素归零。`seam`（3cm 板缝）本来有自己的足迹收敛，不动。
            // 🔴 收敛窗口必须按**半波长**定，不能凭手感：grain 是 7 周期/米 ⇒ 波长 14cm，
            // 半波长 7cm。一个像素一旦盖过 7cm，这个频率就压在 Nyquist 之上、必然拍成
            // 斜向点链（8× 放大实测：单像素暗点成对角线，周期约 3px）。
            // 原来窗口写成 3~16cm，到 7cm 时只衰减到 0.46 —— 所以"改了但几乎没变"
            // （实测高频能量 19.70 → 19.65）。现在 2cm 满幅、7cm 归零。
            let fine = 1.0 - smoothstep(0.02, 0.07, dmax);
            let grain = (sf_vnoise(vec2<f32>(along * 7.0, input.world_pos.y * 7.0)) - 0.5)
                * fine;
            let streak = (sf_vnoise(vec2<f32>(along * 1.7, 3.1)) - 0.5)
                * smoothstep(0.0, 1.5, input.world_pos.y)
                * (1.0 - smoothstep(6.0, 22.0, input.world_pos.y))
                * mix(0.35, 1.0, fine);
            base = base
                * (1.0 - seam * 0.42 * vertical + grain * 0.16 * vertical
                   - streak * 0.24 * vertical);
        }
    }
        // 树冠杂色（2026-08-23 纸片树修复的第二次修正）：旧实现是**逐像素**随机
        // fract(sin(dot(world_pos.xz))*43758) 且按 uv 域的 detail 收敛——而 mesh 路径
        // ICO/SPH 模板所有顶点 uv 恒为 (0,0) → fwidth(uv)=0 → detail 恒为 1 →
        // 满幅逐像素白噪覆盖整个树冠，站远看就是"一簇彼此分离的、闪着噪点的扁平多边形"，
        // 相机一移动噪点整体沸腾（缺陷单"移动时大量线条"的第四条来源）。
        // 改成：① 世界坐标**值噪声**（连续、可平均，格距 ~1.1m = 一团叶子的大小）；
        //      ② 按米/像素足迹收敛，一个像素盖过 0.25m 就退场。
        if (is_canopy) {
            let lump = 1.0 - smoothstep(0.06, 0.25, dmax);
            let v = vnoise2(input.world_pos.xz * 0.9);
            base = base * mix(1.0, 0.80 + 0.40 * v, lump);
        }
        if (light_data.flags.z >= 0.5 && input.flat_flag > 1.5) {
            // NPC 士兵：迷彩军服纹理 × 阵营 tint（去饱和纹素保留色相）
            let texel = textureSample(npc_skin_tex, texture_sampler, input.uv);
            let luma = dot(texel.rgb, vec3<f32>(0.299, 0.587, 0.114));
            // 近处幅度 0.55+0.90·luma 与 D1 验收式逐位一致（勿回退），远处收到 0.55+0.12·luma
            base = input.color * (0.55 + (0.12 + 0.78 * detail) * luma);
        } else if (light_data.flags.z >= 0.5 && !is_glass && !is_canopy && !authored
                   && input.flat_flag < 1.02) {
            // marker 障碍：混凝土墙纹理 × 障碍 tint（近期权重 0.45：tint 保色相，纹理供细节）
            //
            // 🔴 `!is_canopy` 是补漏，不是新行为。上面 756-759 的树冠值噪声是
            // **2026-08-23 为修"纸片树 / 移动时大量线条"专门加的**，而本分支写的是
            // `base = mix(input.color, …)` —— **从 `input.color` 起重算，不带上游 `base`**，
            // 于是树冠噪声被整块覆盖：树冠/灌木重新变回"贴了砂浆缝的纯色团"，
            // 且 `detail` 对 SPH/ICO 恒为 1（那两套模板 uv≡(0,0)，见 663-667 的注释）
            // ⇒ 距离衰减也救不了它，近看就是叶子上长砖缝。
            // 同一条排除在 PT 侧一直是有的（`pt_panorama.glsl` 的 `masonry` 条件），
            // 所以两侧对每丛灌木都不一致；`procedural.rs:627` 那句
            // "树=绿色细节…共用此皮肤"是 §22.7 之前的旧设计，已被 8-23 的树冠噪声取代。
            //
            // `flat_flag < 1.02` = 顶点/mesh 两侧的尺寸闸（1.05 = "这件太小、不可能是砌体"）。
            // 少了它，0.34m 的花岗岩护柱会在一根柱子上摆出"一道被切断的竖缝 + 4 道横缝"，
            // 读作刷了条纹而不是砌了砖——见 vs_main 上方 MASONRY_MIN_SPAN 的取证。
            //
            // 🔴 皮肤按**世界尺度**采样（§22.4b/§22.4f）。原来直接用 `input.uv`，而 marker
            // 的模板 uv 是**逐面 0..1**（铁律 B），`marker_skin` 又在这 0..1 内画 4×4 砖
            // ⇒ 砖行高 = 面高 ÷ 4，**随物体大小线性缩放**：0.45m 护柱得 11cm 砖，
            // 而 2.35m 边界围墙得 **59cm 巨砖**（§22.4f 用围墙竖直 FFT 主峰 k=4=0.570m
            // 定量确认，肉眼亦数到约 4~5 道横带）。真实混凝土砌块约 0.20m 高 × 0.40m 宽，
            // 与墙多大无关 ⇒ 按主轴把世界坐标投影到面内平面，再换算成米制 tile：
            // 一个 tile = 4 砖 ⇒ 水平方向每 1.6m、竖直方向每 0.8m 一个 tile。
            // 分母与 `procedural.rs::marker_skin` 的 `rows=4`/`u*4.0` 同源，勿在此另猜。
            // 远距收敛沿用下面既有的 `detail` 因子，不新增第二套衰减。
            //
            // 🔴 但**朝下的水平面不画砌块网格**（§23.7 / §23.8）。上面三分支对"水平面"
            // 一视同仁：法线主轴是 Y 就取 `world_pos.xz`，于是顶面与底面都显示一张
            // 1.6m×0.8m 的**平面方格网**。这两件事并不等价：
            //   · **顶面**读作帽石/铺地的分缝——俯视实拍 `copingt_b.png` 判定可接受 ⇒ 保持原样；
            //   · **底面**从下方掠射看就是一张"吊顶"，而**同一根构件的竖直面**画的是 0.2m
            //     砖行顺砌（`sw02_b.png` 正中的横梁）⇒ 一个物体上并排两套砌体系统。
            // 真实砌体不存在"底面露出砖的平面排布"：砖墙底面要么露一排砖端，要么是全浇
            // 混凝土的模板缝，不会是 1.6m 见方的砖格 ⇒ 这是**物理判据，不是口味取舍**，
            // 也正因此只切朝下的那一半、不动刚被实拍判定为可接受的顶面。
            // `fnrm` 在前面已翻向观察者 ⇒ 看得见的底面必有 `fnrm.y < 0`；
            // 竖直面的 `fnrm.y ≈ 0`，走 x/z 主轴分支，完全不受这条影响。
            let an = abs(fnrm);
            if !(an.y > an.x && an.y > an.z && fnrm.y < 0.0) {
                var skin_uv = input.world_pos.xy;
                if (an.x > an.y && an.x > an.z) {
                    skin_uv = input.world_pos.zy;
                } else if (an.y > an.x && an.y > an.z) {
                    skin_uv = input.world_pos.xz;
                }
                base = mix(input.color,
                           textureSample(marker_skin_tex, texture_sampler,
                                         skin_uv / vec2<f32>(1.6, 0.8)).rgb,
                           0.45 * (0.25 + 0.75 * detail));
            }
        }
        // 玻璃底面：逐层渐变 + 分格 + 逐格随机（见 glass_shade）。
        // 只给**近竖直**的面画"层/格"图案：天窗、占领底盘这类横放的蓝面没有楼层可言，
        // 让它们保持纯色 tint + 下面的天空反射（屋顶玻璃本来就该泛天光）。
        if (is_glass) {
            let gfac = smoothstep(0.35, 0.75, 1.0 - abs(fnrm.y));
            base = base * mix(1.0, glass_shade(fnrm, input.world_pos, deriv), gfac);
        }
        // D11（第二次修正）：窗带由片元画在**中性混凝土立面**上，零新增几何、零深度风险。
        // 分类一律用 input.color（逐实例常量），不用被皮肤纹理改写过的 base。
        // 通道极差判据天然排除砖墙(红)/木掩体(棕)/树冠(绿)——否则围墙上会长出窗户。
        if (!authored && input.flat_flag < 1.5 && !is_glass) {
            let cmax = max(input.color.r, max(input.color.g, input.color.b));
            let cmin = min(input.color.r, min(input.color.g, input.color.b));
            let neutral = 1.0 - smoothstep(0.06, 0.14, cmax - cmin);
            let vert = 1.0 - abs(fnrm.y);
            // 窗带只从 3m（二层）以上开始：混凝土围墙/矮裙房同样是中性灰，
            // 没有这道下限会在墙上画出一条通长深色窗带。
            if (vert > 0.5 && neutral > 0.01 && input.world_pos.y > 3.0) {
                // 暗化 0.22：玻璃带应比混凝土立面暗一档，而不是变成黑洞。
                // 收敛由 window_dark 的盒式平均负责（严格守恒覆盖率），不再挂 detail。
                base = base * mix(1.0, 1.0 - 0.22 * window_dark(fnrm, input.world_pos, deriv),
                                  vert * neutral);
            }
        }
        // 轮廓分离（D12）：掠射角提亮，让士兵从背景里"读得出来"。
        // 只乘一个亮度标量、不改 RGB 分量比例 → 阵营色相与饱和度保持 D1 验收结论有效。
        if (input.flat_flag > 1.5) {
            base = base * (1.0 + 0.45 * pow(1.0 - abs(dot(fnrm, vdir)), 3.0));
        }
        // ---- Authored 树冠（GLB tree_oak）叶团杂色（2026-10-23）----
        // `is_canopy` 只覆盖 marker 模板树；GLB 行道树走 authored ⇒ 一整块平绿。
        // 放在**光照前最后一步**（authored 必经），只改 base 亮度、不改色相。
        if (authored && !is_glass) {
            let gsat = input.color.g >= input.color.r * 1.12
                && input.color.g >= input.color.b * 1.12;
            if (gsat) {
                let lump = 1.0 - smoothstep(0.06, 0.30, dmax);
                let p = input.world_pos.xz;
                let n1 = vnoise2(p * 0.85 + vec2<f32>(input.world_pos.y * 0.6, 0.0));
                let n2 = vnoise2(p * 2.7 + vec2<f32>(13.0, 7.0));
                base = base * mix(1.0, 1.0 + (n1 - 0.5) * 0.80 + (n2 - 0.5) * 0.32, lump);
            }
        }
        // ---- 墙基污渍带（2026-10-23）：雨水溅泥 + 泛碱，离地 ~0.15–1.4m 渐隐 ----
        // 位置在**光照前最后一步**：marker 混凝土墙与 GLB 立面都走这里（GLB 道具的
        // flat_flag 实际落在 NPC 区间、并不是 authored，所以不能只给 authored 加）。
        // 只作用于"近竖直 + 低饱和"的面：树、玻璃、彩色容器不受影响。
        if (!is_glass && !is_canopy && input.flat_flag > 0.5 && input.flat_flag < 2.5) {
            let an_g = abs(fnrm);
            let vertical_g = 1.0 - smoothstep(0.55, 0.80, an_g.y);
            let cmax_g = max(base.r, max(base.g, base.b));
            let cmin_g = min(base.r, min(base.g, base.b));
            let sat_g = (cmax_g - cmin_g) / max(cmax_g, 1e-3);
            if (vertical_g > 0.01 && sat_g < 0.35) {
                let along_g = select(input.world_pos.x, input.world_pos.z, an_g.z > an_g.x);
                let grime_h = 1.0 - smoothstep(0.15, 1.4, input.world_pos.y);
                let splash = sf_vnoise(vec2<f32>(along_g * 0.75, input.world_pos.y * 0.55 + 11.0));
                base = base * (1.0 - vertical_g * grime_h * (0.16 + 0.20 * splash));
            }
        }
        // ---- 窗洞玻璃感（2026-10-23）----
        // GLB 楼的窗洞是**纯黑矩形**、没有玻璃，远看像一排黑洞。对"近竖直 + 亮度极低"的面
        // 加一层天光反射（越掠射越强，近似菲涅耳），把黑洞读成玻璃窗。
        // 只动 marker/NPC 区间（GLB 道具的 flat_flag 落在这里，见 PROGRESS 2026-10-23 记录）。
        if (!is_glass && !is_canopy && input.flat_flag > 0.5 && input.flat_flag < 2.5) {
            let an_w = abs(fnrm);
            let vert_w = 1.0 - smoothstep(0.50, 0.80, an_w.y);
            let lum_w = dot(base, vec3<f32>(0.2126, 0.7152, 0.0722));
            if (vert_w > 0.25 && lum_w < 0.05) {
                let vdir_w = normalize(input.view_dir);
                let ndv_w = abs(dot(fnrm, vdir_w));
                let fres_w = pow(1.0 - ndv_w, 3.0);
                let sky_w = light_data.ambient.rgb * light_data.ambient.w * 2.2;
                base = base + sky_w * (0.22 + 0.78 * fres_w);
            }
        }
        // 障碍/NPC：应用 Blinn-Phong（同地面路径）——消除纯色剪影的纸片感
        // 🏢 **建筑立面图集**（2026-12-04）：三种立面纵向排在一张 1024x2688 图集里
        //   band 0 = 苏联预制板（4 开间 x 4 层，tile 14.4m x 12.6m，一层 3.15m = FLOOR_H）
        //   band 1 = 抹灰老城（3 开间 x 2 层，tile  9.6m x  6.3m）
        //   band 2 = 厂房（2 扇高窗 + 波纹钢板，tile 12.0m x 10.5m）
        // **按街区确定性选 band**（40m 一格的哈希）⇒ 同一条街同一风格、相邻街区不同，
        // 不需要新顶点属性、也不需要每栋楼一次 draw call。
        //   · X 用**镜像平铺** `abs(fract(x/T)-0.5)*2`：开间左右对称 ⇒ 接缝看不出来；
        //   · Y 直接平铺：接缝落在层高，读作层间缝；
        //   · **显式 mip**：`fract` 会让导数在缝上爆掉，隐式 LOD 会沿缝出现一圈过暗/过亮的线。
        if (light_data.flags.z >= 0.5 && !is_glass && !is_canopy) {
            let an_w = abs(fnrm);
            let vert_w = 1.0 - smoothstep(0.55, 0.80, an_w.y);
            let cmax_w = max(base.r, max(base.g, base.b));
            let cmin_w = min(base.r, min(base.g, base.b));
            let sat_w = (cmax_w - cmin_w) / max(cmax_w, 1e-3);
            if (vert_w > 0.01 && sat_w < 0.75 && base.g <= base.r * 1.12) {
                let along_w = select(input.world_pos.x, input.world_pos.z, an_w.z > an_w.x);
                // 街区哈希（11m 格子，与地面"腹地"噪声同一族函数，保持城市分区一致）
                let blk = floor(input.world_pos.xz / 40.0);
                let bh = fract(sin(dot(blk, vec2<f32>(12.9898, 78.233))) * 43758.5453);
                let band = floor(bh * 3.0);
                // 🔴 **贴图只提供材质，不提供窗**（AGENTS 铁律 B 的 D11 教训）：
                // GLB 立面的窗是**真几何**（`build_city_kit.py` 的 punched openings + reveal），
                // 再画一层贴图窗就会错位 —— 上一版正是这么错的（空白山墙上也长出窗）。
                // tile 按**材质自身的模数**取：预制板 7.2x6.3m（2 层 2 板）、
                // 抹灰 4.5x6.3m、波纹钢 8.0x10.5m（肋距约 20cm）。
                var tile = vec2<f32>(7.2, 6.3);
                if (band > 1.5) {
                    tile = vec2<f32>(8.0, 10.5);
                } else if (band > 0.5) {
                    tile = vec2<f32>(4.5, 6.3);
                }
                let tx = abs(fract(along_w / tile.x) - 0.5) * 2.0;
                let ty = fract(input.world_pos.y / tile.y);
                // 一个像素盖过多少纹素：1024 纹素 / tile.x 米
                let lod = log2(max(dmax * (1024.0 / tile.x), 1.0));
                let texel = textureSampleLevel(wall_tex, texture_sampler,
                                               vec2<f32>(tx, (band + ty) / 3.0), lod);
                let tl = dot(texel.rgb, vec3<f32>(0.299, 0.587, 0.114));
                base = base * mix(1.0, 0.45 + 1.35 * tl, vert_w);
            }
        }
        let lit = apply_lighting(input, base);
        var shaded = lit;
        if (is_glass && light_data.flags.x >= 0.5) {
            // ---- 玻璃反射通路（缺陷单第 1 条的另一半）----
            // 旧实现只做了"玻璃跳过皮肤纹理、直出 tint"→ 一整面死平的近黑，
            // 玩家原话"建筑物里面的墙壁就像一片纸""能看穿"。真实玻璃的可辨识度不是
            // "暗"，而是：掠射角泛出天空（菲涅耳）、镜面方向有一道太阳 glint。
            // 这里给玻璃加一条独立的反射通路，**而不是把它提亮成灰墙**。
            let ndv = clamp(dot(fnrm, vdir), 0.0, 1.0);
            let fres = (0.04 + 0.96 * pow(1.0 - ndv, 5.0)) * valid_nrm;
            let rr = reflect(-vdir, fnrm);
            let up_t = clamp(rr.y * 0.5 + 0.5, 0.0, 1.0);
            // 反射向天 → 取天空色（与 FOG_TINT 同源，远处"楼—天"交界才连续）；
            // 反射向地 → 取暖而暗的地面反弹（楼脚下沿最暗，正是玻璃的样子）。
            let sky_col = mix(vec3<f32>(0.26, 0.23, 0.20),
                              FOG_TINT * vec3<f32>(1.30, 1.26, 1.12), up_t);
            // 影子里的天空反射要压一档（头顶被遮 → 看到的天空立体角变小）。
            // 用"光照结果 / 底色"反推该像素的照明水平，省掉第二次阴影采样、
            // 也不需要给 apply_lighting 加输出参数。
            let illum = min(1.0, dot(lit, vec3<f32>(0.3333))
                          / max(dot(base, vec3<f32>(0.3333)), 1e-3));
            var sheen = fres * sky_col * mix(0.30, 1.0, illum) * (0.30 + 0.70 * up_t);
            if (light_data.directional.direction.w >= 0.5) {
                // 太阳 glint：幂 140 → 一条很窄的高光带，随相机移动在楼面上滑过。
                // 这是"认出那是玻璃"最便宜也最强的一条线索，且它只出现在镜面角上，
                // 不会把整面楼提亮。
                sheen = sheen + pow(max(dot(rr, normalize(light_data.directional.direction.xyz)), 0.0), 140.0)
                      * light_data.directional.color_intensity.rgb
                      * light_data.directional.color_intensity.w * 0.5;
            }
            shaded = lit + sheen;
        }
        // ---- 接触暗角 + 天空遮蔽（2026-10-22，无新增资源/无新 pass）----
        //
        // 目标：解决"楼/箱/人贴地不落地、整体像硬纸板"的观感（Unity/UE 观感差距的第一项）。
        // 真正的屏幕空间 SSAO 要动主 pass 深度 resolve + 新 pass + 描述符集（高风险管线手术），
        // 这里先用**逐像素解析近似**把 80% 的效果拿到手：
        //   ① 天空遮蔽：法线朝上的面见得到天空、朝下的面（檐底/箱底/树冠下缘）看不到
        //      ⇒ 0.62（朝下）→ 1.0（朝上）；竖直面 ≈ 0.81；
        //   ② 接触暗角：离地 1.2m 内渐暗（0.72 → 1.0）——墙角、树根、箱底与地面之间
        //      没有环境光能挤进去，这是"浮空感"的主要来源。
        // 只乘亮度（RGB 同比例），不碰色相；夹在 [0.62, 1.0]，最多压暗 38%。
        // 自发光面（flat_flag=1.05）不参与；地面/地形走另一条分支,本来就不会进来。
        if (abs(input.flat_flag - 1.05) > 0.005) {
            let ao_up = clamp(fnrm.y, -1.0, 1.0);
            let ao_sky = 0.62 + 0.38 * (0.5 + 0.5 * ao_up);
            let ao_h = clamp(input.world_pos.y, 0.0, 1.2) / 1.2;
            let ao_contact = 0.72 + 0.28 * (ao_h * ao_h * (3.0 - 2.0 * ao_h));
            let ao = clamp(ao_sky * ao_contact, 0.62, 1.0);
            shaded = shaded * ao;

            // 🖼 道具 albedo 图集（2026-10-29）：带 UV 的件（uv 非零）才采样；
            // UV 全零 = 旧资产/程序化件 ⇒ 跳过，行为与上一版逐像素一致。
            // 🔴 仅 Authored（flat_flag 在 1.1..1.4）且设了图集槽位（flat_flag > 1.255）才读 instances 槽位与按格采样，
            //    未设槽位的实体（flat_flag == 1.25）直接走既有默认分支，零开销且零像素差。
            if (authored && input.flat_flag > 1.255) {
                let slot = u32(clamp(round((input.flat_flag - 1.26) * 2000.0), 0.0, 255.0));
                let slot_tint = instances[PROP_ATLAS_INSTANCE_BASE + slot].tint;
                let col = clamp(round(slot_tint.x), 0.0, 3.0);
                let row = clamp(round(slot_tint.y), 0.0, 3.0);
                let uv_scale = max(slot_tint.z, 1e-4);
                let origin = vec2<f32>(col, row) * 0.25;
                let in_cell = fract(input.uv * uv_scale);
                let cell_uv = origin + vec2<f32>(0.0002) + in_cell * 0.2496;
                let ddx = dpdx(input.uv) * (uv_scale * 0.2496);
                let ddy = dpdy(input.uv) * (uv_scale * 0.2496);
                let tex = textureSampleGrad(prop_atlas_tex, texture_sampler, cell_uv, ddx, ddy).rgb;
                shaded = shaded * mix(vec3<f32>(1.0), tex * 1.9, 0.85);
            } else if (length(input.uv) > 1e-4 && (feature_bits & 32u) != 0u) {
                // ⚠️ 平铺 UV 的**格内回卷**在导出端做（`import_external.py` 先把源 uv
                // 折进 [0,1) 再重映射到格）。**别在这里写 `floor(uv*4)*0.25 + fract(uv*4)*0.25`
                // ——那在数学上恒等于 `uv`，什么也修不了**（2026-10-31 我自己踩过这一脚）。
                let tex = textureSample(prop_atlas_tex, texture_sampler, input.uv).rgb;
                // 采样值直接当反照率调制：白图（1×1）= 1.0 ⇒ 不影响顶点色。
                shaded = shaded * mix(vec3<f32>(1.0), tex * 1.9, 0.85);
            }
            // 🧱 程序化表面细节（2026-10-29）：真机反馈"柱子/长椅/军箱全是一个色块"。
            // 根因是道具**只有顶点色**（没有贴图、也没法线细节）。这里先用纯 ALU 补两层：
            //   ① 砖缝：竖直面按 7.5cm 一层砖 + 24cm 一块、隔行错半块；
            //   ② 污渍：世界空间 value noise 乘一圈明暗，让大面不再均匀。
            // 它替代不了贴图，但能把"平涂色块"变成"有砌筑感的表面"。
            if (abs(fnrm.y) < 0.6) {
                // 🔴 **按半波长收敛**（2026-11-28 修 —— 这是"墙面绒状点链"的真凶）：
                // 竖向 7.5cm 一层、横向 24cm 一块，而阈值 `smoothstep(0.40,0.5,…)` 极窄 ——
                // 一个像素盖过 3.75cm 后这两个频率必然拍成**斜向单像素点链**（8× 放大实测周期≈3px）。
                // 取证：皮肤换纯灰、关道具图集、关程序化贴图、关 SSAO、关阴影全都不消；
                // 把 `base` 强制成常数也不消 ⇒ 因为它在**光照之后**、对所有近竖直面生效。
                let fine_m = 1.0 - smoothstep(0.020, 0.050, dmax);
                let fine_g = 1.0 - smoothstep(0.100, 0.300, dmax);
                let course = input.world_pos.y / 0.075;
                let row = floor(course);
                let mortar_y = abs(fract(course) - 0.5);
                let horiz = input.world_pos.x + input.world_pos.z + row * 0.12;
                let mortar_x = abs(fract(horiz / 0.24) - 0.5);
                let mortar = max(
                    smoothstep(0.40, 0.5, mortar_y) * fine_m,
                    smoothstep(0.40, 0.5, mortar_x) * fine_m,
                );
                let grime = 0.86
                    + 0.26 * fine_g
                        * vnoise2(input.world_pos.xz * 1.7 + vec2<f32>(input.world_pos.y * 0.9, 0.0));
                shaded = shaded * grime * (1.0 - 0.32 * mortar);
            }

        // 🏢 立面层线（2026-10-29）：GLB 建筑立面没有层线阴影，远看是一整片平墙。
        // 只作用于 Authored（GLB，flat_flag≈1.25）的**竖直面**：按 city.rs 的 FLOOR_H=3.15
        // 每层压一条极淡的暗线。**不画窗**（GLB 已有真窗，屏幕空间窗带会重演 D11 错位）。
        // 判据不依赖 flat_flag（实测建筑的真实值不在 Authored 区间）：改用**几何启发式**
        // —— 竖直面 + 距相机 12 m 以外。近处的枪/近身士兵因此不受影响。
        if ((feature_bits & 2u) != 0u && abs(fnrm.y) < 0.5
            && length(input.view_dir) > 12.0) {
            // ① 底层积污：贴地 5.5 m 内渐暗（0.80 → 1.0）。远距离也看得见，是"楼站地上"的锚点。
            shaded = shaded * mix(0.80, 1.0, smoothstep(0.0, 5.5, input.world_pos.y));
            // ② 层线做成"上暗下亮"的一条带（0.10 m 宽），比 1cm 细线更抗混叠，近看是层间阴影。
            let fl = fract(input.world_pos.y / 3.15);
            let band = smoothstep(0.0, 0.08, fl) * (1.0 - smoothstep(0.08, 0.18, fl));
            shaded = shaded * (1.0 - 0.45 * band);
        }
        }

        let fg = fog_amount(view_distance(input));
        let env_exp = max(1.0 + light_data.env_params.y, 0.01);
        return vec4<f32>(aces_tonemap(mix(shaded, fog_tint(), fg) * ({TONEMAP_EXPOSURE} * env_exp)) * input.fade, 1.0);
    }
    // 世界空间 UV：地面/地形用 world_pos.xz 映射到全图 [0,1]（覆盖 2*256 米），
    // 与 procedural.rs 烘焙纹理严格对齐（marker/NPC/自发光已走 flat_flag 纯色路径，不采样）。
    let world_uv = (input.world_pos.xz + vec2<f32>(256.0, 256.0)) / 512.0;
    // ---- 各向异性近似（2026-10-22）----
    // 把"每像素世界足迹"拆回**两个屏幕轴向**在 xz 平面上的长度：
    //   minor = 垂直视线方向的像素间隔（决定还能保住多细的纹理）
    //   major = 沿视线方向的拉伸（混叠/摩尔纹/横条带的来源）
    // 掠射角下两者差 1–2 个数量级。原来一律取 max（≈major）⇒ 近景地面在最该有细节的
    // 地方被判成"纹理太密"而淡成平色（实测放宽淡出阈值只会把远景带坏，PROGRESS 有记录）。
    // 现在：LOD 用 minor（保住细节），淡出用 major（只在真正拉伸过度时退化成平色）。
    // 代价：长轴方向仍是"拉伸的纹理"而不是真各向异性过滤 —— 这正是可接受的那部分。
    let du_xz = dpdx(input.world_pos.xz);
    let dv_xz = dpdy(input.world_pos.xz);
    let footprint_minor = max(min(length(du_xz), length(dv_xz)), 1e-5);
    let footprint_major = max(length(du_xz), length(dv_xz));
    // 烘焙地面纹理：512m 覆盖 1024 纹素 ⇒ 1 纹素 = 0.5m（与 procedural.rs::GROUND_TEXEL_M 同源）。
    let macro_lvl = log2(max(footprint_minor / 0.5, 1.0));
    let texel = textureSampleLevel(texture_sampled, texture_sampler, world_uv, macro_lvl);
    // 地面/地形：**烘焙纹理是唯一的颜色来源**，顶点色只做乘法性明暗调制。
    //
    // 旧式 `mix(input.color, texel.rgb, 0.75)` 是**加法**混合，它给每个像素抬了一个
    // 与内容无关的底：沥青纹素线性 0.11、人行道方砖 0.25（原图对比 2.3:1），代进
    // 0.25 权重的底（传统路径 input.color = 地面实例 tint 0.7 灰，mesh 路径 =
    // terrain_tint 的草/沙绿，亮度 0.15~0.55）→
    //   沥青 0.25·0.7 + 0.75·0.11 = 0.2575；方砖 0.25·0.7 + 0.75·0.25 = 0.3625
    //   → 对比塌到 1.41:1，而且整层地面被抬亮 2~3 倍（"惨白"）。
    // 更本质的两条：① mip 过滤只可能把暗部**平均**掉，不可能让最暗的东西比最亮的
    // 东西还亮，所以这不是纹理过滤问题；② mesh 路径抬上来的那 25% 是 terrain_tint 的
    // **草绿**——它与烘焙图里的城市分区色是两个互不相关的噪声场，所以玩家看到的街面
    // 绿雾与 city_zone_color 写的沥青/方砖毫无关系，改基色当然"几乎看不出效果"。
    // 乘法调制保留地形 LOD 的顶点色约定（mesh 路径 terrain_tint 的草地/沙粒分域仍
    // 参与明暗，只是不再染色、不再抬底），同时把原始对比完整送进光照。
    let gtone = dot(input.color, vec3<f32>(0.2126, 0.7152, 0.0722));
    // 掠射角纹理淡出（2026-10-22）：贴图锚在 512²/512m（1 纹素 = 1m），地面掠射角时
    // 一个像素覆盖几十个纹素；mip 链只能给"糊"、还带横向摩尔纹带（实测旁路纹理后
    // 地平线条纹强度 3.66→1.90）。做法 = 按**米/像素足迹**把贴图淡出到顶点色调
    // （顶点色调是纯色，不含纹素混叠）。0.10–0.30 m/px：更近保持纹理，更远用平色。
    // 淡出只看 **major**（沿视线拉伸）：显式 LOD 已按 minor 保住细节，第二道闸只在
    // 真正拉伸过度（>1m/像素）时退平，避免把近景判成"纹理太密"。
    let stretch = footprint_major / footprint_minor;
    // 拉伸比过大时（各向异性近似失效区）宁可退平，也别把条纹带回来
    let stretch_fade = 1.0 - smoothstep(4.0, 10.0, stretch);
    let gt_fade = stretch_fade * (1.0 - smoothstep(0.3, 1.0, footprint_major));
    // 🌗 地面分区权重（2026-10-29）：提前算好并留到细节层用 —— 细节图是三通道
    // （R=沥青 / G=混凝土 / B=土草），按这里的权重取对应通道，路面与人行道才有各自质感。
    let gq = abs(input.world_pos.xz - round(input.world_pos.xz / 55.0) * 55.0);
    let gdist = min(gq.x, gq.y);
    let zone_road = 1.0 - smoothstep(4.6, 5.6, gdist);
    let zone_walk = smoothstep(4.6, 5.6, gdist) * (1.0 - smoothstep(8.4, 9.6, gdist));

    var mixed = mix(
        vec3<f32>(gtone),
        texel.rgb * mix(0.85, 1.15, clamp(gtone, 0.0, 1.0)),
        gt_fade,
    );
    // 细节图梯度推出的地表坡度（0 = 不扰动，见 apply_lighting_slope）
    var ground_slope = vec2<f32>(0.0, 0.0);
    // 🌗 地面分层（2026-10-29）：整片地面此前只有一种灰（顶点色调 + 一张烘焙图），
    // 远看就是"一坨灰板"。这里按城市路网（真源 = city.rs：STREET_EVERY/ROAD_HALF/SIDEWALK）
    // 把地面分成 沥青主干道 / 人行道 / 街区腹地(草或铺装) 三档，**只换基色、保留原有纹理细节**。
    if ((feature_bits & 1u) != 0u) {
        let gp = input.world_pos.xz;
        // 腹地：草 / 铺装 由确定性格子噪声决定（11m 一档），避免整片同色
        let lot_h = fract(sin(dot(floor(gp * 0.09), vec2<f32>(12.9898, 78.233))) * 43758.5453);
        let lot = mix(vec3<f32>(0.44, 0.43, 0.41), vec3<f32>(0.17, 0.24, 0.14), step(0.52, lot_h));
        var zone = vec3<f32>(0.12, 0.13, 0.15) * zone_road
                 + vec3<f32>(0.55, 0.54, 0.52) * zone_walk
                 + lot * (1.0 - zone_road - zone_walk);
        // 🛣 路面标线（2026-10-29）：中心虚线 + 两侧车道边线。纯程序化，零资源。
        // 只在"确实在路面上的像素"生效（zone_road > 0.5），不会画到人行道/草地上。
        if (zone_road > 0.5) {
            // 沿哪条路？gq.x 小 ⇒ 这是一条沿 z 走向的路（x≈55k 中心线）
            let along_z = 1.0 - smoothstep(4.6, 5.6, gq.y);
            let across = select(gq.x, gq.y, along_z > 0.5);
            let along = select(input.world_pos.z, input.world_pos.x, along_z > 0.5);
            // 中心虚线：8 m 一段、5 m 空隙
            let dash = step(0.42, fract(along / 13.0));
            // 🔴 **边沿必须在像素空间收窄**（2026-11-20，实测修复）：
            // 原来把过渡放在**世界空间** 0.12 m 上（固定上下界，不随像素尺度变化），
            // 近距离时 0.10 m ≈ **44 像素**（1.7 m 眼高、2.5 m 外的 0.2 m 宽车道线）
            // ⇒ 近处标线糊成一片、远看反而像锐的，观感很怪。
            // 改成 `±fwidth` 的 1~2 像素过渡：**任何距离都锐利**，且线变细到亚像素时
            // `aa` 自动变大 ⇒ 不会出现闪烁/摩尔纹（这才是抗锯齿该做的事）。
            let aa = max(fwidth(across), 0.002);
            let center = (1.0 - smoothstep(0.10 - aa, 0.10 + aa, across)) * dash;
            // 车道边线：距中心 3.4 m，实线
            let edge = 1.0 - smoothstep(0.10 - aa, 0.10 + aa, abs(across - 3.4));
            let paint = clamp(center + edge * 0.85, 0.0, 1.0);
            zone = mix(zone, vec3<f32>(0.72, 0.71, 0.66), paint * 0.85);
        }
        // 保留贴图/顶点色的明暗起伏：按原亮度比例调制新基色
        let base_lum = clamp(dot(mixed, vec3<f32>(0.299, 0.587, 0.114)), 0.0, 1.5);
        mixed = zone * (0.62 + 0.85 * base_lum);
    }
    // ---- 地面微细节层（procedural.rs::generate_default_ground_detail_texture）----
    // 烘焙地面纹理锚定在"512² 覆盖 512m"上 → 一个纹素 = 1 米，街面上任何厘米级质感
    // 都不存在，近看就是一张平涂灰纸（"二维化的一个面"在地面上的那半条表现）。
    // 细节图按 GROUND_DETAIL_METRES 平铺 → 7.8mm/纹素，两个数量级的差距。
    // ⚠ 闸门必须用**米/像素**，不能用视距（本项目已踩过一次：视距闸门在掠射角下
    // 混叠成满屏白点）。每像素盖到 0.25m（=32 纹素）时完全退出。
    // 细节层也按 **minor** 判：掠射角下细节图（7.8mm/纹素）本该沿被压扁的方向"拉长"，
    // 而不是整块消失；只在 minor 粗到 >0.6m/像素时完全退出。
    let gpx = footprint_minor;
    // 细节层（7.8mm/纹素）用**更宽松**的拉伸比闸门（2026-10-23）：近地掠射时
    // stretch 常到 10+，若沿用宏纹理那档（4–10）会在最该有颗粒的脚下把细节整个关掉。
    // 细节图被拉长只是"方向性模糊"，不会像宏纹理那样出横向条带 ⇒ 闸门放到 14–45。
    let gdetail = (1.0 - smoothstep(0.1, 0.3, gpx))
        * (1.0 - smoothstep(14.0, 45.0, stretch));
    // ⚠ 本层由 light_data.flags.w 显式开关，默认关（2026-09-03 定位的"地面全黑/街区黑块"
    // 根因）。binding 9（ground_detail_tex）是本文件里唯一"片元声明了、管线却可能没绑定"
    // 的槽位：set layout 缺项或任一帧描述符漏写 → 驱动给空描述符 → 采样恒 0 → 本层乘法
    // 把 albedo **乘成 0**。gpx < 0.06 米/像素（相机周边整圈地面 = 全部街面/广场）时
    // gdetail=1 → 纯黑；远处掠射 gpx > 0.25 → gdetail=0 → 画面正常，所以症状是"近处一圈
    // 黑、远处正常"，看着像"没画、露出 clear color"，其实是画了再乘 0。这条乘法位于地面/
    // 地形分支（flat_flag <= 0.5 才走到）→ marker/NPC/自发光完全不受影响；且与光照、阴影、
    // 纹理内容无关 —— 精确复现交接文档那三条"三重排除"（NO_SHADOW=1 仍黑 / 光照开关同黑 /
    // 纹理 dump 完美）以及"改城市分区基色无 measurable 效果"（乘 0 之后改什么都没区别）。
    // mesh 与传统两条路径**共用本片元**（mesh 管线加载 assets/triangle.frag.spv）⇒ 同病；
    // 两路径的 gdetail 逐像素相同（gpx 只取 world_pos 的 x/z 屏幕导数，terrain_bump 只动
    // y），mesh 侧唯一的额外变暗是 write_vertex 用 terrain_tint 顶掉实例 tint
    // （gtone 0.7 → ≈0.25 ⇒ mixed 系数 1.05 → 0.93，约 12%），不足以解释"全黑"。
    // 接线方（renderer.rs）必须：binding 9 进 set layout + 每帧写描述符 + UNORM(线性)view
    // + ≥6 级 mip，**并把 light_data.flags.w 置 1.0**；缺任何一条本层就不参与，
    // 地面保持无细节层的正常画面（fail-closed，绝不再变黑）。
    if (gdetail > 0.001 && light_data.flags.w >= 0.5) {
        // 显式 LOD：一个像素盖多少个纹素就取第几级 mip。
        // 为什么不用隐式 textureSample：它在非一致控制流（这个 if）里取屏幕导数属于
        // 未定义行为，而且这里本就是按米算出来的，没必要绕一圈导数。
        // 🔴 mip 偏置 +0.75（2026-10-30 实测）：近处 1 纹素 ≈ 1 像素时，沥青细节图的
        // 高频颗粒会退化成"一排排白点"（底部高频 3.65 → 关层 1.04）。抬一点 mip 就平滑了。
        let lvl = log2(max(gpx / GROUND_DETAIL_TEXEL_M, 1.0)) + 1.0;
        // 三通道取权重：路面=R(沥青)、人行道=G(混凝土)、腹地=B(土草)。
        // 分区功能关掉时（feature_bits 无 1 位）权重退化为沥青单通道，行为与上一版一致。
        let gw = select(vec3<f32>(1.0, 0.0, 0.0),
                        vec3<f32>(zone_road, zone_walk, 1.0 - zone_road - zone_walk),
                        (feature_bits & 1u) != 0u);
        let gtex = textureSampleLevel(ground_detail_tex, texture_sampler,
                                     input.world_pos.xz / GROUND_DETAIL_METRES, lvl).rgb;
        // 🪨 地表坡度（2026-10-31）：用细节图在 +x / +z 方向各再采一次，取**亮度梯度**当法线扰动。
        // 这样沥青/混凝土在低太阳下会有真实的颗粒起伏阴影，而不是"平灰面 + 花纹贴图"。
        // 只在细节层已经生效的近处像素上多两次取数（远处早被 gdetail/detail_fade 关掉）。
        if ((feature_bits & 8u) != 0u) {
            let step_m = GROUND_DETAIL_TEXEL_M * 2.0;
            let gx = textureSampleLevel(ground_detail_tex, texture_sampler,
                       (input.world_pos.xz + vec2<f32>(step_m, 0.0)) / GROUND_DETAIL_METRES, lvl).r;
            let gz = textureSampleLevel(ground_detail_tex, texture_sampler,
                       (input.world_pos.xz + vec2<f32>(0.0, step_m)) / GROUND_DETAIL_METRES, lvl).r;
            let gg = dot(gtex, gw);
            // 增益 22 时近处偏"斑驳"（2026-10-31 目视 A/B）⇒ 收到 11、上限收到 0.35：
            // 保留颗粒起伏，但不再把单纹素噪点放大成一片明暗块。
            ground_slope = vec2<f32>(gx - gg, gz - gg) * 11.0;
            let m = length(ground_slope);
            if (m > 0.35) {
                ground_slope = ground_slope * (0.35 / m);
            }
        }
        let g = dot(gtex, gw);
        // 纹素编码约定：r = 亮度调制 / 2（调制 1.0 → 128）。见 GROUND_DETAIL_GAIN 注释。
        // 二级兜底（flag 已开但图本身有问题时）：clamp 到 [0.5,2.0] 且把 g<=0 判为"该层
        // 不参与"。真实纹素域 ≈[0.33,0.61]（procedural.rs::generate_ground_detail_texture
        // 注释"永不取到 0"）⇒ 调制域 ≈[0.66,1.22] 整个落在带内，对正确接线逐位无影响。
        var gmod = clamp(g * GROUND_DETAIL_GAIN, 0.5, 2.0);
        if (g <= 0.0) {
            gmod = 1.0;
        }
        // 第二层高频细节（2026-10-23）：同一张细节图以不同缩放/相位再采一次，与第一层
        // 相乘 ⇒ 打散平铺重复感、近景地面多一层"砂石颗粒"。只在细节层已生效的近距离
        // 像素上多一次取数（`gdetail>0.35`），远距不进这里。
        // 🔴 第二层高频细节只在**真正近的像素**上开（2026-10-30 真机：掠射处整片点状噪点）。
        // 判据用 `footprint_major`（米/像素）：超过 10cm/像素时这一层只会产生摩尔纹。
        if (gdetail > 0.35 && footprint_major < 0.10) {
            let lvl2 = lvl + 1.5;
            let g2 = textureSampleLevel(
                ground_detail_tex, texture_sampler,
                input.world_pos.xz * (0.41 / GROUND_DETAIL_METRES) + vec2<f32>(0.37, 0.61),
                lvl2,
            ).r;
            gmod = gmod * (0.88 + 0.28 * g2 * GROUND_DETAIL_GAIN * 0.5);
        }
        // 🔴 掠射角要把细节层整体淡出（2026-10-30 真机：地面近处一排排"白点"）。
        // 判据用 `footprint_major`（沿视线方向的米/像素）：超过 30cm/像素时这一层只剩摩尔纹。
        // 🔴 判据必须是**拉伸比**，不是绝对足迹（2026-10-30 实测）：
        // 近处地面 footprint_major 可能只有 2cm/像素，但沿视线方向被拉长 10 倍 ⇒
        // 细节图（7.8mm/纹素）在那个方向上严重欠采样，画面上就是一排排白点。
        // 关掉这一层可让底部高频从 3.65 掉到 1.04 —— 这条 A/B 就是判据。
        let detail_fade = (1.0 - smoothstep(3.0, 8.0, stretch))
            * (1.0 - smoothstep(0.05, 0.30, footprint_major));
        mixed = mixed * mix(1.0, gmod, gdetail * detail_fade);
    }
    // 🛣 **中距地面细节**（2026-12-04）：近距那一层按 gpx 在 0.25m/像素就退出（约 30–40m），
    // 更远的地面退回"512² 覆盖 512m"的烘焙图（1m/纹素）⇒ 中景广场/街道是一片平灰，
    // 正是"走到街上但地面没有材质"的观感来源。
    // 做法：同一条细节图**再按 4 倍 tile 采一次**（等于把有效频率降低 4 倍），
    // 只在中距窗口内以较低幅度参与（±10%），并把 mip 显式抬一档避免走样。
    //   窗口：gpx 从 0.10 → 0.20 满幅，到 1.00 → 1.80 m/像素退场（覆盖约 30–200m）。
    // 判据：`ground_mid_detail_lifts_midrange_contrast` —— 中景框高频↑，天空/近景不变。
    {
        let mid_fade = (1.0 - smoothstep(0.10, 0.20, gpx))
            * (1.0 - smoothstep(1.00, 1.80, gpx))
            * (1.0 - smoothstep(3.0, 8.0, stretch));
        if (mid_fade > 0.001 && (feature_bits & 128u) != 0u) {
            let tile_mid = GROUND_DETAIL_METRES * 4.0;
            let lvl_mid = log2(max(gpx / (GROUND_DETAIL_TEXEL_M * 4.0), 1.0)) + 1.0;
            let gmid = textureSampleLevel(ground_detail_tex, texture_sampler,
                                          input.world_pos.xz / tile_mid, lvl_mid).rgb;
            // 中距层用**分区权重**（与近距同源）：没有 `gw` 时退回沥青单通道。
            let gw_mid = select(vec3<f32>(1.0, 0.0, 0.0),
                                vec3<f32>(zone_road, zone_walk, 1.0 - zone_road - zone_walk),
                                (feature_bits & 1u) != 0u);
            let gm = dot(gmid, gw_mid) * GROUND_DETAIL_GAIN;
            mixed = mixed * mix(1.0, clamp(gm, 0.80, 1.25), mid_fade);
        }
    }
    // 🌧 雨天地面积水（2026-10-31）：低频噪声成片 → 压暗 albedo，配合既有湿面高光就是"水洼"。
    // 只在湿面已开（weather.y>0）时生效；`RV3D_NO_WET` 那条路会自动把它一起关掉。
    if (light_data.weather.y > 0.01 && (feature_bits & 16u) != 0u) {
        // 两级噪声：大尺度决定"哪里有水"，小尺度打散边缘 —— 0.42 单一尺度时水洼只有 2m 宽，
        // 在本机位（1.7m 视线平视 100m 路面）里全被压成细碎斑，肉眼读不出"水面"。
        let pn = vnoise2(input.world_pos.xz * 0.11 + vec2<f32>(3.3, 8.1)) * 0.65
               + vnoise2(input.world_pos.xz * 0.37 + vec2<f32>(13.7, 5.1)) * 0.35;
        // 阈值 0.50–0.72 + 压暗 45% + 掺一点雾色（≈天空反射）：0.30 那版实测只有 4% 像素差异、
        // 肉眼读不出"水洼"，这一版把水面和湿路分开。
        // 第三次调参：前面两版（0.30 压暗 / 0.45 压暗 + 雾色）实测只有 2–5% 像素差异，
        // 肉眼读不出水面 —— 因为湿面那层 fresnel 又把亮度补回来了。这一版直接压 55%、
        // 阈值放宽到 0.45–0.70，并且**不再掺雾色**（掺了反而把水洼抹平）。
        let puddle = smoothstep(0.45, 0.70, pn) * light_data.weather.y;
        mixed = mixed * (1.0 - 0.55 * puddle);
    }
    if (light_data.flags.x < 0.5) {
        return vec4<f32>(wet_ground(mixed, input) * input.fade, 1.0);
    }
    let lit = apply_lighting_slope(input, mixed, ground_slope);
    let fg2 = fog_amount(view_distance(input));
    let env_exp2 = max(1.0 + light_data.env_params.y, 0.01);
    return vec4<f32>(aces_tonemap(mix(wet_ground(lit, input), fog_tint(), fg2) * ({TONEMAP_EXPOSURE} * env_exp2)) * input.fade, 1.0);
}
"#;

/// 网格着色器（VK_EXT_mesh_shader，可选路径）：
/// 每个 workgroup 负责一个实例槽位，GPU 端逐实例视锥剔除 + 顶点变换，
/// 输出与顶点着色器完全一致的 VertexOutput（片元着色器原样复用）。
/// 仅当物理设备支持 VK_EXT_mesh_shader 时才被启用（WSLg/dzn 实测不支持，
/// 本机回退传统顶点管线）。SPIR-V 输出要求 >= 1.4（MeshShadingEXT）。
const MESH_SHADER_WGSL: &str = r#"
enable wgpu_mesh_shader;

struct MeshCamera {
    view: mat4x4<f32>,
    proj: mat4x4<f32>,
    // lod_params = (lod_dist, fade_start, fade_end, 0)
    lod_params: vec4<f32>,
    // 视锥 6 平面（Gribb–Hartmann，法线朝内、归一化；与 renderer.rs CPU 剔除同源）
    planes: array<vec4<f32>, 6>,
    // xyz = 相机世界位置，w = 近档距离²（几何 LOD 切换阈值，随画质预设变化）
    cam_pos: vec4<f32>,
}
@group(0) @binding(0) var<uniform> camera: MeshCamera;

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;

// 槽位约定（必须与 renderer.rs 常量同步）：
// TERRAIN_INSTANCE_INDEX=65536（地形 identity，mesh 路径不绘制该槽）、
// MARKER_INSTANCE_BASE=65537、NPC_INSTANCE_BASE=65537+8192=73729、
// EMISSIVE_INSTANCE_BASE=NPC_INSTANCE_BASE+9216=82945（NPC 三几何区：盒/圆柱/球，各 3072）
const TERRAIN_INSTANCE_INDEX: u32 = 65536u;
const MARKER_INSTANCE_BASE: u32 = 65536u + 1u;
const NPC_INSTANCE_BASE: u32 = 65536u + 1u + 8192u; // marker 区 = MAX_MARKER_INSTANCES(8192)，与 renderer.rs 对齐（2026-09-01 建模重构：1024 装不下真城市；实测 CPU 剔除 4034 个 marker 只花 20µs，所以容量不是瓶颈，再翻一档到 8192。改容量必须同步改本行两处副本 + renderer.rs + 枪槽字面量，见 gun_slot_layout_is_pinned）
// NPC 圆柱段（四肢）/ 球体段（头）起始槽：与 renderer.rs NPC_CYL_SLOT_BASE/NPC_SPH_SLOT_BASE 一致（各区 3072）
const NPC_CYL_BASE: u32 = NPC_INSTANCE_BASE + 3072u;
const NPC_SPH_BASE: u32 = NPC_INSTANCE_BASE + 6144u;
const EMISSIVE_INSTANCE_BASE: u32 = NPC_INSTANCE_BASE + 9216u;
const PROP_ATLAS_INSTANCE_BASE: u32 = 83779u;

// 砌块皮肤尺寸闸（与顶点着色器路径逐字同值，理由写在那一侧）：最长轴 < 1.5m 的
// marker 不吃 `marker_skin`，因为 1.6×0.8m 的砌块 tile 压在一根 0.34m 的石柱上
// 只剩一道被切断的竖缝，读作"刷了条纹"而不是"砌了砖"。
const MASONRY_MIN_SPAN: f32 = 1.5;

fn marker_span(model: mat4x4<f32>, tint: vec4<f32>) -> f32 {
    let hy = select(1.0, 0.5, tint.w > 1.5 && tint.w < 2.5);
    return 2.0 * max(abs(model[0][0]), max(abs(model[1][1]) * hy, abs(model[2][2])));
}

// 与顶点着色器输出逐成员一致（片元着色器原样复用，location 0..5 不可改）
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) fade: f32,
    @location(3) world_pos: vec3<f32>,
    @location(4) view_dir: vec3<f32>,
    @location(5) @interpolate(flat) flat_flag: f32,
    // mesh 路径暂无顶点法线数据（模板几何仍是面着色）⇒ 恒零，片元走导数回退
    @location(8) normal: vec3<f32>,
}

struct MeshPrimitive {
    @builtin(triangle_indices) indices: vec3<u32>,
}

// 最大几何 = NPC 四肢圆柱（50 顶点 / 96 三角形；含立方体 24/12、二十面体 12/20——
// 旧 12 图元上限曾使二十面体 20 三角的 12..19 写入越界被钳位，随本扩容一并根治）
struct MeshOutput {
    @builtin(vertex_count) vertex_count: u32,
    @builtin(primitive_count) primitive_count: u32,
    @builtin(vertices) vertices: array<VertexOutput, 50>,
    @builtin(primitives) primitives: array<MeshPrimitive, 96>,
}
var<workgroup> mesh_out: MeshOutput;

// 本次 mesh draw 的起始实例槽：地面=0 / marker=65537 / NPC=73729 / 自发光=82945 / 枪=83009
struct MeshPush {
    base_slot: u32,
    // 补充到 16 字节（与 renderer.rs push constant range size=16 精确一致）
    pad: array<u32, 3>,
}
// naga 30 用 immediate 地址空间替代 push_constant（SPIR-V 后端映射为 PushConstant 存储类）
var<immediate> mesh_push: MeshPush;

// ---- 几何表：与 renderer.rs 顶点缓冲数据逐值一致（模型空间）----
// 地面平铺 quad（GROUND_VERTS + GROUND_INDICES，绕序 [0,2,1,0,3,2]）
const GROUND_POS: array<vec3<f32>, 4> = array<vec3<f32>, 4>(
    vec3<f32>(-1.0, 0.0, 1.0),
    vec3<f32>(1.0, 0.0, 1.0),
    vec3<f32>(1.0, 0.0, -1.0),
    vec3<f32>(-1.0, 0.0, -1.0),
);
const GROUND_UV: array<vec2<f32>, 4> = array<vec2<f32>, 4>(
    vec2<f32>(0.0, 0.0),
    vec2<f32>(1.0, 0.0),
    vec2<f32>(1.0, 1.0),
    vec2<f32>(0.0, 1.0),
);
const GROUND_TRI: array<vec3<u32>, 2> = array<vec3<u32>, 2>(
    vec3<u32>(0u, 2u, 1u),
    vec3<u32>(0u, 3u, 2u),
);

// 立方体 24 顶点（VERTICES，每面 UV 铺满 0..1；顶点色白化后 color = tint）
// 二十面体（12 顶点/20 三角，单位球近似）：树冠（绿色 tint marker）与
// 自发光（爆炸等）用——摆脱「立方体树冠/方块冲击波」的纸片观感（2026-08-25）
const ICO_POS: array<vec3<f32>, 12> = array<vec3<f32>, 12>(
    vec3<f32>(0.0, 1.0, 0.618), vec3<f32>(0.0, 1.0, -0.618),
    vec3<f32>(0.0, -1.0, 0.618), vec3<f32>(0.0, -1.0, -0.618),
    vec3<f32>(1.0, 0.618, 0.0), vec3<f32>(-1.0, 0.618, 0.0),
    vec3<f32>(1.0, -0.618, 0.0), vec3<f32>(-1.0, -0.618, 0.0),
    vec3<f32>(0.618, 0.0, 1.0), vec3<f32>(-0.618, 0.0, 1.0),
    vec3<f32>(0.618, 0.0, -1.0), vec3<f32>(-0.618, 0.0, -1.0),
);
const ICO_TRI: array<vec3<u32>, 20> = array<vec3<u32>, 20>(
    vec3<u32>(0, 4, 1), vec3<u32>(0, 9, 4), vec3<u32>(9, 5, 4), vec3<u32>(4, 5, 8),
    vec3<u32>(4, 8, 1), vec3<u32>(8, 10, 1), vec3<u32>(8, 3, 10), vec3<u32>(5, 3, 8),
    vec3<u32>(5, 2, 3), vec3<u32>(2, 7, 3), vec3<u32>(7, 10, 3), vec3<u32>(7, 6, 10),
    vec3<u32>(7, 11, 6), vec3<u32>(11, 0, 6), vec3<u32>(0, 1, 6), vec3<u32>(6, 1, 10),
    vec3<u32>(9, 0, 11), vec3<u32>(9, 11, 2), vec3<u32>(9, 2, 5), vec3<u32>(7, 2, 11),
);
// SPH：一级细分二十面体（42 顶点/80 三角，单位半径）——自发光爆炸火球圆润化（D5，
// 确定性脚本预生成，勿手改数值）；ICO 保留给树冠（12v/20t 足够小尺度）
const SPH_POS: array<vec3<f32>, 42> = array<vec3<f32>, 42>(
    vec3<f32>(0.0000, 0.8507, 0.5257), vec3<f32>(0.0000, 0.8507, -0.5257), vec3<f32>(0.0000, -0.8507, 0.5257),
    vec3<f32>(0.0000, -0.8507, -0.5257), vec3<f32>(0.8507, 0.5257, 0.0000), vec3<f32>(-0.8507, 0.5257, 0.0000),
    vec3<f32>(0.8507, -0.5257, 0.0000), vec3<f32>(-0.8507, -0.5257, 0.0000), vec3<f32>(0.5257, 0.0000, 0.8507),
    vec3<f32>(-0.5257, 0.0000, 0.8507), vec3<f32>(0.5257, 0.0000, -0.8507), vec3<f32>(-0.5257, 0.0000, -0.8507),
    vec3<f32>(0.5000, 0.8090, 0.3090), vec3<f32>(0.5000, 0.8090, -0.3090), vec3<f32>(0.0000, 1.0000, 0.0000),
    vec3<f32>(-0.3090, 0.5000, 0.8090), vec3<f32>(0.3090, 0.5000, 0.8090), vec3<f32>(-0.8090, 0.3090, 0.5000),
    vec3<f32>(0.0000, 1.0000, 0.0000), vec3<f32>(-0.3090, 0.5000, 0.8090), vec3<f32>(0.8090, 0.3090, 0.5000),
    vec3<f32>(0.5000, 0.8090, 0.3090), vec3<f32>(1.0000, 0.0000, 0.0000), vec3<f32>(0.3090, 0.5000, -0.8090),
    vec3<f32>(0.5000, -0.8090, 0.3090), vec3<f32>(0.3090, -0.5000, -0.8090), vec3<f32>(-0.8090, -0.3090, -0.5000),
    vec3<f32>(-0.8090, -0.3090, 0.5000), vec3<f32>(0.0000, -1.0000, 0.0000), vec3<f32>(-0.5000, -0.8090, 0.3090),
    vec3<f32>(-0.5000, -0.8090, -0.3090), vec3<f32>(-0.3090, -0.5000, -0.8090), vec3<f32>(0.0000, -1.0000, 0.0000),
    vec3<f32>(0.8090, -0.3090, -0.5000), vec3<f32>(-0.8090, -0.3090, -0.5000), vec3<f32>(0.3090, -0.5000, -0.8090),
    vec3<f32>(-0.5000, 0.8090, -0.3090), vec3<f32>(0.8090, 0.3090, 0.5000), vec3<f32>(0.8090, 0.3090, -0.5000),
    vec3<f32>(-1.0000, 0.0000, 0.0000), vec3<f32>(-0.5000, -0.8090, -0.3090), vec3<f32>(-0.3090, -0.5000, 0.8090),
);
const SPH_TRI: array<vec3<u32>, 80> = array<vec3<u32>, 80>(
    vec3<u32>(0u, 12u, 14u), vec3<u32>(4u, 13u, 12u), vec3<u32>(1u, 14u, 13u), vec3<u32>(12u, 13u, 14u),
    vec3<u32>(0u, 15u, 12u), vec3<u32>(9u, 16u, 15u), vec3<u32>(4u, 12u, 16u), vec3<u32>(15u, 16u, 12u),
    vec3<u32>(9u, 17u, 16u), vec3<u32>(5u, 18u, 17u), vec3<u32>(4u, 16u, 18u), vec3<u32>(17u, 18u, 16u),
    vec3<u32>(4u, 18u, 20u), vec3<u32>(5u, 19u, 18u), vec3<u32>(8u, 20u, 19u), vec3<u32>(18u, 19u, 20u),
    vec3<u32>(4u, 20u, 13u), vec3<u32>(8u, 21u, 20u), vec3<u32>(1u, 13u, 21u), vec3<u32>(20u, 21u, 13u),
    vec3<u32>(8u, 22u, 21u), vec3<u32>(10u, 23u, 22u), vec3<u32>(1u, 21u, 23u), vec3<u32>(22u, 23u, 21u),
    vec3<u32>(8u, 24u, 22u), vec3<u32>(3u, 25u, 24u), vec3<u32>(10u, 22u, 25u), vec3<u32>(24u, 25u, 22u),
    vec3<u32>(5u, 26u, 19u), vec3<u32>(3u, 24u, 26u), vec3<u32>(8u, 19u, 24u), vec3<u32>(26u, 24u, 19u),
    vec3<u32>(5u, 27u, 26u), vec3<u32>(2u, 28u, 27u), vec3<u32>(3u, 26u, 28u), vec3<u32>(27u, 28u, 26u),
    vec3<u32>(2u, 29u, 28u), vec3<u32>(7u, 30u, 29u), vec3<u32>(3u, 28u, 30u), vec3<u32>(29u, 30u, 28u),
    vec3<u32>(7u, 31u, 30u), vec3<u32>(10u, 25u, 31u), vec3<u32>(3u, 30u, 25u), vec3<u32>(31u, 25u, 30u),
    vec3<u32>(7u, 32u, 31u), vec3<u32>(6u, 33u, 32u), vec3<u32>(10u, 31u, 33u), vec3<u32>(32u, 33u, 31u),
    vec3<u32>(7u, 34u, 32u), vec3<u32>(11u, 35u, 34u), vec3<u32>(6u, 32u, 35u), vec3<u32>(34u, 35u, 32u),
    vec3<u32>(11u, 36u, 35u), vec3<u32>(0u, 37u, 36u), vec3<u32>(6u, 35u, 37u), vec3<u32>(36u, 37u, 35u),
    vec3<u32>(0u, 14u, 37u), vec3<u32>(1u, 38u, 14u), vec3<u32>(6u, 37u, 38u), vec3<u32>(14u, 38u, 37u),
    vec3<u32>(6u, 38u, 33u), vec3<u32>(1u, 23u, 38u), vec3<u32>(10u, 33u, 23u), vec3<u32>(38u, 23u, 33u),
    vec3<u32>(9u, 15u, 39u), vec3<u32>(0u, 36u, 15u), vec3<u32>(11u, 39u, 36u), vec3<u32>(15u, 36u, 39u),
    vec3<u32>(9u, 39u, 41u), vec3<u32>(11u, 40u, 39u), vec3<u32>(2u, 41u, 40u), vec3<u32>(39u, 40u, 41u),
    vec3<u32>(9u, 41u, 17u), vec3<u32>(2u, 27u, 41u), vec3<u32>(5u, 17u, 27u), vec3<u32>(41u, 27u, 17u),
    vec3<u32>(7u, 29u, 34u), vec3<u32>(2u, 40u, 29u), vec3<u32>(11u, 34u, 40u), vec3<u32>(29u, 40u, 34u),
);
// （2026-10-02 删除）树冠识别 `is_foliage(t) = t.g > t.r && t.g > t.b * 1.4`。
// 它曾是 mesh 路径"按颜色猜形状"的唯一入口，已被上面的 `shape_tag` 分派取代后成为死代码；
// 保留定义只会诱使后来人再拿颜色猜几何——见 §31 的帐篷事故。

const CUBE_POS: array<vec3<f32>, 24> = array<vec3<f32>, 24>(
    vec3<f32>(-1.0, -1.0, 1.0), vec3<f32>(1.0, -1.0, 1.0),
    vec3<f32>(1.0, 1.0, 1.0), vec3<f32>(-1.0, 1.0, 1.0),
    vec3<f32>(1.0, -1.0, -1.0), vec3<f32>(-1.0, -1.0, -1.0),
    vec3<f32>(-1.0, 1.0, -1.0), vec3<f32>(1.0, 1.0, -1.0),
    vec3<f32>(1.0, -1.0, 1.0), vec3<f32>(1.0, -1.0, -1.0),
    vec3<f32>(1.0, 1.0, -1.0), vec3<f32>(1.0, 1.0, 1.0),
    vec3<f32>(-1.0, -1.0, -1.0), vec3<f32>(-1.0, -1.0, 1.0),
    vec3<f32>(-1.0, 1.0, 1.0), vec3<f32>(-1.0, 1.0, -1.0),
    vec3<f32>(-1.0, 1.0, 1.0), vec3<f32>(1.0, 1.0, 1.0),
    vec3<f32>(1.0, 1.0, -1.0), vec3<f32>(-1.0, 1.0, -1.0),
    vec3<f32>(-1.0, -1.0, -1.0), vec3<f32>(1.0, -1.0, -1.0),
    vec3<f32>(1.0, -1.0, 1.0), vec3<f32>(-1.0, -1.0, 1.0),
);
const CUBE_UV: array<vec2<f32>, 24> = array<vec2<f32>, 24>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);
const CUBE_TRI: array<vec3<u32>, 12> = array<vec3<u32>, 12>(
    vec3<u32>(0u, 1u, 2u), vec3<u32>(0u, 2u, 3u),
    vec3<u32>(4u, 5u, 6u), vec3<u32>(4u, 6u, 7u),
    vec3<u32>(8u, 9u, 10u), vec3<u32>(8u, 10u, 11u),
    vec3<u32>(12u, 13u, 14u), vec3<u32>(12u, 14u, 15u),
    vec3<u32>(16u, 18u, 17u), vec3<u32>(16u, 19u, 18u),
    vec3<u32>(20u, 22u, 21u), vec3<u32>(20u, 23u, 22u),
);

// 远档十字双 quad（FAR_VERTS + FAR_INDICES）
const CROSS_POS: array<vec3<f32>, 8> = array<vec3<f32>, 8>(
    vec3<f32>(-1.0, -1.0, 0.0), vec3<f32>(1.0, -1.0, 0.0),
    vec3<f32>(1.0, 1.0, 0.0), vec3<f32>(-1.0, 1.0, 0.0),
    vec3<f32>(0.0, -1.0, 1.0), vec3<f32>(0.0, -1.0, -1.0),
    vec3<f32>(0.0, 1.0, -1.0), vec3<f32>(0.0, 1.0, 1.0),
);
const CROSS_UV: array<vec2<f32>, 8> = array<vec2<f32>, 8>(
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
);
const CROSS_TRI: array<vec3<u32>, 4> = array<vec3<u32>, 4>(
    vec3<u32>(0u, 1u, 2u), vec3<u32>(0u, 2u, 3u),
    vec3<u32>(4u, 5u, 6u), vec3<u32>(4u, 6u, 7u),
);

// ---- 地形 PBR 细节噪声（确定性、无随机种子：世界坐标纯函数，跨帧/跨象限稳定）----
// 与 CPU 侧 terrain_hash 同族整数哈希（u32 模算术逐位一致），格点值噪声 C1 连续；
// 相邻实例共享顶点世界坐标 → 同一 (x,z) 恒得同一值，quad 间无缝无裂缝。
fn terrain_lattice_hash(ix: i32, iz: i32) -> f32 {
    var h: u32 = u32(ix) * 0x1B873593u ^ u32(iz) * 0xCC9E2D51u;
    h = h ^ (h >> 16u);
    h = h * 0x7FEB352Du;
    h = h ^ (h >> 15u);
    h = h * 0x846CA68Bu;
    h = h ^ (h >> 16u);
    return f32(h & 0xFFFFu) / 65535.0;
}

fn terrain_smooth(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}

/// 双线性 smoothstep 值噪声（确定性、C1 连续，与 CPU terrain_value_noise 同族）
fn terrain_value_noise(x: f32, z: f32, cell: f32) -> f32 {
    let fx = x / cell;
    let fz = z / cell;
    let ix = i32(floor(fx));
    let iz = i32(floor(fz));
    let tx = terrain_smooth(fx - f32(ix));
    let tz = terrain_smooth(fz - f32(iz));
    let h00 = terrain_lattice_hash(ix, iz);
    let h10 = terrain_lattice_hash(ix + 1, iz);
    let h01 = terrain_lattice_hash(ix, iz + 1);
    let h11 = terrain_lattice_hash(ix + 1, iz + 1);
    let a = h00 + (h10 - h00) * tx;
    let b = h01 + (h11 - h01) * tx;
    return a + (b - a) * tz;
}

/// 地形顶点色（草地/沙粒/泥土分域）：大尺度干湿分域（干燥处偏沙黄）叠加
/// 高频草色斑驳（黄绿 ↔ 深绿交替）与细颗粒明暗抖动（泥土感）。
/// 片元着色器按 0.75 纹理 + 0.25 顶点色混合，此 tint 在烘焙地面纹理上
/// 叠加材质变化，光照开/关两条路径均生效。
fn terrain_tint(x: f32, z: f32) -> vec3<f32> {
    let biome = terrain_value_noise(x, z, 48.0) * 0.65 + terrain_value_noise(x, z, 24.0) * 0.35;
    let grass = mix(
        vec3<f32>(0.13, 0.30, 0.08), // 深绿（阴湿草丛）
        vec3<f32>(0.42, 0.44, 0.15), // 黄绿（枯草/阳面）
        terrain_value_noise(x, z, 3.0),
    );
    let sand_col = vec3<f32>(0.60, 0.50, 0.28); // 沙黄（干燥处）
    let col = mix(grass, sand_col, smoothstep(0.45, 0.62, biome));
    // 细颗粒明暗抖动（泥土斑驳，±14%）
    return col * (0.86 + 0.28 * terrain_value_noise(x, z, 1.5)) * 1.0; // keep
}

/// 高度扰动（轻微法线扰动）：低频起伏 + 高频颗粒，幅度 ±3cm。
/// 片元着色器用世界坐标屏幕导数求面法线 → 扰动自动转为 quad 法线倾斜，
/// 光照下表面呈颗粒/起伏质感而非单一平面。
fn terrain_bump(x: f32, z: f32) -> f32 {
    let low = terrain_value_noise(x, z, 7.0);
    let high = terrain_value_noise(x, z, 1.6);
    return (low * 0.55 + high * 0.45 - 0.5) * 0.06;
}

fn write_vertex(
    lid: u32,
    pos: vec3<f32>,
    uv: vec2<f32>,
    inst: Instance,
    cam: vec3<f32>,
    fade: f32,
    flat: f32,
    is_gun: bool,
    terrain: bool,
) {
    var v: VertexOutput;
    var p = pos;
    var col = inst.tint.rgb;
    if (terrain) {
        // 地形 PBR 细节：仅地面/地形槽应用（marker/NPC/自发光不受影响）。
        // 高度扰动经片元世界坐标屏幕导数转法线倾斜（光照下颗粒质感）；
        // 颜色变化表达草地/沙粒/泥土分域（片元 0.75 纹理混合下仍可见）。
        let wpos = (inst.model * vec4<f32>(pos, 1.0)).xyz;
        p = pos + vec3<f32>(0.0, terrain_bump(wpos.x, wpos.z), 0.0);
        col = terrain_tint(wpos.x, wpos.z);
    }
    let wp = inst.model * vec4<f32>(p, 1.0);
    v.position = camera.proj * camera.view * wp;
    // 枪模深度覆盖：第一人称枪槽（NPC 区末 16 槽）强制 z_clip=0（NDC z=0 →
    // 深度 0.5，恒小于世界几何），杜绝枪管/枪托被近墙/地形"穿模遮住"
    if (is_gun) {
        v.position.z = 0.0;
    }
    // 顶点色：地形走程序化 terrain_tint（草地/沙粒/泥土分域）；其余白 × tint
    // （与顶点着色器 color * inst.tint.rgb 一致）
    v.color = col;
    v.uv = uv;
    v.fade = fade;
    v.world_pos = wp.xyz;
    // 相机世界位置：view = [R|t]，相机位置 = -R^T * t（与顶点着色器同源）
    // 与 vs_main 同步：不归一化，片元用 length() 取真实视距驱动雾。
    v.view_dir = cam - wp.xyz;
    v.flat_flag = flat;
    v.normal = vec3<f32>(0.0);
    mesh_out.vertices[lid] = v;
}

@mesh(mesh_out)
@workgroup_size(96)
fn mesh_main(
    @builtin(workgroup_id) wg_id: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    let slot = mesh_push.base_slot + wg_id.x;
    let inst = instances[slot];
    let is_ground = slot < TERRAIN_INSTANCE_INDEX;
    // 包围球半径：地面 quad 半对角线×0.5（与 CPU instance_radii 一致）；
    // 立方体/远档十字覆盖 ±1 三轴 → sqrt(3)
    // 半径与 CPU instance_radii 一致：地面 2x2m quad 半对角线 sqrt(2)≈1.414
    // （2026-08-15 修正：旧 0.707 低估一半 → 屏幕四角地面被过早剔除穿帮）；
    // 其余几何 ±1 三轴 → sqrt(3)≈1.732
    let radius = select(1.7320508, 1.41421356, is_ground);
    let center = inst.model[3].xyz;

    // GPU 视锥剔除：与 CPU 同源（法线朝内平面，d = dot(n,c)+d，d < -r 剔除）
    var visible = true;
    for (var i = 0u; i < 6u; i = i + 1u) {
        let p = camera.planes[i];
        if (dot(p.xyz, center) + p.w < -radius) {
            visible = false;
            break;
        }
    }
    if (!visible) {
        if (lid == 0u) {
            mesh_out.vertex_count = 0u;
            mesh_out.primitive_count = 0u;
        }
        return;
    }

    let cam = camera.cam_pos.xyz;
    let delta = center - cam;
    let dist2 = dot(delta, delta);
    // 地面平面距离（不随相机高度变化，俯瞰全场时不误淡出）——与顶点着色器一致
    let hdist = sqrt(delta.x * delta.x + delta.z * delta.z);
    var fade = 1.0 - smoothstep(camera.lod_params.y, camera.lod_params.z, hdist);
    // 材质编码与顶点着色器一致：0=地面/地形、1=marker、2=NPC
    // （片元着色器按值决定采样哪张皮肤纹理；RV3D_SKIN_TEX=1 启用，缺省纯色）
    var flat = 0.0;
    if (slot >= EMISSIVE_INSTANCE_BASE && slot < EMISSIVE_INSTANCE_BASE + 64u) {
        // 自发光实体：fade > 1 作为 emissive 信号（片元跳过光照/贴图混合，走体积光晕分支）。
        // tint.w 编码种类（0 = 火，>= 0.5 = 烟），与顶点着色器路径完全一致。
        flat = 1.0;
        if (inst.tint.w >= 0.5) {
            fade = 3.5; // 烟
        } else {
            fade = 2.0; // 火
        }
    } else if (slot >= NPC_INSTANCE_BASE) {
        flat = 2.0;
    } else if (slot >= MARKER_INSTANCE_BASE) {
        flat = 1.0;
        // 与 vs_main 同源：太小、不可能是砌体的 marker 用 1.05 标记，片元据此跳过皮肤。
        if (marker_span(inst.model, inst.tint) < MASONRY_MIN_SPAN) {
            flat = 1.05;
        }
    }
    // 外部建模网格（geom.rs Shape::Authored，tint.w = 6.0）→ flat = 1.25，
    // 与顶点路径 vs_main 的第 99 行**同源**。
    //
    // 🔴 这里曾经漏掉：mesh 路径不实现 authored ⇒ marker 槽里的 Authored 实例会掉进
    // marker 皮肤路径，被画上一层窗带/混凝土细节。实测症状（2026-09-15）：
    // 弹孔方片看起来是"一块贴上去的小面板"而不是一个孔。
    // 限定在 marker 槽内，避免影响 NPC / 自发光 / 枪槽（它们各有自己的 flat 语义）。
    if (slot >= MARKER_INSTANCE_BASE && slot < NPC_INSTANCE_BASE
        && inst.tint.w > 5.5 && inst.tint.w < 6.5) {
        flat = 1.25;
    }
    // 枪模槽位 = GUN_INSTANCE_INDEX（83009；旧式 NPC_INSTANCE_BASE+1024-16 是 1024 时代
    // 残留，范围 67569..75777 把 NPC 圆柱/球体段全部误判为枪 → 四肢/头被 z=0 深度覆盖，
    // 「鬼魂/穿模」观感的另一来源；mesh 路径不画枪模，此判定仅保护传统 draw 的 GUN 槽语义）。
    let is_gun = slot == 83009u;

    if (is_ground) {
        if (lid < 4u) {
            write_vertex(lid, GROUND_POS[lid], GROUND_UV[lid], inst, cam, fade, flat, false, true);
        }
        if (lid < 2u) {
            mesh_out.primitives[lid].indices = GROUND_TRI[lid];
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 4u;
            mesh_out.primitive_count = 2u;
        }
        return;
    }

    // 近档立方体 / 远档十字双 quad：与 CPU 近/远分档同一阈值（全 3D 距离²）
    // 障碍 marker 槽恒用立方体（远距十字 quad 俯视是"方块贴图+缝隙"，用户反馈的边界方块感）
    let is_marker = slot >= MARKER_INSTANCE_BASE && slot < NPC_INSTANCE_BASE;
    // NPC 四肢（圆柱）/ 头部（二十面体球）优先判定（2026-08-31 D6：方块人恢复圆柱四肢/球形头）
    let is_npc_cyl = slot >= NPC_CYL_BASE && slot < NPC_SPH_BASE;
    let is_npc_sph = slot >= NPC_SPH_BASE && slot < EMISSIVE_INSTANCE_BASE;
    // 树冠（绿色 marker）→ 二十面体；自发光（爆炸光球）→ SPH 细分球（D5）
    let is_glow = slot >= EMISSIVE_INSTANCE_BASE && slot < EMISSIVE_INSTANCE_BASE + 64u;
    // ---- 形状标签分派（2026-09-01 建模重构；标签语义见 src/engine/geom.rs）----
    // 此前 marker 的形状是从 tint 颜色**猜**的（is_foliage：绿色→二十面体，其余→立方体），
    // 等于"想要圆的就不能有颜色"，所以整座 5×5 街区只能画 43 个盒子。现在形状是数据：
    // 写在 tint.w（marker 带此前恒为 1.0，且片元只用 tint.rgb，是现成的空闲位）。
    // 只有 marker 带读标签——NPC/自发光带的形状与 flat_flag 材质模式都由槽位决定。
    let shape_tag = inst.tint.w;
    let m_cyl = is_marker && shape_tag > 1.5 && shape_tag < 2.5;
    let m_ico = is_marker && shape_tag > 2.5 && shape_tag < 3.5;
    let m_sph = is_marker && shape_tag > 3.5 && shape_tag < 4.5;
    // 🔴 2026-10-02 删除颜色嗅探兜底 `is_tree = is_foliage(tint) && tag∈(0.5,1.5)`。
    //    旧注释声称它服务于"未打标签的绿色植被"，逐条复核**不成立**：
    //      · `city.rs` 的树冠与灌木球全部显式 `.sph()`（tag 4.0），由上面的 `m_sph` 接走；
    //      · `main.rs` 唯一"绿色 + `tint.w=1.0`"的手写件是手雷（`:2692`），
    //        而它在自发光槽带、被 `is_glow` 先接走，走不到这条判据；
    //      · 也没有"我是方块、别嗅我"的标签可用——`Shape::Box(0.0)` 已于 2026-09-08 删除
    //        （`geom.rs:29-32`），而 `Legacy` 既是方块、又正好落在 (0.5,1.5) 窗内。
    //    ⇒ 它当时**只做坏事**：把"绿色 + `Shape::Legacy`"的方块改画成二十面体，
    //      全城 8 顶帐篷（四层堆叠的 `TENT_CAMO` 方块，导出实测 32 个 marker）
    //      因此变成畸形绿色团块；外圈营地与集装箱回退件同病。
    //    ⇒ 形状一律由 `shape_tag` 决定，不再由颜色决定。判据与前后截图见 §31。
    //    ⚠ 片元侧 `fs_main` 的 `is_canopy` 仍是同族的颜色嗅探（只影响着色、不影响几何），
    //      彻底修需要把形状标签送进片元；那是另一次可见变更，单独一轮做。
    if (is_npc_cyl || m_cyl) {
        // 四肢：程序化单位圆柱（r=1、y∈[-0.5,0.5]、Y 轴、24 段含盖；
        // 与 CPU create_cylinder_geometry 同单位空间，实例矩阵按此构建）。
        // 顶点布局：底圈 lid 0..23（y=-0.5）、顶圈 lid 24..47（y=+0.5）、顶盖中心 48、底盖中心 49。
        if (lid < 48u) {
            let i = lid % 24u;
            let theta = f32(i) * 0.2617993877991494; // TAU/24
            let y = select(-0.5, 0.5, lid >= 24u);
            write_vertex(lid, vec3<f32>(cos(theta), y, sin(theta)), vec2<f32>(f32(i) * 0.041666666667, y + 0.5), inst, cam, fade, flat, is_gun, false);
        } else if (lid < 50u) {
            let y = select(-0.5, 0.5, lid == 48u);
            write_vertex(lid, vec3<f32>(0.0, y, 0.0), vec2<f32>(0.5, y + 0.5), inst, cam, fade, flat, is_gun, false);
        }
        // 图元 96：侧面 48（每段 2 三角）+ 顶盖 24 + 底盖 24；绕序模型空间外侧 CCW（同 CUBE 约定）
        if (lid < 48u) {
            let i = lid / 2u;
            if ((lid & 1u) == 0u) {
                mesh_out.primitives[lid].indices = vec3<u32>(i, i + 24u, (i + 1u) % 24u);
            } else {
                mesh_out.primitives[lid].indices = vec3<u32>(i + 24u, ((i + 1u) % 24u) + 24u, (i + 1u) % 24u);
            }
        } else if (lid < 72u) {
            let i = lid - 48u;
            mesh_out.primitives[lid].indices = vec3<u32>(48u, i + 24u, ((i + 1u) % 24u) + 24u);
        } else if (lid < 96u) {
            let i = lid - 72u;
            mesh_out.primitives[lid].indices = vec3<u32>(49u, ((i + 1u) % 24u), i);
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 50u;
            mesh_out.primitive_count = 96u;
        }
    } else if (is_npc_sph || m_ico) {
        // 头部：二十面体归一化到半径 1（与 CPU 球体同单位空间）
        if (lid < 12u) {
            write_vertex(lid, normalize(ICO_POS[lid]), vec2<f32>(0.0, 0.0), inst, cam, fade, flat, is_gun, false);
        }
        if (lid < 20u) {
            mesh_out.primitives[lid].indices = ICO_TRI[lid];
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 12u;
            mesh_out.primitive_count = 20u;
        }
    } else if (is_glow || m_sph) {
        // D5：自发光爆炸用 SPH 一级细分二十面体（42v/80t）保圆润，消除 ICO 大三角面尖刺观感
        if (lid < 42u) {
            write_vertex(lid, SPH_POS[lid], vec2<f32>(0.0, 0.0), inst, cam, fade, flat, is_gun, false);
        }
        if (lid < 80u) {
            mesh_out.primitives[lid].indices = SPH_TRI[lid];
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 42u;
            mesh_out.primitive_count = 80u;
        }
    } else if (is_marker || dist2 < camera.cam_pos.w) {
        if (lid < 24u) {
            write_vertex(lid, CUBE_POS[lid], CUBE_UV[lid], inst, cam, fade, flat, is_gun, false);
        }
        if (lid < 12u) {
            mesh_out.primitives[lid].indices = CUBE_TRI[lid];
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 24u;
            mesh_out.primitive_count = 12u;
        }
    } else {
        if (lid < 8u) {
            write_vertex(lid, CROSS_POS[lid], CROSS_UV[lid], inst, cam, fade, flat, is_gun, false);
        }
        if (lid < 4u) {
            mesh_out.primitives[lid].indices = CROSS_TRI[lid];
        }
        if (lid == 0u) {
            mesh_out.vertex_count = 8u;
            mesh_out.primitive_count = 4u;
        }
    }
}
"#;

fn compile_wgsl(source: &str) -> Vec<u32> {
    let module = naga::front::wgsl::parse_str(source).expect("WGSL 着色器解析失败");
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::default(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("WGSL 着色器验证失败");
    let options = naga::back::spv::Options::default();
    naga::back::spv::write_vec(&module, &info, &options, None).expect("SPIR-V 生成失败")
}

/// 网格着色器编译：SPIR-V 必须 >= 1.4（MeshShadingEXT 能力），
/// 其余选项（含 ADJUST_COORDINATE_SPACE 的 Y 翻转）与顶点着色器完全一致。
fn compile_wgsl_mesh(source: &str) -> Vec<u32> {
    let module = naga::front::wgsl::parse_str(source).expect("WGSL 网格着色器解析失败");
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::default(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .expect("WGSL 网格着色器验证失败");
    let options = naga::back::spv::Options {
        lang_version: (1, 4),
        ..naga::back::spv::Options::default()
    };
    let mut spirv = naga::back::spv::write_vec(&module, &info, &options, None)
        .expect("SPIR-V 生成失败");
    strip_workgroup_explicit_layout(&mut spirv);
    spirv
}

/// 剥掉 **Workgroup 可达类型**上的显式布局装饰（`Offset` / `ArrayStride` /
/// `MatrixStride` / `RowMajor` / `ColMajor`）。
///
/// ## 为什么必须剥
///
/// `MeshShadingEXT` 要求 SPIR-V >= 1.4；而 `Offset` 装饰在 SPIR-V ≤ 1.3 允许，
/// **1.4 起对非 `Block` 类型禁止**（`ArrayStride` 同理），
/// 严格校验器直接报 `VUID-StandaloneSpirv-None-10684`：
///
/// ```text
/// the Workgroup storage class has a explicit layout from the Offset decoration
/// ```
///
/// 根因在 **naga-30.0.0 `src/back/spv/writer.rs:3597`**：`decorate_struct_member`
/// **无条件**写 `Offset`，不区分存储类；网格输出被它落成 `Workgroup` 变量
/// `%_struct_21`。已验证 `global_needs_wrapper`（对 Workgroup 直接 `return false`）
/// 与 `WriterFlags` 都**没有**"别写 Offset"的开关 —— 所以只能在写出后自己剥。
/// （2026-09-14 曾想手写后处理器但中途放弃；2026-09-15 用本函数收口，实测
/// `spirv-val --target-env vulkan1.3/1.4 assets/mesh.spv` 双双 **exit 0**。）
///
/// ## 为什么安全
///
/// 🔴 **只能剥 Workgroup 可达的类型。** `Block` 的 Uniform / StorageBuffer /
/// PushConstant（本文件里是 `_struct_300/303/308`）**一个字节都不能动** ——
/// 那些布局由宿主 Rust 侧按同一份偏移写入，剥了就是缓冲错位（本仓最贵的一类 bug）。
///
/// 而 Workgroup 内存**宿主永远不碰**，着色器访问一律走 `OpAccessChain` 的
/// **成员索引**、偏移由驱动按 std430 自行推导 —— 只要同一个着色器内部一致，
/// 具体偏移是多少都不影响结果。所以"剥掉显式布局"对 Workgroup 是**语义无损**的。
///
/// 可达集**只**从 `OpVariable`（storage class = Workgroup）出发推导，
/// 绝不从"出现了 Offset 装饰"出发 —— 后者会把 Uniform 一起剥掉。
fn strip_workgroup_explicit_layout(words: &mut Vec<u32>) {
    let (_, hits) = workgroup_layout_decorations(words);
    if hits.is_empty() {
        return;
    }
    let dropped = hits.len();
    let mut out = Vec::with_capacity(words.len());
    out.extend_from_slice(&words[..5]);
    let mut i = 5usize;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        if !hits.contains(&i) {
            out.extend_from_slice(&words[i..i + count]);
        }
        i += count;
    }
    *words = out;
    // 自检：剥完再扫一遍必须是 0 条。**比静默产出坏 SPIR-V 强** ——
    // 真出现漏网（比如 naga 换了新装饰），构建当场失败而不是等到驱动拒载。
    let (_, leftover) = workgroup_layout_decorations(words);
    assert!(
        leftover.is_empty(),
        "Workgroup 显式布局装饰未剥净：还剩 {} 条（严格 spirv-val 会拒载 mesh.spv）",
        leftover.len()
    );
    println!(
        "cargo:info=mesh.spv 剥离 {} 条 Workgroup 显式布局装饰（SPIR-V 1.4 禁止非 Block 类型带 Offset）",
        dropped
    );
}

/// 单遍扫描 SPIR-V：返回（**Workgroup 可达类型集合**，命中显式布局装饰的指令起始下标）。
///
/// `words` 是 SPIR-V 字流：`[0..5]` 是魔数与版本头，之后每条指令是
/// `(word_count << 16) | opcode` 加操作数。
fn workgroup_layout_decorations(words: &[u32]) -> (std::collections::HashSet<u32>, Vec<usize>) {
    use std::collections::{HashMap, HashSet};

    const OP_TYPE_ARRAY: u32 = 28;
    const OP_TYPE_RUNTIME_ARRAY: u32 = 29;
    const OP_TYPE_STRUCT: u32 = 30;
    const OP_TYPE_POINTER: u32 = 32;
    const OP_VARIABLE: u32 = 59;
    const OP_DECORATE: u32 = 71;
    const OP_MEMBER_DECORATE: u32 = 72;
    const STORAGE_WORKGROUP: u32 = 4;
    /// `RowMajor` / `ColMajor` / `ArrayStride` / `MatrixStride` / `Offset`
    const EXPLICIT_LAYOUT: [u32; 5] = [4, 5, 6, 7, 35];

    assert_eq!(
        words.first().copied(),
        Some(0x0723_0203),
        "不是 SPIR-V 字流（魔数不符）"
    );

    let mut structs: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut arrays: HashMap<u32, u32> = HashMap::new();
    let mut pointers: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut seeds: Vec<u32> = Vec::new();

    let mut i = 5usize;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = words[i] & 0xFFFF;
        let w = &words[i..i + count];
        match op {
            OP_TYPE_STRUCT => {
                structs.insert(w[1], w[2..].to_vec());
            }
            OP_TYPE_ARRAY | OP_TYPE_RUNTIME_ARRAY => {
                arrays.insert(w[1], w[2]);
            }
            OP_TYPE_POINTER => {
                pointers.insert(w[1], (w[2], w[3]));
            }
            OP_VARIABLE if w[3] == STORAGE_WORKGROUP => {
                if let Some(&(storage, pointee)) = pointers.get(&w[1]) {
                    if storage == STORAGE_WORKGROUP {
                        seeds.push(pointee);
                    }
                }
            }
            _ => {}
        }
        i += count;
    }

    // 从 Workgroup 变量出发做类型可达性闭包（结构体成员 + 数组元素）。
    let mut reachable: HashSet<u32> = HashSet::new();
    let mut stack = seeds;
    while let Some(ty) = stack.pop() {
        if !reachable.insert(ty) {
            continue;
        }
        if let Some(members) = structs.get(&ty) {
            stack.extend(members.iter().copied());
        }
        if let Some(&elem) = arrays.get(&ty) {
            stack.push(elem);
        }
    }

    let mut hits = Vec::new();
    let mut i = 5usize;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        let op = words[i] & 0xFFFF;
        let w = &words[i..i + count];
        let hit = match op {
            OP_MEMBER_DECORATE => reachable.contains(&w[1]) && EXPLICIT_LAYOUT.contains(&w[3]),
            OP_DECORATE => reachable.contains(&w[1]) && EXPLICIT_LAYOUT.contains(&w[2]),
            _ => false,
        };
        if hit {
            hits.push(i);
        }
        i += count;
    }
    (reachable, hits)
}

/// HUD 覆盖层顶点着色器：屏幕空间直通（位置已由 CPU 转为 NDC，Y 翻转完成）
// 全屏雨（2026-10-25）：独立 pass —— 天空着色器里的版本只覆盖天空；
// 这里在主 pass 末尾、HUD 之前画一层 alpha 混合的斜向雨线，覆盖所有几何。
const RAIN_SHADER_WGSL: &str = r#"
struct RainPush {
    // x = 秒, y = rain(0/1), z = 屏幕宽, w = 屏幕高
    params: vec4<f32>,
};
var<immediate> rain_push: RainPush;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let t = rain_push.params.x;
    let rain = rain_push.params.y;
    let res = rain_push.params.zw;
    if (rain < 0.5) {
        return vec4<f32>(0.0);
    }
    // 以 720p 为基准缩放，分辨率变化时雨线粗细一致
    let scale = clamp(res.y / 720.0, 0.5, 4.0);
    let lane_x = floor((frag.x + frag.y * 0.10) / (2.0 * scale));
    let h = fract(sin(lane_x * 12.9898) * 43758.5453);
    let lane = step(0.55, h);
    let y = fract((frag.y - t * 900.0 * scale) * (0.0025 / scale) + h * 3.0);
    let streak = smoothstep(0.90, 1.0, y) * smoothstep(0.0, 0.10, y);
    let a = streak * lane * 0.55;
    return vec4<f32>(0.62, 0.66, 0.74, a);
}
"#;

const HUD_VERTEX_SHADER_WGSL: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv_glass: vec3<f32>,
}

@vertex
fn vs_main(
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) uv_glass: vec3<f32>,
) -> VertexOutput {
    var output: VertexOutput;
    output.position = vec4<f32>(position, 0.0, 1.0);
    output.color = color;
    output.uv_glass = uv_glass;
    return output;
}
"#;

/// HUD 覆盖层片元着色器：直接输出顶点色（alpha 混合由管线状态控制）
const HUD_FRAGMENT_SHADER_WGSL: &str = r#"
struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv_glass: vec3<f32>,
}

// 🧊 磨砂玻璃：面板背后的画面（渲染器每帧把交换链降采样成的模糊图）。
// `uv_glass.z` = 该 quad 是不是玻璃面板（ui.rs 的 `Quad::glass`）。
@group(0) @binding(0) var glass_tex: texture_2d<f32>;
@group(0) @binding(1) var glass_smp: sampler;

@fragment
fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {
    let glass = input.uv_glass.z;
    if (glass < 0.5) {
        return input.color;
    }
    // 模糊图本身就是 1/8 降采样（一次线性 blit ≈ 8×8 盒式平均），这里再补一次五抽头，
    // 把 8 像素块的边界抹平 —— 只采一次时近处的高对比边缘会露出来。
    let uv = input.uv_glass.xy;
    // 纹素尺寸从纹理本身取 —— **不在着色器里写死 320×200**（那是 CPU 侧 `MENU_BLUR_W/H`
    // 的值，写两处就会在改尺寸时静默错位）。
    let texel = 1.0 / vec2<f32>(textureDimensions(glass_tex));
    var blur = textureSample(glass_tex, glass_smp, uv).rgb * 0.36;
    blur = blur + textureSample(glass_tex, glass_smp, uv + vec2<f32>(texel.x, 0.0)).rgb * 0.16;
    blur = blur + textureSample(glass_tex, glass_smp, uv - vec2<f32>(texel.x, 0.0)).rgb * 0.16;
    blur = blur + textureSample(glass_tex, glass_smp, uv + vec2<f32>(0.0, texel.y)).rgb * 0.16;
    blur = blur + textureSample(glass_tex, glass_smp, uv - vec2<f32>(0.0, texel.y)).rgb * 0.16;
    // 面板色只当**染色**：玻璃本身不该把背后抹平，所以底色占比不高（0.45），
    // 再叠一点点亮度让文字有对比。alpha 仍取顶点色 ⇒ 面板外的 HUD 元素不受影响。
    let tinted = mix(blur, input.color.rgb, 0.45) * 1.06;
    return vec4<f32>(tinted, input.color.a);
}
"#;

/// 阴影 depth-only 顶点着色器（2026-08-11）：光空间 view-proj + 实例变换，
/// 输出裁剪空间位置（shadow pass 渲地形/实例场/障碍/NPC 到 shadow map）。
const SHADOW_VERTEX_SHADER_WGSL: &str = r#"
struct ShadowVP {
    view_proj: mat4x4<f32>,
}
@group(0) @binding(0) var<uniform> shadow_vp: ShadowVP;

struct Instance {
    model: mat4x4<f32>,
    tint: vec4<f32>,
}
@group(0) @binding(2) var<storage, read> instances: array<Instance>;

@vertex
fn shadow_main(
    @location(0) position: vec3<f32>,
    @builtin(instance_index) instance_index: u32,
) -> @builtin(position) vec4<f32> {
    let inst = instances[instance_index];
    return shadow_vp.view_proj * inst.model * vec4<f32>(position, 1.0);
}
"#;

/// 阴影 depth-only 片元着色器：无输出（render pass 无颜色附件）
const SHADOW_FRAGMENT_SHADER_WGSL: &str = r#"
@fragment
fn fs_main() {}
"#;

// 【临时探针】naga 对 WGSL ray-query 支持
#[path = "build_spv_rt.rs"]
mod spv_rt_bench;

// ---- 画质 M5：天空/雾色**单一真源**（2026-10-22）----
//
// 为什么要有这几个常量：天空着色器写死一份色、片元雾色再写死一份，两者迟早分叉
// （"远处楼是深蓝、地平线天空是灰白"的接缝）。这里定义一次，构建期注入两份 WGSL。
// 单位：**线性 RGB**（交换链是 SRGB 格式，硬件负责编码），与 apply_lighting 同一色域。
// 注入点见下方 `SKY_SHADER_WGSL.replace(..)` 与 `FRAGMENT_SHADER_WGSL.replace(..)`。
const SKY_ZENITH_XYZ: [f32; 3] = [0.070, 0.135, 0.360];
/// 地平线色 = 雾色：远景雾化到地平线时必须与天空同色，否则出现"楼—天"色带。
const SKY_HORIZON_XYZ: [f32; 3] = [0.455, 0.505, 0.575];
/// 相机俯视时地平线以下的背景（城市外无几何区域的兜底色）
const SKY_BELOW_XYZ: [f32; 3] = [0.145, 0.155, 0.165];

// ---- 画质 M5：ACES 色调映射系数**单一真源**（2026-10-22）----
// Narkowicz 2015 拟合：f(x) = (x(ax+b))/(x(cx+d)+e)。世界片元与天空 pass 必须同一条曲线，
// 否则"雾化到地平线的楼"与天空会裂开；两份 WGSL 都由构建期注入同一组常量。
const ACES_A: f32 = 2.51;
const ACES_B: f32 = 0.03;
const ACES_C: f32 = 2.43;
const ACES_D: f32 = 0.59;
const ACES_E: f32 = 0.14;
/// 曝光基准（1.0 = 保持手调光照亮度；本仓没有物理相机参数）
const TONEMAP_EXPOSURE: f32 = 1.0;

fn vec3_lit(c: [f32; 3]) -> String {
    format!("vec3<f32>({:.6}, {:.6}, {:.6})", c[0], c[1], c[2])
}

// ---- 天空渐变 + 太阳光晕（2026-10-22，画质 M5 第一步）----
// 全屏三角形，不需要顶点缓冲 / 描述符：相机基向量与太阳方向走 push constants。
// 输出**线性空间**颜色（交换链是 SRGB 格式，硬件负责编码），与 apply_lighting 同一色域。

const SSAO_SHADER_WGSL: &str = r#"
struct SsaoPush {
    // x = near, y = far, z = 采样半径（像素，1280x720 基准）, w = 强度
    params: vec4<f32>,
    // 接触阴影（2026-10-24）：x = tan(竖直半 FOV), y = aspect, z/w = 视空间光向 x/y
    aux: vec4<f32>,
    // x = 视空间光向 z, y = 行进长度（米）, z = 步数, w = 深度偏置（米）
    aux2: vec4<f32>,
    // x = 接触阴影强度（按画质档），yzw 保留
    aux3: vec4<f32>,
};
var<immediate> ssao_push: SsaoPush;

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var depth_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // 覆盖整个 NDC 的大三角形：(-1,-1) (3,-1) (-1,3)
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

// 透视深度（0..1）→ 视空间距离（米）。glam perspective_rh：d = 0 → near，d = 1 → far。
fn linear_depth(d: f32, near: f32, far: f32) -> f32 {
    return near * far / max(far - d * (far - near), 1e-4);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let dims = vec2<i32>(textureDimensions(depth_tex));
    let coord = vec2<i32>(i32(frag.x), i32(frag.y));
    let col = textureLoad(scene_tex, coord, 0);
    // texture_2d 的 textureLoad 返回 vec4：深度在 .r
    let d = textureLoad(depth_tex, coord, 0).r;
    let near = ssao_push.params.x;
    let far = ssao_push.params.y;
    let radius_px = ssao_push.params.z;
    let strength = ssao_push.params.w;
    // 天空/远平面：不产生 AO（也避免把 clear color 当几何）
    if (d >= 0.99999 || d <= 0.0) {
        return col;
    }
    let z0 = linear_depth(d, near, far);
    // 逐像素旋转，把 4 方向采样的条带打散成噪声（4px 级、肉眼近似无感）
    let rot = fract(sin(dot(frag.xy, vec2<f32>(12.9898, 78.233))) * 43758.5453) * 6.2831853;
    var occ = 0.0;
    var wsum = 0.0;
    // 3 个半径 × 4 个方向 = 12 taps。半径以 **720p 为基准、按渲染分辨率缩放**
    // （2026-10-23）：固定像素半径在 2560x1600 下相对更小 ⇒ 接触带变窄、AO 观感变弱
    // （实测 720p −4.4% vs 1600p −2.76%）。乘 `dims.y / 720` 后两个分辨率观感一致。
    let res_scale = clamp(f32(dims.y) / 720.0, 0.5, 4.0);
    // 8 tap（2026-10-24）：12 tap（3 半径）→ 8 tap（2 半径）。2560x1600 实测 SSAO 全屏
    // pass 成本约 5% fps；去掉最内圈（贡献最小、与中圈重叠最多）省 1/3 采样。
    for (var i = 0; i < 2; i = i + 1) {
        // 半径按像素：14/22/31px（1280x720 基准）。**不要**用 far/z0 缩放 —— 那会把
        // 低视距地面放大到几百像素，几乎处处过遮挡（2026-10-22 实测 AO 全黑）。
        let rpx = radius_px * res_scale * (1.0 + 0.9 * f32(i));
        for (var k = 0; k < 4; k = k + 1) {
            let a = rot + f32(k) * 1.5707963 + f32(i) * 0.6;
            let off = vec2<f32>(cos(a), sin(a)) * rpx;
            let nc = clamp(coord + vec2<i32>(i32(off.x), i32(off.y)),
                           vec2<i32>(0, 0), dims - vec2<i32>(1, 1));
            let dn = textureLoad(depth_tex, nc, 0).r;
            if (dn >= 0.99999 || dn <= 0.0) {
                continue;
            }
            let zn = linear_depth(dn, near, far);
            // 邻居更近 ⇒ 它挡住了这一点的天光；遮挡量按"相对深度差/接触带宽"给
            let dz = z0 - zn;
            let band = max(0.35, z0 * 0.08);
            let ao = clamp(dz / band, 0.0, 1.0);
            let w = 1.0 / (1.0 + f32(i));
            occ = occ + ao * w;
            wsum = wsum + w;
        }
    }
    if (wsum <= 0.0) {
        return col;
    }
    // ---- 真·屏幕空间接触阴影（SSCS，2026-10-24）----
    // SSAO 只回答"周围挡了多少天光"；SSCS 回答"太阳到这一点那段短光路是否被挡住"。
    // 用屏幕坐标 + 线性深度反推视空间位置（透视射线方向由 tan_half/aspect 直接写出，
    // 不需要逆投影矩阵），再沿视空间光向行进若干步比较深度。
    let tan_half = ssao_push.aux.x;
    let aspect = ssao_push.aux.y;
    let lv = vec3<f32>(ssao_push.aux.z, ssao_push.aux.w, ssao_push.aux2.x);
    let march = ssao_push.aux2.y;
    let taps = i32(ssao_push.aux2.z);
    let bias = ssao_push.aux2.w;
    var cs = 0.0;
    var hits = 0.0;
    if (march > 0.0 && taps > 0 && dot(lv, lv) > 0.25) {
        // Vulkan 的 frag.y 向下，而视图空间 +y 向上 ⇒ NDC y 要取反。
        let ndc = vec2<f32>(frag.x / f32(dims.x) * 2.0 - 1.0,
                            1.0 - frag.y / f32(dims.y) * 2.0);
        let pv = vec3<f32>(ndc.x * tan_half * aspect, ndc.y * tan_half, -1.0) * z0;
        // ⚠ 试过逐像素抖动起点（IGN）：三块区域的高频能量只降 1.6–7.5%，
        // 比不加抖动（7.4–12.1%）更差 ⇒ 已回退（记录在 PROGRESS）。
        for (var i = 1; i <= taps; i = i + 1) {
            let t = march * f32(i) / f32(taps);
            let q = pv + lv * t;
            if (q.z >= -0.05) {
                continue;
            }
            let uv0 = vec2<f32>(q.x / (-q.z) / (tan_half * aspect),
                                q.y / (-q.z) / tan_half) * 0.5 + vec2<f32>(0.5, 0.5);
            // 投影回屏幕时同样按"NDC y 向上"换算成行号（与上面 ndc 的定义互逆）。
            let suv = vec2<f32>(uv0.x, 1.0 - uv0.y);
            if (suv.x <= 0.0 || suv.x >= 1.0 || suv.y <= 0.0 || suv.y >= 1.0) {
                continue;
            }
            let sc = vec2<i32>(i32(suv.x * f32(dims.x)), i32(suv.y * f32(dims.y)));
            let ds = textureLoad(depth_tex, sc, 0).r;
            if (ds >= 0.99999 || ds <= 0.0) {
                continue;
            }
            let zs = linear_depth(ds, near, far);
            // 🔴 必须同时给"厚度上限"：只比较"采样点更近"会让沿光向越过地表的行进点
            // 把它背后的地面判成遮挡（实测整幅下半屏被压黑 −33% 亮度）。
            let dzc = (-q.z) - zs;
            // 厚度上限随距离收紧：远处像素的一个深度台阶本来就跨很多米。
            let thick = min(0.20, max(0.06, z0 * 0.02));
            if (dzc > bias && dzc < thick) {
                hits = hits + 1.0;
            }
        }
        // 软命中（2026-10-24）：二值判定会在物体边缘产生逐像素噪点；用命中比例
        // 让 0..1 连续过渡，配合 8 步采样把噪声平滑掉（不引入时域缓冲）。
        cs = hits / f32(taps);
    }
    // 接触阴影只占强度的一部分（按画质档：Medium 0.30 / High 0.45）：它只补"贴身"那一点。
    let ao = clamp(1.0 - strength * (occ / wsum) - strength * cs * ssao_push.aux3.x, 0.0, 1.0);
    return vec4<f32>(col.rgb * ao, 1.0);
}
"#;

const SKY_SHADER_WGSL: &str = r#"
fn aces_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = {ACES_A};
    let b = {ACES_B};
    let c = {ACES_C};
    let d = {ACES_D};
    let e = {ACES_E};
    let y = (x * (a * x + b)) / (x * (c * x + d) + e);
    return clamp(y, vec3<f32>(0.0), vec3<f32>(1.0));
}

// ---- 程序化云层用的值噪声（2026-10-22）----
// 只用哈希 + 双线性插值的值噪声，5 个八度；不依赖任何纹理资源或额外 pass。
fn cloud_hash(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 = p3 + vec3<f32>(dot(p3, p3.yzx + vec3<f32>(33.33)));
    return fract((p3.x + p3.y) * p3.z);
}
fn cloud_vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = cloud_hash(i);
    let b = cloud_hash(i + vec2<f32>(1.0, 0.0));
    let c = cloud_hash(i + vec2<f32>(0.0, 1.0));
    let d = cloud_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}
fn cloud_fbm(p: vec2<f32>) -> f32 {
    var v = 0.0;
    var amp = 0.5;
    var q = p;
    for (var i = 0; i < 5; i = i + 1) {
        v = v + amp * cloud_vnoise(q);
        q = q * 2.03 + vec2<f32>(17.0, 31.0);
        amp = amp * 0.5;
    }
    return v;
}

struct SkyPush {
    // xyz = 相机前向（世界空间，单位长），w = tan(竖直半 FOV)
    fwd: vec4<f32>,
    // xyz = 相机右向，w = 宽高比（aspect）
    right: vec4<f32>,
    // xyz = 相机上向，w = 太阳强度（0 = 关光晕）
    up: vec4<f32>,
    // xyz = 太阳方向（表面→光源，单位长），w 保留
    sun: vec4<f32>,
    // xy = 本次渲染分辨率（像素），z = 时间，w = 阴雨开关
    screen: vec4<f32>,
    // xyz = 天空色调增量（sky_tint - 1.0），w = 曝光增量（exposure - 1.0）
    env_tint_exp: vec4<f32>,
};
var<immediate> sky_push: SkyPush;

// 构建期注入（真源 = build.rs 的 SKY_*_XYZ 常量）
const SKY_ZENITH: vec3<f32> = vec3<f32>({SKY_ZENITH});
const SKY_HORIZON: vec3<f32> = vec3<f32>({SKY_HORIZON});
const SKY_BELOW: vec3<f32> = vec3<f32>({SKY_BELOW});

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4<f32> {
    // 覆盖整个 NDC 的大三角形：(-1,-1) (3,-1) (-1,3)
    let x = f32((vi << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(vi & 2u) * 2.0 - 1.0;
    // z 取 0（配合 depth_test/write 全关；不参与深度）
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) frag: vec4<f32>) -> @location(0) vec4<f32> {
    let res = max(sky_push.screen.xy, vec2<f32>(1.0, 1.0));
    // 像素 → NDC（Vulkan framebuffer y 向下、NDC y 向上）
    let ndc = vec2<f32>(frag.x / res.x * 2.0 - 1.0, 1.0 - frag.y / res.y * 2.0);
    let tan_half = max(sky_push.fwd.w, 1e-4);
    let ray = normalize(
        sky_push.fwd.xyz
        + sky_push.right.xyz * (ndc.x * tan_half * sky_push.right.w)
        + sky_push.up.xyz * (ndc.y * tan_half)
    );
    // 线性空间天空色（构建期从 Rust 常量注入 ⇒ 与片元雾色同源）
    // 2026-10-24：太阳越低，地平线越暖（低角度穿过更厚的大气）。当前太阳方向固定，
    // 这条为后续关卡/时段切换留接口 —— 只改渐变色，不改几何或采样次数。
    let sun_low = clamp(1.0 - max(sky_push.sun.y, 0.0), 0.0, 1.0);
    let warm = vec3<f32>(1.12, 0.88, 0.64);
    let zenith = SKY_ZENITH;
    let horizon = mix(SKY_HORIZON, SKY_HORIZON * warm, sun_low * 0.38);
    let below = SKY_BELOW;
    var col = mix(horizon, zenith, pow(clamp(ray.y, 0.0, 1.0), 0.42));
    if (ray.y < 0.0) {
        // 地平线以下（相机俯视时的背景）：压暗成地雾，避免"倒悬天空"
        col = mix(horizon, below, clamp(-ray.y * 5.0, 0.0, 1.0));
    }
    // 太阳：圆盘 + 大气光晕（方向来自 push constant，与场景方向光同源）
    let sun_dir = normalize(sky_push.sun.xyz);
    let s = max(dot(ray, sun_dir), 0.0);
    let disk = pow(s, 1200.0) * 1.6;
    let halo = pow(s, 18.0) * 0.14 + pow(s, 4.0) * 0.03;
    col = col + vec3<f32>(1.0, 0.93, 0.80) * ((disk + halo) * sky_push.up.w);
    // ---- 远景天际线（2026-10-23）：地平线上一圈极淡的楼群剪影 ----
    // 全部在天空着色器里完成（零几何/零资源）：按方位角取确定性的高度剖面，
    // 只在 `ray.y ∈ (0, hmax]` 内混入，颜色用 SKY_HORIZON 压暗一档——相当于
    // "1–2km 外的城市楼群"在空气透视下的残影，给空旷的地平线一点纵深。
    // 频率刻意做高（两档 az 噪声 + 窄顶边）：读起来是"高低错落的楼"，不是一条雾带。
    let az = atan2(ray.x, ray.z);
    // 按方位角切成 ~72 个楼块：块内高度线性过渡、块间跳变 ⇒ 读起来是高低错落的屋顶线，
    // 而不是一条平滑雾带。高度用确定性哈希（同一方位永远同一栋楼）。
    let cell = (az / 6.2831853 + 0.5) * 72.0;
    let ci = floor(cell);
    let cf = fract(cell);
    let h0 = cloud_hash(vec2<f32>(ci, 7.7));
    let h1 = cloud_hash(vec2<f32>(ci + 1.0, 7.7));
    let hb = mix(h0, h1, smoothstep(0.90, 1.0, cf));
    // 俯仰角刻度：0.005–0.030 rad ≈ 0.3°–1.7°（≈ 2km 外 10–60m 的楼）
    let hmax = 0.005 + 0.025 * hb;
    let skyline = 1.0 - smoothstep(hmax - 0.0020, hmax, ray.y);
    if (ray.y > 0.0 && skyline > 0.001) {
        col = mix(col, SKY_HORIZON * 0.62, skyline * 0.80);
    }
    // ---- 程序化云层（2026-10-22）----
    // 把视线投影到一块虚拟"云板"（y=1）上：`ray.xz / ray.y` ⇒ 近地平线自然压缩拉长，
    // 这正是层积云在真实天空里的透视形态；不需要任何纹理资源或额外 pass。
    // 云量用平滑阈值控制，地平线附近淡出，太阳侧亮、背光侧灰蓝。
    if (ray.y > 0.012) {
        let deck = ray.xz / max(ray.y, 0.012);
        // 2026-10-24：云层缓慢漂移（screen.z = 渲染时刻秒）。风向斜向左上，
        // 只动云板坐标，不引入纹理/新 pass。
        let t = sky_push.screen.z;
        let wind = vec2<f32>(t * 0.0016, t * 0.0009);
        let p = (deck + wind) * vec2<f32>(1.10, 2.20);
        let base = cloud_fbm(p);
        let det = cloud_fbm(p * 3.7 + vec2<f32>(13.0, 7.0));
        var cov = smoothstep(0.57, 0.66, base + 0.18 * det);
        cov = cov * smoothstep(0.012, 0.11, ray.y) * (1.0 - 0.30 * smoothstep(0.55, 1.0, ray.y));
        let lit = 0.52 + 0.48 * max(dot(ray, sun_dir), 0.0);
        // 云内明暗：用高频层的密度做体积感（密处亮、稀处发蓝灰），避免整片死白
        let shade = mix(0.72, 1.12, smoothstep(0.30, 0.72, det));
        let cloud_col = mix(vec3<f32>(0.70, 0.74, 0.82), vec3<f32>(1.12, 1.09, 1.02), lit) * shade;
        col = mix(col, cloud_col, cov * 1.0);
    }
    // 低太阳整体压暗天空（云一起压）：否则低太阳下天空仍是正午蓝，星点看着像噪点。
    // `sun_dir.y` ≥0.42 时为 1.0（白天完全不变）；日落附近降到 0.22。
    let dayk = mix(0.22, 1.0, smoothstep(0.0, 0.42, sun_dir.y));
    col = col * dayk;
    // 阴雨（screen.w = 1）：去饱和 + 冷灰偏移；强度随 dayk（夜里更暗的灰）。
    let rain = clamp(sky_push.screen.w, 0.0, 1.0);
    if (rain > 0.0) {
        // 灰色同样要按 dayk 压暗：不然夜里"阴雨的灰"比夜空还亮（实测亮度反而 +32）。
        let gray = vec3<f32>(0.40, 0.43, 0.47) * dayk;
        col = mix(col, gray, rain * 0.65);
    }
    // ---- 夜间星空（2026-10-25）----
    // 低太阳时给天空加稀疏星点：方向哈希到 3D 单元，单元内按 hash 决定是否有星，
    // 亮度按第二层 hash 分布，并用 screen.z 做缓慢闪烁。白天 `sun_dir.y` 大 ⇒
    // `night` 为 0，天空不变 ⇒ 不需要开关。
    if (ray.y > 0.06) {
        let star_cell = floor(ray * 220.0);
        let h = cloud_hash(vec2<f32>(star_cell.x + star_cell.z * 0.37, star_cell.y - star_cell.z * 0.21));
        let h2 = cloud_hash(vec2<f32>(star_cell.y + star_cell.x * 0.53, star_cell.z + 7.7));
        let star = smoothstep(0.9962, 1.0, h) * smoothstep(0.30, 0.95, h2);
        let twinkle = 0.75 + 0.25 * sin(sky_push.screen.z * 1.7 + h * 40.0);
        let night = clamp(1.0 - sun_dir.y * 3.0, 0.0, 1.0) * smoothstep(0.06, 0.35, ray.y);
        col = col + vec3<f32>(0.95, 0.97, 1.0) * (star * twinkle * night * 0.9 * (1.0 - rain));
    }
    // 抖动：8bit 输出 + 平滑渐变最容易出色带（本仓历史上被当成"条纹缺陷"排查过）
    let n = fract(sin(dot(frag.xy, vec2<f32>(12.9898, 78.233))) * 43758.5453) - 0.5;
    let sky_tint = max(vec3<f32>(1.0) + sky_push.env_tint_exp.xyz, vec3<f32>(0.0));
    let sky_exp = max(1.0 + sky_push.env_tint_exp.w, 0.01);
    col = max(col * sky_tint, vec3<f32>(0.0)) + vec3<f32>(n / 255.0);
    // 与场景共用同一条 ACES 曲线（否则"楼—天"接缝重新出现）
    return vec4<f32>(aces_tonemap(col * ({TONEMAP_EXPOSURE} * sky_exp)), 1.0);
}
"#;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let vs_spirv = compile_wgsl(VERTEX_SHADER_WGSL);
    let skin_vs_spirv = compile_wgsl(SKIN_VERTEX_SHADER_WGSL);
    let skin_shadow_vs_spirv = compile_wgsl(SKIN_SHADOW_VERTEX_SHADER_WGSL);
    let aces_inject = |src: String| -> String {
        src.replace("{ACES_A}", &format!("{ACES_A:.6}"))
            .replace("{ACES_B}", &format!("{ACES_B:.6}"))
            .replace("{ACES_C}", &format!("{ACES_C:.6}"))
            .replace("{ACES_D}", &format!("{ACES_D:.6}"))
            .replace("{ACES_E}", &format!("{ACES_E:.6}"))
            .replace("{TONEMAP_EXPOSURE}", &format!("{TONEMAP_EXPOSURE:.6}"))
    };
    let fs_src = aces_inject(
        FRAGMENT_SHADER_WGSL.replace("{FOG_TINT}", &vec3_lit(SKY_HORIZON_XYZ)),
    );
    assert!(fs_src.contains("aces_tonemap("), "片元着色器丢了 ACES tonemap");
    assert!(
        fs_src.contains("ao_contact"),
        "片元着色器丢了接触暗角/天空遮蔽项（ao_contact）"
    );
    let fs_spirv = compile_wgsl(&fs_src);
    let mesh_spirv = compile_wgsl_mesh(MESH_SHADER_WGSL);
    let rain_spirv = compile_wgsl(RAIN_SHADER_WGSL);
    let hud_vs_spirv = compile_wgsl(HUD_VERTEX_SHADER_WGSL);
    let hud_fs_spirv = compile_wgsl(HUD_FRAGMENT_SHADER_WGSL);
    let shadow_vs_spirv = compile_wgsl(SHADOW_VERTEX_SHADER_WGSL);
    let shadow_fs_spirv = compile_wgsl(SHADOW_FRAGMENT_SHADER_WGSL);
    let sky_src = aces_inject(
        SKY_SHADER_WGSL
            .replace("{SKY_ZENITH}", &vec3_lit(SKY_ZENITH_XYZ))
            .replace("{SKY_HORIZON}", &vec3_lit(SKY_HORIZON_XYZ))
            .replace("{SKY_BELOW}", &vec3_lit(SKY_BELOW_XYZ)),
    );
    assert!(
        sky_src.contains("aces_tonemap("),
        "天空着色器丢了 ACES tonemap（会与世界雾色接缝）"
    );
    assert!(
        sky_src.contains("cloud_fbm("),
        "天空着色器丢了程序化云层（cloud_fbm）"
    );
    let sky_spirv = compile_wgsl(&sky_src);
    let ssao_spirv = compile_wgsl(SSAO_SHADER_WGSL);
    let out_dir = env::var("OUT_DIR").expect("OUT_DIR 环境变量未设置");
    let dest_path = Path::new(&out_dir).join("shaders.rs");
    let mut output = String::new();
    output.push_str("// 自动生成的着色器 SPIR-V 数据 - 请勿手动修改\n\n");
    output.push_str("/// 顶点着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const VS_SPIRV: &[u32] = &{:?};\n\n", vs_spirv));
    output.push_str("/// 士兵骨骼顶点着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SKIN_VS_SPIRV: &[u32] = &{:?};\n\n", skin_vs_spirv));
    output.push_str("/// 士兵骨骼阴影顶点着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SKIN_SHADOW_VS_SPIRV: &[u32] = &{:?};\n\n", skin_shadow_vs_spirv));
    output.push_str("/// 片元着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const FS_SPIRV: &[u32] = &{:?};\n", fs_spirv));
    output.push_str("/// 网格着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const MESH_SPIRV: &[u32] = &{:?};\n", mesh_spirv));
    output.push_str("/// RT 求交基准 SPIR-V（手工汇编；naga 不支持 WGSL ray-query）\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const RT_BENCH_SPV: &[u32] = &{:?};\n\n", spv_rt_bench::rt_bench_spv()));
    // PT 帧着色器：assets/rt/pt_panorama.glsl --glslang--> .spv（2026-08-31 弃手工拼装 SPIR-V）
    {
        let dir = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("assets").join("rt");
        let spv_path = dir.join("pt_panorama.spv");
        let glsl_path = dir.join("pt_panorama.glsl");
        println!("cargo:rerun-if-changed=assets/rt/pt_panorama.spv");
        println!("cargo:rerun-if-changed=assets/rt/pt_panorama.glsl");
        let stale = match (std::fs::metadata(&glsl_path), std::fs::metadata(&spv_path)) {
            (Ok(g), Ok(s)) => {
                let gm = g.modified().ok();
                let sm = s.modified().ok();
                matches!((gm, sm), (Some(g), Some(s)) if g > s)
            }
            _ => false,
        };
        if stale {
            println!("cargo:warning=PT GLSL 比 SPV 新，请跑 scripts/compile_pt.ps1 重新编译 pt_panorama.spv");
        }
        let bytes = std::fs::read(&spv_path).ok();
        if let Some(bb) = bytes {
            let mut wv = Vec::with_capacity(bb.len() / 4);
            for i in 0..bb.len() / 4 {
                wv.push(u32::from_le_bytes([bb[i*4], bb[i*4+1], bb[i*4+2], bb[i*4+3]]));
            }
            output.push_str("/// PT 帧 SPIR-V（glslang 编译 assets/rt/pt_panorama.glsl，严格 spirv-val 通过）\n");
            output.push_str("#[allow(dead_code)]\n");
            output.push_str(&format!("pub const PT_FRAME_SPV: &[u32] = &{:?};\n\n", wv));
        }
    }
    { let bb = spv_rt_bench::rt_bench_spv(); let mut by = Vec::with_capacity(bb.len()*4); for w in &bb { by.extend_from_slice(&w.to_le_bytes()); } let _ = std::fs::write(Path::new(&out_dir).join("rt_bench.spv"), &by); }
    // 手写 SPIR-V 的结构自检（naga 不支持 ray-query，只能手拼，所以这里替它把门）。
    // 2026-09-08：失败从 `cargo:warning=` 改成**编译期硬失败**——一条滚过去的 warning
    // 挡不住坏字节码进设备，真实后果是运行时 device lost；而成功时那条
    // `RT_SPV_STRUCT_OK` 又让每次构建都多一行假 warning。
    { let bb = spv_rt_bench::rt_bench_spv();
      let mut loader = rspirv::dr::Loader::new();
      if let Err(e) = rspirv::binary::parse_words(&bb, &mut loader) {
          panic!("rt_bench SPIR-V 结构非法（手写汇编被改坏了）: {e}");
      }
    }
    output.push_str("/// HUD 顶点着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const HUD_VS_SPIRV: &[u32] = &{:?};\n\n", hud_vs_spirv));
    output.push_str("/// HUD 片元着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const HUD_FS_SPIRV: &[u32] = &{:?};\n", hud_fs_spirv));
    output.push_str("/// 阴影 depth-only 顶点着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SHADOW_VS_SPIRV: &[u32] = &{:?};\n", shadow_vs_spirv));
    output.push_str("/// 画质 M5：ACES 系数（真源 = build.rs；片元与天空共用；判据 aces_tonemap_coefficients_are_shared）\n");
    output.push_str(&format!("pub const ACES_COEFFS: [f32; 5] = [{ACES_A}, {ACES_B}, {ACES_C}, {ACES_D}, {ACES_E}];\n"));
    output.push_str(&format!("pub const TONEMAP_EXPOSURE: f32 = {TONEMAP_EXPOSURE:.6};\n\n"));
    output.push_str("/// 画质 M5：雾/天空颜色真源（线性 RGB）—— 判据 sky_and_fog_colors_share_one_source\n");
    output.push_str(&format!("pub const SKY_ZENITH_RGB: [f32; 3] = {:?};\n", SKY_ZENITH_XYZ));
    output.push_str(&format!("pub const SKY_HORIZON_RGB: [f32; 3] = {:?};\n", SKY_HORIZON_XYZ));
    output.push_str(&format!("pub const SKY_BELOW_RGB: [f32; 3] = {:?};\n", SKY_BELOW_XYZ));
    // 雾色 = 地平线色（唯一真源；片元 WGSL 里同一份常量以 {FOG_TINT} 注入）
    output.push_str(&format!("pub const FOG_TINT_RGB: [f32; 3] = {:?};\n\n", SKY_HORIZON_XYZ));
    output.push_str("/// 天空渐变着色器 SPIR-V 字节码（vs_main + fs_main 同模块）\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SKY_SPIRV: &[u32] = &{:?};\n\n", sky_spirv));
    output.push_str("/// SSAO 合成着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SSAO_SPIRV: &[u32] = &{:?};\n\n", ssao_spirv));
    output.push_str(&format!("pub const RAIN_SPIRV: &[u32] = &{:?};\n\n", rain_spirv));
    output.push_str("/// 阴影 depth-only 片元着色器 SPIR-V 字节码\n");
    output.push_str("#[allow(dead_code)]\n");
    output.push_str(&format!("pub const SHADOW_FS_SPIRV: &[u32] = &{:?};\n", shadow_fs_spirv));
    fs::write(&dest_path, &output).expect("写入着色器数据失败");
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR 未设置");
    let assets_dir = Path::new(&manifest_dir).join("assets");
    fs::create_dir_all(&assets_dir).expect("创建 assets 目录失败");
    let write_spv = |spirv: &[u32], name: &str| {
        let bytes: Vec<u8> = spirv.iter().flat_map(|w| w.to_le_bytes()).collect();
        let spv_path = assets_dir.join(name);
        // **dev 构建不得覆盖被跟踪的 release 着色器。**
        //
        // 实测（2026-09-11）：`cargo clippy --all-targets` 一次就把 7 个被跟踪的
        // `assets/*.spv` 全部改脏，`mesh.spv` 27572 -> 29432 字节、MD5 全变；
        // 而 `cargo build --release` 产出的是与 HEAD 逐字节相同的那一份。
        // 也就是说 **naga 的输出随构建 profile 而变**（debug 版多出的正是调试类信息），
        // 于是"跑一次测试/clippy 就污染工作区"——上面那条"内容相同就不写"的守卫
        // 对这种情况无效，因为内容**确实**不同。
        //
        // SPIR-V 的正确性与 Rust 的 profile 无关（release 编出来的字节码在 dev 二进制里
        // 一样能加载），所以 dev 构建下**只要文件已存在就不写**。
        // 不存在时（新鲜克隆 + 只跑 dev 构建）仍然写，保证游戏能加载着色器。
        let is_dev_build = env::var("DEBUG").map(|v| v != "false").unwrap_or(false);
        if is_dev_build && spv_path.exists() {
            return;
        }
        // 只在内容真的变了时才写盘。
        //
        // 这 7 个 .spv 是**被版本库跟踪的构建产物**：运行时 `renderer.rs` 直接从磁盘读
        // `assets/triangle.frag.spv`（mesh 与传统两条管线共用它），所以它们必须留在库里、
        // 不能 gitignore。但原来每次构建都无条件 `fs::write`，会白白推进 7 个 mtime——
        // git 按内容比较不会假 dirty，可任何 watch 这些文件的东西（编辑器热重载、
        // 增量脚本、将来给它们加 `rerun-if-changed` 的话连 cargo 自己）都会被无谓触发。
        //
        // ⚠ 注意这条**不解决**"仓库里提交的 .spv 与当前 WGSL 不一致"的问题：那种情况下
        // 内容确实不同，照样会写、照样显示为 modified——而那正是应有的行为。
        if std::fs::read(&spv_path).map(|old| old == bytes).unwrap_or(false) {
            return;
        }
        fs::write(&spv_path, &bytes).unwrap_or_else(|e| panic!("写入 {} 失败: {}", name, e));
        println!("cargo:info=写入 SPIR-V 文件: {:?} ({} 字节)", spv_path, bytes.len());
    };
    write_spv(&vs_spirv, "triangle.vert.spv");
    write_spv(&fs_spirv, "triangle.frag.spv");
    write_spv(&mesh_spirv, "mesh.spv");
    write_spv(&hud_vs_spirv, "hud.vert.spv");
    write_spv(&hud_fs_spirv, "hud.frag.spv");
    write_spv(&shadow_vs_spirv, "shadow.vert.spv");
    write_spv(&shadow_fs_spirv, "shadow.frag.spv");
    println!("cargo:info=着色器编译完成");
}