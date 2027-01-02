# 引擎化路线（2026-11-24 立）

> 引擎定位与能力分级（新 API / 平台 / 最低 GPU / AI 原生 / 2D 附属）见 [ENGINE-VISION.md](ENGINE-VISION.md)；本文件保留引擎化路线与验收判据。
>
> 用户决定：**游戏继续做，同时把底层做成引擎**。目标形态 = 像 Unity/Unreal 那样
> **可视化编辑**（拖拽/旋转物体、导入骨骼与动画、导入贴图、场景树与检视面板），
> 差异化 = **原生 AI 接口**：人用编辑器的时候，AI 可以通过 API/插件**同时**操作同一个场景，
> 并拿到**实时数据反馈**。
>
> 前提判断（用户原话）：渲染、物理、GLB 资产管线这几块最难的在做游戏时已经做完了，
> 现在缺的是**把它们组织成可编辑的东西** ⇒ 这是一次**工具化**，不是重写。
>
> **状态（2026-12-29）：E1/E2/E3/E4 全部完成（引擎化第 1–60 批）——Steel Front 已是完整游戏引擎**；
> 本文保留为路线与判据依据，后续主线是工具化深化与玩法/美术。

---

## 0. 铁律（本路线）

1. **不重写**。每一阶段结束，`steel-front` 必须仍是一局可玩、可通关的游戏（既有 953 条测试不许退化）。
2. **依赖按引擎阶段白名单准入**（见 `AGENTS.md` / `ENGINE-VISION.md`；游戏期的「不新增第三方依赖」红线已废止）。⇒ 编辑器 UI 仍用仓库自己的 immediate-mode quad HUD（`ui.rs`），
   **不引入 egui/bevy 之类**。
3. **分层方向单向**：`core ← engine ← {editor, game} ← app / aipc`。
   反向引用一律判红（见 §3 的棘轮判据）。
4. **一切可被 AI 操作的东西，必须也是人能操作的**（同一个命令面）。不允许"只有 API 能做"的暗路。

---

## 1. 目标分层

```
core/     math / ids / time / cfg / log 包装        （不依赖任何本仓模块）
engine/   renderer  physics  assets  scene  ui      （只依赖 core）
editor/   场景树 检视面板 gizmo 拾取 存盘            （只依赖 core+engine）
game/     steel-front 的内容：城市/AI/波次/武器/目标   （只依赖 core+engine）
app/      winit 壳、帧循环、装配                      （可用全部）
aipc/     AI 控制面：命令 API + 遥测推送              （可用 core+engine+editor，**不许**碰 game 内部）
```

**当前实际形状（2026-11-24 实测）**：`src/engine` = 28,432 行 / 26 文件，
其中 `engine/renderer` 21,151 行、**`engine/game` 8,498 行（玩法就住在 engine 里）**；
另有 `weapons.rs`/`ai.rs`/`city.rs`/`objective.rs`/`map.rs` 这些**玩法文件散落在 `engine/` 顶层**。
`src/app_render.rs`（1138 行）与 `src/lib.rs` 直接驱动渲染器 ⇒ **游戏与引擎之间没有缝**。

---

## 2. 阶段与出口判据

每阶段的"出口"= 一条**能反向变红**的判据 + 四道闸门全绿 + 游戏仍可玩。

### P0 场景层（`engine::scene`）—— 本轮
- `EntityId`（含 generation，防悬空引用）、`Transform`、父子层级、级联删除、世界矩阵。
- 出口判据：`scene_transform_composes_through_parents`（手算值比对）、
  `scene_rejects_cycles`、`scene_despawn_cascades`。
- **为什么先做它**：编辑器拖拽 = 改 `Transform`；渲染 = 读 `Transform`；AI 操作 = 改 `Transform`。
  三者共用一张表，才谈得上"同一场景人机共编"。

### P1 渲染读场景（结束"渲染器直连玩法"）
- 引入 `SceneView`（实体 → draw item 的只读快照）；renderer 只吃 `SceneView`。
- 出口判据：**同帧像素一致** —— 用 `SceneView` 提交与今天的直连路径渲染同一机位，
  `png_diff` 差异 0；否则说明迁移漏了东西。

### P2 选择与 gizmo
- 射线拾取（复用 `physics` 的射线-AABB）、三轴平移/旋转/缩放 gizmo、拖动写回 `Transform`。
- 出口判据：模拟拖动 `dx=1.0m` ⇒ `Transform.translation` 增量 = 1.0（沿 gizmo 轴），误差 < 1e-4。

### P3 编辑器壳
- 场景树 / 检视面板 / 资产浏览器 / 存盘（TOML，复用 `map.rs` 的零依赖解析器）。
- 出口判据：`scene_roundtrip_toml_preserves_transforms`（含负零与极小值）。

### P4 资产导入（骨骼 / 动画 / 贴图）
- ⚠️ 现状：`props.rs` 只读 POSITION（顶点色已烘进去），**没有 JOINTS_0/WEIGHTS_0/动画采样**。
- 出口判据：导入一个带骨骼的 GLB 后，`skin_matrix × inverse_bind × joint_world` 与手算一致；
  动画采样在 `t=0/mid/end` 三点与关键帧数值一致。

### P5 AI 控制面（差异化重点）
- 本地 JSON API（NDJSON over TCP，零依赖；`llm_cmd.rs` 已有手写 HTTP 先例）：
  - 命令：`scene.spawn` / `scene.select` / `scene.set_transform` / `asset.import` / `scene.save` /
    `play.start|stop` / `editor.camera` / `pick.ray`
  - 遥测：`tel.frame`（fps/帧时间/阶段耗时）、`tel.scene`（实体数/选中/脏标记）、`tel.pick`
- 出口判据：脚本走一遍「spawn → set_transform → save → load → 逐字段相等」；
  **且同一条命令走编辑器 UI 与走 API 的可观测结果一致**（否则违反铁律 4）。

### P6 Play / Edit 分离
- 编辑器态暂停 `game/` 的逻辑推进，播放态才跑；两态共用同一 `Scene`。
- 出口判据：编辑态推进 600 帧后实体数/变换不变；播放态推进 600 帧后世界推进（且波次仍能刷出）。

---

## 3. 分层棘轮判据（现在就生效）

`src/engine/**`（除 `engine/game/**`）出现 `crate::engine::game` 或 `crate::game` 的引用 ⇒ 判红。
当前基线为 **0**，所以这条从第一天就是硬判据（不需要棘轮放宽）。

`core` 尚未拆出；等 `engine::scene` 稳定后再把 `math/ids/time` 提到 `core`，
到时补第二条判据：`core/**` 不得引用 `engine`。

---

## 4. 明确不做（避免范围失控）

- 不做可视化着色器图（材质仍走现有的 tint + 程序化皮肤 + GLB 顶点色三条路）。
- 不做 C# 级脚本系统；AI 接口 + TOML 数据就是扩展面。
- 不做动态库插件 ABI（Rust 无稳定 ABI）；"插件"= 同进程注册的系统 + 数据驱动内容。
- 不在本路线里改玩法数值/平衡（那是 `docs/PROGRESS.md` 的另一条线）。

---

## 5. 插件体系（用户 2026-11-24 明确要求，P7）

**为什么是"同进程注册"而不是动态库**：Rust 没有稳定 ABI，`dlopen` 一个 Rust `dylib` 会在
编译器升级后静默错乱（不崩不报，只是字段错位）。所以插件 = **同进程注册 + 数据驱动清单**，
与引擎一起编译；对外可替换的部分走 **AI 接口**（P5）而不是 ABI。

### 5.1 三件东西

1. **`EnginePlugin` trait**（`engine/plugin.rs`）
   ```rust
   pub trait EnginePlugin {
       fn name(&self) -> &'static str;
       /// 注册系统/导入器/命令；只在启动时调用一次
       fn register(&mut self, reg: &mut Registry);
       /// 每帧系统（可选）；`ctx` 只能碰场景/输入/上报，碰不到私有字段
       fn update(&mut self, _ctx: &mut PluginCtx, _dt: f32) {}
       /// 编辑器面板（可选）：返回要画的 HUD 元素，编辑器负责布局
       fn editor_ui(&mut self, _ctx: &mut PluginCtx) -> Vec<crate::ui::HudElement> { Vec::new() }
   }
   ```
2. **`Registry`**：`add_system(phase, fn)`、`add_importer(ext, fn)`、`add_command(name, fn)`
   —— 三者都同时暴露给 **编辑器 UI** 与 **AI 接口**（铁律 4：人能做的 AI 也能做）。
3. **清单 `plugins/<name>/plugin.toml`**：声明启停、要注册的资产类型、要暴露的命令名。
   解析复用 `map.rs` 的零依赖 TOML 解析器。

### 5.2 阶段划分（插件线）

- **P7a 注册表骨架**：`Registry` + `EnginePlugin` + 内置一个 `debug_plugin`（画线框盒）。
  出口判据：`plugin_registry_runs_systems_in_phase_order`（mock 插件记录调用顺序）；
  `plugin_commands_are_reachable_from_both_ui_and_api`（同一条命令两条入口都能调）。
- **P7b 资产导入器插件化**：把 GLB 导入拆成 `asset.importer` 注册项（内置 GLB，可被插件覆盖）。
- **P7c 编辑器面板插件化**：`editor_ui` 返回的 HUD 元素进编辑器停靠区。

### 5.3 明确不做

- 不做热重载（同进程注册的代价；要热重载得走 AI 接口改数据，不是改代码）。
- 不做沙箱（同进程 = 完全信任；不信任的代码请走 AI 接口的外部进程）。

### 5.4 验收纪律（2026-11-25 补，来自一整晚的教训）

每一步都要过**六道闸门**（前四道是硬的，后两道是"判据自己有没有失效"）：

| # | 命令 | 期望 |
|---|---|---|
| ① | `cargo build --release` | 0 警告（`cargo check`/`cargo test` 都不算，见 AGENTS 铁律 F） |
| ② | `cargo test --release` | 全绿 |
| ③ | `python3 tools/cjk_cover_check.py` | OK（缺字就改文案，别加字模） |
| ④ | `python3 tools/commit_guard.py --scan .` | OK |
| ⑤ | `python3 tools/judge_audit.py` | OK（无"恒真断言 / 声称反向验证却没有断言"） |
| ⑥ | `python3 tools/judge_audit.py --self-test` | 通行（证明 ⑤ 不是永远报 OK 的摆设） |

**"反向验证"的记账口径**：注释里写"注入 X ⇒ 红"**不算**验证，只有真的改坏、看到红、
再改回来才算。真跑过的写进 `tools/judge_claims_verified.txt`。
`judge_audit.py --strict` 把"未记账的声称"当成发现（当前 131 条历史欠账，
新建的声称必须补账；老的不许再增加）。

**注入要能复核**：`tools/inject_check.py` 按 `tools/injections.txt` 批量跑
"替换 → 确认文件真的变了 → 跑测试 → 确认变红 → 还原"。
🔴 它在跑测试**之前**先判 `before != after` 与 `git diff` 非空 —— 因为这一晚我三次
栽在"注入没落盘"上（缩进差两空格、删参数导致编译失败、展平恰好等价），
每次都得出"这条声称是假的"的错误结论。`NO-OP` 与 `NOT-RED` 是**两种不同**的失败。

---

## 6. 2026-12-24 起：引擎化优先长计划（暂停玩法/美术；用户补充：重点是引擎化/工具化，玩法功能与美术排后）

每批一个 commit；每批必过六道闸门 + 新判据注入 RED 登记 + 无头实机数值 + PROGRESS + ACDM。
队列按顺序推进，某批遇到事实变化（已做/不可做）先改本节再继续：

- **E1 AIPC 上报（P5 收尾）**
  - ✅ 23（2026-12-24）多行 `TEL` 包：`tel.frame` / `tel.scene` / `tel.pick`——一包 = 一份当前状态快照。
- **E2 渲染器审查漏项（✅ 已清空；2026-12-29）**
  - ✅ 24 UR-14 + UR-15；34 UR-18；35 UR-16；36 UR-19；37 UR-12（UR-04/10/13 已在更早批次收尾）。
- **E3 工具化主线（优先；编辑器 + 资产管线 + AI 控制面）**
  - ✅ 27–33（2026-12-24~29）：GLB `byteStride`、存盘原子性、场景树 ↑↓、资产列表过滤、多选批量与 Translate 组拖动、
    工程路径记忆 + Ctrl+S/Ctrl+O。
  - ✅ 38（2026-12-29）：多选 Rotate / Scale 绕组枢轴（主项 + extras 世界位置平均）旋转/缩放。
  - ✅ 47（2026-12-29）：场景树标题行常驻按键提示（`editor_hint_text` / `title_hint_x`，放不下不画）。
  - ✅ 48（2026-12-29）：`scene.select_step <+1|-1>`（按 `ctx.tree_filter` 可见行步进选中，与编辑器 ↑/↓
    共用 `tree_rows`/`step_tree_selection`；AIPC 真机验证）。
  - ✅ 49（2026-12-29）：`plugin.batch <cmd> [args] ; <cmd> ...` 批量执行与逐步回执（外层不记撤销、
    内层每条各自记账；拒绝嵌套；无注册表报错）。
  - ✅ 50（2026-12-29）：编辑器资产面板 `PageUp`/`PageDown` 翻屏（`editor::step_asset_page`，
    末屏循环）；表头改紧凑写法并带 `PgUp/Dn` 提示（放不下不画，宽度用
    `ASSET_PANEL_INNER_W` 与绘制同源）。
  - ✅ 51（2026-12-29）：`asset.step` 接编辑器实时资产列表（`PluginCtx.asset_browser`；
    四条 ctx 接线；无面板仍按磁盘扫描），AI 与用户面板同一份状态；AIPC 真机验证。
  - ✅ 52（2026-12-29）：资产面板点击写回选中（`AssetBrowser::select_index`，屏号跟随、越界拒绝；
    `editor_click_asset_panel` 改为 `as_mut` 并写回 ⇒ `>` 标记与实例化一致）。
  - ✅ 53（2026-12-29）：场景树滚动跟随（`editor::reveal_tree_selection`；App 三条写回路径在
    `selection` 变化后调用，AIPC 选中窗口外的实体时面板跟过去）。
  - ✅ 54（2026-12-29）：资产面板滚轮翻屏（`editor::cursor_in_asset_panel` 与点击/绘制共用
    `asset_panel_rect`；编辑态滚轮在面板上翻屏，不再落到相机推拉）。
  - ✅ 55（2026-12-29）：编辑器按键命令（`run_editor_command`：Ctrl+D/Ctrl+V/资产面板点击实例化）
    也接场景树滚动跟随（`GameApp::reveal_tree_selection` 提为 pub(crate)，与 AIPC 三条路径一致）。
  - ✅ 56（2026-12-29）：场景树可见行数动态收缩（`editor::tree_visible_rows` /
    `inspector_block_base_y`；`*_n` 版窗口/夹取/滚动；App 的 `editor_tree_visible_rows` 与命中/滚动同源），
    720p 可编辑选中时 10 行（原 16 行会盖到检视块）。
  - ✅ 57（2026-12-29）：`asset.step` 实时资产列表过滤可换可清（`AssetBrowser::has_filter`；
    已过滤时按面板同一路径重扫全表再 `filtered`，否则过滤一次就永久变窄）；AIPC 真机验证。
  - ✅ 58（2026-12-29）：数值直填绑定开始编辑时的实体（`InspectorNumericEdit.target` /
    `commit_target`）：选中被 AIPC / 点选换掉后 Enter 丢弃输入，不把旧值写到新选中上。
  - ✅ 59（2026-12-29）：选中变化统一取消数值直填（`cancel_if_selection_changed` 接进
    `reveal_tree_selection`）；点树 / 视口拖拽点选 / 烘焙新实体也改走统一跟随（滚树 + 取消编辑）。
  - ✅ 60（2026-12-29）：五档预设分辨率 × 三态面板边界回归判据（树/检视块/按钮/资产面板互不覆盖、
    不越出屏幕；含 1 条插件行；注入 RED 已登记）。
  - ✅ 61（2026-12-29）：过滤口径变化后滚动跟随当前选中（`scroll_tree_to_selection`；
    F 键与 AIPC/帧/PLUGIN_CMD 三条写回路径在 filter 变化时调用；选中没变、行号会变）。
  - ✅ 62（2026-12-29）：小窗口（如 640x360，ui_scale 被夹到 1）放不下 1 行树 + 「下面还有」
    提示时隐藏树行（`tree_visible_rows` 返回 0、行点不中、检视块从树顶起排，不越出屏幕上缘）。
  - ✅ 63（2026-12-29）：编辑器面板小窗口自适应缩放（`editor::editor_ui_scale(hud_scale, screen_h)`
    = `min(hud_scale, max(0.25, screen_h/553))`；五档预设维持原缩放，小窗口保证
    「1 行树 + 提示 + 19 行检视块 + 按钮」放得下；App 六处面板调用（渲染/命中/滚轮/可见行数）同源；
    `tree_visible_rows` 边界加 1e-3 浮点余量）。
  - ✅ 64（2026-12-29）：窄窗口资产面板让位（`asset_panel_rect`：放不下 `2×320×s + 间距` 时
    宽 0，不画/不命中/滚轮不认，不再压到右侧面板上；正常宽度位置不变）。
  - ✅ 65（2026-12-29）：`asset.browse` / `asset.count` / `asset.step` 的扫盘回退改走
    `project_dir_or_default(scene.project_base_dir(), "assets/props")`（与编辑器面板同源；
    自定义工程不再扫进程相对路径）。
  - ✅ 66（2026-12-29）：AIPC 无参切换——`editor.filter` 无参 = 循环（与 F 键同）、
    `gizmo.mode` 无参 = 循环（与 TAB 键同，translate→rotate→scale）；显式参数/非法参数语义不变。
  - ✅ 67（2026-12-29）：AIPC 遥测 `tel.scene` 增加 `filter=all|editable` 与
    `gizmo=translate|rotate|scale` 两字段（配合第 66 批无参循环切换，AI 改完可从上报确认当前状态）。
  - ✅ 68（2026-12-29）：AIPC 清空选中——`scene.select_many none|clear|-1`（编辑器点空白清选的
    命令面；清空后 selection/selections 都为空，`scene.dump` 的 selected=-）。
  - ✅ 69（2026-12-29）：上报 `tel.scene` 带场景树窗口三字段 `scroll=`（窗口首行）/ `rows=`（可见行数）/
    `sel_row=`（主选中在过滤树里的行号，无/被过滤 ⇒ `-`）；上报改到选中/过滤滚动跟随之后发（同帧一致）。
  - ✅ 70（2027-01-01）：编辑器面板挂着实时资产列表时，`asset.browse` / `asset.count` 读面板这份列表
    （不再另行扫盘；过滤/分屏参数仍生效、不改面板状态；无实时列表仍走磁盘扫描与工程基准目录）。
  - ✅ 71（2027-01-01）：资产面板带过滤时表头标出过滤子串（`资产[m08] 1/1 屏 共1`，放不下就退回旧表头）；
    `asset.browse` / `asset.count` 回执带 `panel_filter=`（`AssetBrowser::filter()` 暴露当前过滤子串）。
  - ✅ 72（2027-01-01）：编辑器面板按宽度也自适应缩放（`editor_ui_scale(hud, screen_w, screen_h)`
    = `min(hud, max(0.25, min(H/553, W/320)))`；窄窗口右侧面板/按钮不再被挤到屏幕外，五档预设不变；
    App 六处调用（render/window×3/events/update）同步传宽度）。
  - ✅ 73（2027-01-01）：上报包加 `tel.asset`（面板存在时追加 `page=` / `pages=` / `total=` / `sel=` /
    `filtered=0|1`）；AI 读资产面板状态不必经会清过滤的 `asset.step` 写入口。
  - ✅ 74（2027-01-01）：工程基准目录变化后重扫实时资产面板——`AssetBrowser` 新增
    `rescan_for_project_base`；`run_command` 在成功且 `project_base_dir` 变化时把
    `ctx.asset_browser` 重扫到新目录（保留每屏数；覆盖 project.save 换路径 / project.load / project.new）。
  - ✅ 75（2027-01-01）：`asset.step` 回执带出执行后的过滤子串——实时面板写 `panel_filter=`，
    无面板扫盘回退写 `filter=`，清过滤后两者都不带（过滤/清过滤在回执里可见）。
  - ✅ 76（2027-01-01）：极矮窗口检视块溢出保护——`editor_ui_scale` 下限从 0.25 降到 0.05，
    高度因子生效到约 28px 高窗口（旧 0.25 地板在 <138 高时让检视块顶到按钮上）；0 尺寸窗口仍被下限兜住。
  - ✅ 77（2027-01-02）：`scene.instantiate` 按工程基准目录解析资产并规范化路径
    （`resolve_project_asset_bytes`；自定义工程里相对路径/面板给的绝对路径都能读，场景里存相对路径）。
  - ✅ 78（2027-01-02）：上报 `tel.scene` 追加 `matched=`（当前过滤口径下场景树总行数；配合
    `scroll=`/`rows=` 判断下面还有多少行）。
  - ✅ 79（2027-01-02）：场景树表头过滤口径下显示「匹配/总数」（`tree_header_text`：
    不过滤仍 `实体 N (all)`，过滤 `实体 匹配/总数 (editable)`，多选追加 `选N`）。
  - ✅ 80（2027-01-02）：交互拖拽接入撤销——开始拖时存场景快照，松开鼠标走
    `finish_editor_drag_undo` → `record_drag_undo`（有变化才记一步，空拖/没动不占撤销栈）。
  - ✅ 81（2027-01-02）：失焦 / 光标离开窗口时结束编辑器拖拽（`finish_editor_drag_if_active`；
    有变化照常记撤销，避免收不到松开事件导致拖拽状态与快照挂住）。
  - ✅ 82（2027-01-02）：工程替换（`project.load` / `project.new`，`proj_loaded` 四条路径）时
    取消进行中的编辑器拖拽并丢弃快照（`cancel_editor_drag`；旧工程句柄已失效，快照不能记进新工程撤销栈）。
  - ✅ 83（2027-01-02）：`tel.asset` 补 `per=`（面板每屏条数）——配合 page/pages/total 算
    当前屏条目区间 `page*per .. min(total, (page+1)*per)`。
  - ✅ 84（2027-01-02）：`scene.mesh` 规范化引用路径——新增公开 `scene_io::normalize_ref_path`
    （仓库/工程内绝对路径归一成相对路径，缺失引用只统一反斜杠，`asset.list` 仍能报 MISSING）。
  - ✅ 85（2027-01-02）：选中变化（AIPC/命令/撤销清选中）时收尾编辑器拖拽——`reveal_tree_selection`
    在选中变化后先调 `finish_editor_drag_if_active`（有变化记一步撤销，拖拽不继续作用在旧实体上）。
  - 续：编辑器面板更多提示与布局细节。
- **E4 分层收尾（进行中；2026-12-29 起）**
  - ✅ 39 `objective` → `crate::game::objective`；守门 `engine_core_does_not_reference_game_layer`
    （扫 `src/engine` 核心、排除未迁玩法文件）。
  - ✅ 40 `NpcState` 提到 `engine::world`（`ai` 再导出），`anim` / `plugin` 改从 world 取；
    判据 `npc_state_lives_in_world_and_engine_core_imports_it_from_there`。
  - ✅ 41 街道常量（`STREET_EVERY`/`ROAD_HALF`/`SIDEWALK`）+ `block_role` / `block_is_paved` / `ground_zone`
    提到 `engine::world`；`procedural` 改从 world 取（city 保留 `pub use` 再导出）；判据
    `procedural_reads_city_layout_from_world_not_city`。engine 核心**生产代码**对玩法模块引用 = 0
    （只剩 `world.rs` 注释里的历史路径）。
  - ✅ 42 `city` → `crate::game::city`（`session.rs` 改新路径；`tools/injections.txt` 5 条 city 注入路径同步；
    `src/game/mod.rs` 排除表去掉 `city.rs`）；判据 `city_lives_in_game_layer_and_session_loads_it_by_new_path`。
  - ✅ 43 `ai` + `ai_command` → `crate::game::{ai, ai_command}`（`crate::engine::ai` 约 79 处改道、
    `engine/game.rs` 的 `use super::ai` 改 `crate::game::ai`；注入路径同步）；engine 核心守门改为
    **只扫生产代码**（测试模块可构造 Game 夹具）；判据 `ai_lives_in_game_layer_and_team_state_work_from_new_path`。
  - ✅ 44 `weapons` + `weapon_data` → `crate::game::{weapons, weapon_data}`（9 个文件改道；`guns` 测试里的
    `weapon_data` 引用是 test-only，生产守门不受影响）；判据
    `weapons_and_weapon_data_live_in_game_and_fields_work_from_new_path`。
  - ✅ 45 `map` → `crate::game::map`（4 个文件改道、注入路径同步；守门排除表只剩 `game.rs` + `game/**`）；
    判据 `map_lives_in_game_layer_and_parses_toml_from_new_path`。
  - ✅ 46 `game` 运行时 → `crate::game::game`（`engine/mod.rs` 已无任何玩法模块）；守门改为全 engine
    生产代码硬零（排除表删除）；`include_str!` 断言路径与 26 条注入路径同步；判据
    `game_runtime_lives_in_game_layer_and_grid_roundtrip_works`。**E4 分层收尾完成**
    （分层：`core ← engine ← {editor, game} ← app / aipc`，engine 生产代码不引用 `crate::game::`）。
