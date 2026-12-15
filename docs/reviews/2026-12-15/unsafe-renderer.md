# Steel Front 渲染器 unsafe / Vulkan 生命周期与竞争态审查（task-1）

- **审查对象**：`D:\Rust\steel-front`，分支基线 lead 给定 `HEAD=8fee8a4`（本仓禁止 git，未自行核验 HEAD）。
- **范围**：`src/engine/renderer.rs`、`src/engine/renderer/*.rs`（23 个文件，其中生产代码 20 个、测试 4 个）、`src/engine/ray_tracer.rs`、`src/engine/gpu_caps.rs`。
- **方法**：只用 `read` / `grep` 工具读源码；只读运行 `python -X utf8 tools/audit_vk_resources.py`；未运行 cargo / git / 构建 / 测试，未修改 `src/`。
- **审查快照**：`drop.rs` 在本人在场期间被更新过（16:26、16:27 两次，加入 `wall_*` 释放，见 UR-05 备注）；本报告以 **16:27 的 `drop.rs`（543 行）** 与其余 2026-12-14 23:12 版本为准。行号以 `read` 工具输出为准。
- **审计脚本当前输出**：`vk:: handle fields scanned: 173 / no release call found: 0`（`wall_*` 已被补掉；`audit_vk_resources.py` 只扫顶层字段，扫不到 `Vec`/struct 里的句柄——见 UR-05）。

---

## 0. 结论摘要

**没有发现「默认路径下可确定触发的 Rust 内存 unsafe」**：本范围没有 `transmute`、没有 `MaybeUninit`/`zeroed`、没有跨 FFI 的裸指针逃逸（除 `bytemuck_bytes` / `vulkan_debug_callback` 两个隐式前提，见 UR-21/UR-20）。绝大多数 `unsafe` 是 ash 的 FFI 直调，前提显式（句柄非 null、已 `wait_idle`、命令缓冲单线程）。

**但发现 1 条 Critical（启动期越界 panic）与 5 条 High**，集中在：
1. **SSAO 与 MSAA 门控不同源**（文档配置 `RV3D_MSAA=1` → 启动 panic）；
2. **PT 道具 BLAS 的 `vertex_stride=32` 与实际 44B `Vertex` 不符**（静默错位，小场景 / 放宽 cap 时触发）；
3. **HUD 顶点缓冲是单份**，在 `render()` 等围栏**之前**被整块覆盖 → 在飞帧 GPU 读竞争（`descriptors.rs` 的注释还写着「按在飞帧槽位分开」）；
4. **Drop 清单再次漏项**：`depth_resolve_*` / `ssao_*` / `chunk_*` / `prop_lods` 没释放，`vkDestroyDevice` 时仍有存活子对象（VUID-vkDestroyDevice-device-05137）；
5. **`queue_submit` 失败走裸 `?`**，违反「acquire 成功之后不许早退」硬不变量；
6. **`set_props` 失败路径**：旧句柄已销毁/新 index buffer 未初始化，却留旧 `prop_index_count`；GPU 会用旧计数解随机索引。

另有 1 条**销毁顺序与仓库注释自相矛盾**（`shadow_dyn_framebuffer` 在 `shadow_render_pass` 之后销毁，UR-04）——按 Vulkan 通用对象生命周期“可任意顺序销毁、只要不再使用”的规则，**不一定是 VUID/UB**（VVL 的 `vkDestroyRenderPass` 有效用法未列 framebuffer 条件），故降为 Medium 并标 NEEDS-RUNTIME；但代码与 `drop.rs:240/260` 自己写下的“framebuffer 必须先于 render pass”相反，且同类 image view 先销毁曾实测段错误，仍建议顺手调换。

> 说明：用户要求发现 Critical 立即通知 lead；已在 16:40 左右用 `send_message` 发出 UR-01（SSAO/MSAA panic）与 UR-02（PT stride）两条摘要。

### Top-N 一览

| ID | 严重度 | 位置 | 类别 | 一句话 |
|---|---|---|---|---|
| UR-01 | **Critical** | `renderer/device.rs:872-873`、`pipelines.rs:498`、`ssao.rs:167-173` | 启动期 panic / 门控不同源 | `ssao_enabled` 不含 MSAA；`RV3D_MSAA=1` 且设备支持 depth resolve 时 `depth_resolve_views[i]` 越界 panic；Android 默认关 MSAA 同理 |
| UR-02 | **High** | `renderer/pt_assets.rs:465`、`pt_render.rs:758` | buffer/shader 假设不符 | PT 道具 BLAS `vertex_stride=32`，实际 `prop_vertex_buffer` 是 44B `Vertex` → PT 道具几何静默错位 |
| UR-03 | **High** | `renderer/descriptors.rs:383-421`、`pipelines.rs:1177-1188`、`app_render.rs:1231`、`frame.rs:426-432` | 在飞帧 host/device 数据竞争 | HUD 顶点缓冲单份，CPU 在 `wait_for_fences` 之前覆写；注释误称按帧分槽 |
| UR-04 | Medium（NEEDS-RUNTIME） | `renderer/drop.rs:253`、`drop.rs:295-307` | 销毁顺序 / 代码-注释矛盾 | `shadow_dyn_framebuffer` 在 `shadow_render_pass` 销毁之后才销毁，与 `drop.rs:240/260` 自己写的「framebuffer 先于 render pass」相反；按通用对象生命周期规则不一定是 VUID，但建议调换 |
| UR-05 | **High** | `renderer/drop.rs:527`（缺项见正文） | 资源生命周期 / VUID | Drop 漏 `depth_resolve_*`、`ssao_*`、`chunk_*`、`prop_lods`；设备支持 depth resolve 时的默认桌面（SSAO 开+MSAA4）每局正常退出都漏 |
| UR-06 | **High** | `renderer/frame.rs:947-952` | 同步 / 早退 | `queue_submit` 失败裸 `?` 返回，acquire 后的信号量/围栏留在非法状态 |
| UR-07 | **High** | `renderer/parts.rs:1051-1081,1125-1161` | 失败路径状态机 | `set_props` map/remap 失败返回时旧计数配新未初始化 index buffer → GPU 越界抓取风险 |
| UR-08 | Medium | `renderer/geometry.rs:733-769`、`frame.rs:670-672` | 在飞帧 host/device 数据竞争 | 地形 morph 写单份 terrain VB，另一在飞槽可能仍在读 |
| UR-09 | Medium | `renderer/pt_render.rs:127-137,630-655` | 在飞帧 host/device 数据竞争 | PT 非 props 重建先 `pt_fill_geom` 写 `mat_buf`，之后才 `device_wait_idle` |
| UR-10 | Medium | `renderer/record.rs:1325-1329,1444-1454,1624-1629`、`pipelines.rs:1218-1219` | headless 布局假设 | headless 的交换链图不是 swapchain，却按 `PRESENT_SRC_KHR`/`hud_render_pass.finalLayout` 走 overlay/PT 路径 |
| UR-11 | Medium | `renderer/pt_render.rs:431,746-748`、`pt_assets.rs:355,458` | buffer 容量假设 | `record_pt_build` 用未截断的 `box_count*12` 作 primitive_count；`run_pt_view/bench` 传入 `boxes.len()`，>2048 时 BLAS 越界写 |
| UR-12 | Medium | `renderer/pt_assets.rs:28-62,379-409,491-553`、`pt_render.rs:150-530,637-653` | 错误路径资源泄漏 | PT 初始化/一次性路径大量 `?` 早退，离开时局部 shader module/图像/AS/buffer/cb 不释放；`build_pt_as` 失败在反复重建时持续泄漏 |
| UR-13 | Medium（潜在） | `renderer/textures.rs:146,200-204,545-550` | 越界写隐式前提 | `pixels.len()` 直接拷进 `w*h*4` 映射内存，无长度等式检查；当前调用点恰好相等 |
| UR-14 | Medium | `renderer/frame.rs:100-140,162-174,228-328` | 错误路径泄漏 | 截图资源初始化 zip 清漏；读回一次性 command buffer 在 begin/end/reset/submit 失败时泄漏 |
| UR-15 | Medium | `renderer/parts.rs:714-724,747-755,823-831,873-876` | 资源生命周期 / 陈旧几何 | chunk/prop_lods 在 clear/失败路径丢句柄不销毁；chunk merge 为空时旧 bins/counts 保留 → 新地图画旧 chunk；vb 成功 ib 失败泄漏 vb |
| UR-16 | Medium（潜在） | `gpu_layout.rs:180,219,275-277`、`instances.rs:547-555`、`record.rs:951-960` | 槽位碰撞不变量只在上层 | `CHUNK_INSTANCE_INDEX` 借 marker 最后一格；marker 满 8192 时被 `upload_markers` 覆写；渲染器无断言，仅靠 `app_render.rs:487` 的 `no_markers` |
| UR-17 | Comment-only（**非 bug**） | `renderer/drop.rs:29-30`、`device.rs:38-43,593` | 规范核对 | `destroy_command_pool` 无 null 守卫，但 `vkDestroyCommandPool` 允许 `VK_NULL_HANDLE`（VUID 原文「If commandPool is not VK_NULL_HANDLE…」）→ 不违规，仅建议风格统一 |
| UR-18 | Medium | `renderer/pipelines.rs:581-582,725/754/777/810` 等、`shadow.rs:365-366,443/464`、`ssao.rs:223-296` | 错误路径泄漏 | `init_*_pipeline` 在创建 pipeline 之前 `?` 早退会漏 shader module；sky/rain 失败被 `device.rs:60-65` 吞掉 → 泄漏常驻 |
| UR-19 | Medium（内容键） | `renderer/pt_render.rs:66-74`、`parts.rs:975-984,1204-1207` | PT 缓存键不足 | `pt_prop_key` 只含 VB/attr 句柄+index count，不含内容/vertex count；不扩容地图切换若句柄被驱动复用，BLAS 不重建 → 旧几何 |
| UR-20 | Comment-only | `renderer.rs:1292-1331` | FFI 回调 / SAFETY | 回调缺 SAFETY；`CStr::from_ptr(p_message)` 信任驱动；`extern "system"` 内 panic 会 abort（不会跨 FFI unwind）但无 `catch_unwind` |
| UR-21 | Medium（潜在） | `renderer/helpers.rs:788-792` | safe API 内含隐式 unsafe | `bytemuck_bytes<T: Sized>` 是 safe fn，却对任意 `T` 取 `size_of::<T>()` 字节；带 padding 的类型会读未初始化填充（UB）；当前调用点均为无 padding 数组/`SkyPush` |
| UR-22 | Comment-only | 多处 | 注释/规范 | 过时注释与事实不符：`renderer.rs:43` 断言消息写 32B、`parts.rs:1247` 写 stride=32、`pt_render.rs:428-430` 写 AS 按 `boxes.len()` 建、`drop.rs:211-216` 空 unmap 循环等 |
| UR-23 | Comment-only / NEEDS-RUNTIME | `frame.rs:320-326`、`frame.rs:995-1027` | 已知取舍 / 不确定性 | 截图超时后故意不释放 pending cmd/fence（代码已注明）；present 失败除 OUT_OF_DATE 外的处理路径未进重建（可能留 signaled `render_finished`） |

**无 Critical 之外的默认路径 Rust UB**；上表 High 里只有 UR-01 是默认配置即可触发的确定性崩溃（`RV3D_MSAA=1` 或 Android 默认 MSAA 关 + 设备支持 MIN resolve）。若必须只报一条给用户，报 **UR-01**。

---

## 1. Findings

### UR-01【Critical】SSAO 启用条件未包含 MSAA；MSAA=TYPE_1 时 `init_ssao` 越界 panic

- **位置**：
  - `src/engine/renderer/device.rs:872-873`（`ssao_enabled` 定义）
  - `src/engine/renderer/pipelines.rs:498`（`depth_resolve_*` 只在 `use_depth_resolve` 时创建）
  - `src/engine/renderer/ssao.rs:13-20, 167-173`（`init_ssao` 只判 `ssao_enabled`，然后索引 `depth_resolve_views[i]`）
  - `src/engine/renderer.rs:644`（字段注释明确 `RV3D_MSAA=1/2/4/8，0 或 1 = 关`）
  - `src/engine/renderer/ssao.rs:13-16` + `helpers.rs:109-122`（`ssao_active()` 同样只看 `ssao_enabled`）
- **类别**：启动期 panic / 状态门控不同源（Vulkan 资源存在性与使用判据不一致）
- **证据**：
```rust
// device.rs:869-873
// SSAO **默认开** ... 设备不支持 depth resolve / MSAA 关闭时 use 条件自然为 false。
ssao_enabled: depth_resolve_available
    && crate::syscfg::cfg("RV3D_SSAO").as_deref() != Some("0"),

// pipelines.rs:498（init_depth_resources）
if use_depth_resolve(self.depth_resolve_available, self.msaa_samples) {
    for _ in 0..self.swapchain_images.len() { ... self.depth_resolve_views.push(view); }
}

// ssao.rs:20 / 167-173
if !self.ssao_enabled { return Ok(()); }
...
for (i, &set) in sets.iter().enumerate() {
    let scene = vk::DescriptorImageInfo::default()
        .image_view(self.scene_image_views[i])
        ...
    let depth = vk::DescriptorImageInfo::default()
        .image_view(self.depth_resolve_views[i])
```
- **为什么是问题**：`use_depth_resolve` 要求 `msaa != TYPE_1`（`helpers.rs:117-122`），而 `ssao_enabled` 没有这个条件。本机 RTX 5060 支持 `supportedDepthResolveModes`（`depth_resolve_available=true`）；用户按字段文档设 `RV3D_MSAA=1`（或 `0`，解析为 `TYPE_1`）且 `RV3D_SSAO` 未设时：`ssao_enabled=true`、`init_depth_resources` 不创建 `depth_resolve_*`、`init_ssao` 进入循环 → `self.depth_resolve_views[0]` **越界 panic**（`ssao.rs:172`）。Android 默认 `RV3D_MSAA` 关（`device.rs:564-577`）且 SSAO 默认开；若该 Adreno 报 `MIN` resolve，同样启动即崩。`device.rs:870` 的注释「MSAA 关闭时 use 条件自然为 false」与代码相反。即使只修 `init_ssao`，`render()` 里 `ssao_active()` 仍会为 true，`record_command_buffer` 会索引空的 `depth_resolve_images`/`ssao_images`（`record.rs:1162-1163, 1184-1187`）。
- **建议修法**：把 MSAA 条件收敛进唯一真源 `ssao_enabled`（或 `ssao_should_run`）：`ssao_enabled = depth_resolve_available && msaa != TYPE_1 && RV3D_SSAO != "0"`；或者在 `init_ssao`/`ssao_active` 两处都加 `use_depth_resolve(...)` 判据（推荐前者，避免两处再次分叉）。补单测：`msaa=TYPE_1` ⇒ `ssao_should_run` 必 false；源码扫描确保 `init_ssao` 的 `depth_resolve_views` 长度 == `ssao_image_views` 长度（可 `debug_assert_eq!`）。
- **验证**：`RV3D_MSAA=1 RV3D_VALIDATION=1` 启动（本机支持 depth resolve）应不再 panic；Android 默认路径/或伪造 `depth_resolve_available=true` 的单测。**置信度：静态确定（代码路径核对；未运行）。**

---

### UR-02【High】PT 道具 BLAS 的 `vertex_stride=32` 与实际 44B `Vertex` 不一致

- **位置**：
  - `src/engine/renderer/pt_assets.rs:462-468`（`build_pt_as` 的 prop 几何）
  - `src/engine/renderer/pt_render.rs:755-761`（`record_pt_build` 的 prop 几何）
  - `src/engine/renderer/gpu_layout.rs:64-73` + `renderer.rs:41-44`（`Vertex` = 44B，编译期断言）
  - `src/engine/renderer/parts.rs:1099-1120`（`set_props` 按 44B `Vertex` 写入 `prop_vertex_buffer`）
  - `src/engine/renderer/pt_assets.rs:432-440, 777-793`（`prop_tris` 准入）
- **类别**：buffer 元素步长与加速结构/着色器假设不符（静默错位；非崩溃）
- **证据**：
```rust
// pt_assets.rs:462-468（pt_render.rs:755-761 同）
let mut ptri = vk::AccelerationStructureGeometryTrianglesDataKHR::default();
ptri.vertex_format = vk::Format::R32G32B32_SFLOAT;
ptri.vertex_data = vk::DeviceOrHostAddressConstKHR { device_address: pvaddr };
ptri.vertex_stride = 32;                 // ← prop_vertex_buffer 实际是 Vertex(44B)
ptri.max_vertex = self.prop_vertex_count.saturating_sub(1);

// gpu_layout.rs:64-73 / renderer.rs:41-44
pub(crate) struct Vertex { pos:[f32;3], color:[f32;3], uv:[f32;2], normal:[f32;3] } // 44B
const _: () = assert!(std::mem::size_of::<Vertex>() == 44, ...);

// parts.rs:1111-1120
*vptr.add(i) = Vertex { pos:[v[0],v[1],v[2]], color:[v[8],v[9],v[10]], uv:[v[6],v[7]], normal:[v[3],v[4],v[5]] };
```
- **为什么是问题**：BLAS 三角形几何按 `vertex_stride=32` 逐顶点取 `R32G32B32_SFLOAT`，而 `prop_vertex_buffer` 是 `Vertex` 的 44B 数组（pos 在 0..12、color 12..24、uv 24..32、normal 32..44）。第 0 个顶点位置正确，第 1 个起读到的就是上一个 `Vertex` 的 normal/color/uv 字节 ⇒ 道具三角全部错位。`max_vertex = prop_vertex_count-1` 且 32·(n−1)+12 < 44·capacity，所以 **不越界、不崩、不报 VUID**，只静默画错——正是本仓最防的一类。当前默认大城道具约 167 万三角，被 `PT_MAX_PROP_TRIS=400_000` 拦下（`prop_tris=0`）所以默认场景暂时不触发；**小地图 / 自定义工程 / `RV3D_PT_MAX_PROP_TRIS` 放大到 ≥ 当前三角数时触发**。
- **建议修法**：两处改 `std::mem::size_of::<Vertex>() as u32`（44），并加编译期/单测断言「PT prop stride == `size_of::<Vertex>()`」；把 stride 抽成常量，避免两份复制。`vertex_format` 的 `R32G32B32_SFLOAT` 与 `pos@0` 仍成立。
- **验证**：小场景（<400k 三角）开 `RV3D_PT_LIVE=1` 对比 PT 与光栅道具轮廓/位置；或写纯函数判据把 PT prop stride 与 `size_of::<Vertex>()` 绑死。**置信度：静态确定；视觉证据 NEEDS-RUNTIME。**

---

### UR-03【High】HUD 顶点缓冲只有一份，CPU 在等围栏之前覆写 → 在飞帧 GPU 读竞争

- **位置**：
  - `src/engine/renderer/descriptors.rs:383-421`（注释 + 直接写 `hud_mapped`）
  - `src/engine/renderer/pipelines.rs:1177-1188`（单份 `hud_vertex_buffer` / `hud_mapped`）
  - `src/engine/renderer.rs:950-953`（字段没有 per-frame 数组）
  - `src/app_render.rs:1231`（prep 阶段调用 `set_hud_quads`）
  - `src/engine/renderer/frame.rs:426-432`（`render()` 开头只等 `current_frame` 的围栏）
  - `src/engine/renderer/record.rs:1127-1151, 1506-1524, 1662-1665`（每帧绑定同一 buffer/offset 0）
- **类别**：host 写 / device 读数据竞争（在飞帧间）
- **证据**：
```rust
// descriptors.rs:383-388（注释与事实相反）
// 而 HUD 顶点缓冲本来就是**映射内存**、且按在飞帧槽位分开 ⇒ 直接写既省分配也省那次拷贝。
let dst = self.hud_mapped as *mut HudVertex;

// pipelines.rs:1177-1188
let hud_size = (self.hud_capacity_quads as usize * 6 * std::mem::size_of::<HudVertex>()) as u64;
let (buffer, memory) = self.create_host_buffer(...);
self.hud_mapped = unsafe { self.device.map_memory(memory, 0, hud_size, ...)? };

// app_render.rs:1231  →  frame.rs:426-432
renderer.set_hud_quads(&quads);          // 先写单份 HUD 映射缓冲
...
let fence = self.in_flight_fences[self.current_frame];   // 之后才等（只等当前槽）
self.device.wait_for_fences(&[fence], true, FENCE_WAIT_TIMEOUT_NS)
```
- **为什么是问题**：GPU 有 2 个在飞帧槽（`max_frames_in_flight=2`）。`set_hud_quads` 只写 `hud_mapped` 这一块内存，而 `render()` 等到 `current_frame` 的围栏时，**另一槽位上一帧的 HUD pass 完全可能仍在执行**（`render()` 返回只代表 present 已提交，不代表 GPU 已完成）。此时 CPU 已把下一帧 HUD 顶点写进同一缓冲：轻则 HUD 数字/文字撕裂、错帧（`hud_vertex_count` 虽是录制时值，但缓冲内容已被改），重则是未同步的 host-write/device-read（Vulkan 定义的数据竞争）。枪模/道具/投影 UBO 都专门修过同类问题（AGENTS 铁律 B：上传缓冲先建新再拆旧），HUD 是唯一漏掉的。`descriptors.rs:387` 的注释「按在飞帧槽位分开」是错误的，容易让人误以为已安全。
- **建议修法**（按成本从低到高）：
  1. **推荐**：把 HUD 顶点缓冲做成 `max_frames_in_flight` 份（像 `instance_buffers`/`uniform_buffers`），`set_hud_quads` 写 `[current_frame]`，`record` 绑 `[current_frame]` 的 buffer；或
  2. 把 `set_hud_quads` 的映射写入挪进 `render()` 的 `wait_for_fences` 之后（保留 `quads` 到那时），或
  3. 最省事但最贵：写 HUD 前 `wait_idle_checked()`。
- **验证**：静态判据（HUD 缓冲长度/字段含 `max_frames_in_flight`；或 `set_hud_quads` 在 fence wait 之后）；运行期在 160fps 下快速转视角/开火读 HUD 数字，观察是否偶发旧值；开验证层时可配合同步验证（host write sync 验证覆盖有限，建议仍以结构判据为主）。**置信度：静态确定（数据竞争路径明确；视觉表现 NEEDS-RUNTIME）。**

---

### UR-04【Medium / NEEDS-RUNTIME】Drop 顺序与仓库自己写下的不变量相反：`shadow_dyn_framebuffer` 在 `shadow_render_pass` 之后销毁

- **位置**：`src/engine/renderer/drop.rs:240-255`（静态 framebuffer → 管线 → 管线布局 → `shadow_render_pass` 销毁）、`drop.rs:295-307`（动态 framebuffer 销毁）
- **类别**：destroy 顺序 / 代码-注释矛盾（**不一定是 VUID**，见下）
- **证据**：
```rust
// drop.rs:240-255
if self.shadow_framebuffer != vk::Framebuffer::null() {
    self.device.destroy_framebuffer(self.shadow_framebuffer, None);
}
...
if self.shadow_render_pass != vk::RenderPass::null() {
    self.device.destroy_render_pass(self.shadow_render_pass, None);
}
...
// drop.rs:295-298（在 render pass 销毁之后！）
if self.shadow_dyn_framebuffer != vk::Framebuffer::null() {
    self.device.destroy_framebuffer(self.shadow_dyn_framebuffer, None);
}
```
- **为什么是问题**：`shadow_dyn_framebuffer` 与 `shadow_framebuffer` 都是 `init_shadow_resources` 用 `shadow_render_pass` 创建的（`shadow.rs:260-261`）。`drop.rs:240` 与 `drop.rs:260` 两处注释明确写着「framebuffer 先于 render pass」「render pass 必须在它对应的 framebuffer 之后销毁」；动态阴影图那段在 55 行之后才销毁，**代码与自己的注释矛盾**，也在阅读维护上继续复制“手抄清单分叉”的问题。
- **关于严重度的更正（避免误报）**：按 Vulkan 3.3.1 Object Lifetime 的通用规则：「objects can be destroyed or freed in any order … as long as any object that depends on the object being destroyed is not used after the destruction」；`vkDestroyRenderPass` 的有效用法只列了 `00873`（提交命令已完成）/`00874`/`00875`，并没有“framebuffer 必须先销毁”的 VUID。因此**仅凭此顺序不构成可证明的 VUID/UB**（VVL 大概率不报；部分驱动可能仍依赖自己的清理假设）。但同仓库 `drop.rs:42-43` 记载过 image view 先于 framebuffer 销毁“实测退出时段错误”，说明这类顺序在该驱动/该版本上确有实践风险；修法零成本，建议调换。标 **NEEDS-RUNTIME**（是否驱动报错/是否 VVL 报未知）。
- **建议修法**：把 `shadow_dyn_framebuffer` 的销毁移到 `drop.rs:241-243` 附近（紧邻 `shadow_framebuffer`，在 `shadow_render_pass` 之前）；理想是把两个 shadow framebuffer 合并成一个 `for` 循环销毁。图片 `shadow_dyn_image_view/image/memory` 可留在后面（不依赖 render pass）。
- **验证**：`RV3D_VALIDATION=1` 正常退出（不是 taskkill）看 VVL/驱动是否报错；或静态测试断言 `drop.rs` 里 `shadow_dyn_framebuffer` 的 destroy 在 `shadow_render_pass` 的 destroy 之前（与代码注释一致）。**置信度：矛盾本身静态确定；VUID/UB 结论 NEEDS-RUNTIME，报告中不作 VUID 断言。**

---

### UR-05【High】Drop 清单再次不完整：`depth_resolve_*` / `ssao_*` / `chunk_*` / `prop_lods` 未释放，`vkDestroyDevice` 时仍有存活子对象

- **位置**：
  - `src/engine/renderer/drop.rs:527`（`destroy_device`）
  - `drop.rs:314-362`（只补了 `depth_images`/`msaa_*`/`scene_*`；没有 `depth_resolve_*`、`ssao_*`）
  - 字段：`renderer.rs:1133-1148`（`depth_resolve_*`、`ssao_*`）、`renderer.rs:1044-1053`（`prop_lods`、`chunk_*`）
  - 证明它们确实需要销毁：`swapchain.rs:716-717`（`destroy_swapchain` 调 `destroy_ssao_swapchain_dependent`）、`swapchain.rs:761-777`（destroy `depth_resolve_*`）、`parts.rs:756-769`/`833-840`（替换时销毁 chunk/prop_lods）
- **类别**：资源生命周期 / destroy 前无效使用（`VUID-vkDestroyDevice-device-05137` 一类：设备子对象必须先销毁）
- **证据**：
```rust
// drop.rs:527
self.device.destroy_device(None);   // ← 此时 ssao/depth_resolve/chunk/prop_lods 仍存活

// 只在 destroy_swapchain 里出现的清理（drop 没调用它）：
// swapchain.rs:716-717
let _ = self.destroy_ssao_swapchain_dependent();
// swapchain.rs:761-777
for &view in &self.depth_resolve_views { destroy_image_view ... }
for (&image,&memory) in depth_resolve_images.zip(...) { destroy_image; free_memory }
// 以及 drop.rs 从头到尾没有 ssao_* / chunk_* / prop_lods 的 destroy
```
- **为什么是问题**：
  - 默认桌面配置（当设备支持 depth resolve；本机 RTX 5060 的 SSAO 实测路径即如此）：`depth_resolve_available` 为真、MSAA=4（`device.rs:564-577`）、SSAO 默认开（`device.rs:869-873`）⇒ 每局正常退出都会留下 `depth_resolve_images/views/memory` + `ssao_render_pass/pipeline/pipeline_layout/set_layout/pool/sets/images/views/framebuffers`；这些在 `destroy_swapchain` 的 resize 路径会清，但 **Drop 从不调用 `destroy_swapchain`**（手抄清单又分叉）。
  - `chunk_*` 与 `prop_lods` 在启用整城 chunk / 道具 LOD 时同样留下 buffer+memory。
  - 在 `vkDestroyDevice` 前仍有存活子对象：Vulkan 规范要求销毁 device 前销毁其子对象（VVL 会在 `vkDestroyDevice` 报 OBJ ERROR / VUID）；本仓 `RV3D_VALIDATION=1` 若在正常退出路径检查会命中。即使只把它当“进程退出会回收”，注释 `drop.rs:334-335` 的「影响面小」也只对显存回收成立，对 Vulkan 有效用法不成立。
  - 备注：`wall_image/wall_image_view/wall_memory` 的遗漏已由 `tools/audit_vk_resources.py` 抓到，且**审查期间已补进 `drop.rs:486-524`**（现 audit 0）；但该脚本只扫顶层 `vk::` 字段，扫不到 `Vec`/struct 里的句柄，所以本次手工补出的四组是同一形态的再次分叉。
- **建议修法**：
  1. 抽出唯一的 `destroy_swapchain_dependent()`（或直接调用 `destroy_swapchain()` 并删掉 drop 里手抄的 5 段重复代码），Drop 调它；`try_recreate_swapchain` 也用它；这样 `ssao_*`/`depth_resolve_*`/`msaa_*`/`scene_*` 不再分叉。
  2. 在 Drop 的通用句柄清理区补 `chunk_vertex_buffer/index_buffer(+memory)` 与 `prop_lods` 的每项 `vertex/index buffer + memory`，并置 null。
  3. 反向验证：`RV3D_VALIDATION=1` + 正常退出（`RV3D_EXIT_AFTER` 走优雅退出，不要 taskkill）应无泄漏/VUID；加一条静态/运行判据（如 `tools/audit_vk_resources.py` 扩展到 `Vec`/struct，或 VVL 退出检查脚本）。
- **验证**：开验证层优雅退出；或写一个测试枚举 `Renderer` 字段（`drop.rs` 覆盖检查）。**置信度：静态确定；VVL 具体 VUID 编号 NEEDS-RUNTIME。**

---

### UR-06【High】`render()` 中 `queue_submit` 失败裸 `?`，违反「acquire 成功之后任何早退点必须 `abort_after_acquire`/`gpu_stalled`」

- **位置**：`src/engine/renderer/frame.rs:947-952`；不变量定义见 `helpers.rs:300-363`；现有判据 `tests_geom.rs:1970-1984` 只数 `abort_after_acquire(` 出现次数（≥2）。
- **类别**：同步状态机 / 早退
- **证据**：
```rust
// frame.rs:947-952
let t0 = Instant::now();
unsafe {
    self.device
        .queue_submit(self.graphics_queue, &[submit_info], fence)
        .map_err(|e| format!("提交队列失败: {}", e))?;   // ← 裸 ?，发生在 acquire + reset_fences 之后
}
```
- **为什么是问题**：走到这里已经发生：① `acquire_next_image` 成功 ⇒ `image_available_semaphores[current_frame]` 已 signal；② `reset_fences` 成功 ⇒ 本槽围栏已 unsignaled。裸 `?` 直接返回：
  - `current_frame` 末尾自增被跳过 ⇒ 下一帧仍用同一槽位，在 `wait_for_fences(5s)` 上死等；连续 3 次才 `gpu_stalled`（与 `helpers.rs:335-349` 描述完全一致，那正是 `abort_after_acquire` 要防的 15 秒卡死）；
  - 被 signal 的 `image_available` 是**不随交换链重建**的渲染器生命周期信号量；下一帧 acquire 复用它 ⇒ 非 unsignaled 的二元信号量传入 `vkAcquireNextImageKHR`（`VUID-vkAcquireNextImageKHR-semaphore-01286` 一类）。
  现有 `abort_after_acquire` 只覆盖了「录制失败」（`frame.rs:894-905`）与「render_finished 缺失」（`frame.rs:921-934`）；`reset_fences` 失败走了手写 `gpu_stalled`（`frame.rs:541-550`）；唯独 `queue_submit` 失败漏了。`tests_geom.rs` 的 `matches("abort_after_acquire(").count() >= 2` 不能抓到这种“新增早退点”。
- **建议修法**：把 `queue_submit` 失败按 `reset_fences` 失败同款处理：`Err(e) => { self.gpu_stalled = true; log::error!(...); return Err(...); }`；或封装「acquire 成功之后只允许通过一个 `abort_after_acquire` 出口返回」的 guard/RAII（让漏写编译不过/测试可枚举）。补充单测：源码扫描 `acquire_next_image` 成功之后到 `current_frame` 自增之间的所有 `?`/`return`。
- **验证**：单元测试（纯函数/源码扫描）；构造 `queue_submit` 失败（mock/注入）较难，可用阶段检查；VUID 需运行时验证。**置信度：静态确定（路径与不变量文档明确）。**

---

### UR-07【High】`set_props` 失败路径：旧句柄已销毁/新 index buffer 未初始化，却保留旧计数

- **位置**：`src/engine/renderer/parts.rs:1051-1081`（销毁旧 VB/IB 并换上新句柄）、`1125-1138`（顶点 unmap→remap 失败直接 `return`）、`1139-1158`（index map 失败直接 `return`）、`1160-1161`（计数直到最后才更新）；消费处 `record.rs:668-669`（`has_props` 只看计数/桶）
- **类别**：失败路径状态机 / GPU 越界风险
- **证据**：
```rust
// parts.rs:1051-1081（growth 成功分支）
unsafe {
    // 先 unmap/销毁旧 prop_vertex_buffer / prop_index_buffer ...
}
self.prop_vertex_buffer = vb; ... self.prop_index_buffer = ib; ... self.prop_mapped = new_mapped;
...
// parts.rs:1125-1135
unsafe {
    self.device.unmap_memory(self.prop_vertex_memory);
    match self.device.map_memory(self.prop_vertex_memory, 0, v_bytes, ...) {
        Ok(p) => self.prop_mapped = p,
        Err(e) => { log::error!("...跳过道具绘制"); self.prop_mapped = null_mut(); return; } // 计数仍为旧值
    }
}
// parts.rs:1139-1158：index map 失败同样 return；此时 new index buffer 从未写过任何索引
// parts.rs:1160-1161 才写 prop_vertex_count / prop_index_count
```
- **为什么是问题**：
  - 走到 1125 时旧 VB/IB 已被销毁，`prop_index_buffer` 已是**未初始化的新缓冲**；`prop_index_count` / `prop_bins` / `prop_vertex_count` 仍是旧值。`record.rs:668` 的 `has_props` 只查计数和 bins，于是下一帧照常 `cmd_bind_index_buffer(prop_index_buffer)` + `cmd_draw_indexed(prop_index_count, ...)`；若新缓冲容量比旧计数小（`plan_prop_buffer_capacity` 在 `mapped_ok=false` 且 `need<=old_cap` 时可能**缩小**容量，`helpers.rs:559-575`），或索引内容是未初始化垃圾，GPU 就会用随机索引抓取顶点 → 越界 vertex fetch / device lost。
  - 即使 `prop_mapped` 被置空（下一帧 `set_props` 因 `mapped_ok=false` 触发重建），在**当前帧的后续绘制**里 `has_props` 仍为真，错误已经发生。
  - 违反 AGENTS 铁律 B「上传缓冲先建新、失败路径必须原样保留旧句柄」：失败路径把旧句柄销毁了，且没有把绘制计数清零。
- **建议修法**：
  - 最小修法：在两个 `return` 前把 `prop_vertex_count = 0; prop_index_count = 0; prop_bins.clear();`（即退回“不画道具”安全态），并在日志里说明。
  - 更稳：把 mmap/remap/写入/索引拷贝全部放在销毁旧句柄**之前**（新 VB 先 map/写；新 IB 先 map/写；全部成功后 `wait_idle` 已完成再销毁旧）；失败时只销毁新句柄并保留旧三件套。
  - 给 `has_props` 增加 `prop_mapped`/容量一致性判据（但这只是兜底，根因仍是失败路径状态）。
- **验证**：注入 `map_memory` 失败（测试钩子）或单测把失败路径抽成纯函数；VVL 无法稳定抓到未初始化索引。**置信度：静态确定；GPU 越界后果为推断（路径明确）。**

---

### UR-08【Medium】地形 morph 写单份 terrain vertex buffer，与另一在飞槽位 GPU 读竞争

- **位置**：`src/engine/renderer/renderer.rs:524-538`（`TerrainLodMesh` 单份 VB）；`geometry.rs:733-769`（`update_terrain_lod_morph` 直接写 `mesh.vertex_mapped`）；`frame.rs:426-432`（只等当前槽围栏）、`frame.rs:670-672`（morph 调用）、`frame.rs:560-580`（mesh 路径绘制数量为 `instances.len()`，地形 LOD 按距离选级）
- **类别**：在飞帧 host/device 数据竞争（分段写/撕裂）
- **证据**：
```rust
// geometry.rs:751-768
let mapped = crate::engine::cpu::SendPtr(mesh.vertex_mapped as *mut u8);
pool.par_for_each_mut(&mut mesh.verts, move |_seg, start, slice| {
    for (k, v) in slice.iter_mut().enumerate() {
        let y = ys[start + k];
        v.pos[1] = y;
        // SAFETY: mapped 指向 HOST_VISIBLE 顶点缓冲（常驻映射，本帧未写入该区段）；
        // 各段只写 [ (start+k)*stride+4, +4 ) 的 y 分量，互不相交。
        unsafe { std::ptr::copy_nonoverlapping(&y as *const f32 as *const u8,
                  mapped.get().add((start + k) * stride + 4), 4); }
    }
});
```
- **为什么是问题**：地形 LOD 的 vertex buffer 是**单份**（不是 per-frame slot），`update_terrain_lod_morph` 在 `render()` 里只等到 `in_flight_fences[current_frame]` 就写它。此时另一槽位（上一帧）可能仍在用同一 terrain buffer 绘制（`max_frames_in_flight=2`）。morph 只在 `0 < blend < 1` 的过渡带执行（相机距中心约 70–110m 或 200–260m），但一旦进入该带并移动，就会在“上一帧正在读地形”的同时改 y 分量——Vulkan 的 host-write/device-read 数据竞争；观感上是地形裂缝/跳变/闪烁（只发生在过渡带）。SAFETY 注释只论证了 **CPU 分段互不相交**，没有论证 **GPU 在飞**，是典型的「注释覆盖了一半前提」。与 HUD 同类；枪模/道具都已有 `wait_idle`/per-slot，只有地形与 HUD 没有。
- **建议修法**：给每个 terrain LOD 做 `max_frames_in_flight` 份 VB（morph 写当前槽、draw 读当前槽），或 morph 前 `wait_for_fences(all)`/`device_wait_idle`（只在过渡带，代价可接受但会掉帧），或改为每帧把 y 上传到独立的小 buffer/shader 里做 morph。至少把 `geometry.rs:759` 的 SAFETY 改为准确描述并补 GPU 同步。
- **验证**：无头长跑穿过 LOD 过渡带（`RV3D_CAM` 从中心推到 120m）截图序列看地形是否裂缝；或加源码判据（morph 写路径必须在 wait 之后/写 per-slot 缓冲）。**置信度：静态确定（竞争条件明确）；视觉表现 NEEDS-RUNTIME。**

---

### UR-09【Medium】PT 非 props 场景重建：先 `pt_fill_geom` 写 `mat_buf`，之后才 `device_wait_idle`

- **位置**：`src/engine/renderer/pt_render.rs:127-137`（非 props 分支：take assets → `pt_scene_rebuild`）、`pt_assets.rs:613-626`（`pt_fill_geom` 写 `mat_buf`）、`pt_render.rs:630-655`（`pt_scene_rebuild`：637 fill → 638-648 submit → 651 wait_idle）、对比 `pt_render.rs:89-91`（props 分支先 `wait_idle_checked`）；调用点 `app_render.rs:1751-1756`（早于 `renderer.render()`）
- **类别**：在飞帧 host/device 数据竞争（host 写映射内存 vs 上一帧 PT compute 读）
- **证据**：
```rust
// pt_render.rs:89-91（props_changed 分支：先等）
unsafe { self.wait_idle_checked(); }
...
// pt_render.rs:127-131（非 props 分支：没等）
let assets = match self.pt_resident.take() { Some(a) => a, None => return Ok(()) };
let res = self.pt_scene_rebuild(&assets, &boxes, &albedos, n);

// pt_assets.rs:637-651
self.pt_fill_geom(assets, boxes, albedos)?;      // 写 verts/idx/mat（HOST_VISIBLE 映射）
let cb = allocate_command_buffers(...)?;
...
self.device.queue_submit(..., &[submit], Fence::null())?;
self.device.device_wait_idle().map_err(...)?;    // ← 太晚：host 写已发生在上一帧仍可能读 mat_buf 时
```
- **为什么是问题**：`mat_buf` 被 PT compute shader 每命中读取（binding 2）。`app_render` 在 `render()` 之前调用 `pt_set_scene_markers`；上一帧的 PT dispatch 可能尚未完成（当前帧要等到 `render()` 开头才 `wait_for_fences`）。非 props 分支在 `wait_idle` 之前就 `pt_fill_geom` 写 `mat_buf`/`verts_buf`/`idx_buf`：`mat_buf` 是 shader 每帧读的，直接踩 host-write/device-read；`verts/idx` 虽不被 shader 直接读，但也可能被上一帧的 AS build（若重建）读。`pt_scene_rebuild` 里 `wait_idle` 放在 submit 之后，只能保证当前 build 等前帧完成（同队列顺序本来就会），**不能保护 host 写**；注释 `pt_render.rs:649-651` 写的「上一帧仍读同一批…」正好承认了危险，但处置位置错了一拍。props 分支专门加了 `wait_idle_checked`，非 props 分支漏掉——同一件事两份实现再次分叉。
- **建议修法**：在 `pt_scene_rebuild` 开头（`pt_fill_geom` 之前）`self.wait_idle_checked()`（或至少等到上一帧围栏）；若担心每帧重建开销，只在 `sig` 变化（本就低频）时等，仍可接受。不要在 `pt_fill_geom` 之后再等。
- **验证**：PT 场景变换（移动导致 `sig` 变）时开同步验证/观察 PT 亮斑撕裂；或静态判据：`pt_fill_geom` 调用前必须存在 `wait_idle`/fence wait。**置信度：静态确定（路径明确）；视觉表现 NEEDS-RUNTIME。**

---

### UR-10【Medium】headless 路径按 `PRESENT_SRC_KHR` 假设走 overlay/PT，与 headless 图像 `TRANSFER_SRC_OPTIMAL` 终态矛盾

- **位置**：
  - `src/engine/renderer/helpers.rs:40-50`（`swapchain_final_layout(headless)` = `TRANSFER_SRC_OPTIMAL`）
  - `record.rs:1181-1297`（升采样 blit 后把 swapchain 留成 `swapchain_final_layout(self.headless)`）
  - 玻璃路径 `record.rs:1320-1329`（`old_layout(PRESENT_SRC_KHR)`）
  - HUD overlay 路径 `record.rs:1441-1466`（无玻璃时 `from_layout = PRESENT_SRC_KHR`；有玻璃时 `TRANSFER_SRC_OPTIMAL`）
  - PT 路径 `record.rs:1623-1629`（`sw_back` 无条件 `new_layout(PRESENT_SRC_KHR)`）、`record.rs:1631-1639`（HUD bar 期望 `PRESENT_SRC`）
  - `pipelines.rs:1218-1219`（`hud_render_pass` `finalLayout = PRESENT_SRC_KHR`）、`pipelines.rs:1229-1232`
  - headless 不 present：`frame.rs:971-975`
- **类别**：headless 布局假设 / VUID
- **证据**：
```rust
// helpers.rs:44-50
pub(crate) fn swapchain_final_layout(headless: bool) -> vk::ImageLayout {
    if headless { vk::ImageLayout::TRANSFER_SRC_OPTIMAL } else { vk::ImageLayout::PRESENT_SRC_KHR }
}
// record.rs:1325-1329（玻璃路径）
let to_src = vk::ImageMemoryBarrier::default()
    .old_layout(vk::ImageLayout::PRESENT_SRC_KHR)
    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL) ...
// pipelines.rs:1218-1219（hud overlay render pass）
.initial_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
.final_layout(vk::ImageLayout::PRESENT_SRC_KHR);
```
- **为什么是问题**：headless 下 `swapchain_images` 是自己创建的离屏图（`swapchain.rs:39-79`），`PRESENT_SRC_KHR` **只允许用于 swapchain 图像**。默认 headless（无 HUD 玻璃、无 `RV3D_RENDER_SCALE`、无 PT）不走 overlay/PT，能正常工作；但以下任一组合会触发：
  1. headless + HUD 里有 `Quad::glass`（ESC/设置/键位菜单，`ui.rs:822,1340,1489`）：玻璃路径把 `old_layout` 写成 `PRESENT_SRC_KHR`，而实际是 `TRANSFER_SRC_OPTIMAL` → `VUID-VkImageMemoryBarrier-oldLayout-01197` 类错误；
  2. headless + `RV3D_RENDER_SCALE`（HUD 走 overlay）：`record.rs:1444-1453` 取 `from_layout=PRESENT_SRC_KHR`（实际 `TRANSFER_SRC`），且 `hud_render_pass` 的 `finalLayout=PRESENT_SRC_KHR` 写到非 swapchain 图；
  3. headless + PT live：`sw_back` 无条件把图转成 `PRESENT_SRC_KHR`；`do_screenshot_readback`（`frame.rs:241-258`）用 `swapchain_final_layout(true)=TRANSFER_SRC` 当 `old_layout`，必然不匹配；
  4. 任何 headless overlay 的 `hud_render_pass` finalLayout 都把非 swapchain 图转成 `PRESENT_SRC_KHR`。
  结论：这些路径把「windowed 的 swapchain 终态」写死进 `record.rs`/`hud_render_pass`，与 `swapchain_final_layout` 的唯一真源分叉。
- **建议修法**：把所有对 swapchain 图终态的假设收敛到 `swapchain_final_layout(self.headless)`：
  - 玻璃路径 `old_layout` 用 `swapchain_final_layout(self.headless)`；
  - HUD overlay 的 `from_layout` 在有玻璃时用 `TRANSFER_SRC`、无玻璃时用 `swapchain_final_layout(self.headless)`；
  - `hud_render_pass` 的 `finalLayout` 不能在 headless 用 `PRESENT_SRC`：需要为 headless 创建一份 `finalLayout=TRANSFER_SRC_OPTIMAL` 的 pass（或 headless 禁用 overlay/PT 并文档化）；
  - PT `sw_back` 的 `new_layout` 用 helper。
- **验证**：`RV3D_HEADLESS=1 RV3D_VALIDATION=1` + 打开 ESC 菜单（glass）/设 `RV3D_RENDER_SCALE=0.5` 截图；或 headless + `RV3D_PT_LIVE=1`，看 VVL 的 oldLayout/finalLayout 报错。**置信度：静态路径确定；具体 VUID 文案 NEEDS-RUNTIME（headless + overlay 组合未在现有冒烟覆盖里）。**

---

### UR-11【Medium】`record_pt_build` 用未截断的 `box_count*12` 作为 BLAS primitive_count

- **位置**：`src/engine/renderer/pt_render.rs:744-748`（`primitive_count: (box_count * 12) as u32`）、`pt_assets.rs:355,458`（`n = boxes.len().min(PT_MAX_BOXES)`，尺寸按容量 `PT_MAX_BOXES*12` 查）、`pt_render.rs:150/390`（`run_pt_view` 传 `boxes.len()`）、`pt_render.rs:542/660`（`run_pt_bench` 传 `boxes.len()`）、`pt_render.rs:431`（push constant 也用 `boxes.len()*12`）
- **类别**：buffer/AS 容量假设（潜在越界写 device memory）
- **证据**：
```rust
// pt_assets.rs:355
let n = boxes.len().min(PT_MAX_BOXES);
// pt_render.rs:390（run_pt_view）
self.record_pt_build(cb, &assets, boxes.len())?;   // ← 未截断
// pt_render.rs:744-748
ranges = [vk::AccelerationStructureBuildRangeInfoKHR {
    primitive_count: (box_count * 12) as u32, ...
}];
```
- **为什么是问题**：BLAS 的 `get_acceleration_structure_build_sizes` 按 `PT_MAX_BOXES*12` 查询并按该尺寸分配（`pt_assets.rs:458,487-492`）；`build_pt_as` 只填 `n=min(len,2048)` 个盒的顶点/索引。若 `run_pt_view`/`run_pt_bench` 被传入 > `PT_MAX_BOXES` 的 boxes，`record_pt_build` 的 `primitive_count` 超过 BLAS 容量 → 驱动按告知的图元数写 AS 存储 → 越界写/设备丢失；同时 shader `box_tri_end` 也与实际 BLAS 不符。当前两个调用点固定 4 个盒子（`app_events.rs:280-285,295-300`），`pt_set_scene_markers` 的路径已 `take(PT_MAX_BOXES-1)` 且加地面盒后 ≤2048；所以是**潜在**缺陷（`run_pt_view` 的签名是任意 `&[PtBox]`）。
- **建议修法**：`record_pt_build` 内部自己 clamp：`let box_count = box_count.min(PT_MAX_BOXES);`，或在 `build_pt_as` 把实际盒数存进 `PtAssets`（如 `box_count: usize`）并让 `record_pt_build` 用 `assets.box_count`；`run_pt_view` 的 `pc.g.x` 同样用实际值。加测试：`build_pt_as` 后 `assets.box_count <= PT_MAX_BOXES`，`primitive_count == assets.box_count*12`。
- **验证**：单测/静态；或传 2049 个盒给 `run_pt_view`（仅测试环境）看是否设备丢失。**置信度：静态确定（路径明确）；NEEDS-RUNTIME 仅用于确认驱动行为。**

---

### UR-12【Medium】PT 初始化/一次性路径的错误路径资源泄漏

- **位置**：
  - `pt_assets.rs:28-62`（`init_pt_resident`：`assets` 已建，`create_shader_module`/`create_descriptor_set_layout`/`create_pipeline_layout`/`create_compute_pipelines` 任一失败都直接 `?`，已创建对象全部丢）
  - `pt_assets.rs:97-142`（图像/池/dset 创建失败同理）
  - `pt_assets.rs:235-258`（one-shot cb：`begin`/`record`/`end`/`submit`/`wait` 失败时 cb 不释放）
  - `pt_assets.rs:379-409`（`build_pt_as` 三个 `create_host_buffer` 任一后续失败，先前 buffer 泄漏；`pt_fill_geom?` 会漏全部）
  - `pt_assets.rs:491-553`（BLAS/TLAS/scratch 创建失败时已建 buffer/AS 泄漏）
  - `pt_render.rs:150-530`（`run_pt_view`：`assets`、模块/布局/管线/图像/池/cb 全在函数尾部统一清；441 `create_host_buffer?`、467 `map_memory?`、497 `std::fs::write?` 等早退会跳过整个清理块；`screenshots/` 不存在就漏多 MB）
  - `pt_render.rs:542-707`（`run_pt_bench` 同型）
  - `pt_render.rs:637-653`（`pt_scene_rebuild`：`begin/end/submit/wait` 失败漏 cb；`record_pt_build` 目前不返回 Err）
- **类别**：错误路径资源生命周期（显存/命令缓冲泄漏）
- **为什么是问题**：`init_pt_resident` 的开销在启动期一次，失败后进程大概率退出；但 `build_pt_as` 会在 PT 场景重建时反复调用（`pt_set_scene_markers` props_changed 分支），每次失败都会泄漏多条 buffer/memory 与 AS（且 `assets` 局部不落 self，drop 找不到）；`run_pt_view` 的 `screenshots/` 写失败、map 失败属于可恢复 I/O 错误，一次漏数 MB，且 `run_pt_view`/`run_pt_bench` 是可再次触发的调试入口。仓库已经为 `run_single_time_commands` 写了 `CmdBufferGuard`（`device.rs:16-31`）并注释了「释放是唯一出处」，但这些 PT 路径仍手工 `free_command_buffers` + `?`，属同一形态的遗漏。
- **建议修法**：
  - `build_pt_as`：用局部 `struct`/`Drop` 或收集已建句柄，错误时逆序清理；或至少把 `?` 改成 `match` 清理。`pt_fill_geom` 若失败同样清理。
  - `init_pt_resident`/`run_pt_view`/`run_pt_bench`：复用 `CmdBufferGuard`；把 `assets`/管线/图像/池清理放进 `Drop` guard（或 `PtAssets::drop` 里的显式 `destroy`，配合 `vk::Device` 不可存——可做一个小 `struct PtGuard<'a>` 持 `&Device`）。
  - `run_pt_view` 的清理块改为 guard，确保 `?` 前也释放 `read_buf/read_mem`。
- **验证**：错误注入（如临时改 `screenshots` 路径为不存在目录跑 `RV3D_PT_VIEW`，看是否泄漏/VVL 报告）；静态测试扫描 `pt_*` 中 `allocate_command_buffers` 到 `free_command_buffers` 的 `?` 路径。**置信度：静态确定。**

---

### UR-13【Medium / 潜在】`create_sampled_image` 与 `init_texture` 把 `pixels.len()` 直接拷入 `w*h*4` 映射内存，无长度等式检查

- **位置**：`renderer/textures.rs:146`（`image_size = (width*height*4) as u64`）、`textures.rs:200-204`（`copy_nonoverlapping(pixels.as_ptr(), data_ptr, pixels.len())`）、`textures.rs:545-550`（`init_texture` 同型）
- **类别**：越界写隐式前提（Rust UB 潜在；当前调用点恰好相等）/ 错误路径泄漏
- **证据**：
```rust
// textures.rs:146
let image_size = (width * height * 4) as u64;
...
// textures.rs:196-204
let data_ptr = self.device.map_memory(staging_memory, 0, image_size, ...)?;
std::ptr::copy_nonoverlapping(pixels.as_ptr() as *const u8, data_ptr as *mut u8, pixels.len());
```
- **为什么是问题**：staging buffer 与映射窗口都是 `width*height*4` 字节，拷贝长度却取 `pixels.len()`。如果任何调用者传入尺寸与像素数不一致（例如以后新增贴图缩放/通道数变化），`pixels.len() > image_size` 就会越过映射窗口写到未映射页/相邻内存（Rust 侧 UB，且不报 VUID）；`pixels.len() < image_size` 则读入未初始化 staging 数据。当前五个调用点（marker/NPC 皮肤、wall、ground detail、prop atlas、地面纹理）都恰好构造了 `w*h*4`，所以**当前不触发**；但函数签名同时接收 `pixels` 与 `width/height`，这是一条完全没有被守住的前提。另外 `width*height*4` 在 `u32` 域计算后才转 `u64`，极大图会先溢出（现实资产 2048² 不触发）。
- **建议修法**：函数入口加
  `if pixels.len() != (width as usize * height as usize * 4) { return Err(...); }`（用 checked_mul），并加 `debug_assert_eq!(pixels.len(), image_size as usize)`；`image_size` 用 `u64` 计算。`init_texture` 同样检查。
- **验证**：给 `create_sampled_image` 加「长度不匹配必须 Err」的单测；或对 1×1/3 通道输入做边界测试。**置信度：静态确定（当前调用点经核对全部等长）。**

---

### UR-14【Medium】截图资源的两处错误路径泄漏

- **位置**：
  - `renderer/frame.rs:100-140`（`init_screenshot_resources`：buffer 先 push，memory 后 push；中间 `ok_or_else` 失败调用 `destroy_screenshot_resources`）
  - `frame.rs:162-174`（`destroy_screenshot_resources` 用 `zip(buffers, memories)`，长度不齐时短侧停止）
  - `frame.rs:228-328`（`do_screenshot_readback`：`allocate_command_buffers` 后 `begin`/`end`/`reset_fences`/`queue_submit` 的 `?` 均跳过 `free_command_buffers`；另 `wait_for_fences(324-326)` 超时故意不释放，代码已注明）
- **类别**：错误路径资源泄漏（显存/命令缓冲）
- **证据**：
```rust
// frame.rs:100-107  buffer 已 push
let buffer = match unsafe { self.device.create_buffer(...) } { Ok(b) => b, Err(e) => { self.destroy_screenshot_resources(); return Err(...) } };
self.screenshot_buffers.push(buffer);
// frame.rs:124-129  memory 还没 push；失败时 destroy：
let memory_type = ...ok_or_else(|| ...).map_err(|e| { self.destroy_screenshot_resources(); e })?;
// frame.rs:162-174
for (&buffer, &memory) in self.screenshot_buffers.iter().zip(self.screenshot_buffers_memory.iter()) { ... }
```
- **为什么是问题**：
  - `zip` 以短侧为准：在 `push(buffer)` 之后、`push(memory)` 之前失败（找不到合适内存类型、`allocate_memory` 失败），`screenshot_buffers` 比 `screenshot_buffers_memory` 长 1 → 新 buffer 永远不会被 destroy；`clear()` 丢掉句柄，泄漏一个 staging buffer（多帧时每帧一个）。`bind_buffer_memory` 之后失败已被 push 的 memory 覆盖，所以触发窗口是“分配型失败”。
  - `do_screenshot_readback` 的 cmd buffer 在 begin/end/reset/submit 失败时泄漏；虽然这些失败多为 device lost/OOM，但 `do_screenshot_readback` 还包含可恢复的文件/映射错误（在 cmd buffer 已释放之后，无影响）；`begin_command_buffer` 失败会留下已分配 cb。`run_single_time_commands`（`device.rs:16-31,1088-1142`）已用 `CmdBufferGuard` 解决同型问题，截图路径未复用。
  - `wait_for_fences(324-326)` 超时故意不释放是代码注释里明确接受的取舍（比 UB 便宜），本报告不把它当新 bug；但注意它会在下次截图 `reset_fences` 踩 pending fence（已在 `frame.rs:320-323` 注明）。
- **建议修法**：`init_screenshot_resources` 用 `(buffer,memory)` 成对 push（或先 push memory 占位 `null`，或失败时按 `screenshot_buffers.len()` 与 memory 长度差单独 destroy）；`destroy_screenshot_resources` 按 `max(len)` 逐项（缺失 memory 时也 destroy buffer）。`do_screenshot_readback` 给 cb 加 RAII guard（成功后 `drop` 释放；超时路径 `mem::forget` 或显式标记“不释放”）。
- **验证**：单测注入 `map/allocate` 失败；或源码扫描 `screenshot_buffers.push` 后到 `screenshot_buffers_memory.push` 之间的 `?` 点。**置信度：静态确定。**

---

### UR-15【Medium】chunk / prop_lods 的生命周期：clear 丢句柄、失败路径漏 vb、merge 空时留旧几何

- **位置**：
  - `parts.rs:714-724`（`set_city_chunks` 的 `set.is_empty()` 只清 bins/counts；`merged` 为空直接 return，旧 bins/counts 保留）
  - `parts.rs:747-755`（`vb` 创建成功后 `ib` 失败 → `return`，`vb`/`vb.1` 泄漏）
  - `parts.rs:823-831`（`upload_prop_lod` 同型：vb 成功 ib 失败漏 vb）
  - `parts.rs:833-858`（替换旧 LOD 时销毁旧；正常）
  - `parts.rs:868-881`（`set_prop_lod_geometry` 在 `set.lod1.is_empty()` 时 `self.prop_lods.clear()`，不销毁任何 buffer/memory）
  - `drop.rs` 未销毁 `prop_lods` / `chunk_*`（与 UR-05 合并计）
- **类别**：资源生命周期 / 陈旧几何
- **证据**：
```rust
// parts.rs:715-720
if set.is_empty() {
    self.chunk_bins.clear(); self.chunk_vertex_count = 0; self.chunk_index_count = 0;
    return;   // 旧 chunk_vertex_buffer/index_buffer/memory 仍被持有，但 drop 不释放
}
// parts.rs:722-724
if merged.verts.is_empty() || merged.indices.is_empty() { return; } // 旧 chunk_bins/counts 还在
// parts.rs:747-755
let vb = self.create_device_local_buffer(...);
let ib = self.create_device_local_buffer(...);
let (vb, ib) = match (vb, ib) {
    (Ok(v), Ok(i)) => (v, i),
    (Err(e), _) | (_, Err(e)) => { log::warn!(...); return; }  // Ok(vb) 时 vb 泄漏
};
// parts.rs:873-876
if set.lod1.is_empty() { self.prop_lods.clear(); return; } // clear 不 destroy
```
- **为什么是问题**：
  - `set_city_chunks(empty)`（例如切到自定义工程，`app_render.rs:1404`）清掉计数/桶但保留旧 buffer；若之后不再换回 chunk，这些显存直到进程结束（且 drop 不释放）都占着；`drop` 的缺失让“最后一次 chunk”也漏。
  - `merged` 为空时的 early return 会留下**上一张地图的 `chunk_bins`/`chunk_index_count` 与旧 buffer** → 新地图用旧 chunk 几何绘制（z-fighting/错位）；`app_render` 在 `ChunkSet::load_dir` 返回 None 时也不调 `set_city_chunks`，同样保留旧 chunk。
  - `prop_lods.clear()` 丢句柄不销毁：换到无 LOD 的关卡直接漏整组 LOD buffer/memory（每次换关可能数 MB）；`upload_prop_lod` 的 vb 泄漏在 `ib` 创建失败时发生（OOM 类）。
  - 以上均为可恢复/换关路径，不是进程退出才发生，所以比单纯 drop 漏更值得修。
- **建议修法**：写一个 `fn destroy_prop_lod(&mut self, set: PropLodSet)` 与 `fn destroy_chunk_geometry(&mut self)`；`set_city_chunks(empty)` 和 `prop_lods.clear()` 前调用；`merged` 为空时先销毁/清空再返回（或明确保留旧且不改变 counts）；`(vb, ib)` 配对失败时把已成功的一方 destroy/free。再配合 UR-05 的 drop 清理。
- **验证**：换关（`RV3D_CITY_CHUNKS=1` 进不同地图）后看 VVL/显存；`RV3D_NO_CITY_CHUNKS` 对照；单测纯逻辑可检查 `merged` 空分支的计数。**置信度：静态确定。**

---

### UR-16【Medium / 潜在】`CHUNK_INSTANCE_INDEX` 借 marker 最后一格，碰撞不变量只由上层 `no_markers` 维持

- **位置**：`gpu_layout.rs:174-180`（`MAX_MARKER_INSTANCES=8192`、`MARKER_SLOT_BASE=65537`）、`gpu_layout.rs:208-219`（`CHUNK_INSTANCE_INDEX = MARKER_SLOT_BASE + MAX_MARKER_INSTANCES - 1 = 73728`，并注明「chunk 开启时 marker 一定是关的」）、`instances.rs:547-555`（mesh marker 顺序写到 `MARKER_SLOT_BASE + i`）、`instances.rs:433-435`（`set_world_markers` 只截断到 8192）、`geometry.rs:912-924`（chunk 槽初始化）、`record.rs:951-960`（chunk draw 用该槽）、`app_render.rs:487`（`no_markers = city_chunks_enabled() || RV3D_NO_MARKERS`）
- **类别**：实例槽共享不变量（潜在正确性；非越界）
- **证据**：
```rust
// gpu_layout.rs:180 / 219
pub(crate) const MARKER_SLOT_BASE: u32 = INSTANCE_COUNT + 1; // 65537
pub(crate) const CHUNK_INSTANCE_INDEX: u32 = MARKER_SLOT_BASE + MAX_MARKER_INSTANCES - 1; // 73728
// instances.rs:548-553（markers.len() == 8192 时最后一项正落 CHUNK 槽）
std::ptr::copy_nonoverlapping(inst as *const InstanceData as *const u8,
    slot.add(((MARKER_SLOT_BASE + i as u32) as usize) * stride), stride);
```
- **为什么是问题**：`upload_markers` 在 mesh 路径**顺序写满 8192 个 marker 槽**；第 8192 个（i=8191）正好写到 `CHUNK_INSTANCE_INDEX`。当前默认 `chunks_on` 时 `no_markers=true`，静态 marker 不填；但 `append_markers`（弹孔，上限 192）与 `append_scene_view`（场景实体，可大量）仍可追加，理论上可填到 8192；一旦某帧同时画 chunk（`record.rs:953-960`），chunk 的 identity 槽就被 marker 数据覆写（模型矩阵/颜色不对）→ chunk 整块几何错位/消失；**不会越界**（73728 < 84035）所以驱动不报。渲染器侧没有 `assert!(self.markers.len() < MAX_MARKER_INSTANCES)` 或「chunk 与 marker 互斥」检查；只靠 `app_render.rs:487` 一个上层开关，未来编辑器/自定义场景/测试绕过 `app_render` 就可能踩中。
- **建议修法**：让 marker 区只使用 `MAX_MARKER_INSTANCES - 1` 个槽（给 chunk 留最后一格），即 `set_world_markers`/`append_markers` 的容量上限改 `MAX_MARKER_INSTANCES - 1`；或者单独给 chunk 分配一格（需同步 `INSTANCE_BUFFER_ELEMS` 与 `build.rs` 断言）；至少在 `upload_markers`/`record_command_buffer` 加 `debug_assert!`/运行期一次性告警。
- **验证**：构造 `markers.len()==8192` + `chunks`（单测或调试注入）检查 chunk 槽；静态判据：`markers.len() < MAX_MARKER_INSTANCES`。**置信度：静态确定（潜在触发条件明确）。**

---

### UR-17【Comment-only，不是 bug】Drop 的 `destroy_command_pool` 无 null 守卫——合法，但建议与同文件风格统一

- **位置**：`drop.rs:29-30`（`self.device.destroy_command_pool(self.command_pool, None);` 无条件）；`device.rs:38-43`、`device.rs:593`
- **类别**：规范/一致性（经核对：**不构成 VUID**）
- **证据**：
```rust
// drop.rs:29-30
self.device.destroy_command_pool(self.command_pool, None);
// device.rs:593
command_pool: vk::CommandPool::null(),
```
- **核对结论**：Vulkan 隐式有效用法 `VUID-vkDestroyCommandPool-commandPool-parameter` 原文是「**If commandPool is not VK_NULL_HANDLE**, commandPool must be a valid VkCommandPool handle」——非 dispatchable 句柄的 `vkDestroy*` 允许传 `VK_NULL_HANDLE`。所以 `init_swapchain`/`init_render_pass` 早期失败后 Drop 传 null pool **不违规**（也不应作为 bug 上报；我最初误判为 VUID，特此更正并保留核对记录，避免其他人再查一遍）。
- **仍建议**：与同文件其他句柄（pipeline/render_pass/descriptor_pool 均有 `!= null` 守卫）保持一致，加守卫或注释「null 合法」；另注意 `destroy_device`/`destroy_instance`/`destroy_surface` 是 dispatchable/非 optional，必须有有效句柄（当前 `surface` 在 `init_instance` 返回前总已创建，`device`/`instance` 只在 Renderer 构造成功后 Drop，安全）。
- **验证**：无（合法）；若加守卫，静态风格测试即可。**置信度：规范原文核对（Vulkan-Headers/validusage），非本人运行。**

---

### UR-18【Medium】Pipeline 初始化错误路径漏 shader module（及一处 layout）

- **位置**（代表）：
  - `pipelines.rs:581-582`（创建 vs/fs module）→ `725`（layout `?`）、`754`（主 pipeline `?`）、`777`（gun `?`）、`810`（gun_depth `?`）
  - `pipelines.rs:922-923` → `993`（mesh layout `?`）、`1015`（mesh pipeline `?`）
  - `pipelines.rs:1037-1038` → `1143`（hud layout `?`）、`1165`（hud pipeline `?`）
  - `pipelines.rs:1475-1476` → `1494`（sky layout `?`）、`1563`（sky pipeline `?`）；`1579-1580` → `1598`、`1674`（rain）
  - `shadow.rs:365-366` → `443`（shadow layout `?`）、`464`（shadow pipeline `?`）
  - `ssao.rs:223-296`（`create_pipeline_layout` 成功后 `create_graphics_pipelines` 失败：局部 `layout` 未存 self，漏；`init_ssao_pipeline` 的 modules 有清理）
- **类别**：错误路径资源泄漏（shader module / pipeline layout）
- **证据**：
```rust
// pipelines.rs:581-582 / 754-759
let vs_module = self.create_shader_module(&vs_spirv)?;
let fs_module = self.create_shader_module(&fs_spirv)?;
...
self.pipeline = unsafe { self.device.create_graphics_pipelines(...).map_err(...)? .remove(0) };
// 直到 876-880 才 destroy_shader_module；725/754 等 ? 早退会跳过
```
- **为什么是问题**：`create_graphics_pipelines` 是同步的，模块在成功返回后即可销毁；但所有错误分支（layout 创建失败、任一 pipeline 创建失败）都先 `?` 返回，把 `vs_module/fs_module` 留在局部变量里，函数返回后句柄泄漏。启动期 `init_pipeline`/`init_mesh_pipeline`/`init_hud`/`init_shadow_pipeline` 失败会让整个 `new_with_base` 失败（进程退出），影响小；但 `init_sky_pipeline`/`init_rain_pipeline` 的失败被 `device.rs:60-65` **吞掉继续跑**，因此它们失败时会留下常驻泄漏；`ssao` 的 layout 同样。验证层会在 device destroy 时报泄漏/child object。与 UR-05 同类，但属于“初始化失败路径”的另一形态。
- **建议修法**：用 RAII 小 guard（`struct ModuleGuard<'a>{device:&'a Device, m:vk::ShaderModule}`，Drop 时 destroy）或 `fn with_modules(...)`；所有 pipeline 创建函数统一用 guard。`init_ssao_pipeline` 里 layout 用局部 guard 或在失败时 destroy。若不做 guard，至少在每个 `?` 前按成功顺序销毁。`init_sky/rain` 失败时也应保证模块销毁。
- **验证**：错误注入（如给一个无效 SPIR-V/强制 `create_pipeline_layout` 失败）后退出，VVL 查泄漏；或静态测试找出 `create_shader_module` 到 `destroy_shader_module` 之间的 `?`。**置信度：静态确定。**

---

### UR-19【Medium / 内容键】`pt_prop_key` 不含顶点数/内容；不扩容换图时 BLAS 可能不重建

- **位置**：`pt_render.rs:66-74`（`prop_key = (prop_vertex_buffer raw, prop_attr_buf raw, prop_index_count)`；相等即 return）、`parts.rs:975-984`（不扩容时复用同一 VB/IB 句柄，只覆写内容）、`parts.rs:1084-1093,1204-1207`（每次 `set_props` 重建 `prop_attr_buf`）、`pt_assets.rs:462-466,759`（BLAS 构建时把 `prop_vertex_count-1` 作为 `max_vertex`，且地址指向当前 VB）
- **类别**：缓存键不足 / BLAS 旧几何（NEEDS-RUNTIME 依赖驱动是否复用句柄）
- **证据**：
```rust
// pt_render.rs:66-74
let prop_key = (Handle::as_raw(self.prop_vertex_buffer),
                Handle::as_raw(self.prop_attr_buf), self.prop_index_count);
let props_changed = prop_key != self.pt_prop_key;
if sig == self.pt_scene_sig && !props_changed { return Ok(()); }
```
- **为什么是问题**：`set_props` 只在 `need > capacity` 或未映射时重建 VB/IB；换一张地图/关卡若合并后顶点数/索引数未超过容量，会**复用同一 VB/IB 句柄并在原地覆写**（`parts.rs:1160-1161` 只改计数）。`prop_attr_buf` 每次销毁重建，但 Vulkan 驱动很可能立刻复用同一句柄值。若新场景与旧场景 `prop_index_count` 相同、两个句柄值也相同，而 `prop_vertex_count` 不同（或相同但内容不同），`prop_key` 不变 → `pt_set_scene_markers` 早退不重建 BLAS：BLAS 里烘的是旧三角形，PT 道具几何/位置与光栅不一致；`ptri.max_vertex` 也还是旧值。`prop_key` 甚至没包含 `prop_vertex_count`。这是「用句柄身份当内容指纹」的经典陷阱；`pt_scene_sig` 对盒体做了内容量化，道具没有对应物。
- **建议修法**：给 `set_props` 增加一个单调 `prop_generation: u64`（每次成功上传 +1），`pt_prop_key` 改用 `(prop_generation, prop_vertex_count, prop_index_count)` 或直接 content hash（如 `prop_bins` + 顶点/索引长度 + 抽样）；或把 `prop_attr_buf` 与 `prop_vertex_buffer` 的地址/内容指纹都纳入。至少把 `prop_vertex_count` 加入 key。
- **验证**：写一个测试：同一进程内连续 `set_props` 两份三角形数相同、顶点数不同的道具数据（复用容量），检查 `pt_prop_key` 是否变化；实际驱动句柄复用情况 NEEDS-RUNTIME。**置信度：静态逻辑确定（是否触发取决于驱动的句柄复用，标 NEEDS-RUNTIME）。**

---

### UR-20【Comment-only】`vulkan_debug_callback`：缺 SAFETY；`CStr::from_ptr` 信任驱动；panic 不会跨 FFI unwind，但会 abort

- **位置**：`src/engine/renderer.rs:1292-1331`（声明 `unsafe extern "system" fn`；`1316-1323` `p_callback_data.as_ref()` / `CStr::from_ptr(data.p_message)`）；注册 `device.rs:178`
- **类别**：FFI 回调 / SAFETY 注释缺口
- **证据**：
```rust
unsafe extern "system" fn vulkan_debug_callback(
    ..., p_callback_data: *const vk::DebugUtilsMessengerCallbackDataEXT, _user_data: *mut c_void,
) -> vk::Bool32 {
    if let Some(data) = p_callback_data.as_ref() {
        let msg = if data.p_message.is_null() { String::new() }
                  else { unsafe { std::ffi::CStr::from_ptr(data.p_message) } ... };
```
- **回答 lead 的问题**：① **跨 FFI panic 不会 unwind 进驱动**：rustc 1.96 中 `extern "system"` 是非 unwind ABI，回调内 panic 会直接 abort 进程（不是未定义行为）；所以不存在「unwind 穿过 C 栈」的 UB。但 `log::error!` 本身若 panic（自定义 logger、格式化/内存错误）会直接把整个进程 abort，且没有 `catch_unwind` 兜底。② `p_callback_data.as_ref()` 与 `CStr::from_ptr(data.p_message)` 依赖验证层/驱动按 spec 传入有效、NUL 结尾的字符串；非 null 但无 NUL 的指针会越界读。③ 作为 `unsafe extern` 函数没有 SAFETY 注释说明这两条前提；回调可能被多线程调用，`log` 是线程安全的（OK）。
- **建议修法**：加 SAFETY 注释（驱动保证 `pCallbackData`/`pMessage` 有效且 NUL 结尾；本函数不保留指针）；如需绝对不进 abort，用 `std::panic::catch_unwind(AssertUnwindSafe(|| {...}))` 包住日志主体（注意 logger 本身可能不 unwind-safe，至少保证不跨 FFI）；`data.p_message` 读取前保持现 null 检查即可。
- **验证**：静态/审查；无法可靠注入验证层传坏指针。**置信度：对 ABI 行为高（Rust 1.96）；具体 panic 触发 NEEDS-RUNTIME。**

---

### UR-21【Medium / 潜在，归入 unsafe 前提】`bytemuck_bytes<T: Sized>` 是 safe fn，但隐式要求 `T` 无 padding/已初始化

- **位置**：`src/engine/renderer/helpers.rs:788-792`；调用点 `ssao.rs:441`、`record.rs:235,1113,1588`、`pt_render.rs:432`
- **类别**：safe API 内含隐式 unsafe / SAFETY 注释缺口
- **证据**：
```rust
/// POD → &[u8]（push constants 上传，零外部依赖）
#[inline]
pub(crate) fn bytemuck_bytes<T: Sized>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}
```
- **为什么是问题**：函数是 safe 的，任何 `T: Sized` 都能调用；它把 `size_of::<T>()` 字节（**包括 struct padding**）当成 `u8` 切片。若未来传入带 padding 的 `#[repr(C)]` 结构，读 padding 在 Rust 抽象机下是读未初始化内存（UB），Miri 会报；`bytemuck::Pod` 之所以要求 `no padding` 正是这个原因。当前 5 个调用点都是 `[f32;N]` 数组或纯 f32 的 `SkyPush`（无 padding），所以**当前没有实际 UB**。
- **建议修法**：把函数改成 `unsafe fn bytemuck_bytes<T: bytemuck::Pod>`（本仓不新增依赖，可自写一个 `unsafe trait PodBytes` 并给 `[f32;N]`/`SkyPush` 等实现），或保持 safe 但把泛型去掉、只提供 `&[f32]`/`&[[f32;4]]` 版本；至少加 `// SAFETY: 调用方保证 T 无 padding 且已初始化` + `debug_assert` 无法检查 padding，所以限制类型更可靠。
- **验证**：若加 `PodBytes` trait，编译期即可挡；当前可加注释/调用点白名单测试。**置信度：静态确定（当前无触发）。**

---

### UR-22【Comment-only】注释/规范与事实不符（代码审查轮顺手清单）

- `renderer.rs:41-44`：断言消息写「Vertex 必须是 **32B**（pos@0/color@12/uv@24）」，实际断言 44B、字段 pos/color/uv/normal；会误导后来者（AGENTS 已 2026-12-04 校正为 44B）。
- `parts.rs:1246-1248`（`set_soldier_mesh` 文档）：「本引擎顶点格式 `stride=32, pos/color/uv`，没有法线槽位」——已过期；当前 `Vertex`=44B 且 `normal` 在 `33..44`，上传处 `1428-1433` 也写 normal。同段注释会让人以为 `write_soldier_vb` 无需 normal。
- `pt_render.rs:426-430`：注释断言「加速结构也是按 `boxes.len()` 建的」「`record_pt_build(.., boxes.len())`」，但 `build_pt_as` 实际 `min(len, PT_MAX_BOXES)`（见 UR-11）；仅在 `boxes.len() <= PT_MAX_BOXES` 成立。
- `descriptors.rs:383-388`：注释称 HUD 顶点缓冲「按在飞帧槽位分开」，实际单份（UR-03）。
- `drop.rs:211-216`：`for &mapped in &self.uniform_mapped { if !mapped.is_null() { /* 注意... */ } }` 是**空循环**（只有注释），既不 unmap 也不报错；Vulkan 规定 `vkFreeMemory` 时映射内存会被隐式 unmap，所以不是 bug，但这段死代码/误导注释应删除或改成真正 unmap。
- `drop.rs:327-339`：注释自述「手抄 destroy_swapchain 副本，抄漏三样」——现在又漏了 `depth_resolve/ssao/chunk/prop_lods`（UR-05），建议不要再手抄，直接复用函数。
- `geometry.rs:759`：SAFETY 注释只覆盖「本帧未写入该区段 / CPU 分段互不相交」，未覆盖「另一在飞帧 GPU 可能仍读同一 buffer」（UR-08）；建议补全或改实现。
- 通用：有些注释给的是“当前一定成立”的结论而非不变量（如 `pt_render.rs:426-430`、`drop.rs:327-339`），改布局/加字段后容易变假；建议与 compile-time assert/单测配对，而不是只在注释里断言。

---

### UR-23【Comment-only / NEEDS-RUNTIME】已知取舍或不确定项（不作为 bug 断言）

1. **截图超时后不释放 pending cmd/fence**（`frame.rs:320-326`）：代码已明确注释“超时后故意不释放…比 UB 便宜；下次 reset_fences 会踩 UB，但只在 GPU 已卡住时可达”；这是有意取舍，且主循环 fence 超时先 `gpu_stalled`。仅提示：`do_screenshot_readback` 若在 `gpu_stalled` 前超时一次，后续仍可能再次截图；建议在 `gpu_stalled` 后禁用截图或在超时后置 `gpu_stalled`。
2. **present 返回非 OUT_OF_DATE 错误**（`frame.rs:995-1027` + `app_render.rs:1774-1785`）：`FrameAction::Fail` 只返回 `Err("呈现失败: ...")`，`app_render` 仅对 `交换链过期` 触发重建；`SURFACE_LOST` 等错误会落到日志，靠下一次 acquire 失败再走 `recreate_swapchain`（Android 上还有 Resumed/surface 重建路径）。是否会在 present 失败后留下未消费的 `render_finished` 信号量被复用，**NEEDS-RUNTIME**；建议把 `classify_present` 的 `SURFACE_LOST` 单独分类/或统一走重建。
3. **`recreate_surface` 的 `destroy_swapchain` 在创建新 surface 之前**（`swapchain.rs:565-593`）：与文档“新 surface 建成功后再销毁旧的”指的是 surface 本身，swapchain 是先拆的；当前三个调用点都发生在 `recreate_swapchain` 失败之后（`swapchain_broken` 已为 true），所以失败早退仍被 `frame_suppressed` 挡住；若未来有调用者在 `swapchain_broken=false` 时调用，需补 `self.swapchain_broken = true` 提前置位。**NEEDS-RUNTIME / 设计确认。**
4. **`init_headless_target` 销毁旧 headless 图前不自己 `wait_idle`**（`swapchain.rs:13-22`）：当前仅由 `try_recreate_swapchain`（先 `wait_idle`）或首次构造调用；依赖调用方。建议注释/`debug_assert` 标明。
5. **`destroy_swapchain` 非 headless 分支不 `clear()` `swapchain_images`**（`swapchain.rs:732-743`）：随后 `init_swapchain` 覆盖；若 `create_swapchain` 失败会留下旧句柄，但 `swapchain_broken=true` 且 drop 不销毁它们（本就不该销毁 swapchain 图）；无实际危害，仅状态不干净。

---

## 2. SAFETY / 不变量注释缺口（按文件，代表行号）

> 区分：① **FFI 直调显然**（`self.device.cmd_*`、`create_*`、`destroy_*` 在已校验句柄/单线程前提下）——本仓大量这类，不必每条写 SAFETY；② **非显然前提**——下面逐条列出。`device.rs:24-28`（`CmdBufferGuard::drop`）与 `geometry.rs:759`、`instances.rs:980-999` 是已有的好例子。

| 文件 | 代表行号 | 非显然前提 / 当前状态 | 建议 |
|---|---|---|---|
| `helpers.rs` | 788-792 | `bytemuck_bytes<T>` safe fn，要求 T 无 padding/已初始化；**无 SAFETY** | 见 UR-21；加 SAFETY + 限制类型 |
| `renderer.rs` | 1292-1331（尤其 1316、1320） | FFI 回调；`p_callback_data`/`p_message` 由驱动保证有效/NUL；无 SAFETY；panic 在 `extern "system"` 下 abort | 见 UR-20；加 SAFETY + `catch_unwind` |
| `descriptors.rs` | 389-420 | `dst.add(vi)` 写 `hud_mapped`，依赖 `count = min(quads.len(), hud_capacity_quads)`、`count*6` 不越界；注释 383-388 反而误导 | 加 SAFETY/容量断言；修注释（UR-03） |
| `instances.rs` | 548-555、568-595、620-665、711-717、739-764、795-820、1285-1289 | 原始指针写入当前帧 instance 槽；边界来自 `MAX_MARKER_INSTANCES`/`MAX_NPC_INSTANCES`/`MAX_SOLDIER_INSTANCES`/`MAX_EMISSIVE_INSTANCES`/`MAX_PROP_ATLAS_SLOTS` 的截断 + `INSTANCE_BUFFER_ELEMS`；只有 `cull_and_upload`（980-999）写了 SAFETY | 把边界推导写成一条 SAFETY/断言；特别标注 1285 的 `PROP_ATLAS_SLOT_BASE + cap <= INSTANCE_BUFFER_ELEMS` |
| `instances.rs` | 1133、1159-1163、1168、1214、1257 | `from_raw_parts` 依赖 `Mat4::to_cols_array()`=64B、`map_memory` 长度=切片长度、`write_soldier_joint_slot` 的 `base+slot_bytes` 检查；无 SAFETY | 加 SAFETY/静态断言（`stride == 64`） |
| `geometry.rs` | 761-768 | **已有 SAFETY 但不完整**（CPU 分段不相交 ≠ GPU 不在飞）；见 UR-08 | 补 GPU 同步前提或改 per-frame |
| `geometry.rs` | 873-924 | identity/chunk/atlas 槽位写入：依赖 `INSTANCE_COUNT/GUN/PROP/ATLAS/CHUNK` 偏移 < `INSTANCE_BUFFER_ELEMS`；无 SAFETY | 加 SAFETY + 引用 `renderer.rs:395-421` 断言 |
| `geometry.rs` | 473-502 | `from_raw_parts` 取 `Vec<Vertex>`/`Vec<u32>` 字节；Vec 连续、长度乘 size；无 SAFETY（比较显然） | 可省；若要统一规范可加一行 |
| `parts.rs` | 598-604、651-655、1113-1120、1147-1152、1233-1238、1285-1289、1428-1434、1450、1466 | 枪/道具/士兵/图集：原始指针写依赖 `need_* <= capacity`、`verts.len() <= SOLDIER_MESH_VERTS`、`atlas slot < MAX_PROP_ATLAS_SLOTS`；无 SAFETY | 每组加 SAFETY；注意 `set_props` 失败路径（UR-07） |
| `shadow.rs` | 81-87、98-102 | 映射写依赖 `vsize = need_v*44`、`merged.indices.len()*4 == isz`；无 SAFETY | 加 SAFETY |
| `textures.rs` | 200-204、545-550 | 依赖 `pixels.len() == w*h*4`；**未检查**（UR-13） | 加长度检查 + SAFETY |
| `pt_assets.rs` | 510 | `from_raw_parts` 取 `AccelerationStructureInstanceKHR`；依赖 `#[repr(C)]` 无 padding、64B；无 SAFETY | 加 `size_of` 断言/SAFETY |
| `pt_assets.rs` | 514-517、613-626 | `map_memory` 长度 = 缓冲区大小；`verts.len()/idx.len()/mats.len()` 与容量相等；无 SAFETY | 加 SAFETY（或统一 helper） |
| `pt_render.rs` | 467-469、589-590、688-690 | `from_raw_parts`/`write_bytes`/`*hp.add(i)` 依赖 `size*size*4`/`n*4` 与映射长度；无 SAFETY | 加 SAFETY |
| `frame.rs` | 337-339、371-376、766-773、817-824、828-836 | 映射内存拷贝依赖 `buffer_size=width*height*4`、`size_of::<CameraUniform/LightUniform/Mat4>()` 与映射长度；无 SAFETY | 加 SAFETY（量小） |
| `device.rs` | 1012-1022 | staging 映射拷贝 `data.len()`；有 `size` 相等保证；无 SAFETY（比较显然） | 可省 |
| `device.rs` | 24-28 | `CmdBufferGuard::drop` 有 SAFETY，是范本 | — |
| `gpu_caps.rs` | 36-39、105-109、166 | `p_next` 链指向调用方栈上局部结构，create_device 调用期间有效；无 SAFETY | 加生命周期注释（返回裸指针绑定调用方栈） |
| `record.rs` / `swapchain.rs` / `pipelines.rs` / `ssao.rs` | 各自 FFI 块 | 绝大多数是 FFI 直调（句柄来自已校验字段、单线程）；注释多在段首 | 可接受；不必强行每条写 SAFETY |

---

## 3. 已核对且 OK 的关键不变量（避免误报）

1. **实例布局/容量唯一真源**：
   - `INSTANCE_BUFFER_ELEMS = PROP_ATLAS_SLOT_BASE + MAX_PROP_ATLAS_SLOTS = 83_779 + 256 = 84_035`（`gpu_layout.rs:273-277`），`renderer.rs:395-421` 把 `GUN=83009 / EMISSIVE=82945 / PROP=83010 / SOLDIER=83011 / ATLAS=83779 / ELEMS=84035` 全部写死并 `const assert`；
   - 建 buffer（`geometry.rs:829-830`）、主 descriptor `.range()`（`descriptors.rs:293-298`）、阴影 descriptor `.range()`（`shadow.rs:311-337`）三处同源；
   - 手算各槽区：marker 65537..73728、NPC 73729..82944（三区各 3072）、emissive 82945..83008（64）、gun 83009、prop 83010、soldier 83011..83778（768）、atlas 83779..84034（256），均 `< 84035`；`upload_markers/upload_npcs/upload_soldiers/upload_emissive/upload_prop_atlas_slots` 的写入偏移均在各自上界内。**唯一共享槽碰撞见 UR-16。**
2. **Descriptor 池计数**：主布局 15 个 binding：UB 0/4（2）、SAMPLED_IMAGE 1/5/7/8/9/10/12/13（8）、STORAGE 2/14（2）、SAMPLER 3/6/11（3）；阴影布局 0/2/14（UB1+SB2）；池 `UNIFORM=3f, SAMPLED=8f, STORAGE=4f, SAMPLER=3f, max_sets=2f`（`descriptors.rs:225-249`）**逐项恰好覆盖**。PT 池 `AS1/SI2/SB2/CIS2`（`pt_assets.rs:129-138`）与 7 个 binding 一致；HUD glass 池 `SI1/SAMPLER1`（`descriptors.rs:446-453`）与 2 个 binding 一致。`update_texture_descriptor_sets` 写 11 项（1,3,5,6,11,7,8,9,10,12,13），其余（0,2,4,14）在 `init_descriptors`/`init_shadow_resources` 写入，无遗漏。
3. **顶点格式/属性**：`Vertex` 44B（`gpu_layout.rs:64-73` + `renderer.rs:41-44`）、`HudVertex` 36B、`SoldierSkinAttr` 24B、`SkyPush` 96B、`CameraUniform` 336B（测试钉死）均与 pipeline 的 `stride/offset` 一致；**五处 CPU→GPU 重排全部核对**：枪 `parts.rs:598-603`、chunk `729-734`、LOD `805-810`、道具 `1113-1118`、士兵 `1428-1433` 都是 `pos/normal/uv/color`（CPU `[f32;11]`）→ `Vertex{pos,color,uv,normal}`。`Vertex` 的断言消息过期见 UR-22，代码本身正确。
4. **阴影**：两张图 init 后立即 `UNDEFINED→SHADER_READ_ONLY`（`shadow.rs:146-182`）；`record_shadow_pass` 每张图进入时 `SHADER_READ_ONLY→DEPTH_STENCIL_ATTACHMENT`（srcStage FRAGMENT_SHADER/SHADER_READ），末尾转回 `SHADER_READ_ONLY`（`shadow.rs:609-636, 968-989`）；`shadow_split=false`/`void_mode`/`RV3D_SHADOW_PASS_OFF` 下不画时图停在 `SHADER_READ_ONLY`，主 pass 读合法。池/布局见第 2 条；`SHADOW_DYN_BINDING=10`、`WALL_TEX_BINDING=13`、`PROP_ATLAS_BINDING=12` 与 `build.rs` 常量/测试对应。
5. **命令缓冲/在飞槽索引**：`command_buffers` 数量 = `max_frames_in_flight`（`swapchain.rs:410-423, 694-708`）；`render()` 用 `current_frame` 取 fence/command buffer/descriptor sets（`frame.rs:426,848`；`record.rs:250-262`；`shadow.rs:667`），**没有**按 `image_index` 取；`render_finished_semaphores` 按交换链图像数分配（`swapchain.rs:474-523`），按 `image_index` 取（`frame.rs:919-922`）；`image_available_semaphores` 按在飞帧（`swapchain.rs:454-468`）。fence 超时 5s、acquire 1s、present 卡顿降级均有限；`swapchain_waits_are_bounded` 一类测试存在。
6. **acquire 成功后的早退**：录制失败（`frame.rs:894-905`）与 `render_finished` 缺失（`921-934`）走 `abort_after_acquire`；`reset_fences` 失败置 `gpu_stalled`（`541-550`）；`suboptimal` 只登记、本帧照常 present（`533-539`）；present 后由 `frame_action` 决定重建。**例外：`queue_submit` 失败（UR-06）。**
7. **并行剔除**：`cull_and_upload`（`instances.rs:823-1026`）阶段 A/B 用 `par_for_each_mut_capped(scratch, nw, ...)`；`nw = cull_segment_count(workers) = (workers+1).min(CULL_MAX_SEGMENTS=64)`（`helpers.rs:642-643`），段索引数组/栈上前缀和 `[u32;64]` 同源；`work_a` 只写各段 `seg_slice` + 自己的 `seg_near/far[seg]`，`work_b` 的目标偏移由前缀和保证段间不相交；`par_for_each_mut_capped` 以 `WaitOnDrop` 等到 `done==0` 才返回（`cpu.rs:1200-1207,1357-1414`）；worker 发送失败有调用线程补做（`cpu.rs:1384-1399`）。`SendPtr` 的 `unsafe impl Send/Sync`（`cpu.rs:1180-1182`）由于 join 语义与不相交段论证成立。`scratch` 按实际 `instances.len()` 分配（`geometry.rs:821-823`），不是 `INSTANCE_COUNT`。
8. **上传缓冲“先建新、成功后拆旧”**：枪模（`parts.rs:496-592`，并且**不扩容也等 idle**，`518-520`）、道具（`parts.rs:1005-1081`，先 `wait_for_fences`+`wait_idle`，失败保留旧）、阴影 LOD（`shadow.rs:31-56`，先 `wait_idle_checked` 并双清 null 防 double-free；`57-118` 失败时清理新对）、chunk/prop_lod（新对成功后才销毁旧；创建走 `create_device_local_buffer` 内含 `queue_wait_idle`）。**例外：道具 map/remap 失败（UR-07）、chunk/prop_lod 成对失败（UR-15）。**
9. **PT 容量/AS**：`PT_MAX_BOXES=2048` 一次分配，`build_pt_as` 的尺寸查询/`counts` 按容量算（`pt_assets.rs:456-458,485-487`），`pt_fill_geom` 写满容量数组且 buffer 大小等于数组字节数（`pt_assets.rs:376-378,577-625`）；BLAS 用前段 scratch、TLAS 用后段（`549-553`）；BLAS→TLAS 有 `ACCELERATION_STRUCTURE_WRITE→READ` 屏障（`pt_render.rs:813-827`）；`pt_destroy_assets` 先 AS 后 buffer/memory（`pt_assets.rs:738-762`）；`pt_refresh_dset` 的 `prop_attr_buf` 有 null 守卫（`678-691`）；`pt_prop_tris_admitted` 的 4 条准入（`777-793`）与 400k cap 生效。**例外见 UR-02/UR-11/UR-12。**
10. **固定函数/POD 布局**：`bytemuck_bytes` 的 5 个调用点均为 `[f32;N]` 或 `SkyPush`（无 padding）；`CameraUniform`/`LightUniform`/`InstanceData`/`HudVertex` 均 4 字节对齐、全 f32/Mat4，`size_of` 断言覆盖；`AccelerationStructureInstanceKHR` 该实例字段总 64B 无 padding（但缺显式断言/SAFETY，见上表）。
11. **Drop 中已正确/已补的项**：`wall_image/wall_memory/wall_image_view` 已在 `drop.rs:486-524` 补齐（本次审查期间由 lead/其他分身补；`audit_vk_resources.py` 现在 0）；`scene_*`/`msaa_*`/`hud_render_pass`/`hud_glass_*`/`menu_blur_*`/`shadow_*`/`soldier_joint_*`/`soldier_*`/`prop_attr_*`/`prop_sh_*`/`terrain_lods`/`instance_buffers`/`screenshot_*` 均有对应清理或守卫；`shadow_framebuffer` 在 `shadow_render_pass` 之前销毁（静态那半是对的）；`hud_framebuffers` 在 `hud_render_pass`/`swapchain_image_views` 之前销毁。
12. **`vkFreeMemory` 时映射内存**：Vulkan 规范规定「If a memory object is mapped at the time it is freed, it is implicitly unmapped」——因此 `uniform_mapped`/`instance_mapped`/`hud_mapped`/`gun_mapped` 等在 Drop 未显式 `unmap_memory` **不是** VUID/UB；未作为问题上报（`drop.rs:211-216` 的空循环只是死代码，UR-22）。
13. **`gpu_caps.rs`**：`p_next` 链（features2/properties2/device create）指向局部结构，均在调用期间存活；探测 device 成功/失败路径都 `destroy_device`；`CStr::from_ptr` 读 Vulkan 固定 NUL 终止字符数组，合法。
14. **`ray_tracer.rs`**：无 `unsafe`；`box_triangles` 写满 192 个 f32 有 `debug_assert_eq!(i, out_verts.len())`（`ray_tracer.rs:61-63`）；`box_indices` 固定 36；`PtParams::pack` 固定 7×vec4=112B，与 PT push constant 112B 对齐。未发现该文件内存安全问题。
15. **`init_headless_target`**：销毁旧 headless 图前不 `wait_idle`，但当前唯一重建入口 `try_recreate_swapchain` 开头已 `wait_idle`（`swapchain.rs:670-673`）；首次构造无旧图。属调用方依赖（UR-23）。

---

## 4. 覆盖清单

| 文件 | 读法 | 主要发现 |
|---|---|---|
| `src/engine/renderer.rs` | 通读类型/常量/断言块/字段定义、`vulkan_debug_callback`、drop & submodule 声明（`1-180, 380-460, 510-1000, 990-1395`）；字段处按需查 | UR-20、UR-22；UR-05 字段证据 |
| `renderer/drop.rs` | **全文**（543 行，含 16:27 更新） | UR-04、UR-05、UR-17、UR-22 |
| `renderer/frame.rs` | **全文**（1077 行） | UR-03（等待点）、UR-06、UR-14、UR-23；其余同步/超时 OK |
| `renderer/swapchain.rs` | **全文**（802 行） | 生命周期/重建顺序核对；UR-05 证据；UR-23 |
| `renderer/device.rs` | 通读 `1-260, 260-560, 560-780, 820-1150`；初始化字段、`init_*` 调用顺序、debug callback 注册、`create_shader_module`、`create_*_buffer`、`CmdBufferGuard` | UR-01、UR-17、UR-18（调用序/被吞错误） |
| `renderer/descriptors.rs` | **全文**（640 行） | UR-03、UR-22；池计数/布局 OK |
| `renderer/record.rs` | **全文**（1682 行） | UR-10、UR-16；命令/屏障/绘制绑定复核；FFI 直调 OK |
| `renderer/shadow.rs` | **全文**（1032 行） | UR-04（结构）、UR-18（module leak）、UR-05/UR-10 证据；影子布局/屏障 OK |
| `renderer/pipelines.rs` | 通读 `1-570`、`560-1189`、`1180-1689`（含 render pass、scene/msaa/depth、各 pipeline、HUD、sky/rain） | UR-01、UR-03、UR-10、UR-18；错误路径泄漏 |
| `renderer/geometry.rs` | 通读 `1-310`、`300-600`、`600-963`（含 ground field、SIMD morph、terrain LOD、instance buffer） | UR-08、UR-16；morph/实例容量复核 |
| `renderer/instances.rs` | **全文**（1293 行） | UR-16；cull 并行/槽位/上限核对 OK |
| `renderer/parts.rs` | 通读 `1-80`、`240-460`、`470-700`、`700-1000`、`1000-1180`、`1180-1471`（NPC/枪/道具/chunk/LOD/士兵/写入 helper） | UR-02（写格式）、UR-07、UR-15、UR-19、UR-22 |
| `renderer/textures.rs` | 通读 `1-490`、`490-980`、`1070-1140`（`create_sampled_image`/`init_texture`/皮肤/地面/图集/wall/menu_blur）；`980-1070` 只扫 unsafe 行 | UR-13、UR-05（wall 历史）；采样器/布局 OK |
| `renderer/pt_assets.rs` | **全文**（822 行） | UR-02、UR-11、UR-12、UR-19；PT 容量/AS OK |
| `renderer/pt_render.rs` | **全文**（831 行） | UR-02、UR-09、UR-11、UR-12、UR-19；PT 路径/屏障复核 |
| `renderer/ssao.rs` | **全文**（455 行） | UR-01、UR-18；SSAO 资源销毁（UR-05） |
| `renderer/gpu_layout.rs` | **全文**（301 行） | UR-16、槽位/容量/断言核对 OK |
| `renderer/helpers.rs` | 通读 `1-860` + 关键函数；grep `unsafe`/`from_raw_parts` | UR-21；`frame_action`/`abort_after_acquire`/`swapchain`/`plan_prop_buffer` 复核 |
| `renderer/tests_vk.rs`、`tests_geom.rs`、`tests_gpu.rs`、`tests_vk_side.rs`、`tests_support.rs` | **未作为生产代码审查**；仅 grep 相关判据（`abort_after_acquire`、ssao、instances、descriptor 池、像素 blit 等）与参考 | 判据覆盖缺口：UR-01（无 MSAA+SSAO 测试）、UR-03（无 HUD buffer 判据）、UR-04/05（无 drop 顺序/清单判据）、UR-06（`abort_after_acquire` 计数判据抓不到新早退点）、UR-02（无 stride 判据） |
| `src/engine/ray_tracer.rs` | 通读 `1-180`、`250-310`，grep `unsafe`（0 命中）；测试未逐条 | 无 unsafe；`box_triangles` 长度断言 OK |
| `src/engine/gpu_caps.rs` | **全文**（213 行） | pNext 链/`CStr::from_ptr` 的 SAFETY 缺口（上表）；逻辑 OK |
| `tools/audit_vk_resources.py` | 运行两次（审查开始/结束） | 开始 3 条（wall_*），结束 0；局限：只扫顶层字段 |

**未覆盖/未验证**：
- 未运行 `cargo build/test`、`RV3D_VALIDATION=1`、冒烟/截图、`spv_check` 等（按任务纪律由 lead 独占）。
- 未审 `build.rs` 的 WGSL/GLSL 源码（只把它当作 `renderer` 的常量/槽位/布局假设来源；相关数字均以本仓 `renderer.rs`/`build.rs` 注释与测试声明为准）。
- 未逐条审 4 个 `tests_*.rs` 的判据有效性（但注意到上述关键缺口）。
- `pt_assets.rs`/`pt_render.rs` 的 PT 着色器 `pt_panorama.glsl` 未读；`PT` 视觉/设备行为未运行验证。
- Android 真机、实际驱动句柄复用行为、`VUID` 具体编号均标 **NEEDS-RUNTIME**。

---

## 5. 建议修复顺序（给 lead）

1. **UR-01**（启动 panic，`RV3D_MSAA=1`/Android）——一行门控 + 单测，最优先。
2. **UR-05**（Drop 漏项，确定 VUID-vkDestroyDevice-device-05137）——把 `destroy_swapchain` 与 Drop 的重复清单收敛到一份并补 `depth_resolve/ssao/chunk/prop_lods`；顺手按 UR-04 调换 `shadow_dyn_framebuffer`（与注释一致，零成本）。
3. **UR-02**（PT stride 32→44）——低风险高收益；改两处 + compile-time 判据。
4. **UR-03 + UR-08 + UR-09**（在飞帧 host/device 竞争）——HUD 最确定；地形/PT 按是否常开再加 per-slot 或等待。建议先加「写共享映射缓冲前必须等齐/用 per-slot」的源码判据，防止再有第四个。
5. **UR-06 + UR-07**（acquire 后早退/失败路径状态）——可先用 `abort_after_acquire` 统一出口与最小回退「失败就置计数为 0」止血。
6. **UR-10**（headless overlay/PT 布局）——若当前验证流程不开这些组合可排后，但修法应统一走 `swapchain_final_layout`。
7. **UR-11/12/13/14/15/16/18/19** ——错误路径/潜在资源与容量问题，按“换关/出错会漏多少”排；UR-17 已核对为**非 bug**（null handle 合法），仅风格统一。
8. **UR-20/21/22/23** ——SAFETY 注释/规范整理与已知取舍，建议与对应代码改动放在同一提交，避免只补注释不改行为的“看起来修了”。

> 本报告所有 `file:line` 均为 `read` 工具输出行号；`drop.rs` 若再被改动，行号可能整体位移，请以 `drop.rs` 内函数/字段名定位。
