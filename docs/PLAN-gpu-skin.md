# GPU 逐顶点蒙皮与角色材质贴图接入方案（PLAN-gpu-skin）

> **状态**：设计方案（不改 `src/`；基于 `32ac4de` + Task 1 之后代码实测状态撰写）  
> **目标**：把当前静态刚体 1-draw 实例化士兵（`assets/soldier/soldier.glb`）演进为支持 glTF 2.0 骨骼动画（`skins` / `JOINTS_0` / `WEIGHTS_0` / `animations`）与内嵌/图集反照率贴图的角色管线，并保持缺资产/静态资产回退逐像素一致、验证层 `VUID=0`、`cargo test --release` 0 警告与「不新增第三方依赖」约束。

---

## 1. 现状代码锚点与关键硬约束

### 1.1 已有的 CPU 契约模块（零生产调用，等待接线）

| 能力 | 文件与行号 | 已实现内容与已知限制 |
|---|---|---|
| 骨骼解析与数学 | [skin.rs](file:///home/jerry/Work/steel-front/src/engine/skin.rs#L24-L176) | `Skin`（`joint_world` / `inverse_bind` / `joints: Vec<[u16; 4]>` / `weights: Vec<[f32; 4]>`）、`Skin::matrices`（`:45-51`）、`normalized_weights`（`:106-121`，使 GPU 与 CPU 结果对齐）、`shader_reference_skin`（`:126-143`，$\sum_i w_i (M_i p)$ 无额外归一化）、`joint_matrix_buffer`（`:150-156`，列主序 `16×f32/joint`）、`bind_pose_error`（`:162-170`）、`parse_glb_skin`（`:176+`，仅读首个 skin）。 |
| 关键帧动画采样 | [anim.rs](file:///home/jerry/Work/steel-front/src/engine/anim.rs#L19-L379) | `Interp::{Step, Linear, CubicSpline}`（`:19-42`）、`Channel`（`:201-227`）、`parse_glb_animations`（`:230-310`）、`sample_pose_worlds`（`:319-349`，全节点层级求解）、`posed_positions`（`:354-379`，CPU 蒙皮对照）。 |
| 内嵌贴图解码 | [asset_texture.rs](file:///home/jerry/Work/steel-front/src/engine/asset_texture.rs#L28-L134) | `ImportedTexture`（`:28-35`）、`parse_glb_textures`（`:64-90+`，只收 `bufferView` 内嵌图）、`base_color_texture_of`（`:134`）。 |
| 图集重映射策略 | [tex_atlas.rs](file:///home/jerry/Work/steel-front/src/engine/tex_atlas.rs#L36-L418) | `#![allow(dead_code)]`（`:36`，仅被测试与诊断工具引用）；`FEATURE_AUTHORED_TEX = 32`（`:79`）、`should_sample`（`:93-96`，`length(uv) > 1e-4 && (feature_bits & 32) != 0`）、`PROP_ATLAS_GRID`（`:350`，`8×8 = 64` 格）、`prop_cell`（`:357-359`，FNV-1a stem 哈希）、`apply_prop_atlas_uvs`（`:365-378`）、`is_authored_atlas_path`（`:389`，保护手工 `assets/textures/prop_atlas.png`）、`pack_props_into_atlas`（`:418`）。 |
| 诊断控制面命令 | [plugin.rs](file:///home/jerry/Work/steel-front/src/engine/plugin.rs#L491-L1231) | `asset.atlas_pack`（`:491-597`）、`asset.texture_probe`（`:604-657`）、`asset.skin_gpu_info`（`:967-1019`）、`asset.pose_bake`（`:1178-1191`，注 `:1224` 记录整城烘焙重上传约 `224 ms`）、`asset.skin_status`（`:1197-1231`）。 |

### 1.2 渲染管线、缓冲与当前士兵资产现状

1. **当前士兵资产与加载**：
   - [app_assets.rs](file:///home/jerry/Work/steel-front/src/app_assets.rs#L8-L45) 通过 `load_soldier_glb()`（`OnceLock` 缓存）与 `assets::parse_glb`（[assets.rs](file:///home/jerry/Work/steel-front/src/engine/assets.rs#L89)）加载 `assets/soldier/soldier.glb`。
   - **实测磁盘资产规格**（`assets/soldier/soldier.glb`）：`51,292` 字节，**`1,163` 顶点 / `1,800` 索引（`600` 三角）**，属性 `['POSITION', 'NORMAL', 'TEXCOORD_0', 'COLOR_0']`，`skins = 0`、`animations = 0`、`images = 0`、`materials = None`（注意 `app_assets.rs:19` 注释仍写着旧值 `1082` 顶点）。
2. **顶点格式与重排契约**：
   - CPU 中间格式为 `[f32; 11]`：`pos[0..3] / normal[3..6] / uv[6..8] / color[8..11]`。
   - GPU `Vertex` 为 **44 B**（`pos: [f32; 3]`, `color: [f32; 3]`, `uv: [f32; 2]`, `normal: [f32; 3]`，[gpu_layout.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/gpu_layout.rs#L64-L71)，编译期断言在 [renderer.rs](file:///home/jerry/Work/steel-front/src/engine/renderer.rs#L41-L44)）。
   - `set_soldier_mesh`（[parts.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/parts.rs#L1215-L1343)）一次性按固定容量 `SOLDIER_MESH_VERTS = 4096` / `SOLDIER_MESH_INDICES = 8192`（[gpu_layout.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/gpu_layout.rs#L239-L240)）分配 VB/IB 并在 `:1278-1287` 重排写入；`props.rs:212-300` 在 `RV3D_PROP_ATLAS_PACKED` 下通过 `apply_prop_atlas_uvs` 重映射道具 UV，而 `load_soldier_glb` 目前不接 `parse_glb_textures` 或 `apply_prop_atlas_uvs`。
3. **每帧实例区与双 Pass 绘制**：
   - [parts.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/parts.rs#L281-L355)（`set_npc_visuals`）与 `:399-428`（`set_dead_bodies`）为每个士兵/尸体压入一个 `InstanceData`（80 B：`model` + `tint`，`tint[3] = 6.0` 即 `Shape::Authored`）；[instances.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/instances.rs#L699-L722)（`upload_soldiers`）每帧将其拷入 `SOLDIER_INSTANCE_BASE = 83011` 起、容量 `MAX_SOLDIER_INSTANCES = 768` 的槽区（[gpu_layout.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/gpu_layout.rs#L230-L238)），由 `INSTANCE_BUFFER_ELEMS = 83,779` 单一真源统管（[gpu_layout.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/gpu_layout.rs#L247)、[descriptors.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/descriptors.rs#L281-L297)、[shadow.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L309)）。
   - 主 pass [record.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/record.rs#L921-L948) 切回传统 VERTEX+FRAGMENT 管线 `self.pipeline`（[pipelines.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/pipelines.rs#L576-L640)）发 `cmd_draw_indexed(..., first_instance = SOLDIER_INSTANCE_BASE)`；阴影 pass [shadow.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L730-L737) 绑定 `self.shadow_pipeline`（[shadow.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L344-L375)）+ [SHADOW_VERTEX_SHADER_WGSL](file:///home/jerry/Work/steel-front/build.rs#L2461-L2481) 以同一段 `SOLDIER_INSTANCE_BASE` 绘制动态阴影图 `shadow_dyn_image`。
4. **描述符与着色的已占资源**：
   - 主描述符集有 `bindings 0..13`（[descriptors.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/descriptors.rs#L109-L125)），Pool 上限为 `UNIFORM_BUFFER = max_frames*3`、`SAMPLED_IMAGE = max_frames*8`、`STORAGE_BUFFER = max_frames*2`、`SAMPLER = max_frames*3`（[descriptors.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/descriptors.rs#L215-L233)）。
   - 片元侧 `flat_flag = 1.25` 进入 `authored` 分支（[build.rs](file:///home/jerry/Work/steel-front/build.rs#L182-L186)、Task 1 已清除 `1.05` 误覆盖）；材质图集仅在 `length(input.uv) > 1e-4 && (feature_bits & 32u) != 0u` 时采样 `binding 12 prop_atlas_tex`（[build.rs](file:///home/jerry/Work/steel-front/build.rs#L1369-L1376)），未采样时默认保留白/顶点色与 `TEAM_MIX = 0.35`（[parts.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/parts.rs#L344)）阵营调色。

### 1.3 为何士兵**不进** `MESH_SHADER_WGSL`（`MeshOutput` 50 顶点 / 96 图元上限）

- [gpu_layout.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/gpu_layout.rs#L219) 与 [build.rs](file:///home/jerry/Work/steel-front/build.rs#L1976-L2008) 中的 `MESH_SHADER_WGSL` 以**每实例一个 workgroup（`workgroup_size(96)`）**运行，`mesh_out` 的硬件/结构上限仅为 **50 顶点 / 96 图元**——它是为地面 quad、地形小块、18 段箱体/圆柱/球体 NPC 代理设计的。
- `soldier.glb` 实测已有 **1,163 顶点 / 600 三角**（容限 `SOLDIER_MESH_VERTS=4096` / `SOLDIER_MESH_INDICES=8192`），超过单个 `MeshOutput` **23 倍顶点 / 6 倍图元**。若硬走 mesh shader，必须先离线拆 meshlet（额外 ~12–24 块子网格 + task/amplification shader + per-meshlet culling + 同步两套阴影/光栅逻辑）。
- 而传统 `VERTEX + FRAGMENT` 管线 `self.pipeline` 在支持 mesh shader 的设备上仍**无条件创建**（[record.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/record.rs#L914-L917)），士兵/道具/枪模都已在其上工作且实测零开销冲突。**铁律 A 的工程边界结论**：角色蒙皮继续在传统 VERTEX 管线（专用 `soldier_skin_pipeline` 与对应 `shadow_skin_pipeline`，或按开关退回 `self.pipeline`）落地，不破坏 `MESH_SHADER_WGSL` 的 50/96 契约。

---

## 2. 两条技术路线对比（Route A vs Route B）

### Route A：GPU 逐顶点蒙皮（`JOINTS_0` / `WEIGHTS_0` + 关节矩阵 SSBO）

- **顶点输入**（仅限独立 `soldier_skin_pipeline` / `soldier_skin_shadow_pipeline`，**不动**全城共享的 44 B `Vertex`）：
  - 新增 `SkinnedVertex`（建议 **64 B** 对齐，或双绑定 `binding 0 = Vertex(44B)` + `binding 1 = SkinAttr(24B: joints [u16;4]→R16G16B16A16_UINT 或打包 u32 + weights [f32;4]→R32G32B32A32_SFLOAT)`）。双绑定方案可**零拷贝复用现有 44 B 位置/颜色/UV/法线结构**，只需为有骨骼资产多建一张只读静默 `skin_attr_buffer`（1163×24 B ≈ 28 KB）。
- **关节矩阵缓冲与索引**：
  - 每帧每飞帧槽（`MAX_FRAMES_IN_FLIGHT`）维护一块持久映射 `STORAGE_BUFFER` `joint_matrices: array<mat4x4<f32>>`（通过 [skin::joint_matrix_buffer](file:///home/jerry/Work/steel-front/src/engine/skin.rs#L150-L156) 同构的列主序 `mat4x4<f32>`）。
  - **关键省改法（零改动 `InstanceData` 80 B）**：由于士兵只在 `[SOLDIER_INSTANCE_BASE, SOLDIER_INSTANCE_BASE + MAX_SOLDIER_INSTANCES)` 区间，且每个士兵只用 1 个实例，顶点着色器可直接用 `let local_slot = instance_index - SOLDIER_INSTANCE_BASE;` 算 `bone_base = local_slot * MAX_JOINTS`（或查一张 `u32` 姿态桶索引表，若使用剪辑姿态池）！
  - **显存预算**（取 `MAX_JOINTS = 64`、`MAX_SOLDIER_INSTANCES = 768`）：
    - 独立逐 NPC 姿态：`768 × 64 × 64 B = 3,145,728 B`（**3.00 MiB/飞帧**，3 飞帧合计 9 MiB）；每帧仅需为可见/活体 `N` 个士兵写入 `N × 4 KB`（100 人 ≈ `400 KB/帧`）。
    - **可叠加优化（姿态桶量化，Pose Palette Pooling）**：多数士兵处于 `{Idle, Patrol, Chase, Attack, Dead}` 的有限相位上；按 `(clip, quantized_phase)` 采样 64–128 组姿态（共 `256–512 KB`），再用 1 个 `u32` 实例→姿态表索引，CPU `sample_pose_worlds` 从 768 次降到 ≤64 次/帧，GPU 只读 `mat4` 不变。
- **双 Pass 同步**：
  - 主光栅 `vs_skin_main` 同时用 $M_{\text{skin}} = \sum_{k=0}^3 w_k M_{j_k}$ 变换 `position`（$w=1$）和 `normal`（严格 $3\times 3$ 旋转缩放部分或逆转置近似，归一化后写 `@location(8) normal`）。
  - 阴影 pass 新增 `SHADOW_SKIN_VERTEX_SHADER_WGSL`（派生自 [build.rs](file:///home/jerry/Work/steel-front/build.rs#L2461-L2481)）及 `shadow_skin_pipeline`，使用相同 `joint_matrices` 绑定做 `M_skin * vec4(pos, 1.0)`，否则动态阴影图（[shadow.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L730-L737)）会与活体姿势脱节（站桩影子 + 跑步人物）。

### Route B：分摊 CPU 蒙皮（`anim::posed_positions` 预烘焙/每帧多帧槽 VB）

- **思路**：复用现有 [anim::sample_pose_worlds](file:///home/jerry/Work/steel-front/src/engine/anim.rs#L319) + [anim::posed_positions](file:///home/jerry/Work/steel-front/src/engine/anim.rs#L354) 与 `asset.pose_bake` 机制，不新增着色器管线、不扩描述符集。
- **两种子形态**：
  - **B1 离线/加载期姿态库**：对每类动画烘焙 `K` 帧静默 44 B `Vertex` 切片放进扩展的静态 VB（如 32 姿态 × 1200 顶点 × 44 B ≈ `1.6 MB`），按 `cmd_draw_indexed(..., vertex_offset = pose_k * verts)` 或按姿态分批 draw call 绘制；无需每帧写 VB，但**无动作过渡融合**、768 人要发 `K` 次 draw call 且受限于连续相位跳变。
  - **B2 每帧 CPU 算完所有变体写入飞帧槽 VB**：需为每名独立士兵复制一份网格到动态 VB（`200 人 × 1163 顶点 × 44 B = 10.2 MB/帧`，重算平滑法线成本另计），在多核/iGPU-5060 场景下消耗大量 CPU 内存带宽与 host-visible 复制时间，违背“一次上传士兵网格、一次 draw 实例化”设计（[record.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/record.rs#L908-L912)）。

### 对比矩阵

| 维度 | Route A（GPU 蒙皮 + 骨骼 SSBO） | Route B（CPU 蒙皮 / 姿态烘焙） |
|---|---|---|
| **着色器/管线改动** | 新增 2 套专用精简管线（主/阴影 `vs_skin_main` + `shadow_skin_main`），复用现有 `fs_main`；不动 44 B `Vertex` 与 `MESH_SHADER_WGSL`。 | 零新着色器、零新描述符集。 |
| **Draw call 数** | 保持 **1 次**主 pass + **1 次**阴影 pass 实例化绘制（768 人同批次）。 | B1 需按 `K` 姿态拆分 draw call；B2 失去实例化复用，顶点数膨胀 ×`N`。 |
| **每帧 CPU→GPU 传输** | 只写矩阵：`4 KB × 活跃姿态数`（用姿态桶后 ≤ `256 KB/帧`）。 | B1 启动一次性传；B2 每帧写 `10+ MB` 顶点。 |
| **法线/轮廓正确性** | 顶点着色器按骨矩阵同步旋转法线，高光与接触 AO 逐帧准确。 | 需在 CPU 逐帧旋转法线或每帧重跑 `ensure_smooth_normals`。 |
| **动作平滑/混合** | 支持任意状态机混合与逐帧连续 `t`。 | B1 帧间有离散跳变，无实时上身/下身混合。 |
| **推荐结论** | **主线推荐方案**（兼顾实例化效率、阴影同步与连续动画） | 可作低风险调试基线（Step 1 用 CPU `bind_pose_error` 与 `shader_reference_skin` 当黄金真值验证 Route A） |

---

## 3. 角色材质贴图接入方案（Material Texture）

当前 `build.rs:1369-1376` 的采样分支**仅依赖两个条件**：
`length(input.uv) > 1e-4 && (feature_bits & 32u) != 0u`，且缩放公式为 `shaded * mix(vec3(1.0), tex * 1.9, 0.85)`（对应 `tex_atlas::modulate_albedo`）。

接入士兵反照率贴图有两条路径（均与 Route A 正交）：

1. **方案 T1（零新绑定：复用 `binding 12 prop_atlas_tex`）**：
   - 将角色贴图以固定保留格（而非易冲突哈希 [tex_atlas.rs](file:///home/jerry/Work/steel-front/src/engine/tex_atlas.rs#L333-L350)）写入生成图集，加载 `soldier.glb` 时若 `parse_glb_textures` 非空则调 [remap_mesh_uvs](file:///home/jerry/Work/steel-front/src/engine/tex_atlas.rs#L186) 并开启 `FEATURE_AUTHORED_TEX (32)`。
   - **必须规避的三坑**：(a) 目前图集默认未打包时 `prop_atlas` 顶排格是纯白 `255`（会让贴图分支把顶点色提亮 `1.765×`），必须按 `has_texture && pack_ready` 才把 UV 留非零并置位特征位（无贴图模型 UV 保持/清零以避免误采样白底，参见 [tex_atlas.rs](file:///home/jerry/Work/steel-front/src/engine/tex_atlas.rs#L292-L293)）；(b) `assets/props/` 内仅 `crate_textured.glb` 带内嵌贴图，**绝不可覆盖手工 `assets/textures/prop_atlas.png`**（[is_authored_atlas_path](file:///home/jerry/Work/steel-front/src/engine/tex_atlas.rs#L389)）；(c) 注意当前 `soldier.glb` 有 `TEXCOORD_0` 但 `imgs=0`、`uv` 若非零会在开启 `feature_bits & 32u` 时错误采样默认图集白格/他物格，因此**无独立贴图的士兵必须按材质标记跳过图集采样**，不能只靠 `length(uv) > 1e-4`。
2. **方案 T2（推荐用于角色高精纹理：独立 `binding 14` 角色贴图）**：
   - 当需要 `1024²/2048²` 迷彩/装备细节而不挤占 `8×8` 图集每格 `512×512`（4096/8）空间时，新增 `@binding(14) soldier_albedo_tex`，**同步**：
     1. [descriptors.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/descriptors.rs#L219-L225) 的 `SAMPLED_IMAGE` 池计数从 `max_frames * 8` 改到 `max_frames * 9`；
     2. 在 `init_soldier_texture` 中初始化后立刻转成 `SHADER_READ_ONLY_OPTIMAL`（默认 1×1 `[255, 255, 255, 255]` 或 `0` 门控）；
     3. 用独立字符特征位/材质标记区分“走 `soldier_albedo_tex`”与“走 `prop_atlas_tex`”，防止道具和士兵互串，并保留 `TEAM_MIX = 0.35`（`parts.rs:344`）仅作用于阵营袖章/识别色或与贴图温和正片叠底。

---

## 4. 风险清单与对策（对齐本仓历史事故规则）

| 风险 | 触发机制（历史实测） | 对策 / 护栏 |
|---|---|---|
| **Descriptor Pool 不足 / 未转 Layout** | 新增 SSBO (`joint_matrices`) 或 `SAMPLED_IMAGE` (`soldier_albedo_tex`) 时忘加 `pool_sizes` 计数，或新纹理未转 `SHADER_READ_ONLY_OPTIMAL` → 启动报 `VUID-08114` / pool 耗尽。 | 用常量绑定表 + 类似 `tex_atlas::binding_and_pool_count_are_in_sync` 的源码审计判据钉死 `pool_sizes` 与绑定数量；无骨骼/无贴图时绑定 64B 单位阵占位 SSBO 与 1×1 白图。 |
| **阴影 Pass 脱节** | 只改主 pass `vs_skin_main`，漏改 [shadow.rs](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L367-L371) 与 [SHADOW_VERTEX_SHADER_WGSL](file:///home/jerry/Work/steel-front/build.rs#L2461-L2481) → 阴影停在绑定姿势或读取错 stride。 | Step 4 同步建立 `shadow_skin_pipeline`，使用相同 `SkinnedVertex`/双绑定 layout 与 `joint_matrices` 绑定，并通过同机位 A/B 截图对比人物轮廓与脚下阴影对齐度。 |
| **在飞缓冲被销毁 / 竞态写入** | 重建 `joint_matrices` 或动态 VB 未按 `MAX_FRAMES_IN_FLIGHT` 拆分 / 破坏“先建新成功再销毁旧且立刻置 `null`”规则 → NVIDIA device lost（铁律 B）。 | `joint_matrices` 按固定上限 `MAX_SOLDIER_INSTANCES * MAX_JOINTS` 一次分配（不按需扩容），每飞帧独立一份 buffer/memory；`drop.rs` 与 `destroy` 后立刻置 `vk::Buffer::null()` / `DeviceMemory::null()`。 |
| **重量级资产超容 / 越界读** | 未来带骨骼 `soldier.glb` 超出 `SOLDIER_MESH_VERTS=4096` / `SOLDIER_MESH_INDICES=8192`（[parts.rs:1227](file:///home/jerry/Work/steel-front/src/engine/renderer/parts.rs#L1227)）或关节数 > `MAX_JOINTS` → 静默回退箱体或 GPU 越界返回全 0。 | 启动校验 + 编译期 `const _: () = assert!(...)`；超 `MAX_JOINTS` 在 `parse_glb_skin` 报错退回刚体 `soldier.glb` / 18 段箱体并打明确 `log::error!`；权重强制走 `skin::normalized_weights` 确保和为 `1.0`。 |
| **图集白底过曝 & `flat_flag` 误分类** | 未门控 UV 导致无贴图模型采样白底 `1.9×` 过亮；或新管线忘记设 `flat_flag = 1.25`、`fade = 1.0`（重演 Task 1 `1.05` 误伤）。 | 新皮肤管线复用 `tint.w = 6.0`（`Shape::Authored`）与片元 `authored` 判据；显式 bit 标记独立贴图采样，不靠“UV 非零”猜。 |
| **CPU 阵营着色 / `dead_bodies` 失真** | `set_dead_bodies`（`parts.rs:399-428`）只靠根部矩阵绕 X 转 `-90°` 放倒尸体；接入蒙皮后尸体若仍套“跑动动画矩阵”会穿地。 | 尸体槽位显式写静止倒地/死亡姿态槽（独立 `anim_clip = Dead` 或单位绑定阵），与活体同一 SSBO 索引规则统一处理。 |

---

## 5. 分步实施与回滚计划（5 步渐进，每步独立可验证/可回滚）

1. **Step 1：扩展 CPU 资产解析接通骨骼与内嵌贴图缓存（不改渲染管线）**
   - **内容**：在 `app_assets.rs` 旁增加可选 `SoldierSkinData`（`Option<(Skin, Vec<Channel>, Option<ImportedTexture>)>`），对 `assets/soldier/soldier.glb` 调用 `skin::parse_glb_skin`、`anim::parse_glb_animations`、`asset_texture::parse_glb_textures`；若 `skins == 0` 返回 `None`（当前静态 `soldier.glb` 零变化）。
   - **验证**：`cargo test --release` + `asset.skin_status`；构造最小带骨 GLB 在测试中验证 `bind_pose_error < 1e-5`。
   - **回滚**：回退新增结构体字段即可，不影响 `load_soldier_glb()` 返回的 `(Vec<[f32;11]>, Vec<u32>)`。

2. **Step 2：固定容量每飞帧 `joint_matrices` SSBO 与 `RV3D_NO_GPU_SKIN` 开关**
   - **内容**：在 `descriptors.rs` 为每飞帧分配固定大小 `MAX_SOLDIER_INSTANCES * MAX_JOINTS * 64 B`（或姿态桶池）的单位阵初始化 SSBO 绑定（如专用 `soldier_skin_set_layout` 或主池 `STORAGE_BUFFER` 计数同步加帧数），在 `renderer` 记录上传接口但默认先不切换 draw 调用。
   - **验证**：`RV3D_VALIDATION=1` 启动 + 400s `run_survive_pm.ps1` 验证 VUID=0 且内存/pool 无泄漏。
   - **回滚**：禁用 SSBO 更新并退回既有 `descriptor_pool` 计数。

3. **Step 3：主光栅 `vs_skin_main` 与 `soldier_skin_pipeline`（绑定姿势等价性先行）**
   - **内容**：在 `build.rs` 新增传统顶点着色器入口 `vs_skin_main`（按 [skin::shader_reference_skin](file:///home/jerry/Work/steel-front/src/engine/skin.rs#L126-L143) 公式实现 4 骨蒙皮与法线变换，保持 `flat_flag = 1.25` / `fade = 1.0`），接入 `record.rs:921-948`（仅当 `soldier_has_skin && !flag("RV3D_NO_GPU_SKIN")` 时切到 `soldier_skin_pipeline`，否则原样走 `self.pipeline`）。
   - **验证**：使用单位阵 / 绑定姿势测试“启用 `soldier_skin_pipeline` vs `self.pipeline` 同机位截图”，并与 `anim::posed_positions` 的 CPU 参考实现做逐顶点误差对比（误差 `< 1e-4 m`）。
   - **回滚**：`RV3D_NO_GPU_SKIN=1` 运行时一键秒切回 `self.pipeline`；代码回退仅限于 `if self.soldier_skinned_ready` 分支。

4. **Step 4：同步阴影 `SHADOW_SKIN_VERTEX_SHADER_WGSL` 与动态帧姿态驱动**
   - **内容**：新增 `shadow_skin_pipeline` 与 `shadow_main` 蒙皮变体，使 [shadow.rs:730-737](file:///home/jerry/Work/steel-front/src/engine/renderer/shadow.rs#L730-L737) 使用同一 `joint_matrices` 投影动态影子；在 `parts.rs::set_npc_visuals` / `set_dead_bodies` 按 NPC `Idle / Patrol / Chase / Attack / Dead` 与相位填充每帧姿态槽并上传 SSBO。
   - **验证**：`RV3D_NPC_CAM=1` 多动作帧截屏确认四肢动作流畅且动态影子贴合四肢；`RV3D_VALIDATION=1` 验证双 pass 描述符/同步 VUID=0。
   - **回滚**：阴影与更新均共用 `RV3D_NO_GPU_SKIN=1` 开关退回刚体路径。

5. **Step 5：角色纹理贴图上屏与对比度/颜色校准**
   - **内容**：按方案 T2（独立 `@binding(14) soldier_albedo_tex` + 显式材质开关位）或方案 T1（固定图集保留格 + `FEATURE_AUTHORED_TEX`）上传 `ImportedTexture`（无贴图回退 `COLOR_0` + `TEAM_MIX`），移除 `tex_atlas.rs:36` 的 `#![allow(dead_code)]`（若走 T1 复用）。
   - **验证**：`asset.texture_probe` 实测有贴图资产采样生效，无贴图资产 `color_scale_error` 为 0（不被白底提亮 1.765×）；跑完所有 6 道代码闸门。
   - **回滚**：运行期环境变量关闭角色贴图采样开关，片元直退纯 `input.color`。

---

## 6. 量化验收标准与性能噪声基线测法

### 6.1 功能与正确性红线

1. **静态兼容零回归**：当前 `assets/soldier/soldier.glb`（`skins = 0, images = 0`）下，开关默认状态渲染结果与 `32ac4de + Task 1` 同机位像素逐像素一致（`MAX |ΔRGB| == 0`）。
2. **数学契约一致性**：测试构造带 `JOINTS_0` / `WEIGHTS_0`（含非归一权重）的 GLB，运行：
   - `skin::bind_pose_error < 1e-5` m；
   - GPU 公式复刻（`shader_reference_skin` + `normalized_weights`）与 CPU 参考 `anim::posed_positions` 最大顶点误差 `< 1e-4` m。
3. **验证层零违规**：`RV3D_VALIDATION=1 DISABLE_RTSS_LAYER=1 DISABLE_GAMEPP_LAYER=1` 跑通无头/真机长局及窗口缩放探针，**`VUID = 0`**，无悬空或二次销毁句柄。
4. **工程六闸门全绿**：`cargo build --release` 0 警告、`cargo test --release` 全绿、`cjk_cover_check.py` / `commit_guard.py` / `judge_audit.py`（+ `--self-test`）全过，直接依赖保持 10 个（`Cargo.toml` 不加 crate），新增 `反向验证` 测试全部通过 `inject_check.py`。

### 6.2 性能噪声基线与验收门槛

- **基线采样方式（控变量排除混合显示噪声）**：
  - 统一使用 `RV3D_AUTOSTART=1`、固定镜头（如 `RV3D_CAM='fly:-97,1.7,62:0,0'` 或满 NPC 视角），预热至少 3 秒跳过 shader/asset 首帧峰值，连续采集 **10 秒（≥ 600 帧）** `logs/perf_*.log`；
  - 每次对比**只改单一开关**（`RV3D_NO_GPU_SKIN=1` vs 默认开启），重复 **3 次** 取中位数与 IQR，**仅在笔记本 iGPU / 独显直连或同一固定功率档位**下比对 `frame_us`、`cull_us`、`mk_up_us`、`wait_fence_us` 与 `fps`（避开 AMD 610M 混合输出跨卡 `present_us` 抖动，记录时固定 `RV3D_PRESENT_MODE=immediate`）。
- **噪声基线门限**：先跑 3 次无改动对照组测出同机位 `frame_us` 均值与标准差 $\sigma$（通常在固定镜头无头下抖动 `< 2%`）。
- **上线红线**：
  1. 在 768 实例上线以内，开启 GPU 蒙皮相对同模型 `RV3D_NO_GPU_SKIN=1`（刚体 GLB）**每帧 CPU 准备时间增量 ≤ `0.40 ms`**（姿态桶模式下 ≤ `0.15 ms`），**GPU `frame_us` 退化不超过 `max(3%, 2σ)`**，不得触发额外全量 VB 重建停顿（禁止出现类似 `asset.pose_bake` 全城 `224 ms` 级尖峰）；
  2. 角色贴图采样开启后，`wait_fence_us` 中位数增量不超过基线噪声（`≤ 2%`），无任何帧掉出 60 fps 预算之外。
