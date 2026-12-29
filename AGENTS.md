# AGENTS.md — Steel Front 项目记忆与 AI 交接文档

> **体量约定（请遵守）** —— 本文件每次会话被**完整注入**，是稀缺资源：
> 它曾膨胀到 200KB，三分之二是重复段落与没删的旧结论（见教训 1、2）。
> **只写仍然生效的约束**（铁律 / 未结案 / 教训 / 验收红线）：被推翻的**直接删掉**，不留"错误 + 更正"两段；
> 已结案的只留一行结论；**进度与时间线一律写进 `docs/PROGRESS.md`**。
> 目标 **< 48KB**；**硬上限 65,536 B** —— 实测**超出一点点就真会被截断**（2026-09-26 末条教训被截掉，
> 注入进来的是残的）⇒ 改完必看字节数、留 **≥1KB** 余量。加之前先问："三个月后还成立吗"。

---

## 📁 历史事故总集 → `docs/pitfalls.md`

**1334 个提交里全部 283 个 `fix` 的正文**提炼出 **162 条误区/陷阱**（`docs/pitfalls/*.md` 分 7 档）。
🔴 **写判据前必读 `pitfalls/lying-gates.md`（42 条，全是判据自己失效）**；
开工前读总索引 §0.2 的**十个母题**（覆盖 65% 的历史事故）。

## 📁 进度 / 日志 / 交接历史 → `docs/PROGRESS.md`

本文件**只放仍然生效的约束与注意事项**：铁律、未结案清单、教训清单、验收红线。

**每次开工前先读 `docs/PROGRESS.md`** —— 当前状态、历次迭代记录、交接规范与模板、
历史存档指针都在那里。**进度只写进那个文件，不要写回本文件**（理由见文首约定）。

---

## 项目

**21 世纪架空世界观的大战场 FPS**（⚠ 旧版曾误写为「二战题材」；
装备是现代系，默认武器 **AK-12 风暴 7.62×39mm**）。
美术基调按 **2020s 当代东欧/中东战乱城镇**走（混凝土板楼 + 抹灰老城 + 破损，冷灰色调）。

Rust + Vulkan，lib+bin（桌面 rlib / Android cdylib）。**直接依赖 10 个**（`Cargo.toml`）：
`ash` 0.38 / `ash-window` 0.13 / `winit` 0.30(rwh_06) / `glam` 0.29 / `raw-window-handle` 0.6 /
`log` 0.4 / `env_logger` 0.11 / `image` 0.25 / `naga` 30(wgsl-in,spv-out,spv-in) / `rspirv` 0.11。
**不新增第三方依赖**是硬约束。工具链：rustc 1.96.1（2026-06-26）。
> ⚠ **例外（2026-10-09，仅 Android 目标）**：`winit` 的 `android-game-activity` 会引入传递依赖
> `android-activity`（+`ndk`/`ndk-sys`/`jni`）。它是 winit **官方指定的 Android 入口**
> （Activity 生命周期 + `ANativeWindow` surface + 输入），**桌面直接依赖仍为 10 个**。
> 编译须走 `cargo ndk -t arm64-v8a check`（裸 `cargo check` 会因 cc-rs 找不到
> `aarch64-linux-android-clang++` 而失败）。
> **传递依赖全集**（`cargo tree --target aarch64-unknown-linux-android`）：`android-activity` /
> `android-properties` / `jni`(+macros) / `jni-sys`×2 / `ndk` / `ndk-sys` / `ndk-context`，
> **全部仅 Android 目标生效**（带版本号的清单见 `docs/PROGRESS.md` 2026-10-09 节）。

## 引擎化（2026-11-25 起，交接见 `docs/HANDOFF-2026-11-25.md`）

游戏**仍可玩**是硬约束；引擎化只加能力，不改玩法。

- **编辑器**（`RV3D_EDIT=1`）：场景树 / 检视面板 / 资产列表 / 平移旋转缩放 gizmo / 撤销重做 /
  `Home` 对准选中；全部复用 `ui.rs` 的 quad + 点阵字，**没引 egui**。检视数值直填 X/Y/Z/YAW/SX/SY/SZ
  （缩放经 `scene.set_transform <id> x y z yaw sx sy sz` 8 参数写回，非正/NaN 拒绝；`scale` 行在检视行末，旧索引不动）；多选批量：`scene.despawn` / `visible` / `set_emissive`（连带 `nudge` / `duplicate` / `copy` / `set_tint_many`）作用于全部选中，只读成员原子拒绝；场景树 ↑/↓ 在可见行内回绕移动选中并滚动跟随；Ctrl+S / Ctrl+O 按记忆路径存盘/重读（`project.save`/`load` 无参复用 `Scene::project_file`，`project.new` 清空）。
- **AI 控制面**（`RV3D_AIPC=<端口>`）：TCP 行文本协议，命令表**只有一张**
  （`src/engine/plugin.rs`）——编辑器点出来与 AI 发过来走同一条路径。`pick.at <ndc_x> <ndc_y>`
  就注册在 `:403`（按 NDC 点选，**存在**，别照旧结论说它被删了）。遥测：`SUB` 后每周期一包（多行 `TEL`）=
  `tel.frame fps=.. frame_us=.. t=.. mode=edit|play sim=paused|running scale=..` +
  `tel.scene entities=.. sel=.. primary=#i|- undo=可撤/可重 world=(..)` + 可选 `tel.pick hit=#i t=..|none`
  （最近一次 `pick.at`；随包重发）。一包 = 当前状态快照；仍整包最新值覆盖（seq 版本化广播给所有客户端）。自省 `help [前缀]` 单行列出 `name = help`（编辑器与 AIPC 同路径，需 `ctx.registry`）。
  长计划 = `docs/ENGINE-PLAN.md` §6（E1 上报 ✅ → E2 渲染器审查收尾 ✅ → **E3 工具化主线**：编辑器/资产管线/AIPC → E4 分层收尾；用户 2026-12-24：工具化优先，玩法功能与美术排后）。
  🔴 **统计口径（别再数出第三个值）**：`src/engine/plugin.rs` 实际 **75** 条生产命令（`grep -c add_command src/engine/plugin.rs` = **78**，扣去 1 条 `fn add_command` 定义与 `#[cfg(test)]` 2 条测试桩；此前只扫独立行 `^\s+"[a-z_]+\.[a-z_.]+",\s*$` 的正则会漏掉单行写法 `reg.add_command("plugin.list", …)` 而误计为 37）。
- **插件扩展点（P7b/P7c，2026-12-18）**：`PluginRegistry::add_importer(ext, fn)` → `asset.import` 按扩展名分派
  （内置 `glb`；`plugin.list` 自描述含 `importers=[...] editor_rows=[...]`）；`add_editor_row(fn)` → 检视面板
  追加插件行（内置 `debug.sim`）。`PluginCtx.registry` 为空时 `asset.import` 显式报错（**不回退内置**）；
  修 `panel_quads_with_stats` 无生产调用者时**标 `#[cfg(test)]` 而不是 `#[allow]`**。
- **插件体系（P7 收尾，2026-12-19）**：`EnginePlugin { name, register }` + `Registry::install`（重名 panic）；
  `plugins/<name>/plugin.toml`（`name`/`enabled`/`asset_types`/`commands`，零依赖严格解析，跨行数组）由
  `install_builtin_plugins` 读取：`enabled=false` ⇒ 不装；**已装**插件的 `commands`/`asset_types` 声明必须真注册过
  （拼错/过期 ⇒ Err）；清单/声明有错 ⇒ 启动 **fail-closed 一个插件都不装**（半成品注册表丢弃重建）。
  仓库清单 `plugins/debug/plugin.toml` 列全 75 条命令（判据 `debug_manifest_matches_registered_surface` 盯同步）。
  `RV3D_PLUGINS_DIR` 可指到别处做启停实验。不做热重载/沙箱；trait 不挂没接线的 update/editor_ui
  （每帧系统与编辑器行走注册表 `add_system`/`add_editor_row`，引擎真的在调）。清单读取用 `std::fs` 并已进
  `ALLOWED_STD_FS_READS`（不在 `assets/**`；Android 无此目录 ⇒ 空清单 = 默认启用）。
- **分层**：`core ← engine ← {editor, game} ← app / aipc`；判据
  `engine_layer_does_not_grow_game_dependencies`（renderer→玩法 = 0）、`engine_core_does_not_reference_game_layer`（第 39 批 `objective` 已迁 `crate::game`，第 40 批 `NpcState` 提到 `engine::world`）。
- **六道闸门**（前四硬性，后两道抓「判据自己失效」）见 `docs/ENGINE-PLAN.md` §5.4；
  ⑤ `tools/judge_audit.py`（恒真断言 / 声称无断言 / 孤儿记账）、⑥ 它的 `--self-test`。
- **「注入会红」要记账**：注释里写不算，真跑过才算 ⇒ `inject_check.py` + `injections.txt` +
  `judge_claims_verified.txt`（实测 `python3 tools/judge_audit.py | grep claim_coverage` ⇒ **已验证 285 / 共 287**；
  未验证的两条 = `obstacles_are_identical_with_and_without_assets`、`scale_factor_doubles_per_handle_length`；
  欠账**只减不增**）。
- 🔴 **`RV3D_EDIT_PROOF` 的哈希必须用 `dump_lines`，不能用 `to_toml`**：后者跳过只读镜像（NPC），
  用它算哈希就看不到 NPC ⇒ 播放态会假装「帧帧相同」。判据 `dump_includes_readonly_while_save_skips_them`。

### 模块地图（`src/`，按体量）

| 文件 | 行数 | 职责 |
|---|---|---|
| `engine/renderer.rs` + `renderer/*.rs` | 1405 + 22 子模块 | 模块根 = `Renderer` + 类型/常量 + 子模块声明（`pub(crate) use …::*;` 再导出）。**改 pipeline/shader/swapchain 先跑冒烟验 VUID** |
| `engine/game.rs` + `game/*.rs` | 1141 + 14 子模块 | 模块根同上；renderer/game 两树共 36 文件，非测试文件最大 1707 行（`tests_geom.rs` 4339 行为测试）。细分见 `docs/refactor-plan.md`；`tests_support.rs` 是「扫子树」判据入口 |
| `lib.rs` | 1062 | GameApp + 事件循环 + 输入 + 枪模姿态。🔴 Android 的 `android_main` 在这里（`main.rs` 只剩 6 行）⇒ **改事件循环找 `lib.rs`** |
| `audio.rs` / `ui.rs` | 3463 / 3631 | 合成音效与音乐（`audio_out.rs` = 输出层）/ HUD·菜单·设置·键位表 |
| `engine/city.rs` / `engine/ai.rs` / `net.rs` | 3753 / 2275 / 5869 | 程序化城市（40+ 几何契约测试）/ A*·状态机·掩体 / UDP 联机·S2 握手·会话恢复（魔数 'S'） |
| `engine/cjk_glyphs.rs` | 1639 | 生成的中文点阵字模，**勿手改**。🔴 守门测试 `source_cjk_codepoints_all_have_glyphs` 重扫 `src/`（**注释里的字也算**）：红了 = 加了没字模的字，**源字体未入库 ⇒ 只能改写文案**（别拿系统字体顶替）。定位 `python tools/find_codepoint.py <HEX> <file>` |
| `engine/weapons.rs` / `cpu.rs` / `map.rs` / `procedural.rs` / `physics.rs` | 1723 / 2015 / 1570 / 1664 / 1598 | 武器 / CPU 亲和（🔴 只读）/ TOML 关卡 / 程序化贴图 + 烘焙 / 物理 |

其余：`config.rs`（`$HOME/.steel_front.cfg`，原子写 + 容错加载，测试不写盘）、
`game/objective.rs`（据点/胜负）、`engine/ai_command.rs`、`engine/ray_tracer.rs`（PT）、
`engine/lighting.rs`（纯运行时：方向光/点光源/阴影矩阵/镜面参数，**不含烘焙**）、
`engine/assets.rs`、`engine/props.rs`（GLB）、`engine/meshgen.rs`、`engine/gpu_caps.rs`、`perf_log.rs`。

- 地形高度纯函数在 `renderer.rs`（`terrain_height` / `terrain_height_at`），**中央 60×60 压平 y=0**。
- `GameState`：`StartMenu` / `LoadingMap` / `Playing` / `GameOver` / `Victory(Team)` / `Defeat`。
- 关卡资产 `assets/maps/*.toml` 6 张：`index` / `street_fight` / `open_field` / `factory_ambush` /
  `bridgehead` / `defense_line`。手写零依赖 TOML 解析在 `map.rs`。

### 验收约束（硬红线）

`cargo test --release` 全绿、**0 警告**（dead-code=0）、**不新增第三方依赖**、
commit 规范 `feat/fix/docs/chore` + 范围前缀（如 `fix(input)`、`docs(AGENTS.md)`）、
**一个功能一个 commit，禁止 mega-commit**。**内存 12GB：一次只跑一个 cargo，禁止并行构建。**

---

## 开发环境

> **环境铁律（勿回退）**：开发/验证 = **Windows** / **Linux 原生** / **Android**（三平台，坑不互替）；
> WSL2 材料**全部作废**。Linux 侧见 **`docs/linux-native.md`**（**命令在 §10–§15**，入口 `SteelFront.sh`）。

- **机器**：ASUS TUF FA608PM（RTX 5060 Laptop + 8940HX，12GB）／2560x1600。🔴 **混合输出**：面板挂
  **AMD 610M**、独显不直连 ⇒ 每帧跨卡拷贝 + 核显合成；MUX 开关（`asusctl armoury set gpu_mux_mode 0`，
  需重启）可消掉，细节见 `docs/progress/ai-net-audio.md`（21.81(a) 节）。
- **编译** `cargo build --release`；**测试** `cargo test --release`（**0 警告**是硬红线，passed 数见
  `docs/PROGRESS.md`）。UDP 回环测试在沙箱内 bind 会 PermissionDenied ⇒ 需提权跑。
- **GPU 能力（Windows 实测，勿回退）**：`VK_EXT_mesh_shader=true`、光追 RT pipeline/AS/ray_query=true、
  DLSS VK_NVX=true、`present_us 101–373µs`。
- **分辨率**：默认 2560x1600（`C:\Users\Jerry-Huang\.steel_front.cfg`）。
- **功率**：Windows = 奥创中心手动模式解锁 111.92W（默认 55W）；Linux = `asusctl` + `nvidia-powerd`，
  🔴 **基础 TGP 抬不动**（见 `docs/linux-native.md` §7）。
- **git**：`origin = https://github.com/Jerry-Hang/steel-front.git`，分支 `master`，
  作者 `Evernight <3520143257@qq.com>`，push 走 GitHub 令牌。🔴 Linux 钩子须可执行：
  `scripts/install_git_hooks.sh`（100644 ⇒ git **静默跳过**闸门）。

---

## 铁律 A — 渲染技术路线

> 2026-08-16 决策，取代 2026-08-11 的「网格着色器冻结、传统管线主迭代」（已删除，勿再引用）。

- **主开发路径 = `VK_EXT_mesh_shader`（MESH + FRAGMENT）**。所有新渲染功能、性能优化、视觉迭代
  一律在 mesh 路径上做（`build.rs` 的 `MESH_SHADER_WGSL` + `renderer.rs` mesh 管线）。
  支持扩展的设备上自动启用，无需环境变量。
- **传统 VERTEX + FRAGMENT 管线冻结维护**：只作缺扩展时的兼容回退，**不再新增任何功能**；
  冒烟基线仍要求双路径 VUID=0。
- **mesh 路径约定（勿回退）**：
  - naga 30 网格写入器对 `@builtin(vertices)` 数组内 position 的 `ADJUST_COORDINATE_SPACE`
    翻转**失效** → mesh 着色器必须在 WGSL 内显式 `v.position.y = -v.position.y`
    （`build.rs`，删掉会垂直镜像）。
  - `maxMeshWorkGroupCount[0]` 最低保证 65535 ⇒ 地面场 65536 workgroup 必须按查询上限分块下发
    （字段 `mesh_max_wg_x`）。
- **`assets/*.spv` 是运行时从磁盘读的着色器**。改 WGSL 后必须重新构建，**勿手改 .spv**（期望 SHA-256 清单在 `tools/spv_manifest.txt`，由 `spv_check.py` / `judge_audit.py` / `repo_consistency.py` 守门：`touch build.rs` **构建后** `git status -- assets/` 必须为空且匹配清单，构建前后差异仅作修复诊断）；
  看到它们变 dirty：先怀疑库里的是不是过期。

---

## 铁律 B — 渲染约定（勿回退）

**坐标与深度**
- Vulkan Y 翻转**只由 shader 负责**（`triangle.vert.spv` / `hud.vert.spv` 各翻 1 次）；
  `main.rs render()` **禁止**再翻投影（`proj.y_axis = -proj.y_axis` 曾致画面上下颠倒）。
  投影用 `glam::Mat4::perspective_rh`（y-up NDC、深度 [0,1]）。
- **阴影深度映射 = `frag_depth = sp.z`**（glam `ortho_rh` 已是 Vulkan [0,1] 深度），
  `lighting.rs::world_to_shadow_uv` 同步取 `(uv, p.z)`。
  🔴 **旧写法 `clip.z*0.5+0.5` 是错的（2026-08-31 推翻）**，把错误映射固化的回归测试也已删除，
  别再从旧记录里把它捡回来。
- 阴影其它约定：UV 必须 V 镜像 `uv.y = 1-(p.y*0.5+0.5)`；光方向语义 = **表面→光源**
  （`sun.direction` 直接传，勿加负号）；采样器 `.compare_enable(false)` 手动 PCF
  （comparison sampler 非 Dref 采样报 VUID）；**地形 identity 矩阵必须写到槽位
  `INSTANCE_COUNT`(65536)**，槽位 0 每帧被 `cull_and_upload` 覆盖；
  参数 2048² D32、半宽 400m、near=1/far=800（`RV3D_SHADOW_EXTENT` 可调半宽，远平面 = 2×extent）、
  3×3 PCF、bias 0.005/0.02；`RV3D_NO_SHADOW=1` 做 A/B。
  🔴 阴影**两张图**（增益见 §21.40(c)）：`shadow_image`(binding 5) = 静态投射者（地形/地面场/
  marker/道具，每 `RV3D_SHADOW_STATIC_EVERY`=30 帧重画）；`shadow_dyn_image`(binding 10) =
  NPC/士兵（每 `RV3D_SHADOW_EVERY`=2 帧重画）；片元各采一次取 `max()`；
  `RV3D_NO_SHADOW_SPLIT=1` = 单图旧路径。🔴 两张图**必须在 init 时先转 `SHADER_READ_ONLY_OPTIMAL`**
  （否则 VUID-08114），且**主 descriptor pool 的 SAMPLED_IMAGE 计数同步 +1**。
  排阴影问题先用 **`RV3D_DEBUG_SHADOW=1`**（R=frag_depth/G=阴影图深度均值），别再静态推矩阵。

**顶点格式与着色**
- **顶点格式 `stride=44`，CPU 与 GPU 两侧顺序不同，每个上传点都必须逐字段重排**（2026-12-04 校正）：
  - **CPU** `[f32; 11]` = pos `v[0..3]` / **normal `v[3..6]`** / uv `v[6..8]` / **color `v[8..11]`**
    （依据 = `parts.rs:1280` 上传处的注释「`[f32;11]` 布局 = pos+normal+uv+color」）。
  - **GPU** `Vertex` = pos / **color** / uv / **normal**（`renderer/gpu_layout.rs:64-71`，44B；
    编译期断言在 `renderer.rs:42`），着色器 `@location(0..3) = position/color/uv/normal`
    （`build.rs:112-115`）。
  - 两侧顺序**不同** ⇒ 重排是强制的，五处一个都不能少：道具 `parts.rs:1103`、士兵 `:1280`、
    枪 `:598`、chunk `:729`、LOD `:805`。**照 CPU 顺序直投 = 颜色与法线互换 ⇒ 楼变彩虹楼**（实测）。
  - 法线来源：GLB 自带（枪/士兵）或加载期 `ensure_smooth_normals` 生成（道具 —— 实测 GLB 无 NORMAL）；
    **零向量 = 无数据**，片元回退屏幕导数面法线。顶点法线已接进 `apply_lighting` + GGX `pbr_specular`。
    AO / 烘焙光照**仍必须进顶点色**；**绕序反了的面直接黑掉且不报错**。
- 实例场与障碍立方体顶点色**全部白化**，颜色只走 tint；地形实例 tint=0.7 灰、
  marker tint=`WorldMarker.tint`（勿混）。
- `flat_flag`（顶点着色器按槽位定，别凭记忆写阈值）：**0=地面 / 1=marker / 2=NPC(≥73729) /
  1.25=Authored / 3=枪槽**；改槽位常量必须同步 `build.rs::NPC_INSTANCE_BASE` 与
  `renderer.rs::NPC_SLOT_BASE`（判据 `instance_slot_layout_tests`，65537/73729/83009 全钉死）。
- `Shape::Authored`（`tint.w = 6.0`）→ `flat_flag = 1.25`，跳过四条程序化表面效果
  （`window_dark` / `glass_shade`+菲涅尔 / `is_canopy` 值噪声 / marker 混凝土皮肤）。
  **不接这条，GLB 立面会被再画一层错位窗带（D11 重演）**。
- **调试/材质开关**（`RV3D_DEBUG_SHADOW` 见上条）：`RV3D_PROC_TEX=0` 关程序化贴图（铁律 D）、
  `RV3D_NO_SHADOW=1` 关阴影、`RV3D_SKIN_TEX=0` 关皮肤贴图（缺省开）、`RV3D_INSPECT=1` 检视模式。
  （编码见上条 `flat_flag`；binding 7/8。）

**地面**
- 专用平铺 quad（`GROUND_VERTS/INDICES`，4 顶点 6 索引）：绕序必须 `[0,2,1,0,3,2]` 反向才正面朝上；
  **正向绕序 → 整片地面消失只剩 clear color，这就是它的诊断信号**。
  地面实例矩阵纯平移 y=+0.05；地形下沉 `TERRAIN_RENDER_SINK=0.35` 防 z-fighting。
- 地面细节层：`GROUND_DETAIL_BINDING=9`，图像必须 `R8G8B8A8_UNORM`（线性、**非** SRGB）；
  纹素半值编码 `lum*0.5`；`GROUND_DETAIL_SIZE=512`（`procedural.rs:521`）使 `2.0/512 == GROUND_DETAIL_TEXEL_M=0.00390625`（`build.rs`）；
  增益 `GROUND_DETAIL_GAIN=2.0`；`build.rs` 以 `light_data.flags.w >= 0.5` 门控并在 `g<=0` 退回 ×1。
  **改一侧必须同时看另一侧**，否则静默"地面变糊"。
- 地形程序化高度：`terrain_height` 在**方盘** `max(|x|,|z|) ≤ 230m` 内 y=0（城市外缘 ±222m
  含四角 ⇒ 200 万全部在平地；判据 `city_sits_entirely_on_flat_ground`），
  方边外 ≤15m 确定性值噪声丘陵；`terrain_height_at` 同源。

**管线与缓冲**
- 主管线 `depth_test_enable=true`；**枪模用独立 `gun_pipeline`**（`depth_test=OFF` **且不写深度**，
  否则会挡 HUD/粒子）。
- GLB 绕序与引擎约定相反，已在 `props::merge` 统一换面。外部建模的顶点变换（纯旋转+等比缩放+平移）
  本身不改绕序，索引交换是**刻意**的。
- **实例 buffer 元素数只允许 `INSTANCE_BUFFER_ELEMS = SOLDIER_INSTANCE_BASE + MAX_SOLDIER_INSTANCES`（83779）
  单一定义 + 编译期 `const _: () = assert!(...)`**（`renderer/gpu_layout.rs:247`）。三处（建 buffer、主管线 `descriptor.range()`、
  阴影 pass `descriptor.range()`）必须同源 —— 不同步 = **静默越界读**（驱动不崩不报 VUID、
  返回全零 → 几何全消失）。这是本项目最贵的一类 bug。
- 道具 buffer **固定容量一次分配**，绝不照抄枪模 `next_power_of_two` 按需重建
  （destroy 在飞 buffer → NVIDIA device-lost）。`PROP_INSTANCE_INDEX = GUN_INSTANCE_INDEX + 1`（83010）单槽。
- 道具要剔除 → 在**合并阶段按街区分桶**、每桶一次 draw call，不动实例系统
  （生产走 `PROP_BIN_CELL_M = 10.0`，`gpu_layout.rs:258`；早期 `cell=40m` 分桶方案实测 fps 112→152）。
- 验证层 `RV3D_VALIDATION=1`（默认关）是**本仓最强的排障工具**：**改 pipeline / swapchain /
  同步 / 描述符前先开它跑一轮**；交换链路径用 `scripts/run_resize_probe.ps1`（VUID=0）。
  🔴 **最强跑法 = 整局 gameplay + 验证层**：`RV3D_VALIDATION=1 DISABLE_RTSS_LAYER=1
  DISABLE_GAMEPP_LAYER=1 run_survive_pm.ps1 -Secs 400 -NoShot` ⇒ 通关（判据 §21.51）；
  20 秒的 perf/probe 只能证明"启动不炸"。
- 改共享计算（如 `fp_gun_pre` 顶点/矩阵管线）必须**双模式**截图验证：第一人称 + `RV3D_INSPECT=1` 检视模式。
- 性能日志里的 `marker` / `npc` 字段 = 每帧 `upload_markers` / `upload_npcs` 的 (near+far) 计数。
- 🧊 **HUD 磨砂玻璃**：**只有「本帧 HUD 里有 `Quad::glass`」时**才把 HUD 挪到
  overlay pass，并在主 pass 后做一次 `交换链→(LINEAR)→320×200` blit 当模糊图（8×8 盒式平均）
  ——**游戏内 HUD 那条路逐字节不变**，开关 `RV3D_MENU_GLASS=0`。改 HUD 必看两条：
  **三处 HUD 绘制都要绑 `hud_glass_set`**（着色器静态引用 binding 0/1，含 PT 那条），
  且 **PT 强制 `glass=0`**（PT 面板背后没有光栅画面）。
- 🔴 **⚠️ 两个同名的 `npc`，别混**：**HUD 左上那行的
  `npc: I{} P{} C{} A{}`** = NPC 的**状态人数**（Idle/Patrol/Chase/Attack），**与渲染无关**
  （`I1255 P0 C0 A0` 是"1255 个 Idle"，不是 npc=1255）；**perf 日志里的 `npc=`** =
  **箱体实例数**（`last_npc_box_near + last_npc_box_far`）。
  **排查"某物有没有被画"先看这两个计数再看图**，拿 HUD 那个数当实例数会得出完全错误的结论。

**玩家碰撞契约（2026-09-13 变更，勿退回旧写法）**
- 🔴 `PlayerBody::push_out_of_aabb` **现在带 Y 判据**：只有玩家的垂直区间
  `[pos.y, pos.y + eye_height]` 与 `Aabb` 的 `[min.y, max.y]` **相交**时才推挤。
  - 旧契约已废弃（"墙的 y 不含玩家 y 但水平碰撞仍生效" ⇒ **永远站不到东西上面**）。
    `player_y_untouched_by_collision` 等 5 条测试仍写着旧契约 ⇒ 改动时会红是**预期的**：
    **改测试，别改回代码**。
- 🔴 **站立面 = `max(terrain_height_at(x,z), PlayerBody::support_height(world, PLAYER_STEP_UP))`**。
  `support_height` 取所有**水平范围内（按 radius 外扩）且顶面不高于 `pos.y + step_up`**
  的盒子的顶面最大值；没有任何盒子时返回 `f32::NEG_INFINITY`。
  **这两条必须成对存在**：只加 Y 判据而不取支撑，玩家会直接穿进盒子里掉下去。
- `PLAYER_STEP_UP = 0.45` m：路缘/台阶能迈上去，护栏(1.5m)/集装箱(2.6m)必须跳。

**呈现模式（2026-09-13）**
- `RV3D_PRESENT_MODE` = `immediate` / `fifo` / **`mailbox`**；引擎默认 **IMMEDIATE**（基准最稳），
  **玩家路径由 `SteelFront.bat` 设 `mailbox`**（FIFO 在独显直连下等不到 vblank 会锁死）。
- 🔴 **失焦 ≠ 停止渲染**：修法 = **`RV3D_BG_FPS`**（失焦上限；**引擎默认 0 = 不限**，否则 perf/冒烟
  会被静默变成 20 fps；`SteelFront.bat` 设 20：fps 165→19.9）。本机混合输出（面板挂 610M、
  游戏跑 5060）⇒ 窄的是**核显链**（见 `docs/progress/ai-net-audio.md` 21.81(a)）。GPU Engine 计数器按 `luid` 分组（否则两卡相加）；
  开关 `RV3D_FORCE_UNFOCUSED=1`。
- ⚠️ **IMMEDIATE 在真实显示器上持续撕裂**；静态截图抓的是已合成帧 ⇒ 别用它证伪撕裂。
- 🔴 **独显长跑用 `mailbox`；所有 Vulkan 等待必须有上界**：acquire 1s（连 3 次 ⇒ 降级 mailbox
  重建）、围栏 5s（连 3 次 ⇒ `gpu_stalled`：**画面静止但进程与输入还在**）。独显 + `defense_line`
  + IMMEDIATE 曾在第一个 Playing 帧后**静默卡死**（P1=141 TDR），换 mailbox 正常。
  **判据** = `swapchain_waits_are_bounded` + `no_unbounded_wait_on_vulkan_calls`（等待里再出现 `u64::MAX` 即红）。
  `perf_run.ps1` 保持 IMMEDIATE。
- 🔴 **成功 acquire 之后不许提前 return**（`image_available` 信号量**不随交换链重建而重建**）：
  acquire 的 `suboptimal` 只登记、本帧照常 present，重建一律放到 present **之后**；
  判据 `frame_action` + 测试 `acquire_suboptimal_never_aborts_before_present`。
- 🔴 **命令缓冲按「在飞帧槽位」索引，不按 `image_index`**：围栏只保证**本槽位**的上一次提交完成，
  而同一张图像可被连续两帧 acquire（mailbox 下很常见）⇒ 按图像取 = 重录**仍在 pending** 的命令缓冲
  （验证层实测修前 2 条、修后 0）。判据 `command_buffer_is_indexed_by_frame_slot_not_by_swapchain_image`。
- 🔴 **上传缓冲一律「先建新的，成功了再拆旧的」**（枪模 VB/IB 与道具 VB/IB 两条路）：失败路径必须
  原样保留旧句柄，且 `destroy` 之后立刻把字段置 `null`（非 null 的已销毁句柄会被阴影 pass 绑上、
  退出时**二次 destroy**）。生长判据 = `need > capacity`（**不是** `!=`）。
  判据 `upload_buffers_are_created_before_the_old_ones_are_destroyed`。
- 🔴 **设备丢失 = 不可恢复**：`device_lost` 粘性位置位后不再提交、不再重试重建（曾每帧重试
  1961 轮）。判据 `device_lost_stops_rebuilding` + `should_retry_swapchain`（重建失败后限流 1 Hz）。
- 🔴 **验证必须覆盖「非默认配置」**：PT 上屏 blit 曾写死 `2560x1600` = 默认窗口 ⇒ 此前每轮
  验证都躲过去了，换尺寸就 `VUID-vkCmdBlitImage-dstOffset-00248` 打掉设备。
  判据 `blit_regions_never_hardcode_pixel_extents`（非原点 `Offset3D` 不许是纯字面量）。
- 🔴 **交换链 create info 会被驱动回写**：`create_swapchain()` 返回**之后** `imageUsage` 会
  **多出 STORAGE**（关掉验证层仍回写 ⇒ 不是验证层干的），验证层随后照被改过的结构体报
  `02275`/`01778`。**引擎用法合法**；对策：**传副本给驱动**、日志只打印我们申请的那份。

**天空 / 雾（2026-10-22）**
- 主 pass 最先画天空全屏三角形（`init_sky_pipeline`：80B push = 相机基向量 + 半 FOV + 太阳方向，无描述符集、不写深度；`void_mode` 跳过）。雾色与地平线色单一真源 = `build.rs::SKY_*_XYZ`（注入两份 WGSL，判据 `sky_and_fog_colors_share_one_source`）。

**建筑摆放（2026-09-13）**
- `city.rs::pick_building` 缩放是 **`min(w/gw, d/gd)`**（**不是 `max`**）。`max` 会按较大方向贴合、
  另一方向**必然溢出 footprint** ⇒ 相邻楼穿插（用户截图的"乱窗/透视错误"）。**模型没问题，问题在摆放。**
- "无形的墙"由调用方把**碰撞盒设成真实视觉尺寸**消掉（`building_at` 按 `half_footprint × scale` 算，
  ±90° 时 x/z 互换）。

**路径追踪（PT，默认关）**
- 默认关 = "整帧替换光栅 + 1 spp 噪声大"，属调试/烘焙参照视图，**不是"命中没修"**；`RV3D_PT_LIVE=0` 强制关。
- 🥞 **PT/光栅分屏对比**：`RV3D_PT_SPLIT=<0..1>`（缺省 1 = 整屏 PT 替换、0 = 只光栅、0.5 = 左半 PT + 右半本帧光栅，
  源按同比例裁剪不压扁）。纯函数 `helpers::pt_split_rect`；分屏时交换链从 `swapchain_final_layout(headless)`
  转 TRANSFER_DST（**不能用 UNDEFINED，会丢光栅画面**），blit 后按同一 helper 转回。
- ⚠️ 610M 核显跑 PT 必须 `RV3D_PT_SIZE=640`（默认 2560×1600 实测 DEVICE_LOST）；独显空闲时用
  `RV3D_GPU=dgpu`：2560×1600 PT 实测正常（2026-12-29）；PT 参照图光栅侧无道具（道具三角 > 400000 时 BLAS 只含盒体）。
- 采样种子**必须含帧索引**（`frameSeed*64+b`）；push constants 7×vec4=112B，`PtParams::pack` 与
  GLSL `PC{a..g}` 两处 `.size(112)` 必须同步；累积 barrier 用 `GENERAL→GENERAL`
  （`old_layout=UNDEFINED` = 累积白做且不报 VUID）；`pt_frame >= pt_spp_target` 停派发；
  `RV3D_PT_SPP` 覆盖目标（实时 256 / `run_pt_view` 64）。
- 🔴 **改"实例缩放 ↔ 真实尺寸"必须同改所有消费者**：`pt_set_scene_markers` 的 `* 0.5` 是
  "渲染盒 = 2×AABB"的遗留，漏改 ⇒ PT 的 marker 盒小一半（§22.14）；还原半尺寸一律乘
  `Shape::template_half_extent`。
- 时域累积的变化判定粒度**必须粗于相机 idle 抖动**（现值 ~0.5m/~3°/~0.01；1mm 版正是"永不收敛"的根因）。
- RT 命中：`rayQueryGetIntersectionTypeEXT(q, 1)` 必须是 **committed**；**"RT 已验证"必须给命中着色的
  图像证据**，不能只给 rays/s。
- PT 着色器：`assets/rt/pt_panorama.glsl` → glslangValidator → `.spv`，`spirv-val --target-env vulkan1.3`
  严格通过；用 `scripts/compile_pt.ps1`（勿手工拼 SPIR-V）。盒面法线用 `(primitive % 12) / 2` 查表。
- PT 资产：`PT_MAX_BOXES=2048` 一次分配；**BLAS 尺寸按容量上限而非当前盒数**（按 4 盒算 5376B
  塞满容量 → 越界写 device lost）；scratch 归 `PtAssets`；两次构建之间加 barrier。
- 🔴 **存储图像格式必须与 GLSL 逐位相等**：`pt_img` 是 `rgba8` ⇒ 图像与 view 都 `R8G8B8A8_UNORM`
  （"兼容"不算数：不等 = 整张图未定义值）；建图前查 `optimal_tiling_features.STORAGE_IMAGE`。
- 🔴 **PT 要 blit 进交换链 ⇒ `image_usage` 必须含 `TRANSFER_DST`**（缺它 = blit + barrier 两条 VUID）。
- 🔴 **PT 的 HUD overlay 必须独立管线**（1 采样、无深度、`render_pass = hud_render_pass`；主 pass 那条
  是 MSAA 4x + 带深度 ⇒ `renderPass-02684`）。`initialLayout = COLOR_ATTACHMENT_OPTIMAL`、
  `finalLayout = PRESENT_SRC_KHR`，**别再补收尾 barrier**（撞车 = `oldLayout-01197`）。

**弹孔（弹着标记，2026-09-15）**
- 链路：命中障碍 → `ImpactMark`（环形 192 / 寿命 30s / 末 3s 收缩，`game.rs`）→ WorldMarker 方片 →
  `Renderer::append_markers`（**单独一批、只进光栅、不喂 PT**：弹孔每枪都变，混进
  `pt_set_scene_markers` 会让 BLAS 指纹每帧重建）。`RV3D_NO_DECALS=1` = A/B。
- 🔴 **弹孔贴的是「可见面」**：marker **可见尺寸 == 碰撞 AABB**（半幅唯一真源 =
  `geom::Shape::template_half_extent`，判据 `marker_visible_size_matches_aabb`）。**两者必须同源**：
  可见面比碰撞盒大，弹孔就被几何盖住（"墙上没有孔"）。
- 🔴 **命中体取「参数 t 最小」的那个**，不是 `world.bodies` 里第一个命中的（那是**建关顺序**）。
- 方片：8cm 见方 / 厚 1.6cm / 沿法线外移 0.4cm（**埋进墙里一半**，不打 z-fighting 也看不出浮着）；
  `tint.w` 取 **`Shape::Authored`** 走纯色路径（走 marker 皮肤会被叠一层窗带）。
- 一句话判据：**"墙上没有孔" ⇒ 先问"我贴的那个面，是不是被画出来的那个面"。**

---

## 铁律 C — 输入 / 键位 / 分辨率 / 鼠标安全

### ⭐ 鼠标安全协议（用户 2026-09-03 明确要求，2026-09-12 实测**证实其正确**）

> 引擎自己抓光标，抓取期间鼠标被锁 → 用户的机器会「像死机」。
> **按键用 `PostMessage` 投给游戏窗口句柄，不用 `SendInput`、不用 `SetForegroundWindow`。**
> （`SendInput` 6/6 被接受但游戏零收到；`PostMessage` 才进目标窗口队列。）
> 截图用 `PrintWindow`，不前置窗口。
> 每次启动游戏必须用 `cap_safe.ps1`（`finally` 里 taskkill + 硬超时）。
> 手动流程 = 启动后点一下游戏窗口 → 按 R 进入操控；死亡后再按一次 R 复活。
> `RV3D_AUTOSTART=1` **会自动开始**（`app_update.rs`：`StartMenu`/`LoadingMap` → `on_any_key()`；无头冒烟靠它进 Playing）；
> `RV3D_NPC_CAM` / `RV3D_CAM` 单独**不会**自动开始（固定机位分支只有在同时给 `RV3D_AUTOSTART=1` 时才 `on_any_key()`）。

### 光标捕获与视角（`main.rs::sync_cursor` / `device_event` / `window_event`）

- `want = self.focused && state==Playing && !settings_open && !esc_menu_open`。
- **`focused` 初值必须是 `false`**（`49d994f`）：写成 `true` 时若窗口被别的程序占前台，winit 只在
  `WM_SETFOCUS` 才发 `Focused(true)` ⇒ 自认为有焦点 ⇒ ClipCursor 把指针钉成 1×1（**"鼠标死锁"**）。
- **捕获态的视角来源只有两条且互为唯一出口**：`device_event` 的 `MouseMotion` 与 `window_event`
  的 `CursorMoved`（`cursor_locked` 时直接 `return`）。
- 🔴 **`DeviceEvent::MouseMotion` 在 Windows 上不存在**：winit 0.30 的 Windows 后端只构造
  `Added` / `Removed`。**Windows 上绝不能用 `Locked`** —— 锁定即视角失效，且编译期/运行期都不报错。
  现由常量 `RAW_MOUSE_MOTION` + 纯函数 `cursor_grab_plan` 决定（commit `2bfd767`），
  Windows 走 `Confined` + 绝对位置路径（`grab=confined, look=absolute`）。
- **非捕获态有拖拽转视角路径**（`dragging` 由左键按下置位）。该路径每个事件后把真实光标
  warp 回窗口中心并把 `last_cursor` 设为该中心。
- `MAX_LOOK_DELTA_PX = 512`（绝对位置单次位移上限，超过视为光标传送）/ `MAX_RAW_LOOK_DELTA = 1024`。

### ⭐ 无焦点视角注入配方（实测标定，误差 0.3%）

`scripts/pm_play.ps1` 是正确的参照实现，**照抄，别再重推**。四条缺一不可：
① 必须 `PostMessage`；② **每步前重按左键**再投移动（否则 `CursorLeft` 让 `dragging=false`）；
③ 每步用「窗口中心 + step」**不累加**（步长 400、每次差 1px）；④ 步间隔 **>150ms（用 300ms）**
（`recenter_pending_until` 的窗口会吞 `CursorMoved`）。
实测标定：1200px → **-170.30°**（模型预测 -170.79°，误差 0.3%）；**`SetCursorPos` 走不通**（收到 0 个事件）。

### 键位与方向
- **键码一律用 winit 0.30 `KeyCode` 枚举序号**（KeyW=41 / KeyS=37 / KeyA=19 / KeyD=22 /
  KeyR=36 / Space=62 / ContextMenu=54 / Escape=114），**不是 USB HID 码**；**升级 winit 先跑**
  `ui.rs::winit_keycode_indices_match_table`（它锁死这张表）。
  🔴 **注入脚本另有 Windows 虚拟键码 VK**（只有它进 `PostMessage(WM_KEYDOWN)` 的 `wParam`：
  `R=82 C=67 Z=90 W=87 A=65 S=83 D=68 Space=32 Tab=9 Esc=27 Shift=16`）。混用 = 「发出去了但游戏
  零响应」（把 `KeyR=36` 当 VK 发，游戏收到 `VK_HOME`）。`lParam` 的 **bit16-23 必须是扫描码**
  （`MapVirtualKey(vk,0)`）；`cap_safe.ps1` 的 `-Keys` 收 **VK 码**，句柄只能
  `FindWindowW(None, "Steel Front - Vulkan")` + 轮询（`Process.MainWindowHandle` 拿到的不是那个窗口）。
  **`pm_play.ps1` / `gameplay_smoke_pm.py` 是正确参照。**
- `config.rs bindings_version=1`：旧版 HID 键码配置整体忽略回退默认（**勿删迁移逻辑**）。
- **鼠标水平** `look()` → `yaw -= dx*sens`（右移 = 右转）；**垂直** `pitch += dy*sens`
  （winit Y 向下 ⇒ dy>0 = 低头），后坐力 `pitch -= recoil_pitch*dt`。**勿再翻 pitch。**
- **灵敏度**：`game.rs::sensitivity_rads() = 0.0005 + hud.sensitivity * 0.002`
  （默认 0.5 → 0.0015 rad/px），`main.rs` 每帧 `set_mouse_sens` 同步；
  `camera.rs::set_mouse_sens` 夹在 `[0.0005, 0.02]`。**勿改回 0.003 起步。**
- 注入脚本必须**从 `~/.steel_front.cfg` 读真实灵敏度**，不要写死。
- 死亡重开：R 或 Enter。保留键 ESC / TAB / ENTER / F12 / Q / E / N 不可重绑；
  `Tab`（VK 9）在玩法态**不切视角**，别依赖它做环绕取证。
- 🔴 **调试相机取证必须带 `RV3D_NO_NPC_CULL=1`**：`npc_occluded()` 是**以「玩家眼位」为中心**的剔除，
  正常玩法里玩家就是相机 ⇒ 正确；但 `RV3D_CAM` / `RV3D_NPC_CAM` 把相机移开时**玩家仍在原点** ⇒
  **相机眼前的人被判为"从玩家位置看不到" ⇒ 剔除**（实测 `npc` 288→4590）。
  **这正是"看不到士兵"的真正原因**，不是模型/遮挡/取景。
- 🔴 **`RV3D_CAM` 的朝向与 pitch 必须先标定再用来做对照实验**：
  `forward = (-sin(yaw), 0, -cos(yaw))` ⇒ **yaw=90° 面向 −X，不是 +X**；
  **负 pitch = 抬头**（`-84` 是天空），俯看用**正**值（`:0,84`），平视 `:0,0`。
  **⇒ 用任何角度前，先花一次 run 拿一个已知会在/不在视野里的物体验朝向**，
  别信"yaw=90 应该往右"的直觉 —— **规则写了不执行等于没写**。

### 分辨率
`RESOLUTIONS` 5 档含 2560x1600；显式配置非预设分辨率会回退首项；
默认按主显示器宽高比：16:10 → 1280x800，16:9 及其它 → 1280x720（**仅首次运行生效**）。

---

## 铁律 D — 建模与资产

- 建模一律 **headless** `--background --python`，**不要自动化 Blender GUI**（抢焦点/鼠标，违反鼠标安全协议）。
  Blender = `D:\3D_Work\blender\blender-5.2.1-windows-x64\blender.exe`（5.2.1 LTS，自带 Python 3.13；
  系统另有 python 3.11.9）。探针 `tools/glb_survey.py` / `tools/glb_probe.py`。
- **单位约定（勿改）**：1 单位 = 1 米；原点在**底面中心**（z=0，其余 z≥0）；Blender +Z 上；
  导出 `export_yup=True`；单 mesh / 单 primitive / 节点不带变换。
- Blender 5.2 导出器：`export_vertex_color` 是 **ENUM**，用 `"NAME"` + `export_vertex_color_name="Col"`；
  `COLOR_0` 是 VEC4+u16，接引擎必须解决格式不匹配。
- **枪械资产朝向已规范化并烘进顶点**：muzzle **+Z** / up **+Y** / right **+X**、bbox 居中、
  最长边 = 1.0。`main.rs` 的 `scale = 1.35/longest` 因此恒等于 1.35。最长轴朝向启发式对全部
  14 件落 `IDENTITY` —— **绝不能反过来依赖它"修正"朝向**。
- 枪械色彩空间：`Image.pixels` 返回**原始 sRGB 编码值**（脚本自己做 sRGB→linear）；
  `baseColorFactor` 已是线性直接用；贴图 socket 的 0.8 默认值**刻意忽略**。
- 枪模 buffer **只增不减**：容量 = `max(32768, next_pow2(顶点))` / `max(262144, next_pow2(索引))`。
  🔴 AK-12M = **63283 顶点（容量 65536 = 96.6%）** / 70479 索引。换更大的枪会触发一次扩容重建 ⇒
  **扩容前必须 `device_wait_idle()`**；而**换成更小的枪绝不允许重建**（destroy 在飞 buffer =
  device lost：2026-09-15 按一下 "2" 就把整台设备打掉）。回归测试 `gun_glb_indices_all_in_range`
  逐把校验 GLB 索引范围（越界索引 = GPU 顶点抓取越界 = 设备消失，同样不报 VUID）。
- 程序化贴图（勿回退）：写 `R8G8B8A8_SRGB` 前必须 linear→sRGB 编码；材质分域用**世界尺度**
  value_noise（biome ~120m、detail ~10m），旧 `fbm(x*0.025)`（2560m）会致整图单色；
  `RV3D_PROC_TEX=0` 回退做 A/B；`MARKER_INSTANCE_BASE=65537`；片元用 world-space UV。
- `SteelFront.bat` / `SteelFront.sh` 的 touch 列表**必须含 `build.rs` 与 `build_spv_rt.rs`**（否则改着色器后 cargo 静默不重编 = 启动旧版本）。

### ⭐ 设计化建模链路（2026-09-12 建立，取代 `gen_props.py::asset_building`）

> 6 个建筑模块由 `tools/blender/build_city_kit.py` 生成，比例**照着真实板楼/抹灰楼写死**，
> 不是尺寸区间。

```bash
blender --background --python tools/blender/survey_props.py -- assets/props "*.glb"   # 尺寸普查
blender --background --python tools/blender/build_city_kit.py -- <out_dir> [name...]  # 生成
blender --background --python tools/blender/preview_glb.py -- <in.glb> <prefix> [n]   # 4 视图
```
（Windows = `D:\3D_Work\blender\blender-5.2.1-windows-x64\blender.exe`；Linux = `~/opt/blender-5.2.1-linux-x64/blender`，
**生成到临时目录、肉眼看过 4 视图再入库**。）

- **视觉杠杆（2026-10-22）**：GLB 不导出法线（引擎按位置平均）⇒ 曲面可平滑、硬边靠真几何；AO/明暗必须烘进顶点色；道具外观全来自顶点色。
- **尺寸契约是硬的**：`city.rs` 按**占地**摆放（`building_tall` 最多，实测 **132 处**）。资产越出轮廓就会插进邻居 ⇒ **外挑一律改内凹**（凹阳台 loggia 既是东欧板楼真做法，又不占轮廓）；
  允许的小外挑上限 = **0.06m/侧**（勒脚/窗台）。
- **层高反解**：总高固定，`上层 = 3.15`（**等于引擎 `FLOOR_H`**），**底层吸收余量**（现值 3.56），
  **别再写死**。
- **绕序交给叉积判定**：`add_quad_n()` 收"意图法线"，算叉积、反了就翻。引擎侧反的面
  **直接黑掉且不报错**，靠手推绕序是一类静默事故。
- ⚠ **预览图只对"几何与比例"可信，对"最终颜色"不可信**：预览走 Blender 自己的光照 +
  AgX 视图变换。**颜色判断必须在引擎里做**（`RV3D_CAM` 固定机位取证）。
- **顶点预算**：容量 2^21 = 2,097,152（`props: 缓冲扩容 顶点 N/2097152`）。场景 489k 顶点里
  `building_tall`(132×1872) 占 50%、`tree_oak`(372×500) 占 38% ⇒ 要动先动这两类；
  资产改动用 `propdraw:` 几何量验收（GLB 已焊接 = 顶点数即真几何）；道具真实代价 ≈20% 帧时间。
- 🔴 **道具/GLB 两条通则**：① 逐面 UV 岛 + `export_normals=True` 会阻止顶点共享；
  ② 引擎**不需要**这两样（`Shape::Authored` 跳过所有采样 UV 的效果，`assets.rs` 只要 POSITION）。
  ⇒ 改法 = `tools/blender/weld_props.py`（pos+color 去重、UV 常量、`export_normals=False`）。
- **确定性**：`hash(str)` 每个进程都变（PYTHONHASHSEED），生成器里用 `zlib.crc32`。
- 同型号建筑的"克隆军团"由 **`props.rs::placement_tint`** 治（逐摆放确定性色调 ±12%），
  不是靠堆更多型号。

---

## 铁律 E — 平台 / 指令集 / 线程

- **不做原生 Metal 后端**（macOS/iOS 走 MoltenVK，零改动）。
- AArch64 NEON `cull_spheres_neon`（4 实例/批、非 FMA、与标量**逐位一致**）；ash 字符串指针统一
  `RawCString`；`sched_setaffinity` 仅 `target_os="linux"`；交叉验证 `cargo check --target
  aarch64-unknown-linux-gnu`。
- **AVX-512**：AMD Zen4/Zen5 启用；Intel 11 代默认关（能效/降频负收益）、12 代起**防御性关闭**
  （出厂熔丝禁用，防虚拟化透传）；`RV3D_DISABLE_AVX512=1` 强制关。
- **线程红线**：攻击态/接火 NPC **必须每帧步进**（降频仅限无感知的非攻击 NPC：`AI_FAR_DECIMATE=4`，
  `RV3D_AI_DECIMATE=off` 关）；渲染**不拆线程**；**不可写死 SMT 奇偶**（读 sysfs 每对取最小 vCPU）。
- 硬件门槛：最低 3300X + RX 6500 XT（RDNA2）4C8T、内存 8GB / 推荐 12GB+；推荐 8C16T 中端独显，
  最高 16C32T + RTX 40/50。详见 `docs/hardware-requirements-2026-08-11.md`。

---

## 铁律 F — 协作 / 上下文 / 工具

- **并行分身**：文件集两两不相交；**分身禁止 cargo**（12GB 只允许一个）**与 git**；
  上万行的模块树**禁止整文件重写**，只许精确 edit；开工前先把在飞改动 commit 成干净基线。
- 🔴 **双轨同步（每个项目必做）**：代码进 GitHub 的同时写进 ACDM 记忆库（`acdm-record <项目> "<摘要>"
  <仓库内相对文件...>` + `acdm-sync`，store=`~/acdm-store`，规范见 `Jerry-Hang/acdm`）。
- **上下文节约**：不读编译产物（`target/`、`Cargo.lock`、`*.spv`、`*.rlib`）、不反汇编（先 `spirv-dis`
  到临时文件）；**大文件先 rg 定位再限定行号读**；`git diff` 一律 `--stat`（教训 8）。
- 🔴 **`cargo check` 不能替代 0 警告闸门**：它**会重放缓存下来的旧诊断**（实测报 28 条
  `never used`，同代码 `build --release` 是 0 警告）。**⇒ 0 警告只能用 `cargo build --release` 验**；
  🔴 `cargo test --release` 也不算（`cfg(test)` 用到测试专用符号 ⇒ 实测漏报 1 条，§21.75）。
  ⚠️ 实验占着 exe 时 `build` 会卡在**链接**，但**警告在此之前已产出** ⇒ 仍有效。
- 🔴 **`> file` 重定向会写成 UTF-16**（同一个文件会从 100 KB 变成 180 KB）：
  要取 HEAD 版本做字节比对，用 `git checkout-index` / `git cat-file` 写二进制，或用
  `git diff` / `git status` 判断，**不要用 PowerShell 的 `>`**（教训 7 的另一面）。
- 🔴 **`git commit -m` 的中文消息里不要出现 ASCII 双引号**：本机 shell 会再解析一次命令行，
  `-m '……"x"……'` 被拆成多个 pathspec ⇒ 报 `pathspec 'x' did not match any file(s)`、提交失败。
  引用一律用「」或中文引号（2026-09-23 一天踩了三次）。
- 🔴 **脚本里取备份必须取"未改动的"那一份**（脚本跑两次 ⇒ 第二次的备份已是剥过的版本，回滚会把坏文件写回去）：备份从 `git show HEAD:` 取，或开头判断"备份已存在则复用"，**回滚用 `git checkout --`**（教训 30）。
- **看到"规划中"的 dead code，必须回答"那它为什么没被接线"，不许加 `#[allow]` 了事。**
  实测 **92 处** allow 属性 / **89 处** `dead_code`（含 4 条模块级：`net.rs` / `ui.rs` / `engine/ai.rs` / `engine/physics.rs`；
  2026-12-15 复核删掉 `audio.rs::play_shot` 与 `tex_atlas.rs` 两条陈旧压制，并实测 4 条模块级 allow 下只剩测试/遗留 API，清单见 PROGRESS）。
  🔴 **清陈旧压制，判据只能是编译器**（删掉 `#[allow]` 后仍 0 警告即为陈旧），不能是文本匹配。
- 🔴 **未结案条目会过期，而"过期的待办"和"错的结论"一样有害**：
  **动某条之前先用 `rg` 确认它引用的符号/文件还在**；**结案一条时必须把条目本身改掉或删掉**
  —— 只不再提的话，下一个人还会照着旧条目去找。
- 🔴 **核对"文档里的常量值 vs 源码"时，别写正则**（真实写法 `pub const PT_MAX_BOXES: usize = 1024;`
  中间夹着类型标注和一个额外的 `=`，字符类正则到不了那个数字）。
  **⇒ 判据：核对定义就用 `rg --fixed-strings "const $NAME"` 把整行打出来用眼睛看。**
  **同一形态：先有结论，再写一个刚好能"证明"它的工具**（一晚踩了四次）。
- **阈值纪律**：冒烟 `fps_min` 越线先判是不是**首帧窗口**（判据 = 仅首样本越线 +
  `npc` 远低于稳态 + `wait_fence ≈ frame`，SPIR-V 重生成后驱动 JIT 冷缓存），重跑确认
  —— **别改测试、别调阈值**。
- **验收口径**：`run_smoke_pm.ps1` → `gameplay_smoke_pm.py`，判据 = **`panics==0` + `killed>=1` +
  没有未知 VUID**（三条已验证噪声不计：驱动回写 `02275`/`01778`、RTSS/GamePP 的 `flags-parameter`；
  **别的 VUID 一律 FAIL**）。🔴 **`RV3D_VALIDATION` 未开时脚本明说「VUID 判据不适用」**——
  验证层关着时日志里没有 VUID 字样，旧判据 `vuid==0` 是**结构性恒真**（教训 46 同形）。
  **无 fps 门槛**；`playtest_perf.py` 是另一套口径（时长制，跑满即完成，击杀不判 FAIL）。
- 微基准：`cargo test --release <名> -- --nocapture --test-threads=1`
  （`shockwave_path_microbench` / `simd_cull_microbench`）；
  `RV3D_FORCE_SIMD=avx512|avx2|avx|sse4.2|scalar`（硬件不支持时告警回退）。
- `cargo clippy --fix` 在本仓**不可用**（build.rs 代码生成缓存行为，反复提示却不改字节），别再试。

### 常用命令（Linux 原生；Windows 侧见 `docs/linux-native.md` / `scripts/*.ps1`）

```bash
cargo build --release   # 0 警告只能用这个验；cargo test --release 另跑
python3 tools/cjk_cover_check.py      # 字模守门：红了**改写文案**，别加字模
python3 tools/commit_guard.py --scan .  # 提交白名单 + 密钥扫描
python3 tools/judge_audit.py [--self-test]  # 判据自检（恒真断言/声称无断言/孤儿记账）
python3 tools/inject_check.py         # 按 tools/injections.txt 验"注入会红"

# 无窗口取证（**永远是这四条**，不开可见窗口）→ /tmp/steel_front_<epoch>.png
RV3D_GPU=dgpu RV3D_HEADLESS=1 RV3D_HEADLESS_SIZE=640x400 RV3D_AUTOSTART=1 \
RV3D_SHOT_AT=<秒> RV3D_EXIT_AFTER=<秒> ./target/release/steel-front
# 编辑态自证 RV3D_EDIT=1 RV3D_EDIT_PROOF=1（哈希帧帧相同）；播放态对照 RV3D_EDIT=0（帧帧不同）
# AI 控制面：RV3D_AIPC=<端口> + CMD <命令>（NC 风格）
```

⚠ 截图脚本的游戏日志是 **`logs/<tag>.log.err`**（stdout 的 `.log` 常是空文件）。

---

## 铁律 G — 凭据 / 提交白名单（2026-09-22）

- **真实密钥/令牌一律不进仓库**（含「先提交、回头再删」：历史 blob 清不掉，公网爬虫会收割 ——
  2026-08-21 的真实事故见 `docs/PROGRESS.md`）。**只从环境变量或仓库外文件读**，文档写 `<YOUR_KEY>`。
- 🔴 **凭据只从 `~/.dsh/.credentials.yaml`（600）或环境变量读**，运行时读取、不落盘；
  **判断某个 key 是否仍有效 = 直接打一次只读接口看 401**（2026-10-24 实测：历史泄露的 DeepSeek key
  已 401 失效）。**清历史不等于止损，轮换才是**。
- **提交侧闸门**：`core.hooksPath` → `.githooks`（`scripts/install_git_hooks.ps1` 安装，
  **链式保留** `~/.dsh/gates/hooks` 的 pre-push 密钥门 —— 直接改指会把它**静默**关掉）。
  规则 = 路径白名单 + 路径拒绝表 + 内容扫描，**默认拒绝**；放行要改 `tools/commit_guard.py` 的白名单（改动即留痕）。
  手动巡检 `python tools/commit_guard.py --scan`；历史审计 `python tools/history_secret_audit.py`。
- **`scripts/*.ps1` 的每一行都不许以非 ASCII 字节结尾**（测试
  `powershell_scripts_never_end_a_line_with_a_non_ascii_byte`）：PS 5.1 按 ANSI(GBK) 读无 BOM 的 .ps1，
  行尾中文会被当成 GBK 首字节 ⇒ **把行尾吃掉、下一行并进这一行**；若这行是注释，**下一行代码被静默
  注释掉**（2026-09-26 一次命中 5 个脚本、各丢 1~4 行，如 `compile_pt.ps1` 丢了 `$ErrorActionPreference`）。
  中文写在行中间无害，**行尾必须是 ASCII**。


---

## 铁律 H — 导航网格与寻路（2026-09-25 立，代价 = 一整轮 survive 打不通）

- **建网规则只有一个真源**：`game.rs::block_obstacle_cells`（`apply_level` 与单测共用，
  别在别处再写第二套循环）。判据**按尺寸分两类**：
  - **长件**（任一水平方向 ≥ `CELL_BLOCK_LONG_EXTENT_M` = 8m；沙袋/矮墙/围墙/建筑）**碰到就封**
    —— 这类结构 NPC **必须绕着走**，路径不许穿墙；
  - **短件**（隔离墩 6m / 长椅 6m / 花坛 3.4m / 哨塔 3m / 护柱 0.34m / 树 0.4m）按
    **覆盖率 ≥1/3 格**（`CELL_BLOCK_MIN_OVERLAP_M2`）才封格。
  🔴 **4m 格子对 1:1 的世界太粗**：旧规则「碰到就封」把不相连的装饰件连成墙 ⇒ 实测把玩家封在
  **24 格（程序化城市）/ 4 格（defense_line）** 孤岛里，NPC 出生在 40–80m 外 ⇒ 波次永远清不掉。
  **全按覆盖率也会坏**：1m 厚沙袋不封格 ⇒ 路径穿墙 ⇒ NPC 在凹角贴墙磨死（此时"被障碍抵消"仍是 0）。
- **不变式（有测试钉死）**：出生环（40–80m）上每个可站立点都必须落在**玩家可达域**里 ——
  `wave_spawn_ring_is_reachable_from_the_player` + `ai::reachable_mask`。
  🔴 **出生点必须吸附**：`Game::nearest_in_component` 把每个出生点收进目标连通域（波次 = 玩家所在域；
  压力模式 = `ai::largest_component_mask`），否则整支部队出生在 2–9 格的小口袋里 ⇒ 两军永远走不到一起。
  判据 = `aidiag: astar 1s … 连通域穷尽`（修前 278/278、修后 0）。**改地图 / 建网规则后先跑它。**
- **改关卡障碍按 4m 网格思考**：缺口要 ≥10m 且**对齐格子边界**（世界坐标 0±4k）才留得住通道；
  6m 缺口跨在边界上会被邻墙伸进来的 1m 封死（`defense_line` 环形工事就这么封死自己：
  4 段 10m 横墙 + 2 段 10m 纵墙 ⇒ 缺口 6m/2.5m ⇒ 玩家连通域只剩 4 格）。
- **移动侧**：`step_with_slide` —— 整步被障碍推回 > 半步时，把意图方向投影到接触面切向再走一次
  （正撞无切向 / 滑动更差则保留推回点，**绝不倒退**）。判据 = `aidiag: move` 的「被障碍抵消」
  必须远小于「想走」（实测修前 18–30 帧/秒、修后 0–6）。
- **诊断开关**：`RV3D_AI_DIAG=1` 打两类行 —— `aidiag: move 1s`（每只 NPC 的真实速度 / 停滞 /
  想走 / 被障碍抵消 / 分离力 / 最远 3 只的战术 + 目标 + 路点）与 `aidiag: #id …`
 （状态 / 视距 / 遮挡 / 路点）。`Npc::last_goal` = 本帧目标世界坐标
  （**"它到底要去哪"此前在日志里完全隐形**，包抄目标点跳变那个 bug 就是这么藏了两轮）。

---

## 🔴 未结案清单

> 按"值不值得下一轮动手"排序。**没有 lead 的不要瞎猜。**

1. **D12 士兵近距观感**：默认载入 `assets/soldier/soldier_rig.glb`（`tools/blender/build_soldier_rig.py` 生成；skin=1、7 骨骼、**idle/walk/run/aim 四 clip**（run 0.6s）、**2544 三角 / 1368 顶点**、1.84 m；**用 Blender 基本体建模**（bmesh UV 球 / 圆锥柱 / 倒角立方 + 平滑着色，不再是手摆四边形），配色按引擎观感提亮一档）。状态映射：`Idle→idle`、`Patrol→walk`、`Chase→run`、`Attack→aim`（缺 run/walk 互相回退）；0.15s 交叉淡入、有界 FK `<=4`/帧、`<=768` 实例、`sim.pause`/`sim.step` 同步。`npc.state <idx> <Idle|Patrol|Chase|Attack>` 只改状态机状态（固定机位下保持），`python3 tools/showcase_soldier.py` 出四态剧照 `docs/showcase/soldier_states.png`（2x2，clip 映射断言）；`python3 tools/proof_soldier_walk.py` 三帧取证 + 固定姿态 GPU/CPU 0 差异。**仍是程序化替身**（不是美术级角色模型）；换正式角色资产只需替换该 GLB（保持 skin + 四 clip 名）。
2. **PT 与光栅同屏**：分屏对比已做（`RV3D_PT_SPLIT`，第 20 批）。**未做**：像素重投影复用或运动自适应 spp；
   `signature()` 分层（~0.5m/~3°/~0.01），**勿回退到 1mm**。PT 曝光已进 `config.rs`；UR-10 已全部收尾（第 20 批 PT 半边 + 第 22 批；见已结案）。
3. **联网**：UDP Input/Snapshot + 插值 + 超时 + 清理 + 重连已接线（`net.rs` 单测）；
   **双进程握手已验通**（`net_pair.sh`）；**S2 握手 + 会话恢复 + 快照增量压缩（SnapshotQ/D、SnapAck、Resume、InputAck）已实现并接线**（2026-12-15 复核更正旧条目）。
   输入预测 + 回滚重放已接线（`predict_plan`；`record_input`/`pending_log` + `replay_pending` 当误差参照，
   不改本地物理；`InputAck` 裁剪，2026-11-19 续177）。**未做**：NAT 打洞真机、真实两机实战场。
### 已结案（一行一条，别再照旧条目找；细节见 `docs/PROGRESS.md`）

- **GLB `byteStride`（第 27 批）**：`accessor_span` 唯一布局校验：stride ∈ [4,252] 4 倍数且 ≥ 元素、accessor ≤ view.byteLength 与 BIN；判据 `glb_hostile_byte_stride_rejected_and_interleaved_layout_exact`。
- **多选拖动（第 32/38 批）**：Translate 同量平移；Rotate/Scale 绕组枢轴（主项+extras 世界位置平均）旋转/缩放位置；`top_level_drag_targets` 排除主项/子项/只读；`gizmo.mouse_drag` 同语义。
- **资产列表过滤（第 31 批）**：`AssetBrowser::filtered(needle)`（路径子串，不区分大小写）；`asset.*` 第三参数可带子串。
- **`config.rs` `pt_enable` 持久化**：`load_from`/`save_to` 已接线。

- **道具焊接**：改道具 = 改生成器 → 重跑 → 再焊接，**绝不在已焊结果上补颜色**。
- **`pick_building` 缩放取 `min`**（取 `max` ⇒ 相邻楼穿插）；`FLOOR_H` 6 模块实测 6/6。
- **`svd_63` → `svd12`**；**`survive` 5 波真机通关**（`RV3D_MAP=assets/maps/defense_line.toml`）。
- **DLSS 不接**（顶点瓶颈：面积 1/4 只 +12%）；重开判据 = 面积 1/4 而 fps +>40%。
- **`flags-parameter` VUID** = RTSS/GamePP 隐式层；**广场"坑"** = 水平面绕序（`horizontal_winding_tests`）；
  **D4 墙缝亮条** = 檐梁 < 天空，非缺陷；**mesh 严格 `spirv-val`** = `strip_workgroup_explicit_layout`
  只剥 Workgroup 可达类型（测试锁两向）。
- **`ai_us` 尖峰** = 出生点小连通域的下游症状；**编制尾数**并入末位；**重组**判据 = 存活 < 编制×0.55
  **且**战果 < 8；**红蓝阵营不对称**：噪声主导，结论撤回。
- **PT 盒上限** 2048（一次分配 + 一次性告警）；**溢出**有 `warn_npc_cap_once`；**道具进阴影 pass** 已补
  （🔴 剔除用**光源**视锥）。
- **UR-14 + UR-15（第 24 批）**：截图 buffer/memory 成对占位、destroy 按 max 长度、`ScreenshotCmdGuard`（超时 keep=true）；
  chunk/prop_lods 真销毁 + 配对失败清理；判据 `screenshot_error_paths_pair_resources_and_keep_pending_cmd_buffer` / `chunk_and_lod_cleanup_destroys_instead_of_dropping_handles`。
- **UR-10 布局收敛（第 20/22 批）**：`swapchain_final_layout(headless)` 唯一直源；判据 `present_src_only_comes_from_swapchain_final_layout`。
- **存盘原子性（第 28 批）**：`write_file_atomic` 接进 scene.save / project.save / asset.list --csv。
- **UR-18（第 34 批）**：`ShaderModuleGuard`/`PipelineLayoutGuard`：pipelines/shadow/ssao 全走 `create_guarded_shader_module`，ssao layout `keep=true`；判据 `pipeline_init_shader_modules_and_ssao_layout_are_drop_guarded`。
- **UR-16（第 35 批）**：marker 区最后一格留给 chunk：`MAX_MARKER_SLOTS = MAX_MARKER_INSTANCES - 1`，instances/upload 截断改用它。
- **UR-19（第 36 批）**：PT 道具缓存键带单调 `prop_generation`，防句柄复用/覆写漏重建（`pt_prop_cache_key`）。
- **UR-12（第 37 批，E2 清空）**：PT 初始化/构建/一次性入口全走 Drop 守卫（`PtAssetsGuard`/`PtOneShotGuard`/`CmdBufferGuard`/`HostBufferGuard`）；判据 `pt_init_and_one_shot_paths_are_drop_guarded`。

## 教训清单（跨迭代去重合并）

> 46 条编号 / 44 条内容（`23` 并入 `8`、`35` 并入 `43`，编号沿用历史、不复用）。**只留可执行的判据**，
> 案例细节见 `docs/PROGRESS.md`。

1. **新结论与旧约束冲突 ⇒ 删掉旧的那条**（不许"错误版 + 更正版"并存）。
2. **先读文档，再动手。**
3. **判"某个面没画/形状不对"先拍正侧对或正俯视**，别在 45° 斜透视裁剪上判读。
4. **判结构先量尺寸对表设计值**；反算前 FOV/距离必须查代码，不能估。
5. **取证图必须带 provenance**（文件名 + 哪个 commit 的 exe + 相机高度）。
6. **别用"看着像什么"代替验证**；别用没验证过的输入（hFOV、距离、函数归属）。
7. **改源码用编辑器工具，不过 PowerShell 字符串**；`.ps1` 行尾必须 ASCII（铁律 G）。
8. **行号以 `read` 为准**（`Get-Content` 数不准）；怀疑配置没生效先用能正确解码的工具复核，再动手修。
9. **先看日志再看图。**
10. **脚本 kill 的"拆机噪声"不是崩溃**：与在飞帧竞争会刷 `device has been lost`。
11. **`.log` 常是空文件**，游戏日志看 **`.log.err`**。
12. **筛选阈值要从"现象"反推**（曾把真凶整条过滤掉）。
13. **"没有豁口" ≠ "闭合"。**
14. **恒真的断言等于没写**；把**错误结论**固化成回归测试也发生过。
15. **越界读是静默的**（三处副本不同步 → 不崩不报 VUID、返回全零）⇒ 单一定义 + 编译期 `assert!`。
16. **改共享代码双模式验证**（第一人称 + `RV3D_INSPECT=1`）；改 `build.rs`/着色器后 cargo 可能不重编。
17. **同一现象别用没量纲区分度的量去判**（"投影跨度""截图观感"都能被误读）。
18. **"键没生效"先排除自己**：`cmd.exe` 传数组会被并成一个数字。
19. **看门狗用「心跳式」**，不要"启动后睡 N 秒"再 arm。
20. **卡住两轮以上就加埋点，不要继续推理**；**临时埋点验完就删**（别靠打印 cargo warning）。
21. **跨进程读窗口尺寸前必须 `SetProcessDPIAware()`**（DPI 1.5x ⇒ 注入坐标静默偏 1.5 倍）。
22. **几何/坐标换算的前提假设要么写注释、要么加断言**；**回路收敛 ≠ 打中了正确的东西**。
24. **单次 A/B 说明不了任何事**：互换对照 + 无处理对照；**小于 A/A 噪声底不算数**。
25. **"做完了"要有可判定的数字标准**；动手前把契约量出来，每次产出都比一遍。
26. **假警报和漏报一样有害**：判定要允许收敛窗口，不能只查一次。
27. **先确认工具测的是你以为的东西**：任何量化结论之前，先用"必然能测出差异"的已知变化验一次工具。
28. **视觉验收必须给两个数且场景一致**：基线 → 改动 → 重采 → 整幅 diff（第一道筛子）→ 差异集中区
  取指标；**整幅 diff 不是改善幅度**。通道不可靠时改**数值巡检**（过曝/纯黑/异常色 <0.5%）。
29. **"看着不对劲"先换视角看清它是什么，再去读代码找它**（读代码是"知道名字之后"的事）。
30. **改回源码用编辑器工具或 `git checkout --`**：GBK 解码会让中文替换**静默打不中**、按"读到的
  行号"删除会**删错行** ⇒ 中文一律用编辑工具改。
31. **遇到视觉缺陷，`rg` 代码注释是第一动作**（用现象的词搜，常直接命中历史）。
32. **"整类地改"只能否证、不能定位**（判据见教训 17）。
33. **论资产是否"合理"前走完证据链**：名字 → `glb_probe.py` → 生成器规格表。
34. **参数语义读注释，别靠"同一套网格"外推**；**观感改善 ≠ 数值变对**。
36. **「工具跑不起来」本身就是缺陷**（验证层曾被写成"已知限制"后再没人开过）⇒ 当场问根因；
   **修好后的第一个动作是重跑它**。
37. **截图是「崩溃前的最后一帧」**：断言"改动毫无效果"前先 grep `has been lost` / `panicked`。
38. **时间步判据别拿"刚出生的物体"比**：`y <= ground+0.05` 对脚底出手的手榴弹在 ≥108fps 恒真
  ⇒ 先问"dt 缩小 10 倍还成立吗"，并测多个帧率档。
39. **计分 ≠ 打中**：`damage_npc` 对任何敌方死亡都 `+10` ⇒ 判命中看 `weapons: shot #` 与命中来源，
  判 AI 自杀看 `grenade: npc #N throws` 与 `kill: npc #N` 是否同秒。
40. **"某个面没画出来"先查绕序/背面剔除，再查几何参数** ⇒ 判据 `horizontal_winding_tests`；
  探针 = 可疑面涂不可能色。
41. **断言"构件没渲染"前先确认相机在它正面 + 它不在别的体块里** ⇒ `checkpoint_props_stay_out_of_rows`。
42. **阈值型分支必须测「刚好越过」那档**：旧测试用 `waves = 2` 一路绿而线上地图用 5 ⇒ 升关路径
  从没被执行过。见 `>= N` / `> N` / `min(N, …)` 一律给"刚好越过"。
43. **`fps` = 窗口内帧数 / 窗口时长**，不能是某帧的 `1/dt`（同行 `frame_us` 是另一帧；曾据此写错
  **+58%**）⇒ 先量 A/A 噪声底（0.2~5.5%，**每轮现场量**），小于它不算数。
44. **「跳过某对象的处理」必须回答：它还会不会自己结束/推进？**（静音声部不退队 ⇒ 每发枪堆一个）
  ⇒ `mixer_retires_voices_even_when_muted`。**你省掉的那一步，往往正是它退场的唯一机会。**
45. **成本地图三件套：正对照臂 + 同轮轮转 + 每臂 ≥5 对**（正对照不快 ⇒ 整批作废；1 对噪声 ±20%
  ⇒ 1~5% 的效应测不出）⇒ 报中位差 + 符号一致数。
46. **审计/闸门工具必须有第三种结局「没跑成」**：扫到 0 不算通过、读不到输入 fail-closed、**空日志
  也不算通过**；约定 **0=无命中 / 1=有命中 / 2=没扫成**；自检 = "必须有一部分成功"。
47. **时间基减法必须 `checked_sub`**（`Instant` 原点是开机时刻 ⇒ 开机 <1h 会下溢 panic）⇒ 改完 `rg` 全仓扫。
