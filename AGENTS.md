# AGENTS.md — Steel Front 项目记忆与 AI 交接文档

> **体量约定（请遵守）** —— 本文件每次会话被**完整注入**，是稀缺资源：
> **只写仍然生效的约束**（铁律 / 未结案 / 教训 / 验收红线）：被推翻的**直接删掉**，不留「错误 + 更正」两段；
> 已结案只留结论；**进度与时间线一律写进 `docs/PROGRESS.md`**。
> 目标 **< 48KB**；硬上限 **65,536 B**（DSH 每条指令链的 `maxBytes`）——超出先丢较宽泛文件，再对最具体文件做 UTF-8 安全截断并插预算通知。
> 改完必看字节数、留 **≥1KB** 余量；加之前先问「三个月后还成立吗」。

## 资料索引

- **历史事故**：`docs/pitfalls.md` 分 7 档汇总误区/陷阱（条目数由该文件自身维护）；**写判据前必读 `docs/pitfalls/lying-gates.md`（全是判据自己失效）**；
  开工前读总索引 §0.2 的**十个母题**。
- **进度 / 日志 / 交接**：`docs/PROGRESS.md`（**每次开工前先读**）——当前状态、历次迭代、交接规范与历史存档指针；**进度只写那个文件**。

---

## 项目

**Steel Front Engine —— 完整的自研游戏引擎**（Vulkan 1.3 当前；见 `docs/ENGINE-VISION.md`），旗舰作品是 **21 世纪架空世界观大战场 FPS《钢铁前线》**
（默认武器 **AK-12 风暴 7.62×39mm**；美术 2020s 当代东欧/中东战乱城镇：混凝土板楼 + 抹灰老城 + 破损，冷灰色调）。
引擎含渲染器（mesh/PT 分屏/GPU 蒙皮）、编辑器、AI 控制面、插件、场景与资产管线、质量闸门；对外介绍见 `README.md`。

Rust + Vulkan，lib+bin（桌面 rlib / Android cdylib）。**直接依赖 10 个**：
`ash` / `ash-window` / `winit` / `glam` / `raw-window-handle` / `log` / `env_logger` / `image` / `naga` / `rspirv`。
**依赖准入**：核心 Rust；平台绑定 / 着色器工具链按白名单加入（理由 + 许可证）；不引入第三方游戏 / 编辑器框架。rustc 1.96.1。
> ⚠ **仅 Android 的例外**：`winit` 的 `android-game-activity` 拉入 `android-activity` / `ndk` / `jni` 等传递依赖，
> 全部**仅 Android 目标生效**（清单见 `docs/PROGRESS.md` 2026-10-09 节；桌面直接依赖仍 10 个）。
> Android 构建走 `cargo ndk -t arm64-v8a check`（裸 `cargo check` 会因 cc-rs 找不到
> `aarch64-linux-android-clang++` 失败）。

## 引擎化（2026-11-25 起，交接见 `docs/HANDOFF-2026-11-25.md`）

游戏**仍可玩**是硬约束；引擎化只加能力，不改玩法。

- **编辑器**（`RV3D_EDIT=1`）：场景树 / 检视 / 资产列表 / gizmo / 撤销重做 / `Home` 对准选中；全用 `ui.rs` 的 quad + 点阵字，**没引 egui**。
  检视数值直填 X/Y/Z/YAW/SX/SY/SZ 经 `scene.set_transform <id> x y z yaw sx sy sz` 8 参数写回（非正/NaN 拒绝）；多选批量 `scene.despawn` / `visible` / `set_emissive`
  连带 `nudge` / `duplicate` / `copy` / `set_tint_many`，只读成员原子拒绝；场景树 ↑/↓ 回绕并滚动跟随；行数随检视块收缩；
  Ctrl+S/Ctrl+O 按记忆路径存盘/重读（无参复用 `Scene::project_file`；`project.new` 清空）；标题提示 TAB/F/Del；资产面板 PgUp/PgDn/滚轮翻屏、点击回写选中。
- **AI 控制面**（`RV3D_AIPC=<端口>`）：TCP 行文本协议，命令表**只有一张**（`src/engine/plugin.rs`）；编辑器和 AI 走同一路径；`pick.at` 在 `:403`。
  `SUB` 后每周期一包多行 `TEL`（当前快照，seq 版本化广播）：`tel.frame`（fps/frame_us/t/mode/sim/scale）、
  `tel.scene`（entities/sel/primary/undo/world/filter/gizmo/scroll/rows/sel_row/matched）、`tel.asset`（page/per/pages/total/sel/filtered；有面板时）、
  `tel.pick`（hit/t；最近一次 `pick.at`，随包重发）。`help [前缀]` 自省（需 `ctx.registry`）。长计划 = `docs/ENGINE-PLAN.md` §6（E1–E4 全部 ✅，记录到第 85 批）。
  🔴 **统计口径**：`src/engine/plugin.rs` 有 **77** 条生产命令（`grep -c add_command` = **82**，扣 1 条 `fn add_command` 定义 + 4 条测试桩）；
  `plugins/debug/plugin.toml` 列全 77 条（判据 `debug_manifest_matches_registered_surface` 盯同步）。
- **插件**：`add_importer(ext, fn)` → `asset.import`（内置 `glb`）；`add_editor_row(fn)` → 检视插件行（内置 `debug.sim`）；`plugin.list` 自描述；
  `PluginCtx.registry` 为空时 `asset.import` 报错（不回退内置）；无生产调用者的测试桩用 `#[cfg(test)]` 不用 `#[allow]`。
  `EnginePlugin { name, register }` + `Registry::install`（重名 panic）；`plugins/<name>/plugin.toml`（`name`/`enabled`/`asset_types`/`commands`，零依赖严格解析）
  由 `install_builtin_plugins` 读：`enabled=false` 不装；已装插件的声明必须都注册过；清单有错 ⇒ 启动 **fail-closed 一个都不装**；`RV3D_PLUGINS_DIR` 可改目录；
  不做热重载/沙箱；系统与编辑器行走注册表；清单读取已进 `ALLOWED_STD_FS_READS`。
- **分层**：`core ← engine ← {editor, game} ← app / aipc`；判据 `engine_layer_does_not_grow_game_dependencies`、`engine_core_does_not_reference_game_layer`（engine 生产代码对 `crate::game::` 硬零）。
- **六道闸门**见 `docs/ENGINE-PLAN.md` §5.4；⑤ `tools/judge_audit.py`（恒真断言/声称无断言/孤儿记账）、⑥ 它的 `--self-test`。
- **「注入会红」要记账**：真跑过才算 ⇒ `tools/inject_check.py` + `tools/injections.txt` + `tools/judge_claims_verified.txt`
  （实测 `python3 tools/judge_audit.py | grep claim_coverage` ⇒ **已验证 332 / 共 334**；未验证两条 = `obstacles_are_identical_with_and_without_assets`、
  `scale_factor_doubles_per_handle_length`；欠账只减不增）。
- 🔴 **`RV3D_EDIT_PROOF` 哈希用 `dump_lines`，不能用 `to_toml`**（后者跳过只读镜像 NPC ⇒ 播放态假装「帧帧相同」）；判据 `dump_includes_readonly_while_save_skips_them`。

### 模块地图（`src/`，按体量；行数为 2027-01-02 实测）

| 文件 | 行数 | 职责 |
|---|---|---|
| `engine/plugin.rs` | 7800 | AIPC/编辑器命令表 + 插件注册表（77 条生产命令） |
| `engine/renderer.rs` + `renderer/*.rs` | 1408 + 22 子模块 | `Renderer` 根 + 子模块再导出；改 pipeline/shader/swapchain 先跑冒烟验 VUID |
| `game/game.rs` + `game/game/*.rs` | 1141 + 14 子模块 | 模块根同上；renderer/game 共 36 文件，非测试文件最大 1709 行（`tests_geom.rs` 4627 为测试）；细分见 `docs/refactor-plan.md` |
| `lib.rs` | 1078 | `GameApp` + 事件循环 + 输入；Android `android_main` 在这里（`main.rs` 仅 6 行） |
| 编辑器/AIPC 栈：`engine/editor.rs` / `app_render.rs` / `app_events.rs` / `app_update.rs` / `engine/aipc.rs` / `app_window.rs` / `app_gun.rs` | 3578 / 2116 / 1388 / 1301 / 1102 / 980 / 665 | 场景树·检视·资产面板/Gizmo / 渲染主循环 / 事件 / 每帧状态与遥测 / AIPC 协议 / 光标窗口 / 枪模姿态 |
| `audio.rs` / `ui.rs` | 3463 / 3631 | 音效与音乐 / HUD·菜单·设置·键位表 |
| `net.rs` / `game/city.rs` / `game/ai.rs` | 5869 / 3697 / 2277 | UDP 联机·握手·会话恢复 / 程序化城市 / A*·状态机·掩体 |
| `engine/cjk_glyphs.rs` | 1639 | 生成的中文点阵字模，勿手改。守门测试 `source_cjk_codepoints_all_have_glyphs` 重扫 `src/`（注释也算）；缺字模只能改写文案；定位 `python3 tools/find_codepoint.py <HEX> <file>` |
| `game/weapons.rs` / `engine/cpu.rs` / `engine/procedural.rs` / `engine/physics.rs` / `game/map.rs` | 1723 / 2015 / 1664 / 1598 / 1570 | 武器 / CPU 亲和（只读）/ 程序化贴图 / 物理与碰撞 / TOML 关卡 |

其余：`config.rs`（`$HOME/.steel_front.cfg`，原子写）、`game/objective.rs`、`game/ai_command.rs`、`engine/ray_tracer.rs`、`engine/lighting.rs`（纯运行时，不含烘焙）、
`engine/assets.rs`、`engine/props.rs`（GLB）、`engine/meshgen.rs`、`engine/gpu_caps.rs`、`perf_log.rs`。

- 地形高度纯函数在 `engine/renderer/helpers.rs`；平坦区 = 方盘 `max(|x|,|z|) ≤ 230m`（中央 60×60 在内）。
- `GameState`：`StartMenu` / `LoadingMap` / `Playing` / `GameOver` / `Victory(Team)` / `Defeat`。
- 关卡 `assets/maps/*.toml` 6 张：`index` / `street_fight` / `open_field` / `factory_ambush` / `bridgehead` / `defense_line`。

### 验收约束（硬红线）

`cargo test --release` 全绿、**0 警告**（dead-code=0）、**依赖变更走白名单**、
commit 规范 `feat/fix/docs/chore` + 范围前缀（如 `fix(input)`、`docs(AGENTS.md)`）、
**一个功能一个 commit，禁止 mega-commit**。**一次只跑一个 cargo，禁止并行构建。**

---

## 开发环境

> **平台**：Windows / Linux 实测；macOS 目标（Metal 未验证前不宣称支持）；Android 导出目标；WSL2 作废。
> Linux 侧见 **`docs/linux-native.md`**（**命令在 §10–§15**，入口 `SteelFront.sh`）。

- **机器**：ASUS TUF FA608PM（RTX 5060 Laptop + 8940HX，12GB）/ 2560x1600。🔴 **混合输出**：面板挂 **AMD 610M**、独显不直连 ⇒ 每帧跨卡拷贝 + 核显合成；
  MUX 开关（`asusctl armoury set gpu_mux_mode 0`，需重启）可消掉，细节见 `docs/progress/ai-net-audio.md` 21.81(a)。
- **编译** `cargo build --release`；**测试** `cargo test --release`（**0 警告**是硬红线；passed 数见 `docs/PROGRESS.md`）。
  沙箱内 UDP bind 被拒 = 环境问题；换原生环境跑（别提权）。
- **GPU 能力（Windows 实测）**：`VK_EXT_mesh_shader=true`、光追 RT pipeline/AS/ray_query=true、DLSS VK_NVX=true、`present_us 101–373µs`。
- **分辨率**：默认 2560x1600（Windows `%USERPROFILE%\.steel_front.cfg`）；`RESOLUTIONS` 5 档（见铁律 C）。
- **功率**：Windows 奥创手动解锁 111.92W（默认 55W）；Linux `asusctl` + `nvidia-powerd`；🔴 基础 TGP 抬不动（`docs/linux-native.md` §7）。
- **git**：`origin = https://github.com/Jerry-Hang/steel-front.git`，分支 `master`，作者 Evernight（GitHub @Jerry-Hang），push 走 GitHub 令牌。
  🔴 Linux 钩子须可执行：`scripts/install_git_hooks.sh`（100644 ⇒ git **静默跳过**闸门）。

---

## 铁律 A — 渲染技术路线

- **主开发路径 = `VK_EXT_mesh_shader`（MESH + FRAGMENT）**：所有新渲染功能、性能优化、视觉迭代一律在 mesh 路径上做
  （`build.rs` 的 `MESH_SHADER_WGSL` + renderer mesh 管线）；支持扩展的设备自动启用。
- **传统 VERTEX + FRAGMENT 管线冻结维护**：只作缺扩展时的兼容回退，**不再新增任何功能**；冒烟基线仍要求双路径 VUID=0。
- **mesh 路径约定（勿回退）**：
  - naga 30 网格写入器对 `@builtin(vertices)` 数组内 position 的 `ADJUST_COORDINATE_SPACE` 翻转变换**失效** ⇒ WGSL 必须显式
    `v.position.y = -v.position.y`（`build.rs`，删掉会垂直镜像）。
  - `maxMeshWorkGroupCount[0]` 最低保证 65535 ⇒ 地面场 65536 workgroup 必须按查询上限分块下发（字段 `mesh_max_wg_x`）。
- **`assets/*.spv` 是运行时从磁盘读的着色器**。改 WGSL 后必须重新构建，**勿手改 .spv**（期望 SHA-256 清单在 `tools/spv_manifest.txt`，
  由 `spv_check.py` / `judge_audit.py` / `repo_consistency.py` 守门：`touch build.rs` **构建后** `git status -- assets/` 必须为空且匹配清单；
  看到它们变 dirty：先怀疑库里的是不是过期）。

---

## 铁律 B — 渲染约定（勿回退）

**坐标与深度**
- Vulkan Y 翻转**只由 shader 负责**（`triangle.vert.spv` / `hud.vert.spv` 各翻 1 次）；`app_render.rs` **禁止**再翻投影（`proj.y_axis = -proj.y_axis` 曾致上下颠倒）。
  投影用 `glam::Mat4::perspective_rh`（y-up NDC、深度 [0,1]）。
- **阴影深度 = `frag_depth = sp.z`**（glam `ortho_rh` 已是 Vulkan [0,1] 深度），`lighting.rs::world_to_shadow_uv` 同步取 `(uv, p.z)`。
- 阴影约定：UV V 镜像 `uv.y = 1-(p.y*0.5+0.5)`；光方向 = **表面→光源**（`sun.direction` 直接传，勿取负）；采样器 `.compare_enable(false)` 手动 PCF；
  地形 identity 矩阵写槽位 `INSTANCE_COUNT`(65536)（槽位 0 每帧被 `cull_and_upload` 覆盖）；2048² D32 / 半宽 400m / near=1 / far=800 / 3×3 PCF / bias 0.005,0.02
  （`RV3D_SHADOW_EXTENT` 调半宽，远平面=2×extent）；`RV3D_NO_SHADOW=1` A/B。
- 🔴 阴影**两张图**：`shadow_image`(binding 5) = 静态投射者（每 `RV3D_SHADOW_STATIC_EVERY`=30 帧）；`shadow_dyn_image`(binding 10) = NPC/士兵（每 `RV3D_SHADOW_EVERY`=2 帧）；
  片元各采一次取 `max()`；`RV3D_NO_SHADOW_SPLIT=1` 单图。两图 init 先转 `SHADER_READ_ONLY_OPTIMAL`（否则 VUID-08114），主 descriptor pool 的 SAMPLED_IMAGE 计数 +1。
  排障用 `RV3D_DEBUG_SHADOW=1`（R=frag_depth / G=深度均值）。

**顶点与着色**
- **`stride=44`，CPU/GPU 顺序不同，每个上传点逐字段重排**：CPU `[f32;11]` = pos `v[0..3]` / **normal `v[3..6]`** / uv `v[6..8]` / **color `v[8..11]`**；
  GPU `Vertex` = pos / **color** / uv / **normal**（`renderer/gpu_layout.rs`；着色器 `@location(0..3)=position/color/uv/normal`）。
  五个上传点（道具/士兵/枪/chunk/LOD）一个不能少；**按 CPU 顺序直投 = 颜色法线互换 ⇒ 彩虹楼**。
  法线来源：GLB（枪/士兵）或加载期 `ensure_smooth_normals`（道具）；**零向量 = 无数据**，片元回退屏幕导数面法线；AO/烘焙光照必须进顶点色；**绕序反了直接黑掉且不报错**。
- 实例场与障碍立方体顶点色全白化，颜色只走 tint；地形实例 tint=0.7 灰、marker tint=`WorldMarker.tint`。
- `flat_flag`：**0=地面 / 1=marker / 2=NPC(≥73729) / 1.25=Authored / 3=枪槽**；改槽位常量须同步 `build.rs::NPC_INSTANCE_BASE` 与 `renderer/gpu_layout.rs::NPC_SLOT_BASE`
  （判据 `instance_slot_layout_tests`，65537/73729/83009 全钉死）。
- `Shape::Authored`（`tint.w=6.0`）→ `flat_flag=1.25`，跳过 `window_dark` / `glass_shade`+菲涅尔 / `is_canopy` 值噪声 / marker 混凝土皮肤；漏接 = GLB 立面叠错位窗带（D11）。
- 调试开关：`RV3D_PROC_TEX=0`、`RV3D_NO_SHADOW=1`、`RV3D_SKIN_TEX=0`（皮肤贴图默认开）、`RV3D_INSPECT=1`。

**地面**
- 地面 quad 绕序 `[0,2,1,0,3,2]`；正向 → 整片地面消失只剩 clear color。实例矩阵纯平移 y=+0.05；地形下沉 `TERRAIN_RENDER_SINK=0.35`（只平坦区）。
- 地面细节：`GROUND_DETAIL_BINDING=9`；图像必须 `R8G8B8A8_UNORM`（线性、非 SRGB）；纹素编码 `lum*0.5`；`GROUND_DETAIL_SIZE=512` 满足 `2/512 == GROUND_DETAIL_TEXEL_M=0.00390625`；
  增益 `GROUND_DETAIL_GAIN=2.0`；`build.rs` 用 `light_data.flags.w >= 0.5` 门控、`g<=0` 回退 ×1。**改一侧必须同时看另一侧**。
- 地形高度（`renderer/helpers.rs`）：**方盘** `max(|x|,|z|) ≤ 230m` 内 y=0（城市 ±222m 含四角；判据 `city_sits_entirely_on_flat_ground`）；方边外 ≤15m 值噪声丘陵；`terrain_height_at` 同源。

**管线与缓冲**
- 主管线 `depth_test_enable=true`；**枪模独立 `gun_pipeline`**（`depth_test=OFF` 且不写深度，否则挡 HUD/粒子）。
- GLB 绕序与引擎相反，`props::merge` 统一换面；纯旋转+等比缩放+平移不改绕序，索引交换是刻意的。
- **实例 buffer 只允许 `INSTANCE_BUFFER_ELEMS = SOLDIER_INSTANCE_BASE + MAX_SOLDIER_INSTANCES`（83779）单一定义 + 编译期 `assert!`**（`renderer/gpu_layout.rs`）；
  建 buffer、主管线 `descriptor.range()`、阴影 pass 的 `descriptor.range()` 三处同源；不同步 = **静默越界读**（不崩不报 VUID、返回全零 → 几何全消失）。
- 道具 buffer **固定容量一次分配**，不按需重建（destroy 在飞 buffer → device lost）；`PROP_INSTANCE_INDEX = GUN_INSTANCE_INDEX + 1` 单槽。
- 道具剔除在**合并阶段按街区分桶**、每桶一次 draw call（`PROP_BIN_CELL_M = 10.0`）。
- 验证层 `RV3D_VALIDATION=1`（默认关）：改 pipeline/swapchain/同步/描述符前先开；交换链用 `scripts/run_resize_probe.ps1`。
  🔴 **最强跑法 = 整局 gameplay + 验证层**：`RV3D_VALIDATION=1 DISABLE_RTSS_LAYER=1 DISABLE_GAMEPP_LAYER=1 run_survive_pm.ps1 -Secs 400 -NoShot` ⇒ 通关；20 秒 perf/probe 只证明「启动不炸」。
- 改共享计算（如 `fp_gun_pre`）必须**双模式**截图：第一人称 + `RV3D_INSPECT=1`。
- 性能日志 `marker`/`npc` = 每帧 `upload_markers`/`upload_npcs` 的 (near+far) 计数。
- 🧊 **HUD 磨砂玻璃**：仅当本帧有 `Quad::glass` 才把 HUD 挪到 overlay pass，并在主 pass 后做 `交换链→(LINEAR)→320×200` blit 当模糊图（8×8 盒式平均）；游戏内 HUD 逐字节不变，`RV3D_MENU_GLASS=0` 关。
  三处 HUD 绘制都要绑 `hud_glass_set`（含 PT），PT 强制 `glass=0`。
- 🔴 **两个 `npc` 别混**：HUD `npc: I{} P{} C{} A{}` = NPC 状态人数（与渲染无关）；perf 日志 `npc=` = 箱体实例数（`last_npc_box_near + last_npc_box_far`）。

**玩家碰撞契约**
- 🔴 `PlayerBody::push_out_of_aabb` 带 Y 判据：只有玩家垂直区间 `[pos.y, pos.y+eye_height]` 与 `Aabb` 的 `[min.y,max.y]` 相交才推挤。
- 🔴 **站立面 = `max(terrain_height_at(x,z), PlayerBody::support_height(world, PLAYER_STEP_UP))`**；`support_height` 取水平范围（按 radius 外扩）内顶面不高于 `pos.y+step_up` 的盒子顶面最大值，无盒子返回负无穷。
  **两条必须成对**。`PLAYER_STEP_UP=0.45` m：路缘/台阶可迈，护栏(1.5m)/集装箱(2.6m)必须跳。

**呈现模式**
- `RV3D_PRESENT_MODE` = `immediate`/`fifo`/`mailbox`；引擎默认 **IMMEDIATE**，玩家路径 `SteelFront.bat` 设 `mailbox`（FIFO 可能等不到 vblank 锁死）。
- 🔴 **失焦 ≠ 停止渲染**：`RV3D_BG_FPS`（默认 0=不限；`SteelFront.bat` 设 20）；GPU Engine 计数器须按 `luid` 分组；`RV3D_FORCE_UNFOCUSED=1`。⚠️ IMMEDIATE 在真实显示器持续撕裂；静态截图是合成帧。
- 🔴 独显长跑用 `mailbox`；**所有 Vulkan 等待必须有上界**：acquire 1s（连 3 次 ⇒ 降级 mailbox 重建）、围栏 5s（连 3 次 ⇒ `gpu_stalled`）。
  判据 `swapchain_waits_are_bounded` + `no_unbounded_wait_on_vulkan_calls`；`perf_run.ps1` 保持 IMMEDIATE。
- 🔴 **acquire 成功之后不许提前 return**（`image_available` 不随交换链重建）：`suboptimal` 只登记、本帧照常 present，重建放 present 后（判据 `frame_action` + `acquire_suboptimal_never_aborts_before_present`）。
- 🔴 **命令缓冲按在飞帧槽位索引，不按 `image_index`**（同一图像可连续两帧 acquire）；判据 `command_buffer_is_indexed_by_frame_slot_not_by_swapchain_image`。
- 🔴 **上传缓冲先建新的、成功了再拆旧的**；失败保留旧句柄，destroy 后字段立刻 `null`（否则阴影 pass 绑已销毁句柄、退出二次 destroy）；生长判据 `need > capacity`；判据 `upload_buffers_are_created_before_the_old_ones_are_destroyed`。
- 🔴 **设备丢失 = 不可恢复**：`device_lost` 粘性位后不再提交/重建；判据 `device_lost_stops_rebuilding` + `should_retry_swapchain`（重建失败限流 1 Hz）。
- 🔴 验证要覆盖**非默认配置**（PT 上屏 blit 曾写死 2560x1600 ⇒ `VUID-vkCmdBlitImage-dstOffset-00248`）；判据 `blit_regions_never_hardcode_pixel_extents`。
- 🔴 交换链 create info 被驱动回写 `imageUsage` 多出 STORAGE（关验证层也会）；**传副本给驱动**、日志只打印申请的；验证层的 `02275`/`01778` 噪声来自此。

**天空 / 雾 / 建筑**
- 天空：主 pass 最先画全屏三角形（`init_sky_pipeline`，80B push，无描述符集、不写深度；`void_mode` 跳过）；雾色与地平线色单一真源 `build.rs::SKY_*_XYZ`（判据 `sky_and_fog_colors_share_one_source`）。
- 建筑：`city.rs::pick_building` 缩放取 **`min(w/gw, d/gd)`**（不是 `max`，否则相邻楼穿插）；「无形的墙」用碰撞盒设真实视觉尺寸消掉（`building_at` 按 `half_footprint × scale`）。

**路径追踪（PT，默认关）**
- 默认关 = 整帧替换光栅的调试/烘焙参照视图；`RV3D_PT_LIVE=0` 强制关。
- **PT/光栅分屏** `RV3D_PT_SPLIT=<0..1>`（1=整屏 PT、0=只光栅、0.5=左半 PT+右半本帧光栅，源按同比例裁剪不压扁）；`helpers::pt_split_rect`；
  分屏时交换链从 `swapchain_final_layout(headless)` 转 TRANSFER_DST（不能 UNDEFINED，会丢光栅画面），blit 后按同一 helper 转回。
- 610M 核显跑 PT 用 `RV3D_PT_SIZE=640`（默认 2560×1600 实测 DEVICE_LOST）；独显 `RV3D_GPU=dgpu` 的 2560×1600 PT 正常；PT 参照图光栅侧无道具（三角 >400000 只进盒体）。
- 采样种子含帧索引（`frameSeed*64+b`）；push constants 7×vec4=112B（`PtParams::pack` 与 GLSL `PC{a..g}` 的 `.size(112)` 同步）；累积 barrier `GENERAL→GENERAL`（UNDEFINED = 白做）；
  `pt_frame >= pt_spp_target` 停派发；`RV3D_PT_SPP` 覆盖目标。
- 🔴 **实例缩放 ↔ 真实尺寸**必须同改所有消费者：`pt_set_scene_markers` 的 `* 0.5` 是遗留；还原半尺寸一律乘 `Shape::template_half_extent`。
- 时域累积变化判定粒度必须粗于相机 idle 抖动（现值 ~0.5m/~3°/~0.01）；1mm 版「永不收敛」。
- RT 命中：`rayQueryGetIntersectionTypeEXT(q,1)` 必须是 **committed**；**RT 已验证必须给命中着色图像**，不能只给 rays/s。
- 着色器 `assets/rt/pt_panorama.glsl` → `scripts/compile_pt.ps1` → `.spv`，过 `spirv-val --target-env vulkan1.3`；盒面法线 `(primitive % 12) / 2`。
- `PT_MAX_BOXES=2048` 一次分配；**BLAS 按容量上限**（按当前盒数会越界写 device lost）；scratch 归 `PtAssets`；两次构建间加 barrier。
- 🔴 存储图像逐位相等：`pt_img` 是 `rgba8` ⇒ 图像与 view 都 `R8G8B8A8_UNORM`；建图前查 `optimal_tiling_features.STORAGE_IMAGE`。
- 🔴 PT 要 blit ⇒ `image_usage` 含 `TRANSFER_DST`；HUD overlay 必须独立管线（1 采样、无深度、`render_pass = hud_render_pass`；主 pass 那条 MSAA 4x 带深度 ⇒ `renderPass-02684`）；
  `initialLayout=COLOR_ATTACHMENT_OPTIMAL`、`finalLayout=PRESENT_SRC_KHR`，别再补收尾 barrier（`oldLayout-01197`）。

**弹孔（弹着标记）**
- 链路：命中障碍 → `ImpactMark`（环形 192 / 寿命 30s / 末 3s 收缩，`game/game.rs`）→ WorldMarker 方片 → `Renderer::append_markers`（**只进光栅、不喂 PT**；混进 PT 会让 BLAS 每帧重建）。`RV3D_NO_DECALS=1` A/B。
- 🔴 弹孔贴「可见面」：marker 可见尺寸 == 碰撞 AABB（唯一真源 `geom::Shape::template_half_extent`，判据 `marker_visible_size_matches_aabb`）；可见面大了就被几何盖住。
- 🔴 命中体取**参数 t 最小**的那个，不是 `world.bodies` 第一个（那是建关顺序）。
- 方片 8cm 见方 / 厚 1.6cm / 沿法线外移 0.4cm；`tint.w` 取 `Shape::Authored`（纯色，否则叠窗带）。
- 「墙上没有孔」⇒ 先问「我贴的那个面，是不是被画出来的那个面」。

---

## 铁律 C — 输入 / 键位 / 分辨率 / 鼠标安全

### ⭐ 鼠标安全协议

> 引擎自己抓光标，抓取期间鼠标被锁 → 用户的机器会「像死机」。
> **按键用 `PostMessage` 投给游戏窗口句柄，不用 `SendInput`、不用 `SetForegroundWindow`**。
> 截图用 `PrintWindow`，不前置窗口。每次启动游戏必须用 `cap_safe.ps1`（`finally` 里 taskkill + 硬超时）。
> 手动流程 = 启动后点一下游戏窗口 → 按 R 进入操控；死亡后再按一次 R 复活。
> `RV3D_AUTOSTART=1` **会自动开始**（`StartMenu`/`LoadingMap` → `on_any_key()`；无头冒烟靠它进 Playing）；
> `RV3D_NPC_CAM` / `RV3D_CAM` 单独**不会**自动开始（固定机位分支只有在同时给 `RV3D_AUTOSTART=1` 时才 `on_any_key()`）。

### 光标捕获与视角（`app_window.rs::sync_cursor` / `lib.rs::{device_event, window_event}`）

- `want = self.focused && state==Playing && !settings_open && !esc_menu_open`。
- **`focused` 初值必须是 `false`**：写成 `true` 时若窗口被别的程序占前台，winit 只在 `WM_SETFOCUS` 才发 `Focused(true)` ⇒ 自认为有焦点 ⇒ ClipCursor 把指针钉成 1×1（「鼠标死锁」）。
- **捕获态的视角来源只有两条且互为唯一出口**：`device_event` 的 `MouseMotion` 与 `window_event` 的 `CursorMoved`（`cursor_locked` 时直接 `return`）。
- 🔴 **`DeviceEvent::MouseMotion` 在 Windows 上不存在**：winit 0.30 的 Windows 后端只构造 `Added` / `Removed`。**Windows 上绝不能用 `Locked`**——锁定即视角失效，且编译期/运行期都不报错。
  现由常量 `RAW_MOUSE_MOTION` + 纯函数 `cursor_grab_plan` 决定，Windows 走 `Confined` + 绝对位置路径（`grab=confined, look=absolute`）。
- **非捕获态有拖拽转视角路径**（`dragging` 由左键按下置位）。该路径每个事件后把真实光标 warp 回窗口中心并把 `last_cursor` 设为该中心。
- `MAX_LOOK_DELTA_PX = 512`（绝对位置单次位移上限，超过视为光标传送）/ `MAX_RAW_LOOK_DELTA = 1024`。

### ⭐ 无焦点视角注入配方（实测标定，误差 0.3%）

`scripts/pm_play.ps1` 是正确的参照实现，**照抄，别再重推**。四条缺一不可：
① 必须 `PostMessage`；② **每步前重按左键**再投移动（否则 `CursorLeft` 让 `dragging=false`）；
③ 每步用「窗口中心 + step」**不累加**（步长 400、每次差 1px）；④ 步间隔 **>150ms（用 300ms）**（`recenter_pending_until` 的窗口会吞 `CursorMoved`）。
实测标定：1200px → **-170.30°**（模型预测 -170.79°，误差 0.3%）；**`SetCursorPos` 走不通**（收到 0 个事件）。

### 键位与方向

- **键码一律用 winit 0.30 `KeyCode` 枚举序号**（KeyW=41 / KeyS=37 / KeyA=19 / KeyD=22 / KeyR=36 / Space=62 / ContextMenu=54 / Escape=114），**不是 USB HID 码**；升级 winit 先跑 `ui.rs::winit_keycode_indices_match_table`。
- 🔴 **注入脚本另用 Windows 虚拟键码 VK**（进 `PostMessage(WM_KEYDOWN)` 的 `wParam`：R=82 C=67 Z=90 W=87 A=65 S=83 D=68 Space=32 Tab=9 Esc=27 Shift=16）；混用 = 发出去了但游戏零响应。
  `lParam` 的 **bit16-23 必须是扫描码**（`MapVirtualKey(vk,0)`）；`cap_safe.ps1` 的 `-Keys` 收 VK 码；句柄用 `FindWindowW(None, "Steel Front - Vulkan")` + 轮询（`Process.MainWindowHandle` 不对）；
  `pm_play.ps1` / `gameplay_smoke_pm.py` 是正确参照。
- `config.rs bindings_version=1`：旧版 HID 键码配置整体忽略回退默认（**勿删迁移逻辑**）。
- **鼠标水平** `look()` → `yaw -= dx*sens`（右移 = 右转）；**垂直** `pitch += dy*sens`（winit Y 向下 ⇒ dy>0 = 低头），后坐力 `pitch -= recoil_pitch*dt`。**勿再翻 pitch**。
- **灵敏度**：`game/game/player.rs::sensitivity_rads() = 0.0005 + hud.sensitivity * 0.002`（默认 0.5 → 0.0015 rad/px），`app_update.rs` 每帧 `set_mouse_sens` 同步；`engine/camera.rs::set_mouse_sens` 夹在 `[0.0005, 0.02]`。
  **勿改回 0.003 起步**。注入脚本必须从 `~/.steel_front.cfg` 读真实灵敏度。
- 死亡重开：R 或 Enter。保留键 ESC / TAB / ENTER / F12 / Q / E / N 不可重绑；`Tab`（VK 9）在玩法态**不切视角**。
- 🔴 **调试相机取证必须带 `RV3D_NO_NPC_CULL=1`**：`npc_occluded()` 是**以「玩家眼位」为中心**的剔除；`RV3D_CAM` / `RV3D_NPC_CAM` 把相机移开时玩家仍在原点
  ⇒ 眼前的人被判为「从玩家位置看不到」⇒ 剔除。**这是「看不到士兵」的真正原因**，不是模型/遮挡/取景。
- 🔴 **`RV3D_CAM` 的朝向与 pitch 必须先标定**：`forward = (-sin(yaw), 0, -cos(yaw))` ⇒ **yaw=90° 面向 −X，不是 +X**；**负 pitch = 抬头**（`-84` 是天空），俯看用**正**值（`:0,84`），平视 `:0,0`。
  用任何角度前先拿已知会在/不在视野里的物体验朝向，别信直觉。

### 分辨率

`RESOLUTIONS` 5 档：1280x720 / 1280x800 / 1600x900 / 1920x1080 / 2560x1600；显式配置非预设分辨率会回退首项；
默认按主显示器宽高比：16:10 → 1280x800，16:9 及其它 → 1280x720（**仅首次运行生效**）。

---

## 铁律 D — 建模与资产

- 建模一律 **headless** `--background --python`，**不要自动化 Blender GUI**（抢焦点/鼠标，违反鼠标安全协议）。
  Windows `blender.exe`（5.2.1 LTS）；Linux `~/opt/blender-5.2.1-linux-x64/blender`。探针 `tools/glb_survey.py` / `tools/glb_probe.py`。
- **单位约定（勿改）**：1 单位 = 1 米；原点在**底面中心**（z=0，其余 z≥0）；Blender +Z 上；导出 `export_yup=True`；单 mesh / 单 primitive / 节点不带变换。
- Blender 5.2 导出器：`export_vertex_color` 是 **ENUM**，用 `"NAME"` + `export_vertex_color_name="Col"`；`COLOR_0` 是 VEC4+u16，接引擎必须解决格式不匹配。
- **枪械资产朝向已规范化并烘进顶点**：muzzle **+Z** / up **+Y** / right **+X**、bbox 居中、最长边 = 1.0。`app_gun.rs` 的 `scale = 1.35/longest` 因此恒等于 1.35。
  **绝不能反过来依赖朝向启发式「修正」朝向**。
- 枪械色彩空间：`Image.pixels` 返回**原始 sRGB 编码值**（脚本自己做 sRGB→linear）；`baseColorFactor` 已是线性直接用；贴图 socket 的 0.8 默认值**刻意忽略**。
- 枪模 buffer **只增不减**：容量 = `max(32768, next_pow2(顶点))` / `max(262144, next_pow2(索引))`。🔴 AK-12M = **63283 顶点（容量 65536 = 96.6%）** / 70479 索引。
  换更大的枪会触发一次扩容重建 ⇒ **扩容前必须 `device_wait_idle()`**；**换成更小的枪绝不允许重建**（destroy 在飞 buffer = device lost）。
  回归测试 `gun_glb_indices_all_in_range` 逐把校验 GLB 索引范围（越界索引 = GPU 顶点抓取越界 = 设备消失，同样不报 VUID）。
- 程序化贴图（勿回退）：写 `R8G8B8A8_SRGB` 前必须 linear→sRGB 编码；材质分域用**世界尺度** value_noise（biome ~120m、detail ~10m），
  旧 `fbm(x*0.025)`（2560m）会致整图单色；`RV3D_PROC_TEX=0` 回退做 A/B；`MARKER_INSTANCE_BASE=65537`；片元用 world-space UV。
- `SteelFront.bat` / `SteelFront.sh` 的 touch 列表**必须含 `build.rs` 与 `build_spv_rt.rs`**（否则改着色器后 cargo 静默不重编 = 启动旧版本）。

### ⭐ 设计化建模链路

> 建筑模块由 `tools/blender/build_city_kit.py` 生成，比例**照着真实板楼/抹灰楼写死**。

```bash
blender --background --python tools/blender/survey_props.py -- assets/props "*.glb"   # 尺寸普查
blender --background --python tools/blender/build_city_kit.py -- <out_dir> [name...]  # 生成
blender --background --python tools/blender/preview_glb.py -- <in.glb> <prefix> [n]   # 4 视图
```

**生成到临时目录、看过 4 视图再入库**。

- **视觉杠杆**：GLB 不导出法线（引擎按位置平均），硬边靠真几何；AO/明暗必须烘进顶点色。
- **尺寸契约**：`city.rs` 按占地摆放 ⇒ 越界会插进邻居 ⇒ **外挑一律改内凹**；允许小外挑上限 **0.06m/侧**。
- **层高反解**：总高固定，`上层 = 3.15`（= 引擎 `FLOOR_H`），**底层吸收余量**。
- **绕序交给叉积判定**：`add_quad_n()` 按「意图法线」算叉积、反了就翻；引擎对反面**直接黑掉且不报错**，手推绕序是静默事故。
- ⚠ **预览图只对几何与比例可信，对最终颜色不可信**（Blender 光照 + AgX）；**颜色必须在引擎里判**（`RV3D_CAM`）。
- **顶点预算**：容量 2^21 = 2,097,152；`building_tall` / `tree_oak` 占大头；改动用 `propdraw:` 几何量验收（GLB 已焊接 = 顶点数即真几何）。
- 🔴 **道具/GLB 通则**：逐面 UV 岛 + `export_normals=True` 会阻止顶点共享，而引擎**不需要**这两样（`Shape::Authored` 跳过采样 UV，`assets.rs` 只要 POSITION）；
  改法 = `tools/blender/weld_props.py`（pos+color 去重、UV 常量、`export_normals=False`）。**改道具 = 改生成器 → 重跑 → 再焊接，绝不在已焊结果上补颜色**。
- **确定性**：生成器用 `zlib.crc32`（`hash(str)` 每进程都变）。
- 同型号建筑的「克隆军团」由 `props.rs::placement_tint` 治（逐摆放确定性色调 ±12%），不靠堆型号。

---

## 铁律 E — 平台 / 指令集 / 线程

- **原生 Metal 是一等目标后端（规划中）**：无 macOS 设备，未实现 / 未验证；验证前不宣称支持；MoltenVK 仅临时，RHI 先行，上层不泄露 Vulkan 类型。
- AArch64 NEON `cull_spheres_neon`（4 实例/批、非 FMA、与标量**逐位一致**）；ash 字符串指针统一 `RawCString`；`sched_setaffinity` 仅 `target_os="linux"`；
  交叉验证 `cargo check --target aarch64-unknown-linux-gnu`。
- **AVX-512**：AMD Zen4/Zen5 启用；Intel 11 代默认关（能效/降频负收益）、12 代起**防御性关闭**（出厂熔丝禁用，防虚拟化透传）；`RV3D_DISABLE_AVX512=1` 强制关。
- **线程红线**：攻击态/接火 NPC **必须每帧步进**（降频仅限无感知非攻击 NPC：`AI_FAR_DECIMATE=4`，`RV3D_AI_DECIMATE=off` 关）；渲染**不拆线程**；
  **不可写死 SMT 奇偶**（读 sysfs 每对取最小 vCPU）。
- 硬件门槛：引擎目标最低 GPU = GTX 900 系 / RX 470+（回退档，待实机验证）；详见 `docs/hardware-requirements-2026-08-11.md`。

---

## 铁律 F — 协作 / 上下文 / 工具

- **并行分身**：文件集两两不相交；**分身禁止 cargo 与 git**（同一时间只允许一个 cargo）；上万行的模块树禁止整文件重写，只许精确 edit；开工前先把在飞改动 commit 成干净基线。
- 🔴 **双轨同步（每个项目必做）**：代码进 GitHub 的同时写进 ACDM 记忆库（`acdm-record <项目> "<摘要>" <仓库内相对文件...>` + `acdm-sync`，规范见 `Jerry-Hang/acdm`）。
- **上下文节约**：不读编译产物（`target/`、`Cargo.lock`、`*.spv`、`*.rlib`）、不反汇编（先 `spirv-dis` 到临时文件）；大文件先 rg 定位再限定行号读；`git diff` 一律 `--stat`（教训 8）。
- 🔴 **`cargo check` 不能替代 0 警告闸门**（会重放旧诊断）；`cargo test --release` 也不算（`cfg(test)` 会漏报）；**0 警告只用 `cargo build --release` 验**。
- 🔴 **`> file` 在 PowerShell 会写成 UTF-16**：取 HEAD 字节用 `git checkout-index` / `git cat-file`，或看 `git diff` / `git status`；不要用 PowerShell 的 `>`。
- 🔴 **`git commit -m` 的中文消息里不要出现 ASCII 双引号**（shell 会再解析一次 ⇒ 拆 pathspec）；引用一律用「」。
- 🔴 **脚本取备份必须取「未改动的」那一份**：从 `git show HEAD:` 取，或开头判断已存在则复用，**回滚用 `git checkout --`**（教训 30）。
- **「规划中」的 dead code 要回答为什么没接线，不许加 `#[allow]` 了事**；清陈旧压制只能用编译器判定。模块级 `#![allow(dead_code)]` 现仅 `net.rs` / `engine/physics.rs`（2027-01-02 实测）。
- 🔴 **未结案条目会过期**：动某条前先 `rg` 确认它引用的符号/文件还在；结案时把条目本身改掉或删掉。
- 🔴 **核对文档常量 vs 源码别写正则**（`pub const PT_MAX_BOXES: usize = 2048;` 中间夹类型和额外的 `=`）；用 `rg --fixed-strings "const $NAME"` 看整行。
  同一形态：先有结论，再写一个刚好能「证明」它的工具。
- **阈值纪律**：验收门槛越线先判首帧/冷缓存（仅首样本越线 + `npc` 远低于稳态 + `wait_fence ≈ frame`），重跑确认；**别改测试、别调阈值**。
- **验收口径**：`run_smoke_pm.ps1` → `gameplay_smoke_pm.py`，判据 = **`panics==0` + `killed>=1` + 没有未知 VUID**（三条已验证噪声不计：`02275`/`01778`、RTSS/GamePP 的 `flags-parameter`；别的 VUID 一律 FAIL）。
  🔴 `RV3D_VALIDATION` 未开时脚本明说「VUID 判据不适用」——`vuid==0` 是结构性恒真（教训 46 同形）。**无 fps 门槛**；`playtest_perf.py` 另一套口径（时长制，击杀不判 FAIL）。
- 微基准：`cargo test --release <名> -- --nocapture --test-threads=1`（`shockwave_path_microbench` / `simd_cull_microbench`）；`RV3D_FORCE_SIMD=avx512|avx2|avx|sse4.2|scalar`（不支持则告警回退）。
- `cargo clippy --fix` 在本仓不可用（build.rs 代码生成缓存行为），别再试。

### 常用命令（Linux 原生；Windows 见 `docs/linux-native.md` / `scripts/*.ps1`）

```bash
cargo build --release   # 0 警告只能这样验；cargo test --release 另跑
python3 tools/cjk_cover_check.py      # 字模守门：红了改写文案，别加字模
python3 tools/commit_guard.py --scan .  # 提交白名单 + 密钥扫描
python3 tools/judge_audit.py [--self-test]  # 判据自检
python3 tools/inject_check.py         # 按 tools/injections.txt 验「注入会红」
python3 tools/spv_check.py            # SPIR-V 清单一致
python3 tools/repo_consistency.py     # 构建后 assets 干净 + 清单一致

# 无窗口取证（永远是这四条）→ /tmp/steel_front_<epoch>.png
RV3D_GPU=dgpu RV3D_HEADLESS=1 RV3D_HEADLESS_SIZE=640x400 RV3D_AUTOSTART=1 \
RV3D_SHOT_AT=<秒> RV3D_EXIT_AFTER=<秒> ./target/release/steel-front
# 编辑态自证 RV3D_EDIT=1 RV3D_EDIT_PROOF=1（哈希帧帧相同）；播放态对照 RV3D_EDIT=0（帧帧不同）
# AI 控制面：RV3D_AIPC=<端口> + CMD <命令>（NC 风格）
```

⚠ 截图脚本的游戏日志是 **`logs/<tag>.log.err`**（stdout 的 `.log` 常是空文件）。

---

## 铁律 G — 凭据 / 提交白名单

- **真实密钥/令牌一律不进仓库**（含「先提交、回头再删」：历史 blob 清不掉）——**只从环境变量或仓库外的本地凭据文件（权限 600）读**，运行时读取、不落盘；
  文档写 `<YOUR_KEY>`。**判断某个 key 是否仍有效 = 直接打一次只读接口看 401**；清历史不等于止损，轮换才是。
- **提交侧闸门**：`core.hooksPath` → `.githooks`（`scripts/install_git_hooks.ps1` 安装，**链式保留**既有外部 hooks 目录的 pre-push 密钥门——直接改指会把它**静默**关掉）。
  规则 = 路径白名单 + 路径拒绝表 + 内容扫描，**默认拒绝**；放行要改 `tools/commit_guard.py` 的白名单（改动即留痕）。
  手动巡检 `python3 tools/commit_guard.py --scan`；历史审计 `python3 tools/history_secret_audit.py`。
- **`scripts/*.ps1` 的每一行都不许以非 ASCII 字节结尾**（测试 `powershell_scripts_never_end_a_line_with_a_non_ascii_byte`）：PS 5.1 按 ANSI(GBK) 读无 BOM 的 .ps1，
  行尾中文会被当成 GBK 首字节 ⇒ 吃掉行尾、下一行并进这一行；若这行是注释，下一行代码被静默注释掉。中文写在行中间无害，**行尾必须是 ASCII**。

---

## 铁律 H — 导航网格与寻路

- **建网规则只有一个真源**：`game/game/map_util.rs::block_obstacle_cells`（`apply_level` 与单测共用，别在别处写第二套）。按尺寸分两类：
  - **长件**（任一水平方向 ≥ `CELL_BLOCK_LONG_EXTENT_M` = 8m；沙袋/矮墙/围墙/建筑）**碰到就封**——NPC 必须绕行，路径不许穿墙；
  - **短件**（隔离墩 6m / 长椅 6m / 花坛 3.4m / 哨塔 3m / 护柱 0.34m / 树 0.4m）按**覆盖率 ≥1/3 格**（`CELL_BLOCK_MIN_OVERLAP_M2`）才封格。
  🔴 4m 格子对 1:1 世界太粗：「碰到就封」会把装饰件连成墙、把玩家封在孤岛；全按覆盖率又让 1m 厚沙袋不封格 ⇒ 路径穿墙、NPC 在凹角磨死。
- **不变式**：出生环（40–80m）上每个可站立点都必须在玩家可达域内（`wave_spawn_ring_is_reachable_from_the_player` + `ai::reachable_mask`）。
  🔴 **出生点必须吸附**：`Game::nearest_in_component` / `ai::largest_component_mask`（波次=玩家所在域；压力=最大连通域），否则部队生在 2–9 格小口袋里；判据 = `aidiag: astar 1s … 连通域穷尽` 应为 0。
  **改地图 / 建网规则后先跑它。**
- **改关卡障碍按 4m 网格思考**：缺口要 ≥10m 且**对齐格子边界**（世界坐标 0±4k）才留得住通道；6m 缺口跨边界会被邻墙伸进来的 1m 封死。
- **移动侧**：`step_with_slide` —— 整步被障碍推回 > 半步时，把意图方向投影到接触面切向再走一次；正撞无切向 / 滑动更差则保留推回点，**绝不倒退**。判据 = `aidiag: move` 的「被障碍抵消」必须远小于「想走」。
- **诊断开关**：`RV3D_AI_DIAG=1` 打 `aidiag: move 1s`（真实速度/停滞/想走/被障碍抵消/分离力/最远 3 只的战术+目标+路点）与 `aidiag: #id …`（状态/视距/遮挡/路点）；`Npc::last_goal` = 本帧目标世界坐标。

---

## 🔴 未结案清单

> 按「值不值得下一轮动手」排序。**没有 lead 的不要瞎猜。**

1. **D12 士兵近距观感**：默认载入 `assets/soldier/soldier_rig.glb`（`tools/blender/build_soldier_rig.py` 生成；skin=1、7 骨骼、**idle/walk/run/aim 四 clip**（run 0.6s）、**2544 三角 / 1368 顶点**、1.84 m；Blender 基本体建模，配色提亮一档）。
   状态映射 `Idle→idle`、`Patrol→walk`、`Chase→run`、`Attack→aim`（缺 run/walk 互相回退）；0.15s 交叉淡入、有界 FK `<=4`/帧、`<=768` 实例、`sim.pause`/`sim.step` 同步。
   `npc.state <idx> <Idle|Patrol|Chase|Attack>` 只改状态机；`python3 tools/showcase_soldier.py` 出四态剧照 `docs/showcase/soldier_states.png`；`python3 tools/proof_soldier_walk.py` 三帧取证 + 固定姿态 GPU/CPU 0 差异。
   **仍是程序化替身**；换正式角色资产只需替换该 GLB（保持 skin + 四 clip 名）。
2. **PT 与光栅同屏**：分屏对比已做（`RV3D_PT_SPLIT`）。**未做**：像素重投影复用或运动自适应 spp；`signature()` 分层（~0.5m/~3°/~0.01），**勿回退到 1mm**。PT 曝光已进 `config.rs`。
3. **联网**：UDP Input/Snapshot + 插值 + 超时 + 清理 + 重连已接线（`net.rs` 单测）；**双进程握手已验通**（`net_pair.sh`）；**S2 握手 + 会话恢复 + 快照增量压缩（SnapshotQ/D、SnapAck、Resume、InputAck）已接线**；
   输入预测 + 回滚重放已接线（`predict_plan`；`record_input`/`pending_log` + `replay_pending` 当误差参照，不改本地物理；`InputAck` 裁剪）。**未做**：NAT 打洞真机、真实两机实战场。

### 已结案（其余见 `docs/PROGRESS.md`）

- **DLSS 不接**（顶点瓶颈：面积 1/4 只 +12%；重开 = 面积 1/4 而 fps 涨 >40%）。
- `flags-parameter` VUID = RTSS/GamePP；广场「坑」= 水平面绕序（`horizontal_winding_tests`）；D4 墙缝亮条 = 檐梁 < 天空，非缺陷；`spirv-val` 靠 `strip_workgroup_explicit_layout`（测试锁两向）。
- 重组判据 = 存活 < 编制×0.55 且战果 < 8；红蓝不对称结论已撤回（噪声主导）。

## 教训清单（跨迭代去重合并）

> **45 条内容**（编号 1–47；`23` 并入 `8`、`35` 并入 `43`，编号沿用历史、不复用）。**只留可执行的判据**，案例细节见 `docs/PROGRESS.md`。

1. **新结论与旧约束冲突 ⇒ 删掉旧的那条**（不许「错误版 + 更正版」并存）。
2. **先读文档，再动手。**
3. **判「某个面没画/形状不对」先拍正侧对或正俯视**，别在 45° 斜透视裁剪上判读。
4. **判结构先量尺寸对表设计值**；反算前 FOV/距离必须查代码，不能估。
5. **取证图必须带 provenance**（文件名 + 哪个 commit 的 exe + 相机高度）。
6. **别用「看着像什么」代替验证**；别用没验证过的输入（hFOV、距离、函数归属）。
7. **改源码用编辑器工具，不过 PowerShell 字符串**；`.ps1` 行尾必须 ASCII（铁律 G）。
8. **行号以 `read` 为准**（`Get-Content` 数不准）；怀疑配置没生效先用能正确解码的工具复核，再动手修。
9. **先看日志再看图。**
10. **脚本 kill 的「拆机噪声」不是崩溃**：与在飞帧竞争会刷 `device has been lost`。
11. **`.log` 常是空文件**，游戏日志看 **`.log.err`**。
12. **筛选阈值要从「现象」反推**（曾把真凶整条过滤掉）。
13. **「没有豁口」≠「闭合」。**
14. **恒真的断言等于没写**；把**错误结论**固化成回归测试也发生过。
15. **越界读是静默的**（三处副本不同步 → 不崩不报 VUID、返回全零）⇒ 单一定义 + 编译期 `assert!`。
16. **改共享代码双模式验证**（第一人称 + `RV3D_INSPECT=1`）；改 `build.rs`/着色器后 cargo 可能不重编。
17. **同一现象别用没量纲区分度的量去判**（「投影跨度」「截图观感」都能被误读）。
18. **「键没生效」先排除自己**：`cmd.exe` 传数组会被并成一个数字。
19. **看门狗用「心跳式」**，不要「启动后睡 N 秒」再 arm。
20. **卡住两轮以上就加埋点，不要继续推理**；**临时埋点验完就删**。
21. **跨进程读窗口尺寸前必须 `SetProcessDPIAware()`**（DPI 1.5x ⇒ 注入坐标静默偏 1.5 倍）。
22. **几何/坐标换算的前提假设要么写注释、要么加断言**；**回路收敛 ≠ 打中了正确的东西**。
24. **单次 A/B 说明不了任何事**：互换对照 + 无处理对照；**小于 A/A 噪声底不算数**。
25. **「做完了」要有可判定的数字标准**；动手前把契约量出来，每次产出都比一遍。
26. **假警报和漏报一样有害**：判定要允许收敛窗口，不能只查一次。
27. **先确认工具测的是你以为的东西**：任何量化结论之前，先用「必然能测出差异」的已知变化验一次工具。
28. **视觉验收必须给两个数且场景一致**：基线 → 改动 → 重采 → 整幅 diff（第一道筛子）→ 差异集中区取指标；**整幅 diff 不是改善幅度**。
   通道不可靠时改**数值巡检**（过曝/纯黑/异常色 <0.5%）。
29. **「看着不对劲」先换视角看清它是什么，再去读代码找它**（读代码是「知道名字之后」的事）。
30. **改回源码用编辑器工具或 `git checkout --`**：GBK 解码会让中文替换**静默打不中**、按「读到的行号」删除会**删错行** ⇒ 中文一律用编辑工具改。
31. **遇到视觉缺陷，`rg` 代码注释是第一动作**（用现象的词搜，常直接命中历史）。
32. **「整类地改」只能否证、不能定位**（判据见教训 17）。
33. **论资产是否「合理」前走完证据链**：名字 → `glb_probe.py` → 生成器规格表。
34. **参数语义读注释，别靠「同一套网格」外推**；**观感改善 ≠ 数值变对**。
36. **「工具跑不起来」本身就是缺陷**（验证层曾被写成「已知限制」后再没人开过）⇒ 当场问根因；**修好后的第一个动作是重跑它**。
37. **截图是「崩溃前的最后一帧」**：断言「改动毫无效果」前先 grep `has been lost` / `panicked`。
38. **时间步判据别拿「刚出生的物体」比**：`y <= ground+0.05` 对脚底出手的手榴弹在 ≥108fps 恒真 ⇒ 先问「dt 缩小 10 倍还成立吗」，并测多个帧率档。
39. **计分 ≠ 打中**：`damage_npc` 对任何敌方死亡都 `+10` ⇒ 判命中看 `weapons: shot #` 与命中来源，判 AI 自杀看 `grenade: npc #N throws` 与 `kill: npc #N` 是否同秒。
40. **「某个面没画出来」先查绕序/背面剔除，再查几何参数** ⇒ 判据 `horizontal_winding_tests`；探针 = 可疑面涂不可能色。
41. **断言「构件没渲染」前先确认相机在它正面 + 它不在别的体块里** ⇒ `checkpoint_props_stay_out_of_rows`。
42. **阈值型分支必须测「刚好越过」那档**：见 `>= N` / `> N` / `min(N, …)` 一律给「刚好越过」。
43. **`fps` = 窗口内帧数 / 窗口时长**，不能是某帧的 `1/dt`（`frame_us` 是另一帧）⇒ 先量 A/A 噪声底（0.2~5.5%，每轮现场量），小于它不算数。
44. **「跳过某对象的处理」必须回答：它还会不会自己结束/推进？** ⇒ `mixer_retires_voices_even_when_muted`。**你省掉的那一步，往往正是它退场的唯一机会。**
45. **成本地图三件套：正对照臂 + 同轮轮转 + 每臂 ≥5 对**（正对照不快 ⇒ 整批作废；1 对噪声 ±20%）⇒ 报中位差 + 符号一致数。
46. **审计/闸门工具必须有第三种结局「没跑成」**：扫到 0 不算通过、读不到输入 fail-closed、**空日志也不算通过**；约定 **0=无命中 / 1=有命中 / 2=没扫成**；自检 = 「必须有一部分成功」。
47. **时间基减法必须 `checked_sub`**（`Instant` 原点是开机时刻 ⇒ 开机 <1h 会下溢 panic）⇒ 改完 `rg` 全仓扫。
