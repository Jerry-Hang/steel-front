# Steel Front — 注释 / 规范 / 文档一致性审查报告

- 任务：`task-4`（comments-norms）
- 日期：2026-12-15
- 审查范围：`src/**/*.rs`（121 个文件，当前 read-tool 合计 112,712 行；含 `launcher/src/*.rs` 6 文件）的注释、rustdoc、`#[allow]`、TODO/FIXME；对照 `AGENTS.md` / `docs/HANDOFF-2026-11-25.md` / `docs/ENGINE-PLAN.md` 中仍生效的约束。
- 方法：只读 `read` / `grep`；**未运行 cargo / git / build / test，未修改 `src/` 或 `launcher/src/`**。只跑了只读夹具：`python tools/judge_audit.py`、`python tools/cite_audit.py`。
- 行号说明：行号以本轮 `read` 为准（2026-12-15 16:10–16:45）。审查期间 `src/engine/renderer/tests_geom.rs`、`src/engine/renderer/device.rs`、`ssao.rs`、`helpers.rs`、`src/engine/cpu.rs`、`src/audio_out.rs`、`src/engine/aipc.rs`、`src/engine/renderer/drop.rs` 被其他分身并发改动（mtime 16:22–16:40）；这些文件的个别行号可能漂移，定位时以本报告的**引文 / 符号名**为准。本报告引用的主要文件（`lib.rs`/`ui.rs`/`audio.rs`/`lighting.rs`/`parts.rs`/`editor.rs`/`mode.rs`/`plugin.rs`/`net.rs`/`asset_*.rs`/`tex_atlas.rs`/`procedural.rs`/`game.rs` 等）本轮未被改动。
- 统计口径：`#[allow]` 统计同时计入 `#[allow(...)]` / `#![allow(...)]` 与 `#[cfg_attr(..., allow(...))]`；注释里出现的 `#[allow(...)]` 字样不算（`grep` 文本计数会多算，见 §5）。

---

## 0. 结论摘要（按处理价值排序）

1. **`net.rs` 的协议头与「未做」清单已明显落后于代码**：`SnapshotD(0x11)` / `SnapAck(0x12)` / `Resume(0x13)` / `InputAck(0x14)` / `SnapshotQ(0x10)` 与 S2 握手（Challenge/JoinProof/Welcome/Sealed）均已实现并接到 `game/net.rs`；但模块头仍写「会话恢复未做」「快照增量压缩未做」，`net.rs:152` 与 `game/net.rs:302` 还把「重连」写成后续 TODO。`AGENTS.md:581` 的未结案 #3 同样把这两项列为「未做」。
2. **`ui.rs` 有 4 个可独立修复的口径错误**：`resolution_index` 写「0..=3」而 `RESOLUTIONS` 有 5 档；`settings_selection` 写「5..=11」而键位行已是 `5..=12`；`cycle_resolution` 的文档漏了第 5 档 `2560x1600`；5 个「预留：尚未接入 main.rs」的 rebind 方法其实已在 `app_events.rs` / `game/player.rs` 接线。
3. **`renderer.rs` 模块头还是「旋转的带纹理立方体」时代**；更硬的是 `renderer.rs:43` 的编译期断言消息写「32B」，而断言本身与 `gpu_layout.rs:74-82` 都已是 **44B（pos/color/uv/normal）**。`renderer.rs:989` 还写 GPU 骨骼「暂未接顶点着色器」——实际 `SKIN_VS_SPIRV` 主/阴影管线与 `@binding(14)` 都已接。
4. **士兵段数有 5 份互相矛盾的注释**：`parts.rs` 头写 15 段、行 48/107 写 17 段、行 30/40 写 9 盒 + 8 圆柱；实际是 **18 段 = 10 盒 + 8 圆柱 + 0 球**（`tests_gpu.rs:477-484` 的断言已钉死）。`renderer.rs:510` 甚至写「7 段积木人」，`gpu_layout.rs:181` 写「15 段/人 × 8 NPC = 120 段」。
5. **「功能尚未接线」类模块头大面积过期**：`asset_texture.rs`（「完全不读 GLB images / 上屏是下一步」）、`asset_source.rs`（「待接 Android AAssetManager / 未覆盖 PropSet::load_dir」）、`tex_atlas.rs`（「现在只被测试使用 / 接上后删 allow」）、`procedural.rs`（「测试与 renderer 共用」）、`mode.rs`（「暂停不接线」）、`plugin.rs`（「将来的 AI 接口」「还不负责画」）都与当前接线相反。
6. **`lighting.rs:13` / `:245` 的 UBO 大小 352 字节是旧值**：`LIGHT_UBO_SIZE = 400`（`:22-23`），并有 `size_of::<LightUniform>() == 400` 的编译期断言（`:328`）与单测（`:932`）。
7. **`lib.rs` 的鼠标注释仍称「捕获态一律由 XInput2 raw 相对增量驱动」**：Windows 上 `RAW_MOUSE_MOTION = false`，实际走 `Confined` + `CursorMoved` 绝对位置路径（`app_window.rs:28, 108-121`）。另有 `lib.rs:118-119` 一条**孤儿 rustdoc**（`RAW_MOUSE_MOTION` 已搬到 `app_window.rs`，文档会并进 `FRAME_BUDGET`）。
8. **`#[allow]` 实测 91 条属性 / 80 条 dead_code**（`src` + `launcher`；AGENTS 写 95 / 88）：5 条 crate 级 `#![allow(dead_code)]` 的模块都已有生产调用；`audio.rs:1224` 的 `play_shot` 有生产调用（`game/weapons.rs:227`）→ 该 `#[allow]` 确定陈旧。10 条 clippy allow 在当前 `Cargo.toml`（`complexity = allow`）下是冗余的，其中 `app_render.rs:439` 还**错位**到了 0 参数函数上并破坏了 `build_world_markers` 的 rustdoc。
9. **「判据名」引用多处失效**：至少 8 处注释引用的测试名已改名/找不到；`tex_atlas.rs` 声称的 2 条源码扫描判据（`binding_and_pool_count_are_in_sync`、`tex_atlas_v_direction_matches_the_image_rows`）在全仓不存在。`cite_audit.py` 当前报 **10 条 Tier-1 ghost**（全在 PROGRESS.md）。
10. **数字口径**：`lib.rs:539` / `app_render.rs:938,942` 的 AK-12M 枪模体积仍按 32B/顶点算（2.0MB / 2.3MB / 4.6MB）；改成 44B 后应为约 3.1MB / 克隆+上传约 6.2MB。`font_cjk.rs:13` 的表条目写 1,580，实际 1,595（`cjk_glyphs.rs:8` 与文件条目数一致）。
11. **`AGENTS.md` 模块地图整体过期**（`lib.rs 5761` 实为 1066；`net.rs 2412` 实为 5857；`renderer.rs 1199+19` 实为 1395+22 文件；「两个模块树 40 文件全部 ≤ 1200 行」不成立）；`HANDOFF-2026-11-25.md:87` 的「GPU 逐顶点蒙皮 = P4 唯一缺口」也已被实现。
12. **唯一 `# Safety`** 在 `audio_out.rs:412-415`；非渲染器 FFI/unsafe 代表项（`launcher/src/main.rs:205` 的 `unsafe fn app() -> &'static mut App`、`simd.rs` 的 `unsafe fn` 核、`cpu.rs` / `app_window.rs` / `syscfg.rs` / `android_log.rs` 的裸 FFI）缺安全契约注释，详见 §7。

---

## 1. 与代码矛盾 / 过期 / 误导的注释（按文件）

> 格式：**位置** · 严重度 · 现注释 → 事实/冲突 → 建议替换文案。

### 1.1 `src/lib.rs`

**F-01 [疑似错误] `src/lib.rs:106-110`、`:930-931` — 鼠标捕获路径写错（对 Windows 是反的）**
- 现注释（106-110）：「捕获态视角由 DeviceEvent::MouseMotion（XInput2 raw 相对增量）驱动，不适用此像素阈值（raw 位移单位是设备原始计数…）」；`930-931`：「捕获态视角一律由 XInput2 raw 相对增量驱动」。
- 事实：`app_window.rs:27-30` 明确 `#[cfg(target_os = "windows")] RAW_MOUSE_MOTION = false`；`cursor_grab_plan`（`app_window.rs:112-121`）在 `raw_motion=false` 时走 `(false, confined_ok())`，Windows 捕获态是 `Confined` + `CursorMoved` 绝对位置路径。`lib.rs:930` 的「一律 raw」与鼠标安全协议（AGENTS 铁律 C）直接矛盾。
- 建议：
  - 106-110 改为：「非捕获态拖拽路径用绝对位置（上限 512px，超限视为光标传送）；捕获态在 Windows 走 `Confined` + `CursorMoved` 绝对位置，只有 `RAW_MOUSE_MOTION=true` 的平台才走 raw 相对增量（见 `app_window.rs::RAW_MOUSE_MOTION` / `cursor_grab_plan`）。」
  - 930-931 改为：「捕获态视角按平台决策：Windows = Confined + 绝对位置；非 Windows 才用 Locked + raw 相对增量。」
- 证据：`app_window.rs:28, 106-121, 756-771`（文件头长注释已解释 winit 0.30 Windows 不投递 `MouseMotion`）。

**F-02 [规范/过期] `src/lib.rs:118-119` — 孤儿 rustdoc 会污染 `FRAME_BUDGET` 的文档**
- 现注释：「`/// 本平台是否会投递 DeviceEvent::MouseMotion（raw 相对增量）。` `///`」然后空行，紧接 `121-126` 的 `FRAME_BUDGET` 文档；`RAW_MOUSE_MOTION` 常量现在 `app_window.rs:28-30`。
- 事实：Rust 会把中间只隔空行的连续 doc comment 都挂到下一个 item 上，所以 `FRAME_BUDGET` 的 rustdoc 开头会多出一句 mouse-motion 说明；该注释已无对应 item。
- 建议：删除 118-119（其内容并入 `app_window.rs::RAW_MOUSE_MOTION` 的文档，那里已有等价说明）。

**F-03 [过期] `src/lib.rs:833` — 「中文字形按需惰性生成 / GDI 光栅化」已不存在**
- 现注释：「中文字形按需惰性生成（font_cjk 缓存）；不预填充——GDI 光栅化会阻塞启动首帧」。
- 事实：`font_cjk.rs:1-17` 明确是仓内预烘焙的 Noto Sans SC 12×12 点阵、`glyph()` 做二分查表（`font_cjk.rs:39-47`），无 GDI、无惰性生成；`ui.rs:2101-2103` 也已修正为「纯查表、无系统字体依赖、无 GDI」。
- 建议：「中文字形来自仓内预烘焙的 Noto Sans SC 12×12 点阵表（`engine::cjk_glyphs` / `font_cjk::glyph` 二分查找）；无 GDI/系统字体，启动期无字形生成开销。」

**F-04 [过期/文案] `src/lib.rs:837` — 启动日志仍写「二战FPS游戏引擎」**
- 现字符串：`log::info!("  二战FPS游戏引擎 - Rust + Vulkan");`
- 事实：`AGENTS.md:27-29` 明确项目是 **21 世纪架空世界观**，旧版误写「二战题材」是已纠正事故；全仓 `grep 二战` 只剩音频/跳跃/此日志等少量遗留（见 F-30）。
- 建议：`log::info!("  现代大战场 FPS 引擎 - Rust + Vulkan");`（全仓只有这一处该字符串，无测试/脚本匹配它）。

**F-05 [过期] `src/lib.rs:539-541` — AK-12M 枪模字节数仍按 32B/顶点算**
- 现注释：「AK-12M = **63283 顶点 × 32B = 2.0MB** + 70479 索引 × 4B = 282KB ⇒ 每帧约 4.6MB 的无效搬运」。
- 事实：`Vertex` 自画质 M2 起为 **44B**（`gpu_layout.rs:64-82`，`renderer.rs:41-44` 断言 44）。63283×44 = 2,784,452B ≈ 2.78MB；+281,916B ≈ **3.07MB**；克隆+上传约 **6.1MB**（旧 4.6MB 是 2.3MB×2）。
- 建议：「AK-12M = 63283 顶点 × 44B ≈ 2.78MB + 70479 索引 × 4B ≈ 0.28MB ≈ **3.1MB**；上游再返回一份副本 ⇒ 每帧约 **6.2MB** 的无效搬运。」

**F-06 [过期] `src/lib.rs:136-137`、`:175`、`:939-940` — 旧行号 / 旧文件**
- `136-137`：「6.0 m/s（`game.rs:68` PLAYER_SPEED）」→ `PLAYER_SPEED` 现于 `engine/game.rs:75`；`move_first_person` 现于 `engine/game/player.rs:189`。
- `175`：「`game.rs move_first_person`」→ `game/player.rs::move_first_person`。
- `939-940`：「无头回环集成测试在 net.rs / game.rs」「本文件 2579 起的 `entity_state_at`」→ 本文件仅 1066 行；`entity_state_at` 定义在 `net.rs:2891`，消费点在 `app_render.rs:793, 1650`；重连在 `game/net.rs::step_net_client`。
- 建议：按 §3 的映射表统一改；`lib.rs:940` 可写成「远端实体插值渲染（`app_render.rs` 用 `entity_state_at`）与断线重连/会话恢复（`game/net.rs`）已接线」。

**F-07 [过期] `src/lib.rs:847-870` 附近 — 后端选择的 Linux 注释仍准确，但 `:930` 的 XInput2 说法与 Windows 实际相反**（已并入 F-01；此处提示交叉引用）。

**F-08 [规范] `src/lib.rs:193-198` 等 `GUN_*` 注释 — 仍把 `fp_gun_matrix` 称「必须改两处」**
- 这属于「已知且被接受的重复」（`GUN_HIP_DEPTH_M` 与 `fp_gun_matrix` 的 `hip_pos.z`），并非错误；但既然 `app_gun.rs:243` 的 `hip_pos` 是直接字面量 `-0.60`，建议至少把「改一处必须改两处」升级成一个单测/常量引用（`app_gun.rs` 直接 `use crate::lib?` 不可；可把常量移到 `app_gun` 并让 `lib.rs` 引用）。本轮只标规范建议，非阻塞。

### 1.2 `src/engine/renderer.rs` / `renderer/parts.rs` / `gpu_layout.rs` / `instances.rs` / `tests_gpu.rs`

**F-09 [过期] `src/engine/renderer.rs:1-5` — 模块头还是 MVP 立方体时代**
- 现注释：「使用 ash 0.38 初始化 Vulkan，渲染一个旋转的带纹理立方体。包含完整的 Vulkan 管线生命周期管理。已接入 MVP Uniform Buffer（model/view/proj）与深度缓冲。」
- 事实：模块现在是完整渲染器（mesh/传统双路径、阴影双图、SSAO、PT、GPU 蒙皮、实例场、HUD/玻璃/截图/无头），`CameraUniform` 字段为 view/proj + lod_params + prev_view_proj + debug_params（`gpu_layout.rs:5-11`），早已不是 MVP 立方体。
- 建议：「Vulkan 渲染器模块（ash 0.38）。主路径 VK_EXT_mesh_shader + 传统 VERTEX/FRAGMENT 回退；覆盖交换链/管线/阴影/SSAO/PT/GPU 蒙皮/实例场；子模块在 `renderer/*.rs`，本文件保留 `Renderer` 类型、常量与再导出。改 pipeline/shader/swapchain 前先跑验证层（见 AGENTS 铁律 B）。」

**F-10 [疑似错误] `src/engine/renderer.rs:41-43` — 44B 断言的消息还写着 32B**
- 现代码：`assert!(std::mem::size_of::<Vertex>() == 44, "Vertex 必须是 32B（pos@0/color@12/uv@24）：管线步长与着色器取属性都按它写死")`
- 事实：`gpu_layout.rs:74-82` 明确写「旧注释把步长写成 32 字节、属性只有 pos-color-uv … **已过期**」；`Vertex` 已有 `normal`（`gpu_layout.rs:67-73`），`build.rs:112-115` 取 `position/color/uv/normal`。这条消息在断言失败时（或读 panic 的人）会把排查引向错误步长。
- 建议：`"Vertex 必须是 44B（pos@0/color@12/uv@24/normal@32）：管线步长与着色器取属性都按它写死"`。

**F-11 [过期] `src/engine/renderer.rs:989-998` — GPU 骨骼「暂未接顶点着色器」已不成立**
- 现注释（989）：「GPU 骨骼变换第 2 步：每在飞帧一份固定上限关节矩阵存储缓冲（暂未接顶点着色器）。」
- 事实：`pipelines.rs:818-856` 建独立 `SKIN_VS_SPIRV` 管线（顶点属性含 `SoldierSkinAttr`），`descriptors.rs:113` 与 `shadow.rs:263` 声明/绑定 `@binding(14)` 关节矩阵；`frame.rs:629` 每帧 `upload_soldier_joints()`；`record.rs:990` / `shadow.rs:809` 按 `gpu_skin_enabled` 选 skin 管线；`tests_geom.rs` 有 `soldier_skin_pipeline_isolates_descriptor_pool_and_existing_shaders` 等判据。
- 建议：「GPU 骨骼变换已接顶点着色器：主/阴影 skin 管线绑定 `@binding(14)`（`renderer/pipelines.rs` / `shadow.rs`），每在飞帧一份关节矩阵缓冲、由 `upload_soldier_joints()` 写入；`RV3D_NO_GPU_SKIN=1` 回退 CPU 路径。」

**F-12 [过期] `src/engine/renderer.rs:510` — 「7 段积木人」**
- 现注释：「由 main.rs 从游戏 AI 状态转换而来，经 `set_npc_visuals` 展开为 7 段积木人实例数据。」
- 事实：源文件自己的后文已多次写「18 段箱体」（`parts.rs:284, 288, 316, 356, 365, 1263` 等）；`soldier_part_matrices` 返回 10 盒 + 8 圆柱 + 0 球 = 18 段（`tests_gpu.rs:477-484`）。
- 建议：「经 `set_npc_visuals` 展开为 18 段人形士兵实例（10 盒 + 8 圆柱；GLB 可用时改走单个网格实例）；由 app_render 传入位置/朝向/配色/动画态。」

**F-13 [疑似错误/数字簇] 士兵段数：`parts.rs:7, 15, 30, 40, 48, 107` + `instances.rs:669` + `gpu_layout.rs:181-183` + `tests_gpu.rs:470`**
- 现注释：
  - `parts.rs:7`：「15 段人形士兵（大腿/小腿/脚/骨盆/胸/颈/头/上臂/前臂/枪）」
  - `parts.rs:15`：「返回 (盒体组, 圆柱组, 球体组) 三段实例：躯干/脚/枪为盒体，四肢为圆柱，头为球体」
  - `parts.rs:30`：「本表 = 9 盒 + 8 圆柱（2295 / 2040，分别占 75% / 66%）」；`:40` 同样「9 盒 + 8 圆柱」
  - `parts.rs:48` / `:107`：「17 段共用一个 tint」「顺序严格对应上面的 17 段」
  - `instances.rs:669`：「15 段/人（尸体 15 段）」
  - `gpu_layout.rs:181-182`：「人形 15 段/人 × 8 NPC = 120 段…三几何区：盒（躯干/脚/枪）、圆柱（四肢）、球（头）」
  - `tests_gpu.rs:470-471`：「盒 9（脚×2/骨盆/胸廓/背心/头/头盔/枪身/枪托）+ 圆柱 8 = 17」
- 事实：`parts.rs:54` 的表是 `[...; 18]`，实际 **10 盒（脚×2/骨盆/胸廓/背心/头/头盔/枪身/枪托/背包）+ 8 圆柱 + 0 球 = 18 段**；`tests_gpu.rs:477-484` 的断言就是 10 / 8 / 0 / 18。`parts.rs:98-99` 自己写着「背包…盒预算 9→10，10×255 = 2550/3072 = 83%」；`gpu_layout.rs:183` 的注释也写「128v128 + 尸体/存活混合实测峰值 2220」，不是 8 NPC。尸体是 14 段人体 + 枪 = 15 段（`dead_part_matrices`，`:188-203, 226-235`）。
- 建议：
  - `parts.rs:7`：「计算一名 NPC 的 18 段人形士兵实例（10 盒 + 8 圆柱；无球体段）…」
  - `parts.rs:15-16`：「返回 (盒体组, 圆柱组, 球体组)；本版本头/躯干/枪为盒体、四肢为圆柱、球体组为空（保留分区以兼容槽位布局与旧路径）」
  - `parts.rs:30`：「本表 = 10 盒 + 8 圆柱（2550 / 2040，占 3072 的 83% / 66%）」；`:40` 同步；`:48`、`:107` 改「18 段」。
  - `instances.rs:669`：「18 段/人（尸体 15 段 = 14 段人体 + 枪）」
  - `gpu_layout.rs:181-182`：「NPC 每几何区段数上限：18 段/人（10 盒 + 8 圆柱 + 0 球；压力模式 255 人 ⇒ 盒 2550/3072 = 83%，圆柱 2040/3072 = 66%）…」；并说明球区保留但当前 0 段。
  - `tests_gpu.rs:470`：「三几何分组：盒 10（…含背包）+ 圆柱 8（四肢）+ 球 0 = 18」
- 附：`parts.rs:8` 写「总高约 1.78m」而 `:28` 写「~1.79m」、`:78` 算到 1.795m；建议统一为「~1.795m」。

**F-14 [规范/疑似错误] `src/app_render.rs:432-450` — `#[allow]` 与 rustdoc 挂错对象**
- 现状（原文顺序）：`432-438` 是 `build_world_markers` 的文档；`439` 是 `#[allow(clippy::too_many_arguments)]`；`440-445` 是 `city_chunks_enabled` 的文档；`446-450` 是 `fn city_chunks_enabled() -> bool`；`452` 才是 `fn build_world_markers(...)`（5 个参数）。
- 事实：外层属性/文档注释都会挂到**下一个 item** 上，所以现在 `build_world_markers` 的文档与 `city_chunks_enabled` 的文档被合并挂到 `city_chunks_enabled`（0 参数）上；`#[allow(too_many_arguments)]` 也落在 0 参数函数上，对 5 参数的 `build_world_markers` 根本不需要（clippy 默认阈值 7，且 `Cargo.toml` 已 `complexity = allow`）。
- 建议：把 `city_chunks_enabled` 连同 `440-445` 的文档移到 `build_world_markers` 之前（或之后）；`#[allow(clippy::too_many_arguments)]` 直接删除；确认 `build_world_markers` 的文档回到它正上方。这样 `cargo doc` 不再把两段文档拼在一起。

**F-15 [过期/行号] `src/app_render.rs:557` — `renderer.rs:1019 obstacle_model` 行号错误**
- 现注释：「`renderer.rs:1019 obstacle_model` 用 `scale = half / tmpl`」。
- 事实：`fn obstacle_model(ob: &MapObstacle)` 现在 `engine/renderer.rs:441`；`renderer.rs` 仅 1395 行，不存在 1019 行的该函数。
- 建议：「`renderer.rs:441 obstacle_model` 用 `scale = half / tmpl`」（或只写 `renderer::obstacle_model`）。

**F-16 [过期/数字] `src/app_render.rs:938, 942` — AK-12M 克隆体积 2.3MB 按 32B 算**
- 同 F-05：63283×32 + 70479×4 ≈ 2.3MB 是旧步长；44B 后约 3.1MB（克隆+上传约 6.2MB）。
- 建议：两处数字统一改为「44B ⇒ ≈3.1MB」「每帧白克隆/上传约 6.2MB」。

### 1.3 `src/engine/lighting.rs`

**F-17 [疑似错误] `src/engine/lighting.rs:13`、`:245` — `LightUniform` 仍写 352 字节**
- 现注释：`:13`「vec4 对齐，共 352 字节」；`:245`「WGSL `LightUniform` 布局镜像（vec4 对齐，共 352 字节）」。
- 事实：`LIGHT_UBO_SIZE: usize = 400`（`:22-23` 列明 flags 16 + ambient 16 + directional 32 + 4×PointLight 192 + shadow 96 + weather 16 + env_params 16 + env_sky_tint 16 = 400）；`:327-328` 编译期 `assert!(size_of::<LightUniform>() == LIGHT_UBO_SIZE)`；`tests_geom` 外的光照单测 `:929-938` 写「尺寸也从 352 增到 368 再增到 400」。
- 建议：`:13` 与 `:245` 均改「共 **400** 字节（`LIGHT_UBO_SIZE`；weather/env 加入后由 352 增至 400）」；`352` 只在历史说明里保留。

### 1.4 `src/engine/editor.rs`

**F-18 [过期] `src/engine/editor.rs:6-12` — 模块头仍停留在 P3b 第一版**
- 现注释：「这一版只做"能看见场景里有什么、哪一个是选中的"…行数超出面板高度时显示剩余条数（**不滚动**，滚动等鼠标输入接线之后再加）。刻意不做的事：不做拖拽重排、不做多选、不做右键菜单…」
- 事实：`editor.rs` 已有 `TreeFilter`（`:337-364`）、`clamp_scroll` / `tree_window` / `scroll: usize` 参数（`:41-42, 374-380`）、`panel_quads_multi` 与 `toggle_or_set_selection`（`:58-102`）、`EditorDrag`（`:547`）、`InspectorNumericEdit`（`:806`）；HANDOFF §4 也列出过滤/滚动/多选/gizmo。当前实际仍不做的只有「拖拽重排、右键菜单」（可保留）。
- 建议：「编辑器壳：场景树 + 检视面板（P3b/P3h/P3i 起）。已有过滤（`F` / `editor.filter`）、滚动（`clamp_scroll` / `tree_window`）、多选（Ctrl 加选 / `scene.select_many`）、数值编辑（`InspectorNumericEdit`）、gizmo 拾取与拖拽/旋转/缩放。绘制复用 `ui.rs` 的 quad + 点阵字，不引 egui。仍不做：拖拽重排、右键菜单。」

### 1.5 `src/engine/mode.rs`

**F-19 [疑似错误/过期] `src/engine/mode.rs:11-12` — 暂停语义与接线状态都写反了**
- 现注释：「**暂停**（`Play` + `paused`）：推进但时间步为 0 —— 单帧步进调试用（本次不接线，先留语义与判据，接线等编辑器壳做按钮时再加，避免"死代码"）。」
- 事实：`SimControl::next_step`（`:94-116`）在 `paused` 且 `pending_steps == 0` 时返回 `(false, 0.0)`（**根本不推进**）；`pending_steps > 0` 时返回 `(true, FIXED_STEP_DT)`（1/60s）；`time_scale` 只缩放松弛帧 dt。它已接线：`app_init.rs:264` / `lib.rs:580` 持有 `sim: SimControl`，`app_update.rs` 用 `self.sim.next_step`，`plugin.rs:1364-1418` 提供 `sim.pause` / `sim.resume` / `sim.step` / `sim.time_scale`，且 `plugin.rs:4517-4625` 与 `app_assets.rs:600-631` 有判据。
- 建议：「**暂停**（`Play` + `paused`）：本帧不推进（`next_step` 返回 `(false, 0.0)`）；`sim.step` 置 `pending_steps` 后每次推进固定 `FIXED_STEP_DT = 1/60s`；`sim.time_scale` 缩放非暂停帧的 dt。已接线（`app_update::update` 调 `SimControl::next_step`，命令见 `plugin.rs` 的 `sim.*`）。」

### 1.6 `src/engine/plugin.rs`

**F-20 [过期] `src/engine/plugin.rs:7-12` — 「将来的 AI 接口」与「三张表」的字段名**
- 现注释：「`commands`：具名命令 —— 编辑器按钮、`RV3D_PLUGIN_CMD` 诊断、**将来的 AI 接口**调的都是同一张表里的同一个函数」「`names`：注册了哪些插件」。
- 事实：AI 控制面（`engine/aipc.rs`）已存在，命令经 `app_update.rs:261`（pump 的 exec 闭包）与 `app_events.rs:50`（按键命令）调 `self.plugins.run_command`；`PluginRegistry` 的字段是 `systems` / `commands` / `plugins`（`:231-235`），没有 `names` 字段（`plugin.list` 输出名）。
- 建议：「三张表：`systems`（按阶段执行的每帧系统）、`commands`（编辑器按键 / `RV3D_PLUGIN_CMD` / AIPC `CMD` 共用，入口见 `app_events.rs:50`、`app_update.rs:179,261`）、`plugins`（已注册插件名，`plugin.list` 列出）。」

**F-21 [过期] `src/engine/plugin.rs:1159-1160` — 「scene.instantiate 还不负责画」**
- 现注释：「这一步做的是"场景里记住用的是哪个模型 + 尺寸与资产一致"…**还不负责画**（渲染要等 `SceneDrawItem` 接上网格引用，那是下一步）。」
- 事实：带 mesh 的场景实体已走 GLB 道具管线：`SceneView::extract_for_camera` 跳过 `mesh_of(id).is_some()` 的实体（`scene_view.rs:43`），`app_render.rs:241-297` 的 `scene_prop_placements` 把它们转成 `PropPlacement`（继承世界变换、tint、atlas 槽位/缩放），由 props 管线绘制；`tests` 中有 `scene_view_skips_mesh_bound_entities_for_prop_pipeline`。
- 建议：「已接线：带 mesh 的实体由 `app_render.rs::scene_prop_placements` 转 `PropPlacement` 走 GLB 道具管线（继承上层世界变换与图集槽位）；`SceneView` 有意跳过它们，避免真模上再叠方块代理。」

### 1.7 `src/engine/asset_texture.rs`

**F-22 [过期/误导] `src/engine/asset_texture.rs:3-6` — 「完全不读 GLB 的 images/textures / 上屏是下一步」**
- 现注释：「现状（2026-11-25 起）：引擎的材质只有顶点色 + 程序化贴图，**完全不读 GLB 的 `images` / `textures` / `materials[].pbrMetallicRoughness.baseColorTexture`**。本模块先把"能读出来、能解码、能验证"做完整（纯 CPU，不碰渲染管线），上屏是下一步的事…」
- 事实：`parse_glb_textures` 已进入生产：`props.rs:252-260` 在 `RV3D_PROP_ATLAS_PACKED` 下解析内嵌贴图并调用 `tex_atlas::apply_prop_atlas_uvs`；`app_assets.rs:228-234` 解析士兵 GLB 贴图（目前只写日志）；`plugin.rs:598-664` 的 `asset.atlas_pack` 调 `parse_glb_textures` / `base_color_texture_of` 打图集；`renderer/textures.rs:933-965` 已把 `prop_atlas.png` 绑到 `PROP_ATLAS_BINDING = 12` 并在片元采样。
- 建议：「现状（2026-11-26 更新）：本模块负责从 GLB 内嵌 `bufferView` 解 PNG/JPEG 为 RGBA8。**已接入**：`asset.atlas_pack`（`plugin.rs`）与 `props.rs` 加载期 UV 重映射（`RV3D_PROP_ATLAS_PACKED`）经 `prop_atlas` binding 12 上屏；士兵 GLB 的 albedo 目前只解析并记录（`app_events.rs:258-262`），未进士兵着色器。不要再写"完全不读"或"上屏是下一步"。」

### 1.8 `src/engine/asset_source.rs`

**F-23 [过期] `src/engine/asset_source.rs:10-17` — 「待接 Android AAssetManager / 尚未覆盖 load_dir 与 GLB 字节读取」**
- 现注释：「实现进度：…⏳ 待接：Android AAssetManager 实现（真机阶段）。覆盖范围：`load_spirv` / `load_map` / GLB 探测。尚未覆盖（仍直接读盘）：`PropSet::load_dir`（目录枚举）、GLB 实际字节读取。」
- 事实：`AndroidAssetSource` 已实现（`:261-299`，`#[cfg(target_os = "android")] impl AssetSource`），`lib.rs:789-795` 在 Android 启动时 `install` 并打日志；`PropSet::load_dir` / `ChunkSet::load_dir` 已走 `asset_source::global()`（`props.rs:201-241, 698-718`）；GLB 字节读取使用 `src.read`（`props.rs:241`）与 `read_with_project_base`（`app_assets.rs:268`）。同文件 `:38-41` 自己也写着「现在把列举也纳入抽象」。
- 建议：「实现进度：✅ FsSource；✅ MemSource + `RV3D_ASSETS_FROM_MEMORY=1`；✅ Android `AndroidAssetSource`（`lib.rs` 按 cfg 安装）。覆盖：着色器/关卡/GLB 字节读取与 `PropSet`/`ChunkSet` 目录枚举。设计上不覆盖写盘（日志/截图/配置）。」

### 1.9 `src/engine/tex_atlas.rs`

**F-24 [过期 + allow 候选] `src/engine/tex_atlas.rs:33-36` — 「现在只被测试使用 / 接上后删 allow」**
- 现注释：「本模块**现在只被测试使用**：那是刻意的 —— 先写可执行契约，再动承重结构。接线（把模型贴图打进图集并置特征位）是下一步。**接上之后必须删掉下面那行 allow**…」+ `#![allow(dead_code)]`。
- 事实：生产已调用：`plugin.rs:606-629`（`PROP_ATLAS_GRID` / `GENERATED_ATLAS_PATH` / `is_authored_atlas_path` / `AtlasGrid::new`）、`props.rs:252-260`（`apply_prop_atlas_uvs` / `glb_has_texcoord`）、`plugin.rs:717,742`（`asset_texture::*` 配合 `pack_props_into_atlas`）。`renderer/textures.rs:933-965` 已加载 `prop_atlas.png` 到 binding 12。
- 建议：「本模块提供贴图图集契约与打包/重映射实现；**生产路径**：`asset.atlas_pack`（`plugin.rs`）与 `props.rs` 的 `RV3D_PROP_ATLAS_PACKED` 加载期重映射，图集经 binding 12 上屏。仅测试覆盖的纯策略函数仍需要 `#[allow(dead_code)]` 时，改为**逐项** allow 并写理由；先尝试删掉 crate 级 allow，由编译器报告剩余真正的测试专用项。」

**F-25 [疑似错误/判据缺口] `src/engine/tex_atlas.rs:29-31`、`:149-153` — 声称的两条判据在仓库中不存在**
- 现注释：`:29-31`「绑定编号与池计数同源…这条用**源码扫描判据**钉住，见 `binding_and_pool_count_are_in_sync`」；`:152-153`「判据 `grid_cells_cover_the_atlas_without_overlap` 只验几何覆盖，方向由真实采样图（`tex_atlas_v_direction_matches_the_image_rows`）钉住。」
- 事实：全仓 `grep` 这两个名字只命中本注释（无同名测试/函数）；`PROP_ATLAS_BINDING` 仅出现在 `renderer.rs:92` 与 `descriptors.rs:101,617`，没有测试把 `SAMPLED_IMAGE` 池计数与之对照；`tex_atlas.rs` 的测试列表里也没有 `v_direction` 相关测试。已有的相邻判据只有 `uv_epsilon_matches_the_shader`（`:1031`）、`grid_cells_cover_the_atlas_without_overlap`（`:789`）、`remap_sends_uv_corners_to_cell_corners`（`:946`）。
- 建议：要么补上这两条判据（`PROP_ATLAS_BINDING` 与 `descriptors.rs` 的 `SAMPLED_IMAGE` 计数扫描对齐；`cell_rect` 的 V 方向用真实图像行做一次像素探针），要么把注释改成现有判据名并写明「**目前无自动化守卫**」。这是判据自己失效的高风险形态（教训 14/46）。

### 1.10 `src/engine/procedural.rs`

**F-26 [过期] `src/engine/procedural.rs:261-264`、`:296-298` — 「renderer 传入 / 测试与 renderer 共用」不成立**
- 现注释：`:263`「`height_at` 为地形高度采样器（renderer 传入 `terrain_height`）」；`:296`「默认参数生成（测试与 renderer 共用）」；`:265,297` allow 理由「旧程序化纹理 A/B 保留」。
- 事实：全仓 `generate_ground_texture` 只被本文件单测调用（`:1022-1033`）；`generate_default_ground_texture` **全仓零调用**（仅定义 + 内部调用 `generate_ground_texture`）；生产宏观地面纹理走 `generate_city_ground_texture`（`renderer/textures.rs:483`），细节层走 `generate_default_ground_detail_texture`（`textures.rs:913,921`）。`crater_mask` / `ground_material` 只被旧 `generate_ground_texture` 使用，因此也是单测专用。
- 建议：
  - `:263`：「`height_at` 为地形高度采样器。**本函数是旧通用路径，仅单测调用**；生产宏观地面纹理走 `generate_city_ground_texture`（`renderer/textures.rs`）。」
  - `:296`：「默认参数生成（仅测试用；`generate_default_ground_texture` 当前全仓无调用方）。」或直接删除该函数。
  - 4 处 allow 理由改为「旧通用地面纹理路径（仅单测）；生产走 `generate_city_ground_texture`」并考虑用 `#[cfg(test)]` 替代 `#[allow(dead_code)]`。

### 1.11 `src/audio.rs`

**F-27 [过期/铁律冲突] `src/audio.rs:4, 277, 284` — OGG/lewton 规划与「不新增第三方依赖」冲突**
- 现注释：`:4`「OGG 接口：std 无法直接解码 OGG(Vorbis)，提供 `OggDecoder` trait + DEP 注释，集成阶段补 lewton」；`:277`「OGG(Vorbis) 解码器接口：…集成阶段用 lewton 实现」；`:284`「lewton 未装时的占位实现，预留」。
- 事实：`AGENTS.md:36` / `:91` 把「不新增第三方依赖」列为硬约束；`audio.rs` 自己 `:32` 也写「`rodio` 这条出路不存在 —— 本仓禁新增第三方依赖」。`OggDecoder` / `NullOggDecoder` 全仓零调用。
- 建议：「OGG 解码接口（预留）：当前**不引入 lewton**（本仓禁止新增第三方依赖）；若未来需要 OGG，须先做依赖决策（或自写解码器）。当前无调用方，保留仅作为占位契约。」或删除这两个死类型。

**F-28 [过期/allow 候选] `src/audio.rs:1222-1227` — `play_shot` 的 allow 与「仅测试/第三方」理由不成立**
- 现代码：`#[allow(dead_code)] // 兼容入口：主会话已切换 play_shot_with 参数化调用，此签名保留供测试/第三方`。
- 事实：`game/weapons.rs:225-227` 生产路径仍调 `self.audio.synth_mut().play_shot(...)`；这不是「仅测试/第三方」。
- 建议：删除 `#[allow(dead_code)]`，注释改为：「兼容入口（M1_SHOT 默认音色）；远程/兜底开火路径仍直接调用（`game/weapons.rs:227`），参数化路径用 `play_shot_with`。」

**F-29 [规范/重复] `src/audio.rs:1633-1638` — 同一理由连写三遍**
- 现注释：`:1633`「事件式合成走 DspSynth；本枚举仍被预合成链路使用」；`:1635-1636` 与 `:1637-1638` 又重复「事件式合成走 DspSynth（…Gunshot/Footstep/Ambient 三个变体仍未被构造 ⇒ 压制保留；Hit/Reload/UiBlip 在用）」。
- 建议：合并为一行（或两行）保留在 `#[allow(dead_code)]` 旁：`#[allow(dead_code)] // 事件式合成已走 DspSynth；Gunshot/Footstep/Ambient 三变体当前只被测试/索引覆盖，Hit/Reload/UiBlip 在用。`；删掉 1633 与重复段。
- 同形态：`src/engine/weapons.rs:31-32` 同一句「完整接口预留…」在上一行常规注释与 `#[allow]` 行尾各写一次；合并一处。

**F-30 [过期/文案] `src/audio.rs:9, 1432, 1444` + `src/engine/game.rs:76` + `src/ui.rs:603` + `src/engine/game.rs:551` — 二战遗留措辞/示例**
- 现注释：
  - `audio.rs:9`：「…五声旋律动机，二战氛围」；`:1432`「（二战氛围，纯 std 确定性合成）」；`:1444`「A 小调进行，二战军乐氛围」。
  - `game.rs:76`：「真实二战士兵跳跃感」。
  - `ui.rs:603`：「当前武器名（HUD 弹药行显示，如 "M1 Rifle" / "Thompson SMG"）」。
  - `game.rs:551`：「武器架：多把弹匣武器 + 切换计时（M1 Rifle + Thompson SMG，数字键 1/2 或滚轮切换）」。
- 事实：项目是 21 世纪现代大战场（`AGENTS.md:29`）；默认/主武器表是 `ALL_WEAPONS` 的 35 把现代枪（`weapon_data.rs:127-128`；`session.rs:88-89` 用 `ALL_WEAPONS` 建 `WeaponRack`），数字键映射到 1..9（`app_events.rs:816-840`），不是 M1+Thompson/1-2。`audio.rs` 的 `M1_SHOT`/`THOMPSON_SHOT` 是**历史音色常量名**，可保留但应注明不是当前武器表。
- 建议：
  - `audio.rs:9/1432/1444`：「现代大战场氛围 / 冷峻行军氛围」。
  - `game.rs:76`：「~0.55m 跳高——真实士兵跳跃感（2026-08-15 从 4.6 调低去除"月球漫步"）」。
  - `ui.rs:603`：示例改 `"AK-12M 风暴 (7.62×39mm)"`（与 `ui.rs:2430` 一致）。
  - `game.rs:551`：「武器架：35 把弹匣武器（`ALL_WEAPONS`）+ 切换计时（数字键 1..9 / 滚轮切换）」。
  - `audio.rs:823,840,852,1222` 的 M1/Thompson 命名可加一句「历史音色基准名（M1/Thompson 为原型时代命名，非当前武器表）」；不必改常量名（会牵动测试）。

### 1.12 `src/net.rs`（含 `src/engine/game/net.rs`）

**F-31 [过期/疑似错误] `src/net.rs:1-45` — 协议头停留在旧版，且「未做」清单两项已完成**
- 现注释要点：
  - `:16-21`：「`Join(0x01)`：客户端申请加入…→ 服务端回发分配后的 id 确认」「`Leave(0x02)`…`Position`/`Action` 为早期演示消息」；只列 Join/Leave/Position/Action/Input/Snapshot/ObjectiveState。
  - `:36-41`：「限制与后续 TODO…**已接线**…断线自动重连（…重连后按新 id 加入 ⇒ **会话恢复**未做）」「**未做**：NAT 双进程真机验证、**快照增量压缩**、输入预测/回滚、真实两机实战场。」
- 事实：
  - 协议已是 S2 握手：`Challenge(0x09)` / `JoinProof(0x0A)` / `Welcome(0x0B)` / `Sealed(0x0C)`（`net.rs:215-228, 732-761, 2085-2117`）；另有 `Refuse(0x08)`、`PeerHint(0x0D)`、`Punch(0x0E)`、`PunchPort(0x0F)`、`SnapshotQ(0x10)`、`SnapshotD(0x11)`、`SnapAck(0x12)`、`Resume(0x13)`、`InputAck(0x14)`。
  - **会话恢复已完成**：`Resume` 枚举（`:203-208`）、`Server::handle_resume`（`:1899-1955`）、`Client::try_resume`（`:2983-2995`）、`game/net.rs:268-269, 569-571` 已接线；单测 `resume_restores_the_same_player_id`（`:4404`）、`resume_from_new_address_drops_the_stale_one`（`:4463`）。
  - **增量/量化快照已完成**：`SnapshotDelta`（`:777-787`）由 `Client::handle_message` 处理（`:2593-2607`）；`SnapshotQ`（`:189-192, 1221-1223`）；`SnapAck`（`:2629`）；`game/net.rs:261-262` 处理确认；测试覆盖 `SnapshotDelta` 编解码与丢包收敛。`game/net.rs:397` 也直接提到「启用增量时静止 NPC 只花 5 B」。
  - `Join` 的实际握手并非「直接回 id 确认」：服务端先回 `Challenge`（`net.rs:2079`），客户端回 `JoinProof` 后才 `Welcome`（`:2085-2117`）。
- 建议：更新模块头为当前协议表（至少列出 0x01–0x14 与 S2 握手时序），并把「未做」改为「NAT 打洞真机验证、真实两机实战场、完整输入预测/回滚（InputAck 纠偏已接，边界以代码为准）」；删除「会话恢复未做」「快照增量压缩未做」。`net.rs:36` 的 TODO（无分片/重组、`MAX_SNAPSHOT_NPCS` 截断）目前仍准确，可保留。
- 交叉：`AGENTS.md:580-581` 未结案 #3 同样把「快照增量压缩、会话恢复」列为未做，应同步。

**F-32 [过期] `src/net.rs:152`、`src/engine/game/net.rs:302` — 「断线重连为后续 TODO」已过时**
- 现注释：`net.rs:152`「服务端超时判定：客户端超过该时长无数据报则移除注册（断线重连为后续 TODO）」；`game/net.rs:302`「断线基本处理：超过 SERVER_TIMEOUT 无包的客户端移除注册（重连为后续 TODO）」。
- 事实：`net.rs:2897-2898` 明写「重连已经接线：`game.rs::step_net_client` … `reset_connection` … `retry_join`」；`game/net.rs:474+` 的 `step_net_client` 与 `:569-571` 的 `try_resume` 已接重连/恢复；`net.rs:2239-2241` 也写「重连会把它清掉（见 reset_connection）」。
- 建议：两处去掉「（断线重连为后续 TODO）」，改为「（重连/会话恢复见 `game/net.rs::step_net_client` / `Client::try_resume`）」。
- 另：`net.rs:730` 的 `NetworkMessage` 摘要仍写「Join / Leave / Position / Action / Snapshot / Input」，漏了 `ObjectiveState` 及 0x08–0x14 全部新消息；建议补「… / ObjectiveState / Refuse / Challenge / JoinProof / Welcome / Sealed / PeerHint / Punch / PunchPort / SnapshotDelta / SnapAck / Resume / InputAck（编解码见 `MessageType`）」。

**F-33 [过期] `src/net.rs:38, 163, 2795, 2889-2890, 5474` — 「main.rs / game.rs」旧文件**
- `:38`「`main.rs` 按 `entity_state_at` 取平滑位置」→ `app_render.rs:793, 1650`；`:163`、`:2795`、`:5474` 同类；`:2889-2890`「消费点：`main.rs` 用它…`game.rs` 用它做自身上行校正」→ `app_render.rs` / `game/net.rs::step_net_client`；`:2897`「`game.rs::step_net_client`」→ `game/net.rs::step_net_client`。
- 建议：按 §3 的 `main.rs` 映射表统一替换。

### 1.13 `src/audio_out.rs`（并发修改中，行号按 16:45 读取）

**F-34 [过期/行号] `src/audio_out.rs:768`、`:1219` — `game.rs` 旧文件/旧行号**
- `:768`：「边界：`game.rs` 每帧上限 `frames.min(8192)`」→ 实际 `game/session.rs:1146`（`tick(..., frames.min(8192))`）。
- `:1219`：「`game.rs:1833` 的 `open_default_sink(48_000, 2)`」→ 实际 `game/session.rs:220`（测试分流在 `:218`）。
- 建议：分别改为 `game/session.rs:1146` / `game/session.rs:220`（或写符号名，不写行号）。
- 注：`audio_out.rs:79-84` 的 `#[cfg_attr(not(target_os = "windows"), allow(dead_code))]` **不是**陈旧压制：`wave_buffer_bytes` 只在 Windows 的 `WaveBuffer::new` 用，非 Windows 结构性不可达；注释已说明，保留。

### 1.14 `src/ui.rs`

**F-35 [疑似错误] `src/ui.rs:590` — 分辨率索引范围写「0..=3」**
- 现注释：「分辨率索引（0..=3，对应 RESOLUTIONS；默认按显示器宽高比取 0=1280x720 或 1=1280x800）」。
- 事实：`RESOLUTIONS: [(u32,u32); 5]`（`:162-168`，含 `(2560,1600)` 为索引 4）；`cycle_resolution` 取模 `RESOLUTIONS.len()`（`:1692`）。
- 建议：「分辨率索引（0..=4，对应 `RESOLUTIONS` 的 5 档；默认按显示器宽高比取 0=1280x720 或 1=1280x800）」。

**F-36 [疑似错误] `src/ui.rs:601` — 设置行索引写「5..=11」**
- 现注释：「设置面板当前选中项（0=音量 / 1=灵敏度 / 2=音乐 / 3=分辨率 / 4=画质 / 5..=11=键位，Tab 循环）」。
- 事实：`ALL_ACTIONS` 有 8 个动作（`:199-208`），`SETTINGS_KEY_ROW_BASE = 5`、`SETTINGS_ROW_COUNT = 5 + 8 = 13`（`:218-224`），键位行是 **5..=12**；`ui.rs:214-215` 的教训注释自己写「绘制画了 8 行键位，鼠标点击只遍历 7 行」。
- 建议：「… / 5..=12=键位（8 个动作，Tab 循环）」。

**F-37 [过期] `src/ui.rs:1690` — `cycle_resolution` 文档漏第 5 档**
- 现注释：「循环切换分辨率索引（0=1280x720 → 1=1280x800 → 2=1600x900 → 3=1920x1080 → 0）」，函数却 `% RESOLUTIONS.len()`（5）。
- 建议：「循环切换分辨率索引（0=1280x720 → 1=1280x800 → 2=1600x900 → 3=1920x1080 → 4=2560x1600 → 0）」。

**F-38 [过期/误导] `src/ui.rs:582`、`:13-15` — 「接入主循环后」与「尚未接入 main.rs / 整体 allow dead_code」**
- `:582`：「设置面板是否打开（由 `toggle_settings()` 切换，接入主循环后用于拦截游戏输入）」→ 现已大量使用：`app_events.rs:481,652,694,701,713,718,806,842,862,879,891,911,915,938,1035,1040,1054,1060,1226`、`app_update.rs:786`、`app_window.rs:749`。建议去掉「接入主循环后」。
- `:13`：「尚未接入 main.rs 主循环，整体允许 dead_code 警告」→ HUD 是核心路径，`app_render.rs:1217-1231` 每帧构建/上传 quad；`#![allow(dead_code)]` 本身为候选陈旧（§5）。建议改为「HUD 主路径已接入（`app_render.rs` 每帧 `game.hud_quads` → `renderer.set_hud_quads`）」；allow 另行按编译器验证处理。

**F-39 [过期/已接线] `src/ui.rs:1721, 1728, 1735, 1745, 1764` — 5 个「预留：尚未接入 main.rs」的 rebind 方法实际已接线**
- 现注释：`begin_rebind` / `rebinding_action` / `complete_rebind` / `cancel_rebind` / `selected_action` 的文档都带「预留：尚未接入 main.rs，由其…」。
- 事实：`app_events.rs:485-491`（ESC 取消 / 完成）、`:892-905`（设置面板按 Enter 进入 rebind / 选择动作）；`game/player.rs:8-25` 封装 `begin_rebind` / `complete_rebind` / `cancel_rebind` / `rebinding_active`；`game/player.rs:167` 调用 `cycle_settings_selection`；`app_events.rs:481` 检查 `rebinding_active()`。这些 API 已是生产路径。
- 建议：删除「预留：尚未接入 main.rs…」；分别写：
  - `begin_rebind`：「设置面板按 ENTER 时由 `game/player.rs::begin_rebind` 调用（`app_events.rs:905`）」；
  - `rebinding_action`：「`game/player.rs::rebinding_active` 用它拦截按键（`app_events.rs:481`）」；
  - `complete_rebind`：「`app_events.rs:491` 收到键码后调用」；
  - `cancel_rebind`：「`app_events.rs:485,488` / `game/session.rs:414` 取消」；
  - `selected_action`：「`game/player.rs::begin_rebind` 用它决定重绑哪个动作（`app_events.rs:905`）」。
- `ui.rs:215` / `:237` 的 `main.rs::settings_click` → `app_init.rs:275`（定义，`app_events.rs:1037` 调用）；`ui.rs:3449-3450` 的 `main.rs::menu_click_hit` / `main.rs:2089` → `app_init.rs:335`（测试自己 `:3502-3504` 已写「搬到了 app_init.rs」）；`:3509-3536` 传给 `num(..., "main.rs")` 的标签也应为 `"app_init.rs"`。`ui.rs:161` 的「见 main.rs 默认分辨率选择」→ `app_events.rs:112-127`；`:1967`「`main.rs` 顶部 `#![cfg_attr(not(windows), allow(dead_code))]`」→ 实为 `lib.rs` 顶部且已于 2026-10-03 删除（`lib.rs:25-47`）；`:3337`「`main.rs` 与外部都能直接赋值」→ app 层。
- `ui.rs:642`「main.rs 每帧同步」、`:812`「由 main.rs 键位处理驱动」、`:1697`「main.rs 直接赋值」→ `app_update.rs` / `app_events.rs` / `app_init.rs`（详见 §3）。

### 1.15 其它单点

**F-40 [过期] `src/engine/scene.rs:1279-1284` — 分层判据注释仍写「renderer 还依赖 game / 基线 1」**
- 现注释：「今天 `src/engine/renderer.rs:18` 还 `use crate::engine` + `::game::{MapObstacle, ObstacleKind}`…所以在把那个数降到 0 之前，这条判据用**上限**约束：引用行数不许超过 1…」
- 事实：`renderer.rs:18-19` 现在只 `use crate::engine::world::{MapObstacle, ObstacleKind};`；紧接的测试（`:1290-1291`）写「P1a 已完成：renderer 对玩法目录的引用降到 **0**…`const RENDERER_BASELINE: usize = 0;`」；注释与同一函数内代码直接矛盾。
- 建议：「P1a 已完成：`renderer.rs` 只从 `engine::world` 取世界几何类型，对 `engine::game` 的引用为 0；`RENDERER_BASELINE = 0` 为硬零。」

**F-41 [过期] `src/engine/window.rs:8-12` — 窗口创建位置与行数**
- 现注释：「见 `lib.rs` 里的窗口创建处」「`main.rs` 只有 6 行…真正的窗口创建与尺寸决策在 `lib.rs`（`.with_title(window::WINDOW_TITLE)` 那一段）」。
- 事实：`with_title` / `with_inner_size` 在 `app_events.rs:173-174`；`main.rs` 现 7 行。`window.rs:12` 的消费者 `game/session.rs::HudState::new`（`session.rs:204`）仍准确。
- 建议：「窗口创建与尺寸决策在 `app_events.rs`（`.with_title(window::WINDOW_TITLE)` 那一段）；`main.rs` 仅薄入口。」

**F-42 [规范/陈旧符号] `src/engine/camera.rs:73`、`:224`、`:170`/`:697`**
- `:73`：「相机只被 `set_position` 摆位」——`Camera` 无 `set_position`，实际是 `set_first_person_eye`（`:208`）/ `set_flight_pos`（`:213`）。
- `:224`（allow 注释）：「预留：Wave2 集成 game.rs/main.rs 时启用」——`first_person_eye` 当前只被 `camera.rs` 单测读（`:500,526,624-625,674`），生产用 `set_first_person_eye`（`app_update.rs:864`）；建议改为「仅测试/诊断读取；生产每帧用 `set_first_person_eye` 同步」。
- `:170` / `:697`：「`lib.rs` 里直接 `r[1].to_radians()`」→ `app_init.rs:228-246` 的 `RV3D_CAM` 解析。

**F-43 [过期] `src/engine/game.rs:5`、`:136`、`:551`**
- `:5`：「渲染前由 main.rs 取 HUD quad 列表与光照 uniform」→ `app_render.rs:1217-1232`。
- `:136`：「见 `update_ai_npc` 里的注释」——全仓无 `update_ai_npc`，实际 `game/npc_ai.rs::update_ai`（`:504`）。
- `:551`：见 F-30。
- 建议：分别改 `app_render.rs`、`update_ai`（`game/npc_ai.rs:504`）、35 把武器。

**F-44 [过期] `src/engine/scene_view.rs:10-11` — 「等 P4 有了网格组件再扩字段」**
- 现注释：「现在快照里只放"可见实体 + 世界矩阵 + 包围盒 + 色调"。等 P4 有了网格组件再扩字段…」
- 事实：P4 的骨骼/动画/网格组件已存在；设计选择是**带 mesh 的实体不进 `SceneView`**，由 `app_render.rs::scene_prop_placements` 走 GLB 管线（`scene_view.rs:43` 的 `mesh_of(id).is_some()` 过滤；测试 `scene_view_skips_mesh_bound_entities_for_prop_pipeline`）。「等 P4」会让读者以为现在还没有网格组件。
- 建议：「快照只含无 mesh 的可见实体（model/half_extent/tint）；带 mesh 的实体由 `app_render.rs` 转 `PropPlacement` 走 GLB 道具管线（`extract_for_camera` 过滤 `mesh_of`），不重复产出方块代理。」

**F-45 [过期/数字] `src/engine/skin.rs:3-5` — 「本仓 53 件 GLB」**
- 现注释：「实测本仓 **53 件 GLB 一件骨骼都没有**（`skins=0`、`animations=0`）」。
- 事实：当前 `assets/**/*.glb` 共 **72** 件：`props` 53、`city_chunks` 10、`guns` 8、`soldier` 1（`Get-ChildItem assets -Recurse -Filter *.glb`）。AGENTS 未结案 #1 也确认 `soldier.glb` 仍 `skins=0`。53 是 props 的数量。
- 建议：「实测 props 53 件 GLB（当前全仓 GLB 共 72 件：props 53 / city_chunks 10 / guns 8 / soldier 1）都没有 `skins` / `animations`；新增资产需重测。」

**F-46 [疑似错误/数字] `src/engine/font_cjk.rs:13` — 字模表条目 1,580 已过时**
- 现注释：「表**只含用到的码点**：21,486 条 → **1,580 条**（2.26 MB → 163 KB，−92.6%）」。
- 事实：`cjk_glyphs.rs` 的 `CJK_GLYPHS` 现有 **1,595** 条（文件头 `:8` 也写「Coverage: 1595 code points」）；`tools/cjk_used_codepoints.txt` 去掉 3 行注释后也是 1595 条；`font_cjk.rs:77,116` 自己记载「1580 → 实际 1591」的更新史，但仍未同步到 1595。文件当前 169,634 字节（约 166 KB）。
- 建议：「…21,486 条 → **1,595 条**（2.26 MB → 约 166 KB，−92.6%）」；并把 `:77` 的「只用到 1591 个」标注为「2026-09-14 当时实测 1591；当前 1595（以清单/表为准）」，避免读者把历史值当现值。

**F-47 [规范/陈旧符号] `src/engine/city.rs:368`、`src/engine/city.rs:2878-2879`**
- `:368`：「见 `building_at`」——全仓无 `building_at`；相关现函数为 `building`（`:461`）/ `pick_building`（`:373`）/ `blocked_by_building`（`:317`）。建议改「见 `building` / `pick_building`」。
- `:2878-2879`：「由 `lib.rs` 的 `masonry_min_span_matches_every_copy` 钉死」——`lib.rs` 已拆；该测试名在全仓不存在；当前实际守卫是 `app_tests.rs:606-670` 的 `duplicated_shader_constants_stay_in_sync`（断言 4 份 `MASONRY_MIN_SPAN` 副本）。建议改为：「由 `app_tests.rs::duplicated_shader_constants_stay_in_sync` 钉死（`build.rs` 两份 + `ray_tracer.rs` + `pt_panorama.glsl` 共 4 份）」。

**F-48 [过期/文案] `src/engine/gpu_caps.rs:13` — 把 WSL 专用 CUDA 路径列为判定输入**
- 现注释：「CUDA 直通检查（`/usr/lib/wsl/lib`），判断 Tensor Core 可编程访问路径」；同文件 `:195-197` 的日志自己写「只有 WSL 才有这个路径，原生 Windows / Linux 上这里恒为 false，不代表这台机器没有 CUDA」。
- 建议：`13` 行加注「（WSL 遗留：原生平台恒 false，不作为 Tensor Core 判据）」，或从「判定逻辑」列表移除。
- 低优先级；无行为影响。

---

## 2. 数字 / 口径冲突速查表（只列确凿证据）

| 位置 | 注释/口径 | 代码实测 | 处置 |
|---|---|---|---|
| `renderer.rs:43` | Vertex 32B（pos/color/uv） | 44B（+normal@32），`gpu_layout.rs:64-82` | 改断言消息（F-10） |
| `lib.rs:539`、`app_render.rs:938,942` | 32B/顶点；2.0MB / 2.3MB / 4.6MB | 44B；≈2.78MB+0.28MB≈3.07MB；克隆+上传≈6.1MB | 改数字（F-05/F-16） |
| `lighting.rs:13,245` | `LightUniform` 352B | 400B（`LIGHT_UBO_SIZE`，`:22-23,328,932`） | 改 352→400（F-17） |
| `ui.rs:590` | 分辨率索引 0..=3 | 5 档 0..=4 | 改（F-35） |
| `ui.rs:601` | 选中项 5..=11=键位 | 8 动作 ⇒ 5..=12 | 改（F-36） |
| `ui.rs:1690` | cycle 到 3 后回 0 | 有第 5 档 2560x1600 | 补（F-37） |
| `parts.rs:7/48/107` | 15 段 / 17 段 | 18 段（10 盒+8 圆柱+0 球） | 改（F-13） |
| `parts.rs:30/40` | 9 盒+8 圆柱（2295/2040） | 10 盒+8 圆柱（2550/2040） | 改（F-13） |
| `instances.rs:669` | 15 段/人（尸体 15） | 活体 18；尸体 14+枪=15 | 改（F-13） |
| `gpu_layout.rs:181` | 15 段/人 × 8 NPC = 120 | 18 段/人；压力模式 255 人；盒 2550/3072 | 改（F-13） |
| `renderer.rs:510` | 7 段积木人 | 18 段（GLB 时 1 实例） | 改（F-12） |
| `tests_gpu.rs:470` | 盒 9 + 圆柱 8 = 17 | 断言就是 10/8/0=18（`:477-484`） | 改（F-13） |
| `font_cjk.rs:13` | 1,580 条 / 163KB | 1,595 条 / 169,634B ≈166KB | 改（F-46） |
| `skin.rs:3` | 本仓 53 件 GLB | 全仓 72 件（props 53） | 改（F-45） |
| `cjk_glyphs.rs:8` | 1595 code points | 1595 条（✓ 准确） | — |
| `weapon_data.rs:3,128` | 35 把（红 17/蓝 18） | `ALL_WEAPONS: [WeaponSpec; 35]`（✓） | — |
| `plugin.rs` 命令数 | AGENTS: 71 生产命令（grep 74） | `add_command` 出现 74 次 = 1 定义 + 71 生产 + 2 测试桩（✓） | — |
| `cjk_glyphs.rs:1639` / 行数 | AGENTS 1639 | 1639（✓） | — |

---

## 3. 重构后旧文件名 / 旧符号 / 旧行号

### 3.1 `main.rs` 引用（`main.rs` 现仅 7 行，只做 `run_steel_front(None)`；全仓 `grep main.rs` 113 处，其中约 70 处是「当前行为」而非历史说明）

> 建议：不要全局盲目替换；按「行为归属」改成以下实际文件。历史说明（「以前 main.rs…」）可保留但最好补「现 `app_*.rs`」。

| 现注释位置（示例，非全量） | 原文指向 | 实际位置 | 建议 |
|---|---|---|---|
| `lib.rs:5`?（module header 旧称）; `game.rs:5` | 渲染前取 HUD quad / 光照 uniform | `app_render.rs:1217-1232, 900, 1232` | 改 `app_render.rs` |
| `game.rs:348, 662, 664`、`game/projectiles.rs:591`、`game/session.rs:1237,1241` | 生成/读取爆炸、命中、弹孔、据点 marker | `app_render.rs:1237-1326, 1451-1455` | 改 `app_render.rs` |
| `game.rs:564, 580, 617, 626, 648, 773, 775`、`game/player.rs:41,55,114,122,161,185,224` | 每帧输入/后坐/开镜/开火/眼睛同步 | `app_update.rs:718, 811, 864-881, 979`；`app_events.rs` | 改 `app_update.rs` / `app_events.rs` |
| `game/weapons.rs:162,270,274,351,369,441` | 玩家开火/散布/枪模姿态 | `app_update.rs:811,888`；`app_gun.rs:241`（`fp_gun_matrix`） | 改实际文件 |
| `game/weapons.rs:767,825`、`game/session.rs:596,1332`、`game/npc_ai.rs:12` | marker/缓存/剔除 | `app_render.rs` | 改 `app_render.rs` |
| `net.rs:38,163,2795,2889-2890,5474` | `main.rs` 取 `entity_state_at` / 无条件进画面 | `app_render.rs:793, 1650` | 改 `app_render.rs` |
| `ui.rs:642,812,1697,215,237,3449-3450,3509-3536` | 同步/键位/赋值/`settings_click`/`menu_click_hit` | `app_update.rs` / `app_events.rs` / `app_init.rs:275,335` | 改实际文件；`main.rs:2089` 行号删除 |
| `config.rs:118,327,354` | 读取配置/曝光 | `app_init.rs` / `app_update.rs`；历史说明可保留 | 加注「现 app 层」 |
| `app_window.rs:319` | 分辨率走 `PhysicalSize` | `app_events.rs:131-174` | 改 `app_events.rs` |
| `engine/camera.rs:170,697` | `RV3D_CAM` 解析 | `app_init.rs:228-246` | 改 `app_init.rs` |
| `engine/city.rs:191,2315`、`geom.rs:17,42,272`、`world.rs:14`、`map.rs:1164` | marker 组装/跳过 `Shape::None`/颜色映射/占领底盘 | `app_render.rs:1237-1326, 571-578` | 改 `app_render.rs` |
| `renderer.rs:424,426,510,515,766`、`renderer/instances.rs:411,598,668`、`parts.rs:295,396,458,661`、`renderer/frame.rs:7,391`、`helpers.rs:501`、`swapchain.rs:533,629`、`descriptors.rs:373`、`ray_tracer.rs:86,112`、`guns/mod.rs:5,112` | marker/NPC/动画相位/PT 参数/交换链/投影/枪模锚点 | `app_render.rs`、`app_gun.rs:241`、`app_update.rs` | 改 `app_render.rs` / `app_gun.rs` |
| `engine/game/diag.rs:23,31,57` | `cam:`/诊断行/`main.rs` 传参 | `app_update.rs` / `app_render.rs` | 改实际文件 |
| `engine/game.rs:5`、`engine/game/net.rs:202,206,575` | 渲染前取 HUD/开火转发/相机应用 | `app_render.rs` / `app_update.rs` / `game/net.rs` | 改实际文件 |
| `engine/ai.rs`、`ai_command.rs`、`objective.rs`、`map.rs` 中的 `game.rs::foo` | 连排班/网状/波次/网络 | 见 §3.2 | 改 `game/*.rs` |
| `window.rs:10-11` | main.rs 6 行 / 窗口创建在 lib.rs | `main.rs` 7 行；`app_events.rs:173` | 改（F-41） |
| `engine/physics.rs:9` | 「尚未接入 main.rs 主循环」 | 物理已接线（`game.rs:23` 起大量使用；`PlayerBody`/`World`/`support_height`） | 删除该句（F-49，见 §5） |
| `ui.rs:1967` | 「main.rs 顶部 `#![cfg_attr(...)]`」 | 实为 `lib.rs:25-47`（已删除） | 改 `lib.rs` 并注「已删」 |
| `ui.rs:13`、`1721-1764`、`physics.rs:9` | 「尚未接入 main.rs」 | 已接线 | 改（F-38/F-39/F-49） |

### 3.2 `game.rs` 符号位置（`game.rs` 现 1141 行；其余在 `game/*.rs`）

| 注释引用 | 实际位置 |
|---|---|
| `game.rs::nearest_in_component`（`ai.rs:507`） | `game/waves.rs:303` |
| `game.rs::spawn_npc_ring`（`ai.rs:547`） | `game/waves.rs:194` |
| `game.rs::spawn_wave`（`ai.rs:953, 1875`） | `game/waves.rs:134` |
| `game.rs` `pick_attack_cover`（`ai.rs:1057`） | `game/ai_util.rs:303` |
| `game.rs::FLANK_OFFSET`（`ai.rs:837`） | `game.rs:177`（仍在根文件，✔ 无需改；`ai_util.rs:406` 消费它） |
| `game.rs::step_net_server` / `step_net_client`（`net.rs:1877,1964,2897`） | `game/net.rs:242, 474` |
| `game.rs move_first_person`（`lib.rs:137,175`；`app_update.rs:995`；`game/net.rs:600,737`） | `game/player.rs:189` |
| `game.rs::light_uniform`（`procedural.rs:21`；`game.rs:427` 附近） | `game/view.rs:223` |
| `game.rs apply_level`（`app_render.rs:1236`；`game.rs:787`） | `game/session.rs:522` |
| `game.rs` `target_occluded`（`ai.rs:652`） | `game/npc_ai.rs:14 npc_occluded` / `:24 npc_occluded_untimed` |
| `game.rs` `block_obstacle_cells`（AGENTS 铁律 H；`game.rs` 注释） | `game/map_util.rs:32` |
| `game.rs:68 PLAYER_SPEED`（`lib.rs:136`） | `game.rs:75`（仍在根文件） |
| `game.rs::GRID_SIZE`（`city.rs:3313`） | `game.rs:42`（仍在根文件） |
| `game.rs::MAP_BLOCK_HEIGHT`（`map.rs:15`） | `game.rs:196`（仍在根文件） |
| `game.rs` `MissionObjective`（`objective.rs:6`） | `game.rs:435` / `game/types.rs`（仍在） |
| `game.rs::PARALLEL_AI_MIN`（`cpu.rs` 注释） | `game.rs:154`（仍在） |
| `game.rs:1833`（`audio_out.rs:1219`） | `game/session.rs:220`（`open_default_sink`） |
| `game.rs` 每帧上限 `frames.min(8192)`（`audio_out.rs:768`） | `game/session.rs:1146` |
| `game.rs` 设置面板测试（`config.rs:170`） | `game/tests/combat.rs:862`（`settings_panel_toggle_and_adjust`）等 |
| `update_ai_npc`（`game.rs:136`） | `game/npc_ai.rs:504 update_ai` |
| `game.rs` 的 A* 注释（`ai.rs:10` 等） | 现在应写 `game/npc_ai.rs` / `game/ai_util.rs` / `game/waves.rs` 等 |

### 3.3 `renderer` / `lib.rs` / 其他行号引用（按 `read` 核过）

| 位置 | 旧引用 | 现状 / 实际位置 | 建议 |
|---|---|---|---|
| `app_render.rs:557` | `renderer.rs:1019 obstacle_model` | `renderer.rs:441` | 改行号（F-15） |
| `city.rs:2309` | `renderer.rs:7085` | 盒 0 预算在 `renderer/pt_render.rs:30-38`（`PT_MAX_BOXES - 1`）；`PT_MAX_BOXES` 在 `ray_tracer.rs:247` | 改符号名，不写行号 |
| `city.rs:2312` | `renderer.rs:7091-7093` 告警闩 | `renderer/pt_assets.rs:365-374`（`pt_box_cap_warned`）/`pt_render.rs:30-37` | 改符号名 |
| `city.rs:2315` | `main.rs:2536` | `app_render.rs:1451-1455`（`render_geometry` 循环）/`:1754`（`pt_set_scene_markers`） | 改 `app_render.rs` |
| `city.rs:843` | `city.rs:921-928` 喷泉那条 | 喷泉段现 `city.rs:1121-1143`（且 `:1140` 已「广场中央不再放喷泉」） | 改「见本文件「喷泉」段」 |
| `city.rs:2570` | `city.rs:31` | `STREET_EVERY` 在 `city.rs:32` | 行号+1或写符号 |
| `city.rs:2816-2817` | `city.rs:720`/`:711` 仓库 | 仓库 `warehouse` 现 `city.rs:826+`（天窗段 `:834-849`） | 改符号/段名 |
| `city.rs:3448` | `city.rs:440-441` `band_base` | `band_base` 现 `city.rs:533` | 改行号/写符号 |
| `city.rs:2878-2879` | `lib.rs` 的 `masonry_min_span_matches_every_copy` | `app_tests.rs:606-670` 的 `duplicated_shader_constants_stay_in_sync` | 改（F-47） |
| `procedural.rs:576` | `renderer.rs:1399` 各向异性 16x | `renderer/textures.rs:824-830`（`.anisotropy_enable` / `max_anisotropy`） | 改 `renderer/textures.rs` |
| `procedural.rs:571` | 「见 renderer.rs 的 `ground_detail_image` 字段注释」 | 字段在 `renderer.rs:929-931`，相关说明 `:83` | 行号不写，保留字段名即可 |
| `renderer/frame.rs:811` | `renderer.rs:6134` | `renderer.rs` 仅 1395 行；相关说明就在 `frame.rs:804-813` 自身 | 删除行号，改「本篇 `RV3D_NO_GROUND_TEX` 说明」 |
| `renderer/frame.rs:598` | `lib.rs` 遍历 `render_geometry()` | `app_render.rs:520` 等 | 改 `app_render.rs` |
| `renderer/gpu_layout.rs:80-82` | `parts.rs:1103 / :1280 / :598 / :729 / :805`（道具/士兵/枪/chunk/LOD） | 五处重排现在是 道具 `1115`、士兵 `1430`、枪 `602`、chunk `731`、LOD `807`；`:1103`/`:1280` 已是正常诊断/释放代码 | 用「五处重排点」符号列表或更新行号 |
| `renderer/gpu_layout.rs:213` | `lib.rs` 的 `no_markers = chunks_on || …` | `app_render.rs:487-488` 的 `let no_markers = Self::city_chunks_enabled() \|\| flag("RV3D_NO_MARKERS")` | 改 `app_render.rs` |
| `renderer/helpers.rs:501`、`tests_vk.rs:685` | `main.rs` 尺寸自检每帧重试 | `app_render.rs:1736-1749` | 改 `app_render.rs` |
| `renderer/instances.rs:441`、`renderer.rs:777` | 「`lib.rs` 里两句相邻」追加弹孔 | `app_render.rs:1310,1325-1326` | 改 `app_render.rs` |
| `renderer/parts.rs:506,516` | `lib.rs` 首次上传/不再每帧 | `app_render.rs:950-991`（`gun_key_changed` 分支）、`:1774`（`renderer.render`） | 改 `app_render.rs` |
| `renderer/parts.rs:1246` | `upload_props` | 实际 `upload_prop_lod`（`parts.rs:789`） | 改函数名 |
| `renderer/gpu_layout.rs:236` | `write_soldier_instances` | 注释已自标「原先引用的」；当前是 `set_npc_visuals`（`instances.rs`）展开 + `upload_soldiers`（`instances.rs:699`；背景见 `gpu_layout.rs:235-236`）上传 | 历史说明可保留 |
| `engine/game/npc_ai.rs:339` | `lib.rs` 的 `NpcVisual { yaw: n.facing }` | `app_render.rs:795,851,880,1065` 构造 `NpcVisual` | 改 `app_render.rs` |
| `camera.rs:170,697` | `lib.rs` 的 `r[1].to_radians()` | `app_init.rs:228-246` | 改 `app_init.rs` |
| `ui.rs:532` | `lib.rs` 的键盘处理 | `app_events.rs` 的 `window_event`（键盘分支 `:650-950`） | 改 `app_events.rs` |
| `audio_out.rs:768,1219` | `game.rs` | `game/session.rs:1146,220` | 改（F-34） |
| `engine/city.rs:2878` | `lib.rs` 的判据 | `app_tests.rs` | 改（F-47） |
| `tests_geom.rs:1284` | `renderer.rs:14664` | `renderer.rs` 仅 1395 行；且该文件正被并发修改 | 改符号/删除行号；由 lead 复核 |
| `tests_geom.rs:3134` | `renderer.rs:112` | `renderer.rs:112` 是 `TERRAIN_RENDER_SINK`；平坦半径说明在 `:113-116` | 改 `:113-116` 或写符号 `TERRAIN_FLAT_RADIUS` |

### 3.4 其它旧符号

- `city.rs:368` `building_at`（不存在）→ `building` / `pick_building`。
- `camera.rs:73` `set_position`（不存在）→ `set_first_person_eye` / `set_flight_pos`。
- `game.rs:136` `update_ai_npc`（不存在）→ `update_ai`。
- `game.rs:551` M1/Thompson/数字键 1-2 → 35 把武器 / 数字键 1..9。

---

## 4. 「判据 / 测试名」引用失效（lyings-gates 风险）

### 4.1 已确认改名（建议按右侧替换）

| 位置 | 现引用（全仓无同名 fn） | 实际判据 / 证据 |
|---|---|---|
| `engine/game/weapons.rs:827` | `destroying_an_obstacle_bumps_the_map_generation` | 断言在 `game/tests/session.rs:587-613` 的 `obstacles_take_damage_and_destroy`（`:609-613` `assert_ne!(map_generation…)`） |
| `engine/ai_command.rs:543` | `regroup_threshold_follows_the_roster` | `ai_command.rs:967 regroup_threshold_uses_the_roster_and_the_score`（模块头 `:30` 用的是新名，仅 `:543` 漏改） |
| `engine/cpu.rs:1202` | `par_for_each_mut_waits_for_workers_even_if_the_head_segment_panics` | `cpu.rs:1829 head_segment_panic_still_waits_for_workers` |
| `engine/editor.rs:1895` | `editor_panel_bounds_its_rows` | `editor.rs:1916 editor_panel_is_bounded_regardless_of_entity_count`（同时被 `cite_audit` 列为 Tier-2 ghost） |
| `engine/game/tests/ai.rs:868` | `wave_spawns_land_inside_the_players_reachable_component` | `game/tests/ai.rs:253 wave_spawns_land_inside_the_players_component` |
| `engine/renderer/record.rs:98` | `clear_values_follow_attachment_count` | `renderer/tests_geom.rs:2459 clear_values_count_follows_the_attachment_table`（该文件并发修改中，名字以当前 grep 为准） |
| `city.rs:2879` | `masonry_min_span_matches_every_copy` | `app_tests.rs:606-670 duplicated_shader_constants_stay_in_sync` |
| `engine/renderer/parts.rs:1246` | `upload_props` | `parts.rs:789 upload_prop_lod`（以及 `upload_prop_*` 系列；无 `upload_props`） |

### 4.2 声称有判据但全仓找不到（需 lead 确认是改名、删除，还是守卫已丢失）

| 位置 | 声称的判据 | 现状 |
|---|---|---|
| `engine/tex_atlas.rs:31` | `binding_and_pool_count_are_in_sync` | 全仓仅此一处；`PROP_ATLAS_BINDING` 与 `descriptors.rs` 的 `SAMPLED_IMAGE` 计数没有对照测试（F-25） |
| `engine/tex_atlas.rs:153` | `tex_atlas_v_direction_matches_the_image_rows` | 全仓仅此一处；`tex_atlas` 测试只有 `uv_epsilon_matches_the_shader` / `remap_sends_uv_corners_to_cell_corners` 等（F-25） |
| `engine/props.rs:192` | `lod1_matches_full_footprint` | 全仓仅此一处；相近测试有 `lod_bins_align_with_full_bins`（`:1974`）、`one_bin_per_chunk_with_exact_index_ranges`（`:1854`），但都不验证 LOD1 占地 = 整模 |
| `engine/props.rs:1028` | `chunks_are_not_tinted` | 全仓仅此一处；props 测试里没有 chunk tint 断言（`placement_tint*` 只测普通摆放） |

> 前两条若确实丢失，是「承诺的守卫不存在」；后两条是「注释宣称有判据但代码里没有」。建议 lead 决定补测或改写为「目前无自动化守卫」。

### 4.3 只读工具 `cite_audit.py` 的当前结果（供参考）

`python tools/cite_audit.py` 当前 exit 1：
- `scanned 117 .rs + 59 tool .py (9334 definitions), 2 doc(s): tier1=179 tier2=556 cited names`
- **TIER 1 ghosts（10，全部在 PROGRESS.md）**：`build_with_no_lights`、`dump_env_global`、`editor_panel_is_bounded_and_reports_the_remainder`、`env_uniform_write`、`glb_skin_bind_pose`、`no_bare_early_return_between_fence_reset_and_submit`、`scale_factor_doubles`、`sim_pause_gate`、`sim_step_dt`、`soldier_flat_flag_matches_the_renderer_constant`。
  - 其中 `sim_pause_gate` / `sim_step_dt` 实际是 `mode.rs:95-102` 的**源码扫描标记注释**（`// sim_pause_gate` / `// sim_step_dt`），不是 Rust 定义；`cite_audit` 只认定义 ⇒ 可能属工具口径问题，需 lead 确认（另 `sim_edit_mode_gate` 存在）。
- **TIER 2（41）** 里含 `editor_panel_bounds_its_rows`（与 §4.1 相互印证）、`ground_detail_tex`、`load_soldier_glb` 等。
- 注：本轮按指示未运行会调 cargo 的 `repo_consistency.py` / `inject_check.py`。

---

## 5. `#[allow(...)]` 全仓统计与陈旧性判断

### 5.1 实测统计（`src/**/*.rs` + `launcher/src/*.rs`；属性行，不含注释文本）

- **属性总数：91** = 88 条 `#[allow(...)]` / `#![allow(...)]` + **3 条 `#[cfg_attr(..., allow(dead_code))]`**。
- **lint 压制数：93** = **80 dead_code** + 6 `clippy::too_many_arguments` + 4 `clippy::assertions_on_constants` + 1 `non_snake_case` + 1 `static_mut_refs`。
- 另有 `tools/rt-bench/src/rt_impl.rs:61` 1 条 `clippy::too_many_arguments`（不计入上述 src+launcher）。
- 6 条 crate 级：5 条 `#![allow(dead_code)]`（`ui.rs:15`、`net.rs:47`、`engine/ai.rs:12`、`engine/physics.rs:11`、`engine/tex_atlas.rs:36`）+ `launcher/src/main.rs:8` 的 `#![allow(non_snake_case, static_mut_refs)]`。
- **28 条裸 `#[allow(dead_code)]`（同行无理由）**：`audio.rs:778`、`llm_cmd.rs:75`、`net.rs:47`、`ui.rs:15`、`engine/ai.rs:12`、`ai_command.rs:117`、`camera.rs:99`、`lighting.rs:61,64,382,395,406,420,468,476,482`、`physics.rs:11`、`tex_atlas.rs:36`、`weapons.rs:60,72,129,276`、`weapon_data.rs:84,112,122`、`game/weapons.rs:952`、`renderer/helpers.rs:130,146`。
- 3 条 `cfg_attr`：`audio_out.rs:84`（非 Windows 才 allow；有 `:79-84` 的长理由）、`engine/cpu.rs:32,34`（非 x86_64 才 allow；枚举变体在非 x86 构造不到）—— **三条都合理，不属于陈旧**。

**与 `AGENTS.md:482` 的「95 处 / allow(dead_code) 88」不一致**（实测 91 属性 / 80 dead_code；`AGENTS` 数字需更新；历史文本可能把注释里的 `#[allow` 也数进去了）。

### 5.2 按文件分布

| 文件 | 属性数 | 其中 dead_code | 其中 clippy | 备注 |
|---|---:|---:|---:|---|
| `src/audio.rs` | 29 | 27 | 2（`1381 too_many_arguments`、`3209 assertions_on_constants`） | WAV/OGG 预留多；`play_shot` 确定陈旧（§5.3） |
| `src/engine/weapons.rs` | 13 | 12 | 1（`1647 assertions_on_constants`） | MeleeWeapon / 历史工厂 / getter 预留 |
| `src/engine/lighting.rs` | 10 | 10 | 0 | CPU 参考实现 + 测试专用；**允许理由成立** |
| `src/engine/ai_command.rs` | 5 | 5 | 0 | leader/platoon_ids 预留守卫；**理由成立** |
| `src/engine/procedural.rs` | 4 | 4 | 0 | 旧地面纹理路径；`generate_default_ground_texture` 零调用（§5.3） |
| `src/engine/weapon_data.rs` | 3 | 3 | 0 | `part_multiplier`/`chest_kills`/`tiered_chest_damage` 仅测试；**理由成立** |
| `src/engine/camera.rs` | 3 | 3 | 0 | `fp_vel` 未读（成立）；`:99` 整 impl allow 过宽；`:224` 注释过期 |
| `src/engine/game/weapons.rs` | 2 | 2 | 0 | `is_firing` 零调用（`:369`）；`part_multiplier` 测试备用 |
| `src/engine/guns/mod.rs` | 2 | 2 | 0 | `length`（仅 `mod.rs:476` 测试读）/ `transformed`（零调用） |
| `src/engine/renderer/helpers.rs` | 2 | 2 | 0 | `terrain_lod_*` 包装仅测试；**成立** |
| `src/engine/renderer/tests_geom.rs` | 3 | 0 | 3 | 测试常量断言/参数多；当前配置下冗余 |
| `src/engine/editor.rs` | 2 | 0 | 2 | 8/9 参数函数；当前配置下冗余 |
| `src/app_render.rs` | 2 | 0 | 2 | `:306` 7 参数（疑似不触发）；`:439` 错位（F-14） |
| `src/ui.rs` | 1 | 1 | 0 | crate 级，**候选陈旧** |
| `src/net.rs` | 1 | 1 | 0 | crate 级，**候选陈旧** |
| `src/engine/ai.rs` | 1 | 1 | 0 | crate 级，**候选陈旧** |
| `src/engine/physics.rs` | 1 | 1 | 0 | crate 级，**候选陈旧**；模块头「尚未接入」也过期 |
| `src/engine/tex_atlas.rs` | 1 | 1 | 0 | crate 级，**候选陈旧**（生产已用） |
| `src/app_gun.rs` | 1 | 1 | 0 | `reset_motion` 零调用 |
| `src/llm_cmd.rs` | 1 | 1 | 0 | `JoinHandle` 预留（注释说明成立，但「将来 Drop」长期无进展） |
| `launcher/src/main.rs` | 1 | 0（2 lints） | 0 | `non_snake_case, static_mut_refs`；理由见 §7 |
| `src/audio_out.rs` | +1 cfg_attr | 1 | 0 | 非 Windows 可达性；**成立** |
| `src/engine/cpu.rs` | +2 cfg_attr | 2 | 0 | 非 x86_64 枚举变体；**成立** |

### 5.3 「候选可删 / 可收窄」清单（按证据强度）

> 按 AGENTS 铁律 F：陈旧压制只能由**编译器**验证。以下「可删」= 本轮静态证据判断，**未编译**；请 lead 用 `cargo build --release`（0 警告）验证后处理。clippy 类 allow 不受 `cargo build` 影响，需另判。

**A. 确定/高可信陈旧（建议删 allow 并改注释）**

1. `src/audio.rs:1224` `play_shot`：生产调用 `game/weapons.rs:227`。删 allow 后应 0 警告；注释见 F-28。
2. `src/engine/tex_atlas.rs:36` crate 级 `#![allow(dead_code)]`：生产已用 `PROP_ATLAS_GRID`/`AtlasGrid`/`is_authored_atlas_path`/`apply_prop_atlas_uvs`（`plugin.rs:606-629`、`props.rs:252-260`）；删后可能还剩若干纯测试函数，按编译器结果收敛为少量 item allow（且注释里的「只被测试使用」必须改，F-24）。
3. 其余 4 个 crate 级 `#![allow(dead_code)]`（`ui.rs:15`、`net.rs:47`、`engine/ai.rs:12`、`engine/physics.rs:11`）：四个模块都已有大量生产消费者（ui：`app_render`/`app_update`；net：`lib.rs`/`game/net.rs`；ai：`game.rs:18-22` 等；physics：`game.rs:23`、`PlayerBody`/`World`）；crate 级压制是旧「未接线」时代的遗产。删掉后由编译器逐项报告残留死代码，**大概率能显著减少**。
4. `src/engine/physics.rs:9` 的模块头「尚未接入 main.rs 主循环，整体允许 dead_code 警告」：随上条一起删改。

**B. 零调用 / 仅测试用，建议删除或接线（不是「注释错」，是「压制住了没人用的代码」）**

- `src/app_gun.rs:152-153 reset_motion`：全仓仅定义（0 调用）；注释称「game.rs 侧提供显式传送事件时调用」——`game.rs` 已拆，且没有该事件。→ 删或明确接线。
- `src/engine/weapons.rs:342 with_explosive`：全仓仅定义（0 调用）；35 把枪确实无爆炸弹（`weapon_data.rs` 已验证 35 把）。→ 删或标 `#[cfg(test)]`/留待榴弹接线时再加。
- `src/engine/procedural.rs:297 generate_default_ground_texture`：全仓 0 调用；`:143-144 crater_mask`、`:176 ground_material` 也仅服务旧 `generate_ground_texture`（仅单测）。→ 删 `generate_default_ground_texture`，旧路径整体 `#[cfg(test)]` 或删。
- `src/audio.rs:277 OggDecoder` / `:284 NullOggDecoder`：全仓仅定义；lewton 与「不新增依赖」冲突。→ 删或按 F-27 改写理由。
- `src/audio.rs:778 sink_mut`：0 调用（注释已承认）；`src/engine/guns/mod.rs:116 transformed`：0 调用（注释已承认）；`src/engine/game/weapons.rs:369 is_firing`：0 调用；`src/engine/guns/mod.rs:37 length`：仅 `guns/mod.rs:476` 测试读；`src/engine/weapons.rs:451 age`：仅测试；`src/audio.rs:1696 play_variant`：仅测试。→ 这些 allow **本身不陈旧**；建议逐条决定「删 / `#[cfg(test)]` / 接线」，而不是长期靠 allow 挂着。

**C. 过宽 allow（候选收窄，不能直接证明可删）**

- `src/engine/camera.rs:99` `#[allow(dead_code)] impl Camera`：整个 impl 被压制；至少 `first_person_eye` 是测试专用（`camera.rs:500,526,624-625,674`），但其他方法都在生产用。建议只给 `first_person_eye` 单点 allow，其余按编译器结果处理。
- `src/audio.rs:561` `impl Mixer`、`:744` `impl AudioPlayer<S>`：整 impl allow；`Mixer`/`AudioPlayer` 有大量生产调用，压制面过宽。建议删掉 impl 级 allow，逐个保留真正未接线的方法（`:778 sink_mut`、`:1696 play_variant`、`:1224 play_shot` 等已单点标注）。
- `src/audio.rs:307 SilentSink`（字段 `sample_rate/channels` 在 trait impl 读）、`:295 AudioSink`（trait 方法）、`:534 Voice.id` 等：静态上可能仍由 trait/测试覆盖，**需编译器验证**。

**D. clippy allow：当前 Cargo.toml 下整体冗余（需 `cargo clippy` 或配置判断）**

- `Cargo.toml:67-72`：`complexity = allow`、`style = allow`、`perf = allow`。`too_many_arguments` 与 `assertions_on_constants` 属 complexity 组 ⇒ 6 + 4 条 `#[allow(clippy::…)]` 在**当前配置**下都是冗余的（若临时 `cargo clippy -- -W clippy::complexity` 才需要）。
- 其中 `app_render.rs:439` 是**错位**（F-14）；`app_render.rs:306 append_hud_text_overlays` 只有 7 个参数，而 clippy 默认阈值 7（>7 才触发），大概率不触发；`audio.rs:1381`、`editor.rs:106/131`、`tests_geom.rs:1753` 的参数数确实 ≥8，但同样被 complexity=allow 覆盖。
- 4 条 `assertions_on_constants`（`audio.rs:3209`、`weapons.rs:1647`、`tests_geom.rs:682,713`）都有明确注释「整条测试就是断言常量」；若团队保留「临时严格 clippy」习惯，**这 4 条可保留**，其余可清。

**E. 明确合法、不要当陈旧删**

- `audio_out.rs:84`（非 Windows 不可达，且 `wave_buffer_bytes` 必须跨平台可测）；`cpu.rs:32,34`（非 x86_64 的枚举变体）；`launcher/src/main.rs:8`（单线程 Win32 GUI 字段名/`static mut`，理由成立；但 `static_mut_refs` 的安全边界见 §7）；`lighting.rs` 10 条（CPU 参考实现）；`weapon_data.rs` 3 条（测试/规格）；`ai_command.rs` 5 条（leader 预留守卫）；`renderer/helpers.rs` 2 条（测试专用包装）。

---

## 6. 其它 rustdoc / 规范问题

**F-49 [规范/安全注释] 非渲染器 FFI / unsafe 的安全契约缺口（渲染器部分留给另一分身）**
- 全仓仅 `src/audio_out.rs:412-415` 有 `# Safety`（`unsafe fn sym`，写得很好，可作模板）。
- `src/engine/simd.rs:211,228,289,347,405,471`：6 个 `unsafe fn`（`transpose_aos3` + 5 个 `#[target_feature]` 核：avx512/avx2/avx/sse/neon）没有 `# Safety`；调用点有 `// safety: 上面已确认 <ISA> 硬件支持`（`:103,109,115,121,134` 等）。建议补：
  - `transpose_aos3`：`# Safety`：`base` 必须指向至少 `3*N` 个连续 `f32`；`charge` 由调用方保证。
  - `shockwave_pressure_*`：`# Safety`：调用方已确认 CPU 支持该 `target_feature`；`out.len() >= points.len()`（函数内按下标写 `out`，不满足会 panic 而非 UB，但仍应写清）。
- `launcher/src/main.rs:205`：`unsafe fn app() -> &'static mut App`（`APP: static mut Option<App>`）没有 `# Safety`。`#![allow(static_mut_refs)]` 的理由（`:6-8`）只说明「单线程」，**没有覆盖「同一 `&'static mut` 在重入时二次借用」**：`switch_page`（`:226-233`）在 `let a = app()` 之后调 `show_controls` → `ShowWindow`（`:218-223`），`wnd_proc`（`:300+`）在 `WM_PAINT` 等分支里再次 `APP.as_mut()`。`ShowWindow` 是否同步重入主窗口过程需实测/查 Win32 文档；若可能，`&mut` 别名是 UB。
  - 建议：补 `/// # Safety`「调用者必须保证在返回的 `&'static mut App` 生命周期内不重入 `wnd_proc` / 不再调 `app()`」；更稳的修法是 `app()` 只做短借用（返回 `*mut App`，用完即弃）或加一个重入断言/`RefCell`。**本条请与 unsafe 审查分身交叉确认**。
- `src/engine/cpu.rs:432-443` 的 `sched_setaffinity` / `sched_getaffinity` / `GetLogicalProcessorInformationEx` 等 extern 声明与调用（如 `:601,606,620,1055,1133,1931-1958`）无 `// SAFETY:`；`:247-307` 的 `&*(base.add(off) as *const InfoEx)` 等裸指针读只有逻辑注释、没有「指针来自刚分配的字节缓冲 + off+sz 已边界检查」的安全说明。建议在首个 unsafe 块补一条 `// SAFETY:` 并在每个新类型强转处说明不变量。
- 代表性低风险 FFI：`src/app_window.rs:60-71`（`GetForegroundWindow` / `GetWindowThreadProcessId` / `GetCurrentProcessId`）、`src/syscfg.rs:89`（`__system_property_get`）、`src/android_log.rs:51-53`（`__android_log_write`）——均可补一行 `// SAFETY:`（指针/字符串为本地有效 C 字符串、返回值立即拷贝/不使用）。
- `src/engine/gpu_caps.rs:51-52,109-118,139-141,166-174` 的 Vulkan 探测 `unsafe` 块（非渲染器管线，属能力探测）也没有 `// SAFETY:`；可补「physical_device/instance 来自已初始化的 ash 对象；probe 设备创建后立即销毁」。
- 说明：`renderer/geometry.rs`、`instances.rs`、`device.rs`、`pt_assets.rs` 的 11 个 `pub(crate) unsafe fn` 全在渲染器范围，本轮不展开（按任务分工）。

**F-50 [规范] 重复段落 / 复制粘贴**
- `src/engine/weapons.rs:31-32`：同一句「完整接口预留…」在上一行 `//` 与 `#[allow]` 行尾各写一遍。
- `src/audio.rs:1633-1638`：同一理由三遍（F-29）。
- `src/engine/tex_atlas.rs:33-35` 与模块头 `:1-31` 对「只被测试使用」的重复说明（与事实俱过期）。

**F-51 [规范] 其它 rustdoc 小项**
- `src/engine/editor.rs:37` / `:105` 的 `#[cfg(test)]` 与 `#[allow]` 顺序、`src/engine/ai_command.rs:117` 的 `#[allow]` 在 `///` 文档之前：语法合法但可读性差；建议统一为 `///` 文档 → `#[allow]` → item（与绝大多数文件一致）。
- `src/engine/window.rs:13` 的 `WINDOW_WIDTH` / `WINDOW_HEIGHT` 仍被 `game/session.rs:204` 用，但注释说「消费者是 game.rs → session.rs::HudState::new」——文件对但 `game.rs` 已拆；可写 `game/session.rs:204`。
- `src/engine/editor.rs` 文档里「面板宽度…（设计像素，乘 `ui_scale` 后生效）」等仍与实现一致（`PANEL_W` 等）。

---

## 7. 只读审计工具实测与文档（AGENTS / HANDOFF）漂移

### 7.1 `judge_audit.py` 实测（只读，未调 cargo）

输出摘要：
```
SPV CHECK: OK（8 个 .spv 与清单一致）
claim_coverage: 已验证 241 / 共 245
  未验证：src\audio_out.rs:1314 wom_done_matches_mmsystem_header
          src\engine\city.rs:3553 obstacles_are_identical_with_and_without_assets
          src\engine\gizmo.rs:709 scale_factor_doubles_per_handle_length
          src\engine\renderer\tests_geom.rs:2162 renderer_drop_releases_every_texture_handle_created_by_init_texture
  记账里有 1 条对不上现行声称：renderer_drop_releases_every_texture_handle_created_by_init_texturewom_done_matches_mmsystem_header
JUDGE AUDIT: 1 处需要复核
```
- 对比 `AGENTS.md` 的「已验证 239 / 共 241；未验证两条 = `obstacles_are_identical_with_and_without_assets`、`scale_factor_doubles_per_handle_length`」：当前是 **241/245、4 条未验证**，并多出一条记账对不上（看起来是两条记录被拼成了一行）。
- `docs/ENGINE-PLAN.md:157` 的「当前 131 条历史欠账」也已旧。
- 另：`judge_audit` 的 `wom_done_matches_mmsystem_header` 在 `audio_out.rs`（本轮被并发修改）——若被改动的是该文件，结论需以 lead 重跑为准。

### 7.2 `AGENTS.md` 模块地图行数（用 read-tool 行数实测）

| AGENTS 行 | 声称 | 实测 |
|---|---|---|
| `:71` | `renderer.rs` 1199 + 19 子模块 | `renderer.rs` **1395** + `renderer/` 下 **22** 个文件（17 生产 + 5 测试） |
| `:72` | `game.rs` 1120 + 16 子模块；40 文件全部 ≤1200 行 | `game.rs` **1141** + `game/` **17** 个文件；`renderer.rs` 1395、`parts.rs` 1471、`tests_geom.rs` ~4000、`game/tests/session.rs` 1442、`game/tests/ai.rs` 1278、`game.rs` 1141 都 >1200 ⇒ 全称不成立 |
| `:73` | `lib.rs` 5761；`main.rs` 6 行 | `lib.rs` **1066**；`main.rs` **7** 行 |
| `:74` | `audio.rs` / `ui.rs` 2918 / 3069 | **3465 / 3615** |
| `:75` | `city.rs` / `ai.rs` / `net.rs` 2609 / 2133 / 2412 | **3753 / 2269 / 5857** |
| `:77` | `weapons.rs` / `cpu.rs` / `map.rs` / `procedural.rs` / `physics.rs` 1561 / 1188 / 1290 / 1266 / 1125 | **1723 / 1960 / 1570 / 1663 / 1592** |
| `:482` | 95 处 allow / 88 dead_code | **91 属性 / 80 dead_code**（§5） |
| `:581` | 未做：…快照增量压缩、会话恢复 | 两项均已实现（`net.rs` SnapshotDelta/Resume + `game/net.rs`，见 F-31） |
| `:328-329` | `RV3D_AUTOSTART=1` 不跳过菜单；`RV3D_NPC_CAM` 自己会调 `on_any_key()` | 代码：`app_update.rs:529-538` 的 `RV3D_AUTOSTART` 分支直接调 `on_any_key()` → `start_run()`（`session.rs:367-371, 513` 打 `game: run started`）；`RV3D_NPC_CAM` 分支（`app_update.rs:291-297`）**只有同时设 AUTOSTART 才** `on_any_key()`。与 AGENTS 的表述不一致（`launcher/src/main.rs:248` 也依赖 AUTOSTART 进编辑器态）——需 lead 确认是文档过期还是代码回归。 |
| `:331` | `main.rs::sync_cursor` / `device_event` / `window_event` | 现 `app_update.rs:718`（`sync_cursor`）、`app_events.rs`（`window_event`/`device_event` 转发）、`app_window.rs`；`main.rs` 只有 7 行。 |

> AGENTS 明确要求「3 个月后还成立吗」；模块表建议直接删掉行数列（会持续漂移），或只保留「职责」列；行数若保留，至少改成当前值并标注「2026-12-15 实测」。

### 7.3 `docs/HANDOFF-2026-11-25.md`

- `:18` / `:87`「GPU 逐顶点蒙皮（P4 唯一缺口）」→ 已实现：`renderer.rs:595`、`renderer/pipelines.rs:818-856`（`SKIN_VS_SPIRV`）、`descriptors.rs:113,239`（binding 14）、`shadow.rs:263,492-511`、`frame.rs:629`、`record.rs:990`，以及 `tests_geom.rs` 的 CPU/GPU 姿势对照测试。HUGO 的「P4 唯一缺口」应改为「已做（剩余为士兵资产本身 `skins=0`）」。
- `:29`（1056 passed）、`:32`（1063 tests / 174 条反向验证）、`:105`（119/174 欠账）：本轮按纪律未跑 `cargo test`，无法核验；`judge_audit` 当前声称口径是 241/245（§7.1），与 174 条不一致。列为「需 lead 验证」。
- `:4`「PROGRESS.md 6195 行」当前 PROGRESS 更大（661KB）；属日期快照，可不改。

---

## 8. 证据不足 / 需 lead 验证清单

1. **`#[allow]` 删除候选**（§5.3 A/B/C）：必须由 `cargo build --release` 验证 0 警告；`cargo test --release` 不能替代（AGENTS 铁律 F：测试用到的符号会漏报）。尤其 5 条 crate 级 allow 删除后可能浮出若干真正的死项，需决定「删/接线/cfg(test)」。
2. **clippy allow**（§5.3 D）：`cargo build` 不跑 clippy；`Cargo.toml` 的 complexity=allow 使 6+4 条冗余，但 `assertions_on_constants` 4 条有明确的「临时严格 clippy」意图。建议 lead 用 `cargo clippy`（或读配置）裁定，不要仅凭 build 结果。
3. **`audio.rs:1224 play_shot`** 的 allow 是否已陈旧：静态证据（`game/weapons.rs:227` 生产调用）很强，仍建议编译器确认。
4. **判据缺口**：`binding_and_pool_count_are_in_sync`、`tex_atlas_v_direction_matches_the_image_rows`、`lod1_matches_full_footprint`、`chunks_are_not_tinted` 是否曾存在、被改名还是被删；`cite_audit` 的 10 条 Tier-1 ghost 中 `sim_pause_gate`/`sim_step_dt` 是 `mode.rs` 源码扫描标记（可能属工具口径），其余 8 条是否已有替代判据需查 git 历史。
5. **`editor_panel_bounds_its_rows`**：很可能是 `editor_panel_is_bounded_regardless_of_entity_count`（`:1916`）的旧名；若如此，同步修改 `editor.rs:1895` 与 PROGRESS.md。
6. **`AGENTS.md:328-329` 的 `RV3D_AUTOSTART` / `RV3D_NPC_CAM` 表述**：代码行为与文档不一致（见 §7.2）；是「文档旧」还是「代码回归」需实跑或查历史 commit 确认。`launcher/src/main.rs:246-249` 的编辑器启动说明也依赖该行为。
7. **HANDOFF 的 1056/1063/174 与 `judge_audit` 的 241/245**：均需 lead 跑 `cargo test --release` / `judge_audit --strict` 确认；本轮不能跑。
8. **`launcher/src/main.rs:205` 的 `&'static mut App` 重入别名**：需 unsafe 审查分身确认 `ShowWindow` 是否可能同步重入 `wnd_proc`；若是，属真 UB 风险，不只是注释问题。
9. **`renderer/tests_geom.rs`、`audio_out.rs`、`cpu.rs`、`aipc.rs`、`drop.rs`** 在本轮被并发修改：本报告对它们的行号/状态是 16:35–16:45 的快照；lead 应用前请复核当前文件。
10. **`vec![]` / `unused` / 警告状态**：本轮未编译，无法给出「0 警告」结论；`cargo check` 也不能替代（会重放缓存旧诊断）。

---

## 9. 建议处理顺序（本轮不改源码，供 lead 安排）

1. **先修「读错就会修错」的注释**（低风险、无行为改动）：F-10（32B 消息）、F-01/F-02（鼠标/孤儿 doc）、F-11（GPU skin）、F-17（UBO 400）、F-13/F-12（18 段簇）、F-19（mode 暂停）、F-24/F-26/F-22/F-23（未接线类模块头）、F-31/F-32（net 协议/TODO）、F-35..F-39（ui 口径/接线）、F-14（doc/attr 错位）。
2. **判据名修复/补测**（§4）：优先 `tex_atlas` 两条与 `props` 两条——若确实无守卫，属于「判据自己失效」；改名类可低风险直接改注释。
3. **`#[allow]` 清理**（§5）：先删 `play_shot` + 5 条 crate 级 allow，由 lead 跑一次 `cargo build --release` 看真实浮出项；再决定零调用项的删留。clippy allow 单独按 `cargo clippy` 裁定。
4. **旧文件名/行号批量替换**（§3）：建议不要保留易漂移的 `file:line` 引用，改成「符号 + 所属模块」（例如 `renderer::obstacle_model`）；确实要保留行号的，再逐条核对。
5. **最后再更新 AGENTS/HANDOFF 数字**（§7）：模块表行数、allow 统计、未结案 #3、AUTOSTART 表述、GPU skin 状态、HANDOFF 测试数；先与 lead 确认哪些是「应改文档」还是「应改代码」。

---

### 附：本轮核过的「正向」事实（避免后续误改）

- 35 把枪（红 17 / 蓝 18）与 `ALL_WEAPONS` 长度一致（`weapon_data.rs:128, 205, 238-246`）。
- `plugin.rs` 生产命令 71 条（`add_command` 74 次 = 1 定义 + 71 注册 + 2 测试桩），与 AGENTS 口径一致。
- `cjk_glyphs.rs:8` 的 1595 code points 与文件条目/`tools/cjk_used_codepoints.txt` 一致（1595）。
- `audio_out.rs` 队列 4×2048 帧≈170ms @48k 与常量一致（`BUFFER_COUNT=4, FRAMES_PER_BUFFER=2048`）。
- `game.rs:114` `PLAYER_STEP_UP=0.45` 与 `game/net.rs:29` 重放常量一致；网络测试 `include_str!("../game.rs")` 仍能查到它。
- `GUN_HIP_DEPTH_M=0.60` 与 `app_gun.rs:243` 的 `hip_pos.z=-0.60` 一致。
- `AGENTS.md:328` 的 `RV3D_AUTOSTART` 行为见 §7.2（不是正向，留给 lead 确认）。
