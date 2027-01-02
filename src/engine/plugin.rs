//! 插件注册表（引擎化 P7a，见 `docs/ENGINE-PLAN.md` §5）。
//!
//! **为什么是"同进程注册"而不是动态库**：Rust 没有稳定 ABI，`dlopen` 出来的 Rust `dylib`
//! 在编译器升级后会静默错位（不崩不报，只是字段读到别处）。所以插件与引擎一起编译，
//! 靠这里的注册表接线；"可替换"的部分走 AI 接口（P5）而不是 ABI。
//!
//! 三张表，**同一份数据两个入口**（用户要求的"人机共编"）：
//! - `systems`：按阶段顺序执行的每帧系统；
//! - `commands`：具名命令 —— 编辑器按钮、`RV3D_PLUGIN_CMD` 诊断、AIPC `CMD` 入口
//!   （`app_events.rs` / `app_update.rs`）调的都是**同一张表里的同一个函数**，
//!   不允许有"只有 API 能做"的暗路（铁律 4）；
//! - `plugins`：注册了哪些插件（`plugin.list` 与编辑器面板用）。

use crate::engine::scene::Scene;
use glam::Vec3;

/// 系统执行阶段。顺序固定（`PreUpdate → Update → PostUpdate → PreRender`），
/// 与 `runtime` 将来的帧结构一一对应；**不要**按注册顺序执行 —— 那会让"谁先 add
/// 谁先跑"这种隐式依赖混进插件里。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    PreUpdate = 0,
    Update = 1,
    PostUpdate = 2,
    PreRender = 3,
}

impl Phase {
    pub const ALL: [Phase; 4] = [
        Phase::PreUpdate,
        Phase::Update,
        Phase::PostUpdate,
        Phase::PreRender,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Phase::PreUpdate => "pre_update",
            Phase::Update => "update",
            Phase::PostUpdate => "post_update",
            Phase::PreRender => "pre_render",
        }
    }
}

/// 系统拿到的上下文。**刻意收窄**：插件碰不到 `Game` 的私有字段，只能改场景、读时间、
/// 写缓冲。将来要放开什么，就往这里加一个字段 —— 加字段的地方就是权限清单。
pub struct PluginCtx<'a> {
    pub scene: &'a mut Scene,
    /// 本帧的累计游戏时间（秒）。
    pub time: f32,
    /// 本帧 dt（秒）。
    pub dt: f32,
    /// 输出缓冲（诊断/上报用；编辑器面板与 AI 接口读同一份）。
    pub out: Vec<String>,
    /// 骨骼姿势烘焙请求 `(资产路径, 时间 t)`。
    ///
    /// 为什么是"请求"而不是当场烘：烘焙要往**道具套件**里塞一件新网格，
    /// 而套件由 `App` 持有（`PluginCtx` 只借到 `Scene`）。命令只登记意图，
    /// `App` 在帧末统一处理 —— 与 `selection` 的写回是同一套模式。
    pub bake_requests: Vec<(String, f32)>,
    /// 撤销栈（编辑器与 AI 共用；`run_command` 在改动前后自动记录）。
    pub undo: &'a mut crate::engine::undo::UndoStack,
    /// 波次状态快照 `(波次号, 存活 NPC, 倒计时)`，由 App 每帧填好。
    pub wave_info: Option<(u32, usize, f32)>,
    /// 请求立即刷某一波（由 App 应用到玩法层）。
    pub wave_spawn: Option<u32>,
    /// 「对准实体」请求 `(eye, yaw, pitch)`。相机不归 `Scene` 管，
    /// 所以命令只**算**并把参数放这里，由 App 在帧末应用（与 `selection` 同模式）。
    pub focus_to: Option<(glam::Vec3, f32, f32)>,
    /// 场景树过滤口径（编辑器用 `F` 键、AI 用 `editor.filter`，共用这一份）。
    pub tree_filter: crate::engine::editor::TreeFilter,
    /// 当前 gizmo 模式（编辑器与 AI 共用；命令 `gizmo.mode` 改它）。
    pub gizmo_mode: crate::engine::gizmo::Mode,
    /// 当前相机视角（取点命令要用；编辑器与 AI 接口都需要"从这里看到什么"）。
    pub view: Option<crate::engine::gizmo::ViewInfo>,
    /// **当前选中实体**（编辑器选中的那个；AI 接口也能改它）。
    /// `None` = 没选中 —— 跟"对选中项操作"有关的命令必须报错而不是猜一个。
    pub selection: Option<crate::engine::scene::EntityId>,
    /// 多选列表（`Ctrl` 加选或 `scene.select_many` 维护，与 `selection` 同源同步）。
    pub selections: Vec<crate::engine::scene::EntityId>,
    /// `project.load` 成功加载工程后置位，通知 `App` 切换到自定义工程接管态。
    pub project_loaded: bool,
    /// 内部剪贴板引用（由 App 持有并跨命令保留；为空时退回 `fallback_clipboard`）。
    pub clipboard: Option<&'a mut Vec<String>>,
    /// 无外部剪贴板绑定时的本地后备剪贴板。
    pub fallback_clipboard: Vec<String>,
    /// 当前命令表中的注册命令总数（供 `project.export` 写入 `manifest.toml`）。
    pub command_count: usize,
    /// 调用方当前是否处于编辑态（`RV3D_EDIT=1` / `Mode::Edit`；`asset.reload` / `sim.*` 门控）。
    pub edit_mode: bool,
    /// 待在主渲染帧应用的 GLB 热重载请求队列（资产相对路径）。
    pub reload_requests: Vec<String>,
    /// 播放态仿真控制器（暂停 / 单帧步进 / 时间缩放）。
    pub sim: crate::engine::mode::SimControl,
    /// 当前加载的关卡地图路径（`project.export --with-game` 使用）。
    pub active_map: Option<String>,
    /// 非自定义工程下的城市渲染基线统计偏移 `(bins, vertices, indices, extra_lights)`。
    pub live_stats_offset: Option<(usize, usize, usize, usize)>,
    /// 当前存活 NPC 状态快照 `(id, state)`（由 App 在命令执行前写入，`npc.dump` 使用）。
    pub npc_states: Vec<(usize, crate::engine::world::NpcState)>,
    /// 当前士兵 GLB 内的动画 clip 名列表（空表示静态无骨骼或未提供）。
    pub soldier_clips: Vec<String>,
    /// 与 `SimControl` 同步推进的当前动画时钟（秒）。
    pub anim_clock: f32,
    /// 导入器 / 编辑器行插件所在的注册表（`asset.import` 按扩展名分派、编辑器行扩展点用）。
    /// `None` = 不在注册表上下文里（单测裸构造 ctx）；此时 `asset.import` 显式报错，不回退内置。
    pub registry: Option<&'a PluginRegistry>,
    /// 编辑器资产面板的**实时列表**（`App` 持有）。`Some` 时 `asset.step` 直接翻它/选它，
    /// 让 AIPC 与用户看到的资产面板是同一份状态；`None`（无头/单测）= 退回按磁盘扫描。
    pub asset_browser: Option<&'a mut crate::engine::asset_browser::AssetBrowser>,
    /// `npc.focus <idx>` 请求按索引对准指定存活 NPC（不退出正常玩法仿真循环）。
    pub npc_focus_idx: Option<usize>,
    /// `npc.state <idx> <状态>` 请求直接设定某只 NPC 的 AI 状态（预览/取证用；固定机位分支
    /// 不跑 `game.update`，设定后会保持；正常玩法下一帧 AI 仍按感知重算）。
    pub npc_state_req: Option<(usize, crate::engine::world::NpcState)>,
    /// `render.shot <path>` 请求在本帧渲染结束后保存当前交换链 PNG 到指定路径。
    pub shot_request: Option<String>,
}

impl<'a> PluginCtx<'a> {
    /// 撤销栈由调用方持有并传进来：**上下文不持有它**，
    /// 因为上下文是每帧临时的，而撤销栈要活过整个会话。
    pub fn new(
        scene: &'a mut Scene,
        undo: &'a mut crate::engine::undo::UndoStack,
        time: f32,
        dt: f32,
    ) -> Self {
        PluginCtx {
            scene,
            undo,
            time,
            dt,
            out: Vec::new(),
            bake_requests: Vec::new(),
            wave_info: None,
            wave_spawn: None,
            focus_to: None,
            tree_filter: crate::engine::editor::TreeFilter::Editable,
            gizmo_mode: crate::engine::gizmo::Mode::Translate,
            view: None,
            selection: None,
            selections: Vec::new(),
            project_loaded: false,
            clipboard: None,
            fallback_clipboard: Vec::new(),
            command_count: 0,
            edit_mode: false,
            reload_requests: Vec::new(),
            sim: crate::engine::mode::SimControl::new(),
            active_map: None,
            live_stats_offset: None,
            npc_states: Vec::new(),
            soldier_clips: Vec::new(),
            anim_clock: 0.0,
            registry: None,
            asset_browser: None,
            npc_focus_idx: None,
            npc_state_req: None,
            shot_request: None,
        }
    }

    /// 推进一步当前上下文中的仿真（主循环与无窗口单测共用同一判定）。
    #[cfg(test)]
    pub fn tick_sim(&mut self, raw_dt: f32) -> (bool, f32) {
        let mode = if self.edit_mode {
            crate::engine::mode::Mode::Edit
        } else {
            crate::engine::mode::Mode::Play
        };
        let (adv, dt) = self.sim.next_step(mode, raw_dt);
        self.scene.step_animations(adv, dt);
        self.scene.step_behaviors(adv, dt);
        (adv, dt)
    }

    #[cfg(test)]
    pub fn tick_sim_with_camera(&mut self, raw_dt: f32, cam_pos: glam::Vec3) -> (bool, f32) {
        let (adv, dt) = self.tick_sim(raw_dt);
        self.scene.sync_face_camera(adv, cam_pos);
        (adv, dt)
    }

    pub fn set_single_selection(&mut self, id: Option<crate::engine::scene::EntityId>) {
        self.selection = id;
        self.selections.clear();
        if let Some(e) = id {
            self.selections.push(e);
        }
    }

    pub fn set_multi_selection(&mut self, ids: Vec<crate::engine::scene::EntityId>) {
        let mut clean = Vec::new();
        for id in ids {
            if self.scene.is_alive(id) && !clean.contains(&id) {
                clean.push(id);
            }
        }
        self.selection = clean.first().copied();
        self.selections = clean;
    }

    pub fn selected_ids(&self) -> Vec<crate::engine::scene::EntityId> {
        let mut out = Vec::new();
        for &id in &self.selections {
            if self.scene.is_alive(id) && !out.contains(&id) {
                out.push(id);
            }
        }
        if let Some(id) = self.selection {
            if self.scene.is_alive(id) && !out.contains(&id) {
                out.push(id);
            }
        }
        out
    }

    /// 往上报缓冲里写一行（机读格式由调用方决定）。
    pub fn emit(&mut self, line: impl Into<String>) {
        self.out.push(line.into());
    }
}

pub type SystemFn = fn(&mut PluginCtx<'_>);

/// 命令：`args` 是空格切开的参数（与将来的文本协议一致）。
/// 返回 `Ok(回显)` 或 `Err(原因)`；**不要**在这里吞错误 —— 编辑器与 AI 都要看到失败原因。
pub type CommandFn = fn(&mut PluginCtx<'_>, &[&str]) -> Result<String, String>;

/// 资产导入器插件：`asset.import` 按扩展名（小写、不带点）分派；`args` 与命令参数同形（`args[0]` = 路径）。
pub type ImporterFn = fn(&mut PluginCtx<'_>, &[&str]) -> Result<String, String>;

/// 编辑器行扩展点：返回 `None` = 本帧不显示；返回 `Some(行)` 追加到检视面板（顺序 = 注册顺序）。
pub type EditorRowFn = fn(&mut PluginCtx<'_>) -> Option<String>;

struct SystemEntry {
    phase: Phase,
    name: &'static str,
    func: SystemFn,
}

struct CommandEntry {
    name: &'static str,
    help: &'static str,
    func: CommandFn,
}

/// 取点半径（米）。场景层还没有包围盒组件，先用固定球半径：
/// 太小要像素级对准，太大相邻实体会被抢走。等实体带上包围盒后换成盒判据。
const PICK_RADIUS: f32 = 0.9;

/// 插件注册表。生命周期 = 进程；构造后不再增删（不做热重载，见计划 §5.3）。
#[derive(Default)]
pub struct PluginRegistry {
    systems: Vec<SystemEntry>,
    commands: Vec<CommandEntry>,
    plugins: Vec<&'static str>,
    importers: Vec<(&'static str, ImporterFn)>,
    editor_rows: Vec<(&'static str, EditorRowFn)>,
}

impl PluginRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一个插件名（诊断/编辑器面板列出"装了哪些"）。
    pub fn add_plugin(&mut self, name: &'static str) {
        if !self.plugins.contains(&name) {
            self.plugins.push(name);
        }
    }

    /// 安装一个同进程插件（P7）：先登记名字（同名重复安装 = 编程错误），再调它的 `register`。
    ///
    /// `register` 里用 `add_system` / `add_importer` / `add_command` / `add_editor_row` 注册内容；
    /// 引擎真的调用它们（不做热重载、不做沙箱，见 `docs/ENGINE-PLAN.md` §5.1/§5.3）。
    pub fn install(&mut self, plugin: &mut dyn EnginePlugin) {
        assert!(
            !self.plugins.iter().any(|p| *p == plugin.name()),
            "插件重复安装：{}",
            plugin.name()
        );
        self.add_plugin(plugin.name());
        if true { // install_runs_register
            plugin.register(self);
        }
    }

    /// 注册一个资产导入器（扩展名不带点；大小写不敏感；重复注册 = 编程错误）。
    pub fn add_importer(&mut self, ext: &'static str, func: ImporterFn) {
        assert!(
            !self.importers.iter().any(|(e, _)| e.eq_ignore_ascii_case(ext)),
            "导入器重复注册：{ext}"
        );
        self.importers.push((ext, func));
    }

    /// 按扩展名（大小写不敏感）取导入器。
    pub fn importer_for(&self, ext: &str) -> Option<ImporterFn> {
        self.importers
            .iter()
            .find(|(e, _)| e.eq_ignore_ascii_case(ext))
            .map(|(_, f)| *f)
    }

    /// 已注册的导入器扩展名（`plugin.list` 自描述、报错信息用）。
    pub fn importer_extensions(&self) -> Vec<&'static str> {
        self.importers.iter().map(|(e, _)| *e).collect()
    }

    /// 注册一个编辑器行扩展（名字重复 = 编程错误）。
    pub fn add_editor_row(&mut self, name: &'static str, func: EditorRowFn) {
        assert!(
            !self.editor_rows.iter().any(|(n, _)| *n == name),
            "编辑器行重复注册：{name}"
        );
        self.editor_rows.push((name, func));
    }

    /// 跑一遍所有编辑器行扩展，收集非空行（注册顺序）。
    pub fn editor_rows(&self, ctx: &mut PluginCtx<'_>) -> Vec<String> {
        if true { // editor_rows_hook
            self.editor_rows.iter().filter_map(|(_, f)| f(ctx)).collect()
        } else {
            Vec::new()
        }
    }

    /// 已注册的编辑器行名（自描述用）。
    pub fn editor_row_names(&self) -> Vec<&'static str> {
        self.editor_rows.iter().map(|(n, _)| *n).collect()
    }

    pub fn add_system(&mut self, phase: Phase, name: &'static str, func: SystemFn) {
        // 同名系统重复注册 = 编程错误，当场暴露（否则"跑了两遍"很难查）。
        assert!(
            !self.systems.iter().any(|s| s.name == name),
            "系统名重复注册：{name}"
        );
        self.systems.push(SystemEntry {
            phase,
            name,
            func,
        });
    }

    pub fn add_command(
        &mut self,
        name: &'static str,
        help: &'static str,
        func: CommandFn,
    ) -> &mut Self {
        assert!(
            !self.commands.iter().any(|c| c.name == name),
            "命令名重复注册：{name}"
        );
        self.commands.push(CommandEntry { name, help, func });
        self
    }

    pub fn plugin_names(&self) -> &[&'static str] {
        &self.plugins
    }

    /// 命令名清单（编辑器列表 / AI 接口的 capabilities 都读它）。
    pub fn command_names(&self) -> Vec<&'static str> {
        self.commands.iter().map(|c| c.name).collect()
    }

    /// `name` 与 `help` 的对照（给编辑器提示与 AI 自描述用）。
    pub fn command_help(&self) -> Vec<(&'static str, &'static str)> {
        self.commands.iter().map(|c| (c.name, c.help)).collect()
    }

    /// 按阶段执行本帧所有系统。**同一阶段内按注册顺序**，阶段之间按 `Phase` 的顺序。
    pub fn run_phase(&self, phase: Phase, ctx: &mut PluginCtx<'_>) {
        for s in self.systems.iter().filter(|s| s.phase == phase) {
            (s.func)(ctx);
        }
    }

    /// 一次跑完四个阶段（帧循环的正常用法）。
    pub fn run_frame(&self, ctx: &mut PluginCtx<'_>) {
        for p in Phase::ALL {
            self.run_phase(p, ctx);
        }
    }

    /// 执行一条具名命令。**唯一入口** —— 编辑器按钮与 AI 接口都走这里。
    pub fn run_command(&self, name: &str, args: &[&str], ctx: &mut PluginCtx<'_>) -> Result<String, String> {
        let entry = self
            .commands
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| {
                format!(
                    "没有这条命令：{name}；已注册：{:?}",
                    self.command_names()
                )
            })?;
        // 🔴 **撤销记录放在这一处**，而不是每个命令自己记：
        // 命令表是编辑器与 AI 的**唯一入口**，记在这里就保证两条入口都能撤销，
        // 也不会出现"新加的命令忘了记录"（那类遗漏在编辑器里极难发现 ——
        // 表现为"有些操作能撤销、有些不能"，而没人知道是哪些）。
        //
        // 撤销/重做自身要排除，否则它们会被自己记录 ⇒ 撤销一步之后栈顶是自己。
        let track = name != "scene.undo" && name != "scene.redo" && name != "scene.copy" && name != "plugin.batch";
        let before = if track {
            crate::engine::scene_io::to_toml(ctx.scene).ok()
        } else {
            None
        };
        // 第 74 批（E3 资产管线）：命令前后的工程基准目录对比（project.save 换路径 / project.load / new）
        let base_before = ctx
            .scene
            .project_base_dir()
            .map(std::path::Path::to_path_buf);
        ctx.command_count = self.commands.len();
        let ret = (entry.func)(ctx, args);
        if ret.is_ok() && ctx.scene.project_base_dir() != base_before.as_deref() {
            // 实时资产面板跟着新的工程基准目录重扫（保留每屏数）；旧列表不能继续指着上一个工程。
            if let Some(live) = ctx.asset_browser.as_deref_mut() {
                let per = live.per_page();
                match crate::engine::asset_browser::rescan_for_project_base(
                    ctx.scene.project_base_dir(),
                    per,
                ) {
                    Ok(b) => *live = b,
                    Err(e) => log::warn!("工程基准目录变化后资产重扫失败：{e}"),
                }
            }
        }
        if track {
            if ret.is_ok() {
                if let Some(before) = before {
                    // 只有**真的变了**才记录：否则一次只读取的命令也会压一格，
                    // 用户按两次撤销却什么都没变（"撤销没反应"的典型来源）。
                    let after = crate::engine::scene_io::to_toml(ctx.scene).unwrap_or_default();
                    let was = crate::engine::scene_io::to_toml(ctx.scene).is_ok();
                    if was && after != before {
                        ctx.undo.record(before);
                    }
                }
            }
        }
        let ret = ret?;
        // `plugin.list` 需要看到注册表自身（函数指针拿不到 `self`），
        // 这里用约定标记替换成真正的自描述 —— 编辑器与 AI 读到的就是这份。
        if ret == "SELF" {
            let mut out = format!(
                "plugins={:?} importers={:?} editor_rows={:?}",
                self.plugin_names(),
                self.importer_extensions(),
                self.editor_row_names()
            );
            for (n, h) in self.command_help() {
                out.push_str(&format!("; {n} = {h}"));
            }
            return Ok(out);
        }
        Ok(ret)
    }
}

/// 内置调试插件：证明注册表真的在跑（系统 + 一条命令），也给编辑器一个最小的可用命令。
///
/// ⚠️ 它不是"示例代码"：`RV3D_PLUGIN_CMD=scene.count` 走的就是它，
/// 所以这条链路每一轮回归都在被真实调用。
fn parse_pos_yaw_scale(
    args: &[&str],
    usage: &str,
    allow_scale: bool,
) -> Result<(glam::Vec3, f32, f32), String> {
    let valid_len = matches!(args.len(), 1 | 4 | 5) || (allow_scale && args.len() == 6);
    if !valid_len {
        return Err(format!("用法：{usage}"));
    }
    let mut xyz = [0.0f32; 3];
    if args.len() >= 4 {
        for i in 0..3 {
            let v: f32 = args[i + 1]
                .parse()
                .map_err(|_| format!("第 {} 个坐标不是数字：{}", i + 1, args[i + 1]))?;
            if !v.is_finite() {
                return Err(format!("坐标分量必须有限：{}", args[i + 1]));
            }
            xyz[i] = v;
        }
    }
    let yaw = if let Some(ys) = args.get(4) {
        let v: f32 = ys.parse().map_err(|_| format!("yaw 不是数字：{ys}"))?;
        if !v.is_finite() {
            return Err(format!("yaw 必须有限：{ys}"));
        }
        v
    } else {
        0.0
    };
    let scale = if allow_scale {
        if let Some(ss) = args.get(5) {
            let v: f32 = ss.parse().map_err(|_| format!("scale 不是数字：{ss}"))?;
            if !v.is_finite() || v <= 0.0 {
                return Err(format!("scale 必须为正有限数：{ss}"));
            }
            v
        } else {
            1.0
        }
    } else {
        1.0
    };
    Ok((glam::Vec3::new(xyz[0], xyz[1], xyz[2]), yaw, scale))
}

/// 内置 GLB 导入器（注册在扩展名 `glb` 上；经注册表由 `asset.import` 分派）。
fn import_glb(ctx: &mut PluginCtx<'_>, args: &[&str]) -> Result<String, String> {
    if args.is_empty() {
        return Err("参数不足：需要 GLB 路径".to_string());
    }
    let (pos, yaw, _) =
        parse_pos_yaw_scale(args, "asset.import <路径> [x y z] [yaw]", false)?;
    let info = crate::engine::scene_io::validate_and_inspect_glb_with_base(
        ctx.scene.project_base_dir(),
        args[0],
    )?;
    let id = ctx.scene.spawn(
        None,
        crate::engine::scene::Transform {
            translation: pos,
            rotation: glam::Quat::from_rotation_y(yaw),
            scale: glam::Vec3::ONE,
        },
    );
    ctx.scene.set_mesh(id, Some(info.rel_path.clone())).ok();
    ctx.scene
        .set_tint(id, crate::engine::scene::DEFAULT_PROP_TINT)
        .ok();
    ctx.set_single_selection(Some(id));
    let idx = ctx.scene.index_of(id);
    log::info!(
        "asset.import: {} -> #{idx}（顶点数={} / 索引数={} / 包围盒 min=({:.3},{:.3},{:.3}) max=({:.3},{:.3},{:.3})）",
        info.rel_path,
        info.vertices,
        info.indices,
        info.bounds_min[0],
        info.bounds_min[1],
        info.bounds_min[2],
        info.bounds_max[0],
        info.bounds_max[1],
        info.bounds_max[2],
    );
    Ok(format!(
        "imported #{idx} path={} verts={} indices={} faces={} bbox=({:.3},{:.3},{:.3})..({:.3},{:.3},{:.3}) entities={}",
        info.rel_path,
        info.vertices,
        info.indices,
        info.faces,
        info.bounds_min[0],
        info.bounds_min[1],
        info.bounds_min[2],
        info.bounds_max[0],
        info.bounds_max[1],
        info.bounds_max[2],
        ctx.scene.len()
    ))
}

/// 同进程插件（P7）：与引擎一起编译，启动时 `install` 一次；**不做热重载、不做沙箱**。
///
/// trait 只留 `name` + `register` 两件事 —— 每帧系统 = 在 `register` 里 `add_system`、
/// 编辑器行 = `add_editor_row`、资产导入器 = `add_importer`，这些引擎都真的在调；
/// 不在 trait 上再挂一层没接线的 `update` / `editor_ui`。
pub trait EnginePlugin {
    /// 唯一名字（`plugin.list` 与 `plugins/<name>/plugin.toml` 对得上）。
    fn name(&self) -> &'static str;
    /// 注册系统 / 导入器 / 命令 / 编辑器行；只在启动时调一次。
    fn register(&mut self, reg: &mut PluginRegistry);
}

/// 内置 debug 插件（名字 `debug`）：编辑器与 AIPC 的全部命令 + `debug.tick` 系统 +
/// 内置 glb 导入器 + `debug.sim` 编辑器行。
pub struct DebugPlugin;

impl EnginePlugin for DebugPlugin {
    fn name(&self) -> &'static str {
        "debug"
    }
    fn register(&mut self, reg: &mut PluginRegistry) {
        register_debug_plugin(reg);
    }
}

/// `help [前缀]` 的过滤与格式化（纯函数，第 30 批）：按命令名前缀筛选，输出 `name = help` 行。
pub fn help_rows(entries: Vec<(&'static str, &'static str)>, prefix: &str) -> Vec<String> {
    if true { // help_prefix_gate
        entries
            .into_iter()
            .filter(|(n, _)| n.starts_with(prefix))
            .map(|(n, h)| format!("{n} = {h}"))
            .collect()
    } else {
        entries
            .into_iter()
            .map(|(n, h)| format!("{n} = {h}"))
            .collect()
    }
}

pub fn register_debug_plugin(reg: &mut PluginRegistry) {
    reg.add_plugin("debug");
    // 内置 GLB 导入器（P7b）：`asset.import` 按扩展名分派，插件可用 `add_importer` 扩更多格式。
    reg.add_importer("glb", import_glb);
    // 内置编辑器行（P7c）：检视面板底部的仿真状态行，演示扩展点（也真的有用）。
    reg.add_editor_row("debug.sim", |ctx| {
        Some(format!(
            "sim {} x{:.2}",
            if ctx.sim.paused { "paused" } else { "play" },
            ctx.sim.time_scale
        ))
    });
    // 每帧系统：只在被要求时输出，避免刷屏（`RV3D_PLUGIN_DIAG=1`）。
    reg.add_system(Phase::Update, "debug.tick", |ctx| {
        if crate::syscfg::flag("RV3D_PLUGIN_DIAG") {
            ctx.emit(format!(
                "plugin: tick phase={} t={:.2} dt={:.4} entities={}",
                Phase::Update.name(),
                ctx.time,
                ctx.dt,
                ctx.scene.len()
            ));
        }
    });
    reg.add_command(
        "scene.count",
        "打印场景实体数：scene.count",
        |ctx, _args| Ok(format!("entities={}", ctx.scene.len())),
    );
    reg.add_command(
        "scene.spawn",
        "在原点新建一个实体：scene.spawn",
        |ctx, _args| {
            let id = ctx
                .scene
                .spawn(None, crate::engine::scene::Transform::IDENTITY);
            // **新建的实体接管选中项**：这样 AI/脚本可以"spawn → drag → save"走通一整条
            // 不依赖玩家身体的链路。玩家实体是「玩家体位置的镜像」会被每帧覆盖，
            // 场景自己的实体不会 —— 这是在 P1b/P6 把权威方向翻过来之前的正确用法。
            ctx.set_single_selection(Some(id));
            Ok(format!("spawned entities={} id={id:?}", ctx.scene.len()))
        },
    );
    // ---- P2：三轴 gizmo（射线取点与拖动）----
    //
    // 这两条命令就是编辑器鼠标拖动时走的**同一个函数**（`gizmo.rs` 的纯数学）。
    // `gizmo.pick` 给出沿轴的米制参数，`gizmo.drag` 用两次取点的差写回玩家平移。
    reg.add_command(
        "gizmo.pick",
        "沿轴取点：gizmo.pick <X|Y|Z> <ox> <oy> <oz> <dx> <dy> <dz>",
        |_ctx, args| {
            let axis = args
                .first()
                .and_then(|s| crate::engine::gizmo::Axis::parse(s))
                .ok_or_else(|| "缺轴或轴非法（X/Y/Z）".to_string())?;
            if args.len() < 8 {
                return Err("参数不足：需要 轴 + 射线原点3 + 方向3".to_string());
            }
            let f = |i: usize| -> Result<f32, String> {
                args[i]
                    .parse::<f32>()
                    .map_err(|_| format!("第 {i} 个参数不是数字：{}", args[i]))
            };
            let o = glam::Vec3::new(f(1)?, f(2)?, f(3)?);
            let d = glam::Vec3::new(f(4)?, f(5)?, f(6)?);
            match crate::engine::gizmo::axis_param(o, d, glam::Vec3::ZERO, axis.dir()) {
                Some(t) => Ok(format!("t={t:.6} axis={}", axis.name())),
                None => Err("射线与轴近平行，拒绝取点".to_string()),
            }
        },
    );
    reg.add_command(
        "gizmo.drag",
        "把玩家沿轴拖到新参数：gizmo.drag <X|Y|Z> <t0> <t1>",
        |ctx, args| {
            let axis = args
                .first()
                .and_then(|s| crate::engine::gizmo::Axis::parse(s))
                .ok_or_else(|| "缺轴或轴非法（X/Y/Z）".to_string())?;
            if args.len() < 3 {
                return Err("参数不足：需要 轴 + t0 + t1".to_string());
            }
            let t0: f32 = args[1].parse().map_err(|_| "t0 不是数字".to_string())?;
            let t1: f32 = args[2].parse().map_err(|_| "t1 不是数字".to_string())?;
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            let cur = ctx
                .scene
                .world_matrix(sel)
                .map(|m| m.w_axis.truncate())
                .map_err(|_| "选中实体句柄失效".to_string())?;
            // 构造两条"恰好取点到 t0 / t1"的射线：与轴垂直、交于 axis*t。
            // 这样无鼠标的入口（脚本 / AI / 自检）走的也是**鼠标那条数学路径**，
            // 不是另写一份"直接加增量"的绕过路径。
            let ray_at = |t: f32| {
                (
                    axis.dir() * t + Vec3::new(1.0, 1.0, 0.0),
                    -Vec3::new(1.0, 1.0, 0.0),
                )
            };
            let (o0, d0) = ray_at(t0);
            let start = crate::engine::gizmo::TranslateDrag::begin(axis, cur, o0, d0)
                .ok_or_else(|| "起始射线与轴近平行".to_string())?;
            let (o1, d1) = ray_at(t1);
            let moved_raw = start
                .drag(o1, d1)
                .ok_or_else(|| "结束射线与轴近平行".to_string())?;
            let moved = crate::engine::gizmo::snap_vec3(moved_raw, ctx.scene.snap_grid());
            ctx.scene
                .set_local(sel, crate::engine::scene::Transform::from_translation(moved))
                .map_err(|_| "写回 Transform 失败".to_string())?;
            Ok(format!(
                "drag axis={} delta={:.4} from=({:.3},{:.3},{:.3}) to=({:.3},{:.3},{:.3})",
                start.axis().name(),
                t1 - t0,
                cur.x,
                cur.y,
                cur.z,
                moved.x,
                moved.y,
                moved.z
            ))
        },
    );
    // ---- P3：场景存盘 / 读回（编辑器的"改完能留下"，也是 P5 往返判据的前提）----
    reg.add_command(
        "scene.save",
        "把场景存成 TOML：scene.save <路径>",
        |ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let text = crate::engine::scene_io::to_toml(ctx.scene)
                .map_err(|e| format!("存盘失败：{e}"))?;
            crate::engine::scene_io::write_file_atomic(
                std::path::Path::new(path),
                text.as_bytes(),
            )?;
            Ok(format!("saved entities={} path={path}", ctx.scene.len()))
        },
    );
    reg.add_command(
        "scene.load",
        "从 TOML 读回场景并统计：scene.load <路径>（只读校验，不改当前场景）",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let text = std::fs::read_to_string(path).map_err(|e| format!("读文件失败：{e}"))?;
            let (scene, _map) =
                crate::engine::scene_io::from_toml(&text).map_err(|e| format!("读回失败：{e}"))?;
            Ok(format!("loaded entities={}", scene.len()))
        },
    );
    // ---- P3c：鼠标取点（编辑器点选与 AI 接口共用）----
    reg.add_command(
        "pick.at",
        "按屏幕坐标点选：pick.at <ndc_x> <ndc_y>（-1..1，屏幕中心 0,0）",
        |ctx, args| {
            let view = ctx.view.ok_or_else(|| "当前没有相机视角".to_string())?;
            if args.len() < 2 {
                return Err("参数不足：需要 ndc_x ndc_y".to_string());
            }
            let x: f32 = args[0].parse().map_err(|_| "ndc_x 不是数字".to_string())?;
            let y: f32 = args[1].parse().map_err(|_| "ndc_y 不是数字".to_string())?;
            match view.pick(ctx.scene, x, y, PICK_RADIUS) {
                Some((id, t)) => {
                    ctx.set_single_selection(Some(id));
                    Ok(format!(
                        "picked #{} t={t:.3}",
                        ctx.scene.index_of(id)
                    ))
                }
                None => Ok("picked none".to_string()),
            }
        },
    );
    // ---- P3d：鼠标式拖拽（与编辑器左键拖动同一条实现）----
    reg.add_command(
        "gizmo.mouse_drag",
        "模拟鼠标拖动把手：gizmo.mouse_drag <ndc0x> <ndc0y> <ndc1x> <ndc1y>",
        |ctx, args| {
            let view = ctx.view.ok_or_else(|| "当前没有相机视角".to_string())?;
            if args.len() < 4 {
                return Err("参数不足：需要 4 个 NDC 分量".to_string());
            }
            let f = |i: usize| -> Result<f32, String> {
                args[i].parse::<f32>().map_err(|_| format!("第 {i} 个参数不是数字"))
            };
            let (x0, y0, x1, y1) = (f(0)?, f(1)?, f(2)?, f(3)?);
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            let targets = ctx.selected_ids();
            ensure_editable_targets(ctx.scene, &targets)?;
            let local = ctx
                .scene
                .local(sel)
                .map_err(|_| "选中实体句柄失效".to_string())?;
            let cur = ctx
                .scene
                .world_matrix(sel)
                .map(|m| m.w_axis.truncate())
                .unwrap_or(local.translation);
            let parent_world = match ctx.scene.parent(sel) {
                Ok(Some(p)) => ctx.scene.world_matrix(p).unwrap_or(glam::Mat4::IDENTITY),
                _ => glam::Mat4::IDENTITY,
            };
            match crate::engine::gizmo::mouse_drag_translate(&view, cur, (x0, y0), (x1, y1)) {
                Some((axis, moved)) => {
                    let local_raw = parent_world.inverse().transform_point3(moved);
                    let local_pos = crate::engine::gizmo::snap_vec3(local_raw, ctx.scene.snap_grid());
                    let snapped_world = parent_world.transform_point3(local_pos);
                    ctx.scene
                        .set_local(
                            sel,
                            crate::engine::scene::Transform {
                                translation: local_pos,
                                ..local
                            },
                        )
                        .map_err(|_| "写回失败".to_string())?;
                    // 第 32 批：多选同量平移（与编辑器拖动共用 top_level_drag_targets；
                    // 其余顶层选中项按主项**吸附后**的世界位移平移，不各自吸附 ⇒ 相对位置保持）。
                    let delta = snapped_world - cur;
                    let extras: Vec<_> =
                        crate::engine::editor::top_level_drag_targets(ctx.scene, sel, &targets);
                    for &other in &extras {
                        let ol = ctx
                            .scene
                            .local(other)
                            .map_err(|_| "选中实体句柄失效".to_string())?;
                        let ow = ctx
                            .scene
                            .world_matrix(other)
                            .map(|m| m.w_axis.truncate())
                            .unwrap_or(ol.translation);
                        let opw = match ctx.scene.parent(other) {
                            Ok(Some(p)) => ctx.scene.world_matrix(p).unwrap_or(glam::Mat4::IDENTITY),
                            _ => glam::Mat4::IDENTITY,
                        };
                        let nl = opw.inverse().transform_point3(ow + delta);
                        ctx.scene
                            .set_local(
                                other,
                                crate::engine::scene::Transform {
                                    translation: nl,
                                    ..ol
                                },
                            )
                            .map_err(|_| "写回失败".to_string())?;
                    }
                    Ok(format!(
                        "dragged axis={} from=({:.2},{:.2},{:.2}) to=({:.2},{:.2},{:.2}) moved={}",
                        axis.name(), cur.x, cur.y, cur.z, snapped_world.x, snapped_world.y, snapped_world.z, 1 + extras.len()
                    ))
                }
                None => Ok("dragged none（光标没落在把手上）".to_string()),
            }
        },
    );
    // ---- P4：骨骼探针（导入骨骼的第一个可用入口）----
    reg.add_command(
        "asset.skin_probe",
        "读 GLB 并报告骨骼与骨骼变换：asset.skin_probe <路径>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let bytes = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
            match crate::engine::skin::parse_glb_skin(&bytes) {
                Ok(None) => Ok(format!("{path}: 没有骨骼（skins 为空）")),
                Ok(Some((skin, positions))) => {
                    let err = crate::engine::skin::bind_pose_error(&skin, &positions);
                    Ok(format!(
                        "{path}: joints={} vertices={} bind_err={err:.6}",
                        skin.joint_count(),
                        skin.vertex_count()
                    ))
                }
                Err(e) => Err(format!("{path}: {e}")),
            }
        },
    );
    // ---- 图集打包（2026-11-26：贴图上屏第 2 步，写侧）----
    //
    // 把 `assets/props/*.glb` 里各自的内嵌贴图打进**一张图集 PNG**（渲染器 binding 12 读的就是它）。
    // 格号由 `cell_for_name`（名字哈希）决定 —— 打包与游戏加载是两条不同的代码路径，
    // 只有"只依赖名字"的规则才能保证两边算出同样的格。
    //
    // 这一条让打包代码成为**生产路径**（而不是只在测试里活着），同时给 AI 一个可调用的入口。
    reg.add_command(
        "asset.atlas_pack",
        "把 props 目录下的内嵌贴图打进图集 PNG：asset.atlas_pack <格数> <输出png> [目录]",
        |_ctx, args| {
            let cells: u32 = args
                .first()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| "缺格数（如 8 表示 8x8=64 格）".to_string())?;
            // 与加载侧共用同一个网格口径（tex_atlas::PROP_ATLAS_GRID）
            if cells != crate::engine::tex_atlas::PROP_ATLAS_GRID.cols {
                log::warn!(
                    "atlas_pack: 传入 {cells}x{cells} 与 PROP_ATLAS_GRID {}x{} 不一致 —— \
                     加载侧按后者算格号，两边不一致会导致贴图错位",
                    crate::engine::tex_atlas::PROP_ATLAS_GRID.cols,
                    crate::engine::tex_atlas::PROP_ATLAS_GRID.rows
                );
            }
            let out = args
                .get(1)
                .copied()
                .unwrap_or(crate::engine::tex_atlas::GENERATED_ATLAS_PATH)
                .to_string();
            // 🔴 绝不写作者维护的那张（覆盖过一次：4096² 手作图集 → 纯白板，编译器不会报错）
            if crate::engine::tex_atlas::is_authored_atlas_path(&out) {
                return Err(format!(
                    "拒绝写 {out}：那是作者手工维护的图集（现有道具的 UV 全靠它）。\
                     请写 {} 或别的路径。",
                    crate::engine::tex_atlas::GENERATED_ATLAS_PATH
                ));
            }
            let dir = args.get(2).copied().unwrap_or("assets/props").to_string();
            let grid = crate::engine::tex_atlas::AtlasGrid::new(cells, cells);
            // 🔴 尺寸取**作者图集的尺寸**：作者 UV 是相对它的，同尺寸才能逐像素不变
            // ⇒ 差异只可能来自本次写进去的格子（否则会被"整体缩放"污染）。
            let authored = "assets/textures/prop_atlas.png";
            let base = image::open(authored).ok().map(|im| {
                let im = im.to_rgba8();
                (im.width(), im.height())
            });
            let (side_w, side_h) = match base {
                Some((w, h)) => (w, h),
                None => {
                    let s = (cells * 128).clamp(256, 4096);
                    (s, s)
                }
            };
            let mut glbs: Vec<(String, Vec<u8>)> = Vec::new();
            let rd = std::fs::read_dir(&dir).map_err(|e| format!("读目录 {dir} 失败：{e}"))?;
            for ent in rd.flatten() {
                let path = ent.path();
                if path.extension().and_then(|e| e.to_str()) != Some("glb") {
                    continue;
                }
                // 🔴 用 **stem**（不带 .glb）：加载侧的道具名就是 stem，
                // 两边必须同一口径，否则同一个模型落在不同的格（贴图错位）。
                let name = path
                    .file_stem()
                    .and_then(|n| n.to_str())
                    .unwrap_or("?")
                    .to_string();
                if let Ok(bytes) = std::fs::read(&path) {
                    glbs.push((name, bytes));
                }
            }
            if glbs.is_empty() {
                return Err(format!("{dir} 里没有 .glb"));
            }
            glbs.sort_by(|a, b| a.0.cmp(&b.0)); // 只为输出稳定，格号与顺序无关
            let inputs: Vec<crate::engine::tex_atlas::AtlasInput<'_>> = glbs
                .iter()
                .map(|(n, b)| crate::engine::tex_atlas::AtlasInput { name: n, bytes: b })
                .collect();
            // 以**现有输出图**为底（重复运行不会把上次的结果覆盖掉）；没有就从白板开始
            let (mut atlas, rep) =
                crate::engine::tex_atlas::pack_props_into_atlas(&inputs, grid, side_w, side_h);
            // 🔴 以**作者图集**为底：只覆盖本次写到的格子，其余像素原样保留。
            // 不这么做的话生成图集是白底 —— 其它没有内嵌贴图的道具会全部丢贴图
            // （实测只写白底时 off vs on 差 15%，而差异主要在树/楼上，不是木箱）。
            if base.is_some() {
                if let Ok(im) = image::open(authored) {
                    let im = im.to_rgba8();
                    if (im.width(), im.height()) == (atlas.width, atlas.height) {
                        for (i, px) in im.pixels().enumerate() {
                            let off = i * 4;
                            if atlas.data[off..off + 4] == [255, 255, 255, 255] {
                                atlas.data[off..off + 4].copy_from_slice(&px.0);
                            }
                        }
                        log::info!("atlas_pack: 以作者图集 {}x{} 为底", atlas.width, atlas.height);
                    }
                }
            }
            // 写 PNG
            let img: image::RgbaImage =
                image::ImageBuffer::from_raw(atlas.width, atlas.height, atlas.data.clone())
                    .ok_or_else(|| "图集缓冲尺寸不符".to_string())?;
            img.save(&out).map_err(|e| format!("写 {out} 失败：{e}"))?;
            Ok(format!(
                "atlas {side_w}x{side_h} cells={}x{} packed={} skipped={} collisions={} → {out}",
                grid.cols,
                grid.rows,
                rep.packed.len(),
                rep.skipped.len(),
                rep.collisions.len()
            ))
        },
    );

    // ---- 贴图探针（2026-11-25：GLB 内嵌贴图导入的读侧）----
    //
    // 与 `asset.skin_probe` / `asset.anim_probe` 同族：让 AI 能**读到**这个模型有没有贴图、
    // 多大、像素校验和是多少。有这一条，贴图解析才不是死代码 ——
    // 而且它给出的 checksum 可以和外部工具算的值直接比对。
    reg.add_command(
        "asset.texture_probe",
        "读 GLB 并报告内嵌贴图：asset.texture_probe <路径>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let bytes = std::fs::read(path).map_err(|e| format!("读文件失败：{e}"))?;
            let texs = crate::engine::asset_texture::parse_glb_textures(&bytes)
                .map_err(|e| format!("{path}: {e}"))?;
            if texs.is_empty() {
                return Ok(format!("{path}: 没有内嵌贴图（images 为空）"));
            }
            // 逐张报名字/尺寸/像素校验和 + 左上角像素（解码对不对，看这一个数最快）
            let mut parts = Vec::with_capacity(texs.len());
            for t in &texs {
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for b in &t.rgba8 {
                    h ^= *b as u64;
                    h = h.wrapping_mul(0x0000_0100_0000_01b3);
                }
                let px = t
                    .pixel(0, 0)
                    .map(|p| format!("({},{},{},{})", p[0], p[1], p[2], p[3]))
                    .unwrap_or_else(|| "<空>".to_string());
                parts.push(format!("{}={}x{} px0={px} px_hash={h:016x}", t.name, t.width, t.height));
            }
            // 材质 → 贴图下标：报告里要有这一层，否则"有贴图"和"贴图被用上"分不清
            let mats = {
                let (json, _) = crate::engine::assets::glb_chunks(&bytes)
                    .map_err(|e| format!("{path}: {e}"))?;
                (0..8)
                    .map_while(|m| {
                        crate::engine::asset_texture::base_color_texture_of(json, m)
                            .map(|t| (m, t))
                    })
                    .collect::<Vec<_>>()
            };
            let mat_txt = if mats.is_empty() {
                "materials=无引用".to_string()
            } else {
                format!(
                    "materials={}",
                    mats.iter()
                        .map(|(m, t)| format!("#{m}→tex{t}"))
                        .collect::<Vec<_>>()
                        .join(",")
                )
            };
            Ok(format!(
                "{path}: textures={} {} | {mat_txt}",
                texs.len(),
                parts.join("; ")
            ))
        },
    );

    // ---- P4b：动画探针 ----
    reg.add_command(
        "asset.anim_probe",
        "读 GLB 并报告骨骼动画通道与采样：asset.anim_probe <路径>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let bytes = std::fs::read(&path[..]).map_err(|e| format!("读文件失败：{e}"))?;
            let channels = crate::engine::anim::parse_glb_animations(&bytes)?;
            if channels.is_empty() {
                return Ok(format!("{path}: 没有动画"));
            }
            let dur = channels
                .iter()
                .map(|c| c.duration())
                .fold(0.0f32, f32::max);
            let mid: Vec<String> = channels
                .iter()
                .take(3)
                .map(|c| {
                    let v = c.sample(dur * 0.5);
                    format!(
                        "node{}:{}[{}] mid=({:.3},{:.3},{:.3},{:.3})",
                        c.node,
                        c.path,
                        c.interp.name(),
                        v.x,
                        v.y,
                        v.z,
                        v.w
                    )
                })
                .collect();
            Ok(format!(
                "{path}: channels={} duration={dur:.3} {}",
                channels.len(),
                mid.join(" ")
            ))
        },
    );
    // ---- P4c：姿势探针（动画 → 关节世界矩阵 → 骨骼变换顶点，整条 CPU 链）----
    reg.add_command(
        "asset.pose_probe",
        "按时间采样姿势并报告顶点位移：asset.pose_probe <路径> <t>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let t: f32 = args
                .get(1)
                .ok_or_else(|| "缺时间参数 t".to_string())?
                .parse()
                .map_err(|_| "t 不是数字".to_string())?;
            let bytes = std::fs::read(&path[..]).map_err(|e| format!("读文件失败：{e}"))?;
            // 重复解析一次 JSON（探针命令，性能不必在意；不值得为它改解析器签名）
            let (json, _bin) = crate::engine::skin::split_glb(&bytes)?;
            let Some((skin, positions)) = crate::engine::skin::parse_glb_skin(&bytes)? else {
                return Ok(format!("{path}: 没有骨骼"));
            };
            let channels = crate::engine::anim::parse_glb_animations(&bytes)?;
            if channels.is_empty() {
                return Ok(format!("{path}: 有骨骼但没有动画"));
            }
            let joints: Vec<usize> = json
                .get("skins")
                .and_then(|s| s.as_arr())
                .and_then(|s| s.first())
                .and_then(|s| s.get("joints"))
                .and_then(|j| j.as_arr())
                .map(|a| {
                    a.iter()
                        .map(|v| v.as_f64().unwrap_or(0.0) as usize)
                        .collect()
                })
                .unwrap_or_default();
            let worlds = crate::engine::anim::sample_pose_worlds(&json, 0, &channels, t);
            let posed = crate::engine::anim::posed_positions(&skin, &joints, &positions, &worlds);
            let mut worst = 0.0f32;
            let mut worst_i = 0;
            for (i, (a, b)) in positions.iter().zip(&posed).enumerate() {
                let d = (*b - *a).length();
                if d > worst {
                    worst = d;
                    worst_i = i;
                }
            }
            Ok(format!(
                "{path}: joints={} channels={} t={t:.2} max_disp={worst:.4} at v{worst_i}",
                joints.len(),
                channels.len()
            ))
        },
    );
    /// 拒绝改只读实体（镜像实体每帧会被玩法层重写）。
    ///
    /// 错误文案要**说清是哪一类实体**：只说"不能改"会让人以为是 bug。
    fn reject_readonly(
        scene: &crate::engine::scene::Scene,
        id: crate::engine::scene::EntityId,
    ) -> Result<(), String> {
        if scene.is_readonly(id) {
            return Err(format!(
                "#{} 是只读镜像实体（每帧由玩法层重写），不能在编辑器里改",
                scene.index_of(id)
            ));
        }
        Ok(())
    }

    fn resolve_entity_arg(
        scene: &crate::engine::scene::Scene,
        raw: &str,
    ) -> Result<crate::engine::scene::EntityId, String> {
        let s = raw.trim().trim_start_matches('#');
        let idx: usize = s
            .parse()
            .map_err(|_| format!("实体 id 不是整数：{raw}"))?;
        scene
            .entity_at_index(idx)
            .ok_or_else(|| format!("实体 #{idx} 不存在或已失效"))
    }

    fn parse_tint_rgb(args: &[&str]) -> Result<[f32; 3], String> {
        if args.len() < 3 {
            return Err("参数不足：需要 r g b".to_string());
        }
        let mut rgb = [0.0f32; 3];
        for i in 0..3 {
            let v: f32 = args[i]
                .parse()
                .map_err(|_| format!("第 {i} 个参数不是数字：{}", args[i]))?;
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                return Err(format!("颜色分量必须在 0..=1 内：{}", args[i]));
            }
            rgb[i] = v;
        }
        Ok(rgb)
    }

    fn ensure_editable_targets(
        scene: &crate::engine::scene::Scene,
        ids: &[crate::engine::scene::EntityId],
    ) -> Result<(), String> {
        if ids.is_empty() {
            return Err("没有选中实体".to_string());
        }
        for &id in ids {
            reject_readonly(scene, id)?;
        }
        Ok(())
    }

    // 第 48 批（E3 工具化：编辑器能做的都走同一张命令表）：场景树步进选中（与 ↑/↓ 同一实现）。
    reg.add_command(
        "scene.select_step",
        "按当前过滤的可见行步进选中：scene.select_step <+1|-1>",
        |ctx, args| {
            let delta: isize = match args.first().map(|s| s.trim()) {
                Some("+1") | Some("1") | Some("next") => 1,
                Some("-1") | Some("prev") => -1,
                Some(other) => return Err(format!("步进只能是 +1 / -1：{other}")),
                None => return Err("缺步进：scene.select_step <+1|-1>".to_string()),
            };
            let rows = crate::engine::editor::tree_rows(ctx.scene, ctx.tree_filter);
            let Some(id) =
                crate::engine::editor::step_tree_selection(&rows, ctx.selection, delta)
            else {
                return Err("场景树为空（无可选实体）".to_string());
            };
            ctx.selection = Some(id);
            ctx.selections = vec![id];
            Ok(format!("selected #{} (step {:+})", ctx.scene.index_of(id), delta))
        },
    );
    reg.add_command(
        "scene.select_many",
        "设置多选集（none/clear/-1 = 清空选中）：scene.select_many <id,id,...|none>",
        |ctx, args| {
            // 第 68 批（E3 场景树操作）：编辑器点空白会清空选中，AIPC 原先没有清空入口。
            if args.iter().any(|a| {
                matches!(
                    a.trim().to_ascii_lowercase().as_str(),
                    "none" | "clear" | "-1"
                )
            }) {
                ctx.set_single_selection(None);
                return Ok("selection cleared".to_string());
            }
            if args.is_empty() {
                return Err("参数不足：需要实体 id 列表".to_string());
            }
            let mut ids = Vec::new();
            for chunk in args {
                for tok in chunk.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    let id = resolve_entity_arg(ctx.scene, tok)?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
            }
            if ids.is_empty() {
                return Err("参数不足：没有解析出有效实体 id".to_string());
            }
            ctx.set_multi_selection(ids);
            let names: Vec<String> = ctx
                .selected_ids()
                .iter()
                .map(|id| format!("#{}", ctx.scene.index_of(*id)))
                .collect();
            Ok(format!("selected {}: {}", names.len(), names.join(",")))
        },
    );
    reg.add_command(
        "scene.set_parent",
        "设置上下层级关系：scene.set_parent <child_id> <parent_id|-1>",
        |ctx, args| {
            if args.len() < 2 {
                return Err("参数不足：需要 child_id 与 parent_id|-1".to_string());
            }
            let child = resolve_entity_arg(ctx.scene, args[0])?;
            reject_readonly(ctx.scene, child)?;
            let parent_raw = args[1].trim();
            let parent = if parent_raw == "-1" || parent_raw == "-" || parent_raw.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(resolve_entity_arg(ctx.scene, parent_raw)?)
            };
            ctx.scene.set_parent(child, parent).map_err(|e| match e {
                crate::engine::scene::SceneError::WouldCycle => {
                    "成环拒绝：不能把实体挂到自己或后代下".to_string()
                }
                crate::engine::scene::SceneError::NoSuchEntity(_) => "实体句柄失效".to_string(),
            })?;
            let child_idx = ctx.scene.index_of(child);
            Ok(match parent {
                Some(p) => format!("parent #{child_idx} = #{}", ctx.scene.index_of(p)),
                None => format!("parent #{child_idx} = -"),
            })
        },
    );

    // ---- P3f：检视面板的写入口（面板与 AI 接口共用）----
    //
    // 检视面板显示的就是 `editor::inspector_lines` 的四个字段；这里提供**同一个**写入口，
    // 保证"面板上改的"与"AI 改的"落到同一处、走同一条校验。
    reg.add_command(
        "scene.set",
        "设置选中实体的平移：scene.set <x> <y> <z>",
        |ctx, args| {
            if args.len() < 3 {
                return Err("参数不足：需要 x y z".to_string());
            }
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            reject_readonly(ctx.scene, sel)?;
            let mut v = [0.0f32; 3];
            for i in 0..3 {
                v[i] = args[i]
                    .parse()
                    .map_err(|_| format!("第 {i} 个参数不是数字：{}", args[i]))?;
            }
            let local = ctx
                .scene
                .local(sel)
                .map_err(|_| "选中实体句柄失效".to_string())?;
            ctx.scene
                .set_local(
                    sel,
                    crate::engine::scene::Transform {
                        translation: glam::Vec3::new(v[0], v[1], v[2]),
                        ..local
                    },
                )
                .map_err(|_| "写回失败".to_string())?;
            Ok(format!(
                "set #{} pos=({:.3},{:.3},{:.3})",
                ctx.scene.index_of(sel),
                v[0],
                v[1],
                v[2]
            ))
        },
    );
    reg.add_command(
        "scene.nudge",
        "微调或批量位移选中实体：scene.nudge <dx> <dy> <dz> 或 scene.nudge <X|Y|Z> <增量>",
        |ctx, args| {
            let delta_vec = if args.len() >= 3 {
                let mut d = [0.0f32; 3];
                for i in 0..3 {
                    let v: f32 = args[i]
                        .parse()
                        .map_err(|_| format!("第 {i} 个位移参数不是数字：{}", args[i]))?;
                    if !v.is_finite() {
                        return Err(format!("位移分量必须有限：{}", args[i]));
                    }
                    d[i] = v;
                }
                glam::Vec3::new(d[0], d[1], d[2])
            } else {
                let axis = args
                    .first()
                    .and_then(|s| crate::engine::gizmo::Axis::parse(s))
                    .ok_or_else(|| "缺轴或位移参数（<X|Y|Z> <增量> 或 <dx> <dy> <dz>）".to_string())?;
                let d: f32 = args
                    .get(1)
                    .ok_or_else(|| "缺增量".to_string())?
                    .parse()
                    .map_err(|_| "增量不是数字".to_string())?;
                if !d.is_finite() {
                    return Err("增量必须有限".to_string());
                }
                axis.dir() * d
            };
            let targets = ctx.selected_ids();
            ensure_editable_targets(ctx.scene, &targets)?;
            let mut last = glam::Vec3::ZERO;
            for &id in &targets {
                let mut local = ctx
                    .scene
                    .local(id)
                    .map_err(|_| "选中实体句柄失效".to_string())?;
                let snapped = crate::engine::gizmo::snap_vec3(local.translation + delta_vec, ctx.scene.snap_grid()); // snap_nudge_gate
                local.translation = snapped;
                last = local.translation;
                ctx.scene
                    .set_local(id, local)
                    .map_err(|_| "写回失败".to_string())?;
            }
            if targets.len() == 1 {
                Ok(format!(
                    "nudge ({:.3},{:.3},{:.3}) → ({:.3},{:.3},{:.3})",
                    delta_vec.x, delta_vec.y, delta_vec.z, last.x, last.y, last.z
                ))
            } else {
                Ok(format!(
                    "nudge {} entities by ({:.3},{:.3},{:.3})",
                    targets.len(),
                    delta_vec.x,
                    delta_vec.y,
                    delta_vec.z
                ))
            }
        },
    );
    // 读回并**替换当前场景**（`scene.load` 仍然只做校验，两者界限分开）：
    // 编辑器里"打开一个场景"= 换掉整个世界；而"看看这个文件坏没坏"不该动现场。
    reg.add_command(
        "scene.load_into",
        "读回 TOML 并替换当前场景：scene.load_into <路径>",
        |ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let text =
                std::fs::read_to_string(&path[..]).map_err(|e| format!("读文件失败：{e}"))?;
            let n = crate::engine::scene_io::apply_to(ctx.scene, &text)
                .map_err(|e| format!("读回失败：{e}"))?;
            // 选中项可能指向被清掉的实体：清空而不是留一个悬空句柄
            ctx.set_single_selection(None);
            Ok(format!("loaded_into entities={n}"))
        },
    );
    // ---- P3h：资产列表（命令面，与面板同一份数据）----
    //
    // 列表本体在 `App` 里（要读盘、要懒扫描），命令只操作**一份共享的列表
    // 这里用"按路径重扫 + 分屏 + 选中"的极简形态：命令面能验证排序/分屏/选中，
    // 面板显示的就是同一份 `panel_lines()`。
    reg.add_command(
        "asset.browse",
        "列资产（分屏，可按路径子串过滤；编辑器面板有实时列表时按面板列表）：asset.browse <屏号> [每屏数] [过滤子串]",
        |ctx, args| {
            let page: usize = args
                .first()
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
            let per: usize = args
                .get(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(8);
            let raw_filter = args.get(2).map(|s| s.trim()).unwrap_or("");
            // 第 65 批（E3 资产管线）：与编辑器面板同一份工程基准目录（自定义工程不再扫进程相对路径）。
            // 第 70 批：编辑器面板挂着实时列表时以面板列表为准（与 asset.step 同一原则），
            // 另行扫盘会让 AI 看到的和用户看到的不一致；无实时列表时仍按磁盘扫描。
            let mut b = match ctx.asset_browser.as_deref() {
                Some(live) => {
                    let paths: Vec<String> = (0..live.len())
                        .filter_map(|i| live.entry_at(i).map(|e| e.path.clone()))
                        .collect();
                    crate::engine::asset_browser::AssetBrowser::from_paths(paths, per)
                }
                None => {
                    let dir = crate::engine::asset_source::project_dir_or_default(
                        ctx.scene.project_base_dir(),
                        "assets/props",
                    );
                    crate::engine::asset_browser::AssetBrowser::scan(&dir, per)?
                }
            }
            .filtered(raw_filter);
            for _ in 0..page {
                b.next_page();
            }
            let mut out = b.panel_lines().join(" | ");
            if let Some(sel) = b.selected() {
                out.push_str(&format!(" ; selected={}", sel.path));
            }
            // 第 71 批：实时面板正带过滤时把子串报出来（AI 才知道这份列表是子集）。
            if let Some(f) = ctx.asset_browser.as_deref().and_then(|b| b.filter()) {
                out.push_str(&format!(" ; panel_filter={f}"));
            }
            if !raw_filter.is_empty() {
                out.push_str(&format!(" ; filter={raw_filter}"));
            }
            Ok(out)
        },
    );
    reg.add_command(
        "asset.count",
        "报告资产数量（可选路径子串过滤；编辑器面板有实时列表时按面板列表）：asset.count [过滤子串]",
        |ctx, args| {
            let filter = args.first().map(|s| s.trim()).unwrap_or("");
            // 第 70 批：实时面板列表优先（同 asset.browse）；无面板仍走磁盘扫描。
            let b = match ctx.asset_browser.as_deref() {
                Some(live) => live.filtered(filter),
                None => {
                    let dir = crate::engine::asset_source::project_dir_or_default(
                        ctx.scene.project_base_dir(),
                        "assets/props",
                    );
                    crate::engine::asset_browser::AssetBrowser::scan(&dir, 8)?
                        .filtered(filter)
                }
            };
            // 第 71 批：回执同样报出面板当前过滤子串（`panel_filter=`），与 `asset.browse` 一致。
            let mut suffix = String::new();
            if let Some(f) = ctx.asset_browser.as_deref().and_then(|b| b.filter()) {
                suffix.push_str(&format!(" panel_filter={f}"));
            }
            if !filter.is_empty() {
                suffix.push_str(&format!(" filter={filter}"));
            }
            Ok(format!(
                "assets={} pages={} empty={}{suffix}",
                b.len(),
                b.page_count(),
                b.is_empty()
            ))
        },
    );
    // 翻屏/选中的**行为**要给一条能被脚本驱动的入口：`asset.step <前后翻屏 -1/1> <选中位移>`
    // —— 三个方法（prev_page / move_selection / page）都在这条路径上被真实调用。
    reg.add_command(
        "asset.step",
        "翻屏并移动选中（编辑态驱动面板实时列表；无面板按磁盘扫描）：asset.step <翻屏次数 ±> <选中位移 ±> [过滤子串]",
        |ctx, args| {
            let turn: isize = args.first().and_then(|s| s.parse().ok()).unwrap_or(0);
            let shift: isize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            let filter = args.get(2).map(|s| s.trim()).unwrap_or("");
            // 第 51 批（E3）：编辑器面板有实时列表时**直接驱动它**（AI 与用户看同一份状态，
            // 与 `scene.select_step` 同一做法）；无面板（无头 / 单测）仍按磁盘扫描，保持旧行为。
            let had_live = ctx.asset_browser.is_some();
            let mut scanned;
            let b = match ctx.asset_browser.as_deref_mut() {
                Some(live) => {
                    if live.has_filter() {
                        // 第 57 批：`filtered()` 是有损的（未命中项已丢）⇒ 换过滤 / 清过滤时
                        // 按编辑器面板同一路径重扫，否则 AIPC 过滤一次后实时列表永久变窄。
                        let dir = crate::engine::asset_source::project_dir_or_default(
                            ctx.scene.project_base_dir(),
                            "assets/props",
                        );
                        let fresh =
                            crate::engine::asset_browser::AssetBrowser::scan(&dir, live.per_page())
                                .map_err(|e| format!("资产目录重扫失败（{dir}）：{e}"))?;
                        *live = fresh.filtered(filter);
                    } else if !filter.is_empty() {
                        *live = live.filtered(filter);
                    }
                    live
                }
                None => {
                    let dir = crate::engine::asset_source::project_dir_or_default(
                        ctx.scene.project_base_dir(),
                        "assets/props",
                    );
                    scanned = crate::engine::asset_browser::AssetBrowser::scan(&dir, 8)?
                        .filtered(filter);
                    &mut scanned
                }
            };
            for _ in 0..turn.abs() {
                if turn > 0 {
                    b.next_page();
                } else {
                    b.prev_page();
                }
            }
            b.move_selection(shift);
            let mut out = format!(
                "page={} selected={} path={:?}",
                b.page(),
                b.selected_index(),
                b.selected().map(|e| e.path.as_str())
            );
            // 第 75 批（E3 资产管线）：回执报出执行后的过滤子串——实时面板用 `panel_filter=`，
            // 无面板的扫盘回退用 `filter=`（否则过滤/清过滤这事在回执里看不见）。
            if let Some(f) = b.filter() {
                if had_live {
                    out.push_str(&format!(" ; panel_filter={f}"));
                } else {
                    out.push_str(&format!(" ; filter={f}"));
                }
            }
            Ok(out)
        },
    );
    // ---- P3i：把资产实例化进场景（导入模型的数据层）----
    //
    // 这一步做的是"场景里记住用的是哪个模型 + 尺寸与资产一致"。
    // 已接线：带 mesh 的实体由 `app_render.rs::scene_prop_placements` 转 `PropPlacement` 走 GLB
    // 道具管线（继承上层世界变换与图集槽位）；`SceneView` 有意跳过它们，避免真模上再叠方块代理。
    reg.add_command(
        "scene.instantiate",
        "按资产路径实例化：scene.instantiate <assets/props/x.glb>",
        |ctx, args| {
            let raw = args.first().ok_or_else(|| "缺资产路径".to_string())?;
            // 第 77 批（E3 资产管线）：按工程基准目录解析并规范化——自定义工程的资产在
            // `<base>/assets/...`（面板扫描给的是绝对路径），旧实现直接 global().read(raw)
            // 在 cwd 找不到、还把绝对路径原样写进场景，存档/导出会夹带机器路径。
            let (path, bytes) = crate::engine::scene_io::resolve_project_asset_bytes(ctx.scene.project_base_dir(), raw)?;
            let mesh = crate::engine::assets::parse_glb(&bytes)?;
            // 包围盒：由真实顶点算，实例尺寸必须与资产一致（这是本步的验收口径）
            let (lo, hi) = crate::engine::assets::mesh_bounds(&mesh)
                .ok_or_else(|| format!("{path}: 没有顶点"))?;
            let (lo, hi) = (
                glam::Vec3::new(lo[0], lo[1], lo[2]),
                glam::Vec3::new(hi[0], hi[1], hi[2]),
            );
            let half = ((hi - lo) * 0.5).max(glam::Vec3::splat(0.01));
            let center = (hi + lo) * 0.5;
            let id = ctx.scene.spawn(
                None,
                crate::engine::scene::Transform::from_translation(glam::Vec3::new(
                    center.x, lo.y.max(0.0), center.z,
                )),
            );
            ctx.scene.set_mesh(id, Some(path.clone())).ok();
            ctx.scene
                .set_tint(id, crate::engine::scene::DEFAULT_PROP_TINT)
                .ok();
            ctx.set_single_selection(Some(id));
            Ok(format!(
                "instantiated #{} mesh={path} verts={} half=({:.3},{:.3},{:.3})",
                ctx.scene.index_of(id),
                mesh.verts.len(),
                half.x,
                half.y,
                half.z
            ))
        },
    );
    // ---- P4e 前置：GPU 侧骨骼变换的**输入清单**探针 ----
    //
    // 它报告"如果现在上 GPU，缓冲里会有什么"：关节矩阵个数 × 16 个 f32、
    // 以及用**着色器算法**（不归一化）算出来的一个顶点位置。
    // GPU 接线之后，这条命令就是"CPU 与 GPU 应该一致"的对照真值。
    reg.add_command(
        "asset.skin_gpu_info",
        "报告 GPU 侧骨骼变换输入：asset.skin_gpu_info <路径> <t>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let t: f32 = args
                .get(1)
                .ok_or_else(|| "缺时间参数 t".to_string())?
                .parse()
                .map_err(|_| "t 不是数字".to_string())?;
            let bytes = std::fs::read(&path[..]).map_err(|e| format!("读文件失败：{e}"))?;
            let (json, _bin) = crate::engine::skin::split_glb(&bytes)?;
            let Some((skin, positions)) = crate::engine::skin::parse_glb_skin(&bytes)? else {
                return Ok(format!("{path}: 没有骨骼"));
            };
            let channels = crate::engine::anim::parse_glb_animations(&bytes)?;
            let worlds = crate::engine::anim::sample_pose_worlds(&json, 0, &channels, t);
            let joints: Vec<usize> = json
                .get("skins")
                .and_then(|s| s.as_arr())
                .and_then(|s| s.first())
                .and_then(|s| s.get("joints"))
                .and_then(|j| j.as_arr())
                .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as usize).collect())
                .unwrap_or_default();
            // 骨骼矩阵 = 当前世界 × 绑定 inverseBind（与 `posed_positions` 同一公式）
            let mats: Vec<glam::Mat4> = joints
                .iter()
                .enumerate()
                .map(|(k, node)| {
                    worlds.get(*node).copied().unwrap_or(glam::Mat4::IDENTITY)
                        * skin.inverse_bind.get(k).copied().unwrap_or(glam::Mat4::IDENTITY)
                })
                .collect();
            let buf = crate::engine::skin::joint_matrix_buffer(&mats);
            let nw = crate::engine::skin::normalized_weights(&skin);
            let p0 = positions.first().copied().unwrap_or(glam::Vec3::ZERO);
            let q = crate::engine::skin::shader_reference_skin(
                p0,
                skin.joints.first().copied().unwrap_or([0; 4]),
                nw.first().copied().unwrap_or([0.0; 4]),
                &mats,
            );
            Ok(format!(
                "{path}: t={t:.2} joints={} buffer_floats={} v0=({:.3},{:.3},{:.3})",
                mats.len(),
                buf.len(),
                q.x,
                q.y,
                q.z
            ))
        },
    );
    // ---- P2b：旋转（绕 Y）----
    //
    // 与平移 gizmo 同一套做法：编辑器用鼠标走它，AI/脚本用命令走它，**同一个函数**。
    reg.add_command(
        "gizmo.rotate",
        "绕 Y 旋转选中实体：gizmo.rotate <ndc0x> <ndc0y> <ndc1x> <ndc1y>",
        |ctx, args| {
            let view = ctx.view.ok_or_else(|| "当前没有相机视角".to_string())?;
            if args.len() < 4 {
                return Err("参数不足：需要 4 个 NDC 分量".to_string());
            }
            let f = |i: usize| -> Result<f32, String> {
                args[i].parse::<f32>().map_err(|_| format!("第 {i} 个参数不是数字"))
            };
            let (x0, y0, x1, y1) = (f(0)?, f(1)?, f(2)?, f(3)?);
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            reject_readonly(ctx.scene, sel)?;
            let local = ctx
                .scene
                .local(sel)
                .map_err(|_| "选中实体句柄失效".to_string())?;
            let world_pos = ctx
                .scene
                .world_matrix(sel)
                .map(|m| m.w_axis.truncate())
                .unwrap_or(local.translation);
            let d = crate::engine::gizmo::rotate_delta_y(
                world_pos,
                &view,
                (x0, y0),
                (x1, y1),
            )
            .ok_or_else(|| "光标离物体太近或物体在相机背后".to_string())?;
            let parent_rot = match ctx.scene.parent(sel) {
                Ok(Some(p)) => ctx
                    .scene
                    .world_transform(p)
                    .map(|wt| wt.rotation)
                    .unwrap_or(glam::Quat::IDENTITY),
                _ => glam::Quat::IDENTITY,
            };
            let q_raw = (parent_rot.inverse()
                * glam::Quat::from_rotation_y(d)
                * parent_rot
                * local.rotation)
                .normalize();
            let q = crate::engine::gizmo::snap_rotation_y(q_raw, ctx.scene.snap_angle());
            ctx.scene
                .set_local(
                    sel,
                    crate::engine::scene::Transform {
                        rotation: q,
                        ..local
                    },
                )
                .map_err(|_| "写回失败".to_string())?;
            Ok(format!(
                "rotated #{} by {:.1}° (yaw now {:.1}°)",
                ctx.scene.index_of(sel),
                d.to_degrees(),
                q.to_euler(glam::EulerRot::YXZ).0.to_degrees()
            ))
        },
    );
    reg.add_command(
        "gizmo.mode",
        "切换 gizmo 模式（无参 = 循环，与 Tab 键同）：gizmo.mode [translate|rotate|scale]",
        |ctx, args| {
            let m = match args.first() {
                Some(s) => crate::engine::gizmo::Mode::parse(s)
                    .ok_or_else(|| "缺模式或模式非法（translate/rotate）".to_string())?,
                None => ctx.gizmo_mode.next(),
            };
            ctx.gizmo_mode = m;
            Ok(format!("gizmo_mode={}", m.name()))
        },
    );
    reg.add_command(
        "scene.set_snap",
        "设置网格位置吸附步长（米，0=关闭）：scene.set_snap <meters|0>",
        |ctx, args| {
            let raw = args.first().ok_or_else(|| "缺步长（meters 或 0）".to_string())?;
            let meters: f32 = raw
                .parse()
                .map_err(|_| format!("网格步长不是数字：{raw}"))?;
            if !meters.is_finite() || meters < 0.0 {
                return Err(format!("网格步长必须 >= 0：{raw}"));
            }
            ctx.scene.set_snap_grid(meters);
            Ok(format!("snap_grid = {}m", ctx.scene.snap_grid()))
        },
    );
    reg.add_command(
        "scene.set_snap_angle",
        "设置旋转角度吸附步长（度，0=关闭）：scene.set_snap_angle <degrees|0>",
        |ctx, args| {
            let raw = args.first().ok_or_else(|| "缺角度步长（degrees 或 0）".to_string())?;
            let deg: f32 = raw
                .parse()
                .map_err(|_| format!("角度步长不是数字：{raw}"))?;
            if !deg.is_finite() || deg < 0.0 {
                return Err(format!("角度步长必须 >= 0：{raw}"));
            }
            ctx.scene.set_snap_angle(deg);
            Ok(format!("snap_angle = {}deg", ctx.scene.snap_angle()))
        },
    );
    reg.add_command(
        "sim.pause",
        "暂停播放态仿真（仅 Play 态可用）：sim.pause",
        |ctx, _args| {
            if ctx.edit_mode {
                return Err("编辑态不支持 sim.pause：请先切换到 Play 态".to_string());
            }
            ctx.sim.paused = true;
            ctx.sim.pending_steps = 0;
            Ok("sim = paused".to_string())
        },
    );
    reg.add_command(
        "sim.resume",
        "恢复播放态仿真（仅 Play 态可用）：sim.resume",
        |ctx, _args| {
            if ctx.edit_mode {
                return Err("编辑态不支持 sim.resume：请先切换到 Play 态".to_string());
            }
            ctx.sim.paused = false;
            ctx.sim.pending_steps = 0;
            Ok("sim = running".to_string())
        },
    );
    reg.add_command(
        "sim.step",
        "在暂停态单帧步进固定 dt=1/60s（仅 Play 态可用）：sim.step",
        |ctx, _args| {
            if ctx.edit_mode {
                return Err("编辑态不支持 sim.step：请先切换到 Play 态".to_string());
            }
            ctx.sim.paused = true;
            ctx.sim.pending_steps = ctx.sim.pending_steps.saturating_add(1);
            Ok(format!(
                "sim = step dt={:.6} pending={}",
                crate::engine::mode::FIXED_STEP_DT,
                ctx.sim.pending_steps
            ))
        },
    );
    reg.add_command(
        "sim.time_scale",
        "设置播放态时间缩放倍率（仅 Play 态可用）：sim.time_scale <0..10>",
        |ctx, args| {
            if ctx.edit_mode {
                return Err("编辑态不支持 sim.time_scale：请先切换到 Play 态".to_string());
            }
            let raw = args.first().ok_or_else(|| "缺时间缩放倍率".to_string())?;
            let scale: f32 = raw
                .parse()
                .map_err(|_| format!("时间缩放不是数字：{raw}"))?;
            if !scale.is_finite() || !(0.0..=10.0).contains(&scale) {
                return Err(format!("时间缩放必须在 0..=10 之间：{raw}"));
            }
            ctx.sim.time_scale = scale;
            Ok(format!("sim = time_scale {scale:.3}"))
        },
    );
    reg.add_command(
        "gizmo.scale",
        "按轴缩放选中实体：gizmo.scale <X|Y|Z> <沿轴位移米数>",
        |ctx, args| {
            let axis = args
                .first()
                .and_then(|s| crate::engine::gizmo::Axis::parse(s))
                .ok_or_else(|| "缺轴或轴非法（X/Y/Z）".to_string())?;
            let delta: f32 = args
                .get(1)
                .ok_or_else(|| "缺位移".to_string())?
                .parse()
                .map_err(|_| "位移不是数字".to_string())?;
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            reject_readonly(ctx.scene, sel)?;
            let mut local = ctx
                .scene
                .local(sel)
                .map_err(|_| "选中实体句柄失效".to_string())?;
            let f = crate::engine::gizmo::scale_factor_from_drag(delta);
            // 等比缩放（三轴同倍）：`Scale` 模式下把手是"整体缩"，不做单轴拉伸。
            local.scale *= f;
            let sc = local.scale;
            ctx.scene
                .set_local(sel, local)
                .map_err(|_| "写回失败".to_string())?;
            Ok(format!(
                "scaled #{} {} by {:.3}x → ({:.3},{:.3},{:.3})",
                ctx.scene.index_of(sel),
                axis.name(),
                f,
                sc.x,
                sc.y,
                sc.z
            ))
        },
    );
    // ---- P3k：撤销 / 重做 ----
    //
    // 记录在 `run_command` 里统一做（命令表是编辑器与 AI 的唯一入口），
    // 所以这两条命令**不需要**自己记，只需把快照换回去。
    //
    // ⚠️ `apply_to` 是"清空重建" ⇒ 撤销之后**旧句柄全部失效**，选中项必须清掉。
    reg.add_command(
        "scene.undo",
        "撤销上一步场景改动：scene.undo",
        |ctx, _args| {
            let current = crate::engine::scene_io::to_toml(ctx.scene)
                .map_err(|e| format!("取快照失败：{e}"))?;
            let Some(prev) = ctx.undo.undo(current) else {
                return Ok("undo: 没有可撤销的步骤".to_string());
            };
            let n = crate::engine::scene_io::apply_to(ctx.scene, &prev)
                .map_err(|e| format!("恢复失败：{e}"))?;
            ctx.set_single_selection(None);
            Ok(format!(
                "undo → entities={n} 剩余可撤销={}",
                ctx.undo.past_len()
            ))
        },
    );
    reg.add_command(
        "scene.redo",
        "重做被撤销的一步：scene.redo",
        |ctx, _args| {
            let current = crate::engine::scene_io::to_toml(ctx.scene)
                .map_err(|e| format!("取快照失败：{e}"))?;
            let Some(next) = ctx.undo.redo(current) else {
                return Ok("redo: 没有可重做的步骤".to_string());
            };
            let n = crate::engine::scene_io::apply_to(ctx.scene, &next)
                .map_err(|e| format!("恢复失败：{e}"))?;
            ctx.set_single_selection(None);
            Ok(format!(
                "redo → entities={n} 可重做={}",
                ctx.undo.future_len()
            ))
        },
    );
    reg.add_command(
        "scene.undo_state",
        "报告撤销栈状态：scene.undo_state",
        |ctx, _args| {
            Ok(format!(
                "past={} future={} can_undo={} can_redo={}",
                ctx.undo.past_len(),
                ctx.undo.future_len(),
                ctx.undo.can_undo(),
                ctx.undo.can_redo()
            ))
        },
    );
    // ---- P4f：把某个时刻的骨骼姿势**烘成一件网格** ----
    //
    // 为什么要烘：渲染侧的道具管线吃的是**静态合并网格**（一条 draw call 画一堆件），
    // 没有逐顶点关节属性。GPU 侧骨骼变形要改整条 mesh 着色器（所有几何都依赖它），
    // 所以在动它之前，先用"把姿势烘进几何"得到**看得见的骨骼动画结果**。
    // 这条路是实在的：顶点由 CPU 侧同一套公式算（`anim::posed_positions`），
    // 上屏的确实是变形后的几何，不是占位盒。
    reg.add_command(
        "asset.pose_bake",
        "把骨骼姿势烘成可用资产：asset.pose_bake <路径> <t>",
        |ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?.to_string();
            let t: f32 = args
                .get(1)
                .ok_or_else(|| "缺时间参数 t".to_string())?
                .parse()
                .map_err(|_| "t 不是数字".to_string())?;
            ctx.bake_requests.push((path.clone(), t));
            Ok(format!("bake_requested {path} t={t:.3}"))
        },
    );
    // ---- P4g：**骨骼能力边界自查** ----
    //
    // 存在的理由：实现分了几步（解析 / 采样 / CPU 姿势 / 烘焙上屏 / GPU 逐顶点），
    // 每一步的完成度都能从"命令跑通了"被误解成"动画能播了"。
    // 这条命令把**能做什么、不能做什么**印成一行，谁读都不会高估。
    reg.add_command(
        "asset.skin_status",
        "报告骨骼动画能力边界：asset.skin_status <路径>",
        |_ctx, args| {
            let path = args.first().ok_or_else(|| "缺路径".to_string())?;
            let bytes = std::fs::read(&path[..]).map_err(|e| format!("读文件失败：{e}"))?;
            let (json, _bin) = crate::engine::skin::split_glb(&bytes)?;
            let Some((skin, positions)) = crate::engine::skin::parse_glb_skin(&bytes)? else {
                return Ok(format!("{path}: 无骨骼（静态几何）"));
            };
            let channels = crate::engine::anim::parse_glb_animations(&bytes).unwrap_or_default();
            let dur = channels
                .iter()
                .filter_map(|c| c.times.last().copied())
                .fold(0.0f32, f32::max);
            let worlds = crate::engine::anim::sample_pose_worlds(&json, 0, &channels, 0.0);
            let joints: Vec<usize> = json
                .get("skins")
                .and_then(|s| s.as_arr())
                .and_then(|s| s.first())
                .and_then(|s| s.get("joints"))
                .and_then(|j| j.as_arr())
                .map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as usize).collect())
                .unwrap_or_default();
            // 真算一次姿势（不是只看字段）：能算出顶点就说明这条链在这件资产上可用
            let posed = crate::engine::anim::posed_positions(&skin, &joints, &positions, &worlds);
            Ok(format!(
                "{path}: joints={} verts={} posed={} channels={} dur={dur:.3}s | 解析=yes 采样=yes CPU姿势=yes 烘焙上屏=yes 连续播放=no GPU逐顶点=no | 依据: 合并网格重建一次约224ms(实测)",
                skin.joint_count(),
                skin.vertex_count(),
                posed.len(),
                channels.len()
            ))
        },
    );
    // `RV3D_DEBUG_NUDGE=<米>`：每帧把第 0 个实体沿 X 推一点。
    //
    // **它只用于"证明测量本身灵敏"**：编辑态自证要求"600 帧哈希全同"，
    // 而一个永远不变的测量也可能只是"根本没东西会变"——那就成了恒真判据。
    // 打开这个开关哈希必须变，否则说明自证通道坏了。
    reg.add_system(Phase::Update, "debug.nudge", |ctx| {
        let Some(step) = crate::syscfg::cfg("RV3D_DEBUG_NUDGE")
            .and_then(|s| s.parse::<f32>().ok())
        else {
            return;
        };
        let ids: Vec<_> = ctx.scene.iter_alive().map(|(id, _)| id).collect();
        if let Some(&id) = ids.first() {
            if let Ok(mut local) = ctx.scene.local(id) {
                local.translation.x += step;
                ctx.scene.set_local(id, local).ok();
            }
        }
    });

    // 可见性 / 网格绑定：这两个字段**也要能被 AI 改**，否则 P5 的"逐字段核对"
    // 根本覆盖不到它们（判据里造不出来 ⇒ 等于没测）。
    reg.add_command(
        "scene.visible",
        "设置选中实体（多选全部）可见性：scene.visible <0|1>",
        |ctx, args| {
            let on = match args.first().map(|s| &s[..]) {
                Some("1") | Some("on") | Some("true") => true,
                Some("0") | Some("off") | Some("false") => false,
                _ => return Err("参数应是 0 或 1".to_string()),
            };
            let targets = ctx.selected_ids();
            if targets.is_empty() {
                return Err("没有选中实体".to_string());
            }
            for &id in &targets {
                ctx.scene
                    .set_visible(id, on)
                    .map_err(|_| "选中实体句柄失效".to_string())?;
            }
            if targets.len() == 1 {
                Ok(format!("visible #{} = {on}", ctx.scene.index_of(targets[0])))
            } else {
                Ok(format!("visible {} entities = {on}", targets.len()))
            }
        },
    );
    reg.add_command(
        "scene.set_tint",
        "设置选中实体材质颜色：scene.set_tint <r> <g> <b>（0..1）",
        |ctx, args| {
            let rgb = parse_tint_rgb(args)?;
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            reject_readonly(ctx.scene, sel)?;
            ctx.scene
                .set_tint(sel, rgb)
                .map_err(|_| "写回颜色失败".to_string())?;
            Ok(format!(
                "tint #{} = ({:.3},{:.3},{:.3})",
                ctx.scene.index_of(sel),
                rgb[0],
                rgb[1],
                rgb[2]
            ))
        },
    );
    reg.add_command(
        "scene.set_tint_many",
        "批量设置多选集材质颜色：scene.set_tint_many <r> <g> <b>（0..1）",
        |ctx, args| {
            let rgb = parse_tint_rgb(args)?;
            let targets = ctx.selected_ids();
            ensure_editable_targets(ctx.scene, &targets)?;
            for &id in &targets {
                ctx.scene
                    .set_tint(id, rgb)
                    .map_err(|_| "写回颜色失败".to_string())?;
            }
            Ok(format!(
                "tint_many {} entities = ({:.3},{:.3},{:.3})",
                targets.len(),
                rgb[0],
                rgb[1],
                rgb[2]
            ))
        },
    );
    reg.add_command(
        "scene.set_anim",
        "设置实体骨骼动画：scene.set_anim <id> <clip> <time> <speed>",
        |ctx, args| {
            if args.len() < 2 {
                return Err("参数不足：需要 id clip time speed".to_string());
            }
            let id = resolve_entity_arg(ctx.scene, args[0])?;
            reject_readonly(ctx.scene, id)?;
            let idx = ctx.scene.index_of(id);
            if args.len() == 2 && (args[1] == "clear" || args[1] == "-" || args[1].eq_ignore_ascii_case("none")) {
                ctx.scene
                    .set_anim(id, None)
                    .map_err(|_| "清除动画失败".to_string())?;
                return Ok(format!("anim #{idx} cleared"));
            }
            if args.len() < 4 {
                return Err("参数不足：需要 id clip time speed".to_string());
            }
            let clip = args[1].trim().to_string();
            let time: f32 = args[2]
                .parse()
                .map_err(|_| format!("time 不是数字：{}", args[2]))?;
            let speed: f32 = args[3]
                .parse()
                .map_err(|_| format!("speed 不是数字：{}", args[3]))?;
            if !time.is_finite() || !speed.is_finite() {
                return Err("time 与 speed 必须是有限数".to_string());
            }
            ctx.scene
                .set_anim(
                    id,
                    Some(crate::engine::scene::AnimState {
                        clip: clip.clone(),
                        time,
                        speed,
                    }),
                )
                .map_err(|_| "设置动画失败".to_string())?;
            Ok(format!("anim #{idx} clip={clip} t={time:.3} speed={speed:.3}"))
        },
    );
    reg.add_command(
        "anim.list",
        "列出 GLB 资产的动画 clip 名、时长与通道数：anim.list <path|asset>",
        |ctx, args| {
            if args.len() != 1 {
                return Err("用法：anim.list <path|asset>".to_string());
            }
            let (rel_path, clips) = crate::engine::scene_io::list_glb_clips_with_base(
                ctx.scene.project_base_dir(),
                args[0],
            )?;
            if clips.is_empty() {
                return Ok(format!("asset={rel_path} clips=0 | -"));
            }
            let rows: Vec<String> = clips
                .iter()
                .map(|c| format!("{} {:.4}s ch={}", c.name, c.duration, c.channels))
                .collect();
            Ok(format!(
                "asset={rel_path} clips={} | {}",
                clips.len(),
                rows.join(" ; ")
            ))
        },
    );
    reg.add_command(
        "scene.set_behavior",
        "设置实体内置行为：scene.set_behavior <id> <spin|bob|orbit|orbit_local|pulse_tint|face_camera|none> [rate]",
        |ctx, args| {
            if args.len() < 2 || args.len() > 3 {
                return Err(
                    "用法：scene.set_behavior <id> <spin|bob|orbit|orbit_local|pulse_tint|face_camera|none> [rate]"
                        .to_string(),
                );
            }
            let id = resolve_entity_arg(ctx.scene, args[0])?;
            reject_readonly(ctx.scene, id)?;
            let idx = ctx.scene.index_of(id);
            let name = args[1].trim();
            if name.eq_ignore_ascii_case("none") || name == "clear" || name == "-" {
                ctx.scene.set_behavior(id, None, 1.0)?;
                return Ok(format!("behavior #{idx} cleared"));
            }
            let rate = if let Some(raw) = args.get(2) {
                raw.parse::<f32>()
                    .map_err(|_| format!("rate 不是数字：{raw}"))?
            } else {
                1.0
            };
            ctx.scene.set_behavior(id, Some(name.to_string()), rate)?;
            Ok(format!("behavior #{idx} = {name} rate={rate:.3}"))
        },
    );
    reg.add_command(
        "scene.duplicate",
        "复制实体及其子树并沿 +X 等距排开：scene.duplicate [id] [count]",
        |ctx, args| {
            const DUPLICATE_STEP_X: f32 = 1.5;
            let parse_count = |raw: &str| -> Result<usize, String> {
                let s = raw.strip_prefix("count=").unwrap_or(raw);
                let c: usize = s
                    .parse()
                    .map_err(|_| format!("复制次数不是正整数：{raw}"))?;
                if c == 0 || c > 1024 {
                    return Err(format!("复制次数越界（期望 1..=1024）：{c}"));
                }
                Ok(c)
            };
            let (targets, count) = if args.is_empty() {
                let ids = ctx.selected_ids();
                if ids.is_empty() {
                    return Err("没有选中实体".to_string());
                }
                ensure_editable_targets(ctx.scene, &ids)?;
                (ids, 1usize)
            } else if args.len() == 1 && args[0].starts_with("count=") {
                let ids = ctx.selected_ids();
                if ids.is_empty() {
                    return Err("没有选中实体".to_string());
                }
                ensure_editable_targets(ctx.scene, &ids)?;
                (ids, parse_count(args[0])?)
            } else {
                let id = resolve_entity_arg(ctx.scene, args[0])?;
                reject_readonly(ctx.scene, id)?;
                let count = match args.get(1) {
                    Some(raw) => parse_count(raw)?,
                    None => 1,
                };
                (vec![id], count)
            };
            let mut new_roots = Vec::new();
            let mut created_total = 0usize;
            for &target in &targets {
                let orig_local = ctx
                    .scene
                    .local(target)
                    .map_err(|_| "源实体句柄失效".to_string())?;
                for copy_i in 1..=count {
                    let (new_root, created) = ctx
                        .scene
                        .duplicate_subtree(target)
                        .map_err(|e| format!("复制实体失败：{e:?}"))?;
                    if let Ok(mut tr) = ctx.scene.local(new_root) {
                        tr.translation.x =
                            orig_local.translation.x + DUPLICATE_STEP_X * (copy_i as f32);
                        let _ = ctx.scene.set_local(new_root, tr);
                    }
                    created_total += created.len();
                    new_roots.push(new_root);
                }
            }
            ctx.set_multi_selection(new_roots.clone());
            let list = new_roots
                .iter()
                .map(|id| format!("#{}", ctx.scene.index_of(*id)))
                .collect::<Vec<_>>()
                .join(",");
            Ok(format!(
                "duplicated roots=[{list}] created={created_total} step_x={DUPLICATE_STEP_X:.1} entities={}",
                ctx.scene.len()
            ))
        },
    );
    reg.add_command(
        "scene.copy",
        "将选中实体（含子树）复制到内部剪贴板：scene.copy [id...]",
        |ctx, args| {
            let targets = if args.is_empty() {
                let ids = ctx.selected_ids();
                if ids.is_empty() {
                    return Err("没有选中实体".to_string());
                }
                ensure_editable_targets(ctx.scene, &ids)?;
                ids
            } else {
                let mut ids = Vec::with_capacity(args.len());
                for a in args {
                    let id = resolve_entity_arg(ctx.scene, a)?;
                    reject_readonly(ctx.scene, id)?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                ids
            };
            let lines = crate::engine::scene_io::copy_dump_lines(ctx.scene, &targets);
            let n = lines.len();
            if let Some(buf) = ctx.clipboard.as_mut() {
                **buf = lines;
            } else {
                ctx.fallback_clipboard = lines;
            }
            Ok(format!("copied lines={n}"))
        },
    );
    reg.add_command(
        "scene.paste",
        "从内部剪贴板粘贴生成新实体（含子树）：scene.paste",
        |ctx, _args| {
            let lines = match ctx.clipboard.as_deref() {
                Some(buf) if !buf.is_empty() => buf.to_vec(),
                _ => ctx.fallback_clipboard.clone(),
            };
            if lines.is_empty() {
                return Err("内部剪贴板为空".to_string());
            }
            let (roots, created) = crate::engine::scene_io::paste_dump_lines(ctx.scene, &lines)?;
            ctx.set_multi_selection(roots.clone());
            let list = roots
                .iter()
                .map(|id| format!("#{}", ctx.scene.index_of(*id)))
                .collect::<Vec<_>>()
                .join(",");
            Ok(format!(
                "pasted roots=[{list}] created={} entities={}",
                created.len(),
                ctx.scene.len()
            ))
        },
    );
    reg.add_command(
        "scene.set_atlas",
        "设置实体图集贴图槽位：scene.set_atlas <id> <col> <row> [uv_scale]",
        |ctx, args| {
            if args.len() < 2 {
                return Err("参数不足：需要 id col row [uv_scale]".to_string());
            }
            let id = resolve_entity_arg(ctx.scene, args[0])?;
            reject_readonly(ctx.scene, id)?;
            let idx = ctx.scene.index_of(id);
            if args.len() == 2
                && (args[1] == "clear"
                    || args[1] == "-"
                    || args[1].eq_ignore_ascii_case("none"))
            {
                ctx.scene
                    .set_atlas_cell(id, None, 1.0)
                    .map_err(|_| "清除图集槽位失败".to_string())?;
                return Ok(format!("atlas #{idx} cleared"));
            }
            if args.len() < 3 {
                return Err("参数不足：需要 id col row [uv_scale]".to_string());
            }
            let col: u8 = args[1]
                .parse()
                .map_err(|_| format!("col 不是整数：{}", args[1]))?;
            let row: u8 = args[2]
                .parse()
                .map_err(|_| format!("row 不是整数：{}", args[2]))?;
            if col >= 4 || row >= 4 {
                return Err(format!("atlas 槽位越界（期望 0..3）：({col}, {row})"));
            }
            let uv_scale = if let Some(raw_scale) = args.get(3) {
                let v: f32 = raw_scale
                    .parse()
                    .map_err(|_| format!("uv_scale 不是数字：{raw_scale}"))?;
                if !v.is_finite() || v <= 0.0 {
                    return Err(format!("uv_scale 必须为正有限数：{raw_scale}"));
                }
                v
            } else {
                ctx.scene.uv_scale_of(id).unwrap_or(1.0)
            };
            ctx.scene
                .set_atlas_cell(id, Some((col, row)), uv_scale)
                .map_err(|_| "写入图集槽位失败".to_string())?;
            Ok(format!("atlas #{idx} cell=({col},{row}) scale={uv_scale}"))
        },
    );
    reg.add_command(
        "scene.set_emissive",
        "设置选中实体（多选全部）自发光强：scene.set_emissive <值>=0",
        |ctx, args| {
            let raw = args.first().ok_or_else(|| "缺自发光参数".to_string())?;
            let v: f32 = raw
                .parse()
                .map_err(|_| format!("自发光参数不是数字：{raw}"))?;
            if !v.is_finite() || v < 0.0 {
                return Err(format!("自发光参数必须 >= 0：{raw}"));
            }
            let targets = ctx.selected_ids();
            ensure_editable_targets(ctx.scene, &targets)?;
            for &id in &targets {
                ctx.scene
                    .set_emissive(id, v)
                    .map_err(|_| "写回自发光失败".to_string())?;
            }
            if targets.len() == 1 {
                Ok(format!(
                    "emissive #{} = {v:.3}",
                    ctx.scene.index_of(targets[0])
                ))
            } else {
                Ok(format!("emissive {} entities = {v:.3}", targets.len()))
            }
        },
    );
    reg.add_command(
        "scene.set_transform",
        "设置指定实体位置/朝向/缩放：scene.set_transform <id> <x> <y> <z> [yaw] [sx sy sz]",
        |ctx, args| {
            if !matches!(args.len(), 4 | 5 | 8) {
                return Err("用法：scene.set_transform <id> <x> <y> <z> [yaw] [sx sy sz]".to_string());
            }
            let raw_id = args[0].trim().trim_start_matches('#');
            let idx: usize = raw_id
                .parse()
                .map_err(|_| format!("实体 id 不是整数：{}", args[0]))?;
            let id = ctx
                .scene
                .entity_at_index(idx)
                .ok_or_else(|| format!("实体 #{idx} 不存在或已失效"))?;
            reject_readonly(ctx.scene, id)?;
            let mut xyz = [0.0f32; 3];
            for i in 0..3 {
                let v: f32 = args[i + 1]
                    .parse()
                    .map_err(|_| format!("第 {} 个参数不是数字：{}", i + 1, args[i + 1]))?;
                if !v.is_finite() {
                    return Err(format!("坐标分量必须有限：{}", args[i + 1]));
                }
                xyz[i] = v;
            }
            let local = ctx
                .scene
                .local(id)
                .map_err(|_| "实体句柄失效".to_string())?;
            let rotation = if let Some(yaw_s) = args.get(4) {
                let yaw: f32 = yaw_s
                    .parse()
                    .map_err(|_| format!("yaw 不是数字：{yaw_s}"))?;
                if !yaw.is_finite() {
                    return Err(format!("yaw 必须有限：{yaw_s}"));
                }
                glam::Quat::from_rotation_y(yaw)
            } else {
                local.rotation
            };
            // 8 参数形式带逐轴缩放（检视面板 SX/SY/SZ 数值编辑用）；5 参数时 scale 保持不变。
            let scale = if args.len() == 8 {
                let mut sc = [0.0f32; 3];
                for i in 0..3 {
                    let v: f32 = args[5 + i]
                        .parse()
                        .map_err(|_| format!("scale 分量不是数字：{}", args[5 + i]))?;
                    if !v.is_finite() || v <= 0.0 {
                        return Err(format!("scale 必须为正有限数：{}", args[5 + i]));
                    }
                    sc[i] = v;
                }
                glam::Vec3::new(sc[0], sc[1], sc[2])
            } else {
                local.scale
            };
            ctx.scene
                .set_local(
                    id,
                    crate::engine::scene::Transform {
                        translation: glam::Vec3::new(xyz[0], xyz[1], xyz[2]),
                        rotation,
                        scale,
                    },
                )
                .map_err(|_| "写回变换失败".to_string())?;
            let (yaw_now, _, _) = rotation.to_euler(glam::EulerRot::YXZ);
            if args.len() == 8 {
                Ok(format!(
                    "transform #{idx} pos=({:.3},{:.3},{:.3}) yaw={yaw_now:.3} scale=({:.3},{:.3},{:.3})",
                    xyz[0], xyz[1], xyz[2], scale.x, scale.y, scale.z
                ))
            } else {
                Ok(format!(
                    "transform #{idx} pos=({:.3},{:.3},{:.3}) yaw={yaw_now:.3}",
                    xyz[0], xyz[1], xyz[2]
                ))
            }
        },
    );
    reg.add_command(
        "scene.set_sun",
        "设置场景全局太阳角（度）：scene.set_sun <azim> <elev>",
        |ctx, args| {
            if args.len() < 2 {
                return Err("参数不足：需要 azim elev".to_string());
            }
            let azim: f32 = args[0]
                .parse()
                .map_err(|_| format!("方位角不是数字：{}", args[0]))?;
            let elev: f32 = args[1]
                .parse()
                .map_err(|_| format!("高度角不是数字：{}", args[1]))?;
            if !azim.is_finite() || !elev.is_finite() {
                return Err("太阳角度必须是有限数".to_string());
            }
            ctx.scene.set_sun(Some((azim, elev)));
            Ok(format!("sun = azim:{azim:.2} elev:{elev:.2}"))
        },
    );
    reg.add_command(
        "scene.set_env",
        "设置全局环境（雾/曝光/天空色）：scene.set_env <clear|hazy|dusk|default> 或 <fog> <exp> <r> <g> <b>",
        |ctx, args| {
            if args.is_empty() {
                return Err("参数不足：需要预设名或 <fog_density> <exposure> <r> <g> <b>".to_string());
            }
            if args.len() == 1 {
                let key = args[0].trim().to_ascii_lowercase();
                if matches!(key.as_str(), "default" | "reset" | "none") {
                    ctx.scene.set_env(None);
                    return Ok("env = default".to_string());
                }
                if let Some((name, preset)) = crate::engine::scene::ENV_PRESETS
                    .iter()
                    .find(|(n, _)| *n == key.as_str())
                {
                    ctx.scene.set_env(Some(*preset));
                    return Ok(format!(
                        "env = {name} fog:{:.2} exp:{:.2} sky:({:.2},{:.2},{:.2})",
                        preset.fog_density,
                        preset.exposure,
                        preset.sky_tint[0],
                        preset.sky_tint[1],
                        preset.sky_tint[2]
                    ));
                }
                return Err(format!("未知环境预设：{}（可选 clear / hazy / dusk / default）", args[0]));
            }
            if args.len() < 5 {
                return Err("参数不足：需要 <fog_density> <exposure> <r> <g> <b>".to_string());
            }
            let parse_num = |i: usize, label: &str| -> Result<f32, String> {
                let v: f32 = args[i]
                    .parse()
                    .map_err(|_| format!("{label} 不是数字：{}", args[i]))?;
                if !v.is_finite() {
                    return Err(format!("{label} 必须有限：{}", args[i]));
                }
                Ok(v)
            };
            let fog_density = parse_num(0, "fog_density")?;
            let exposure = parse_num(1, "exposure")?;
            let r = parse_num(2, "sky_r")?;
            let g = parse_num(3, "sky_g")?;
            let b = parse_num(4, "sky_b")?;
            if fog_density < 0.0 || exposure <= 0.0 || r < 0.0 || g < 0.0 || b < 0.0 {
                return Err("环境参数越界：需要 fog >= 0、exposure > 0 且 sky_tint >= 0".to_string());
            }
            let env = crate::engine::scene::EnvSettings {
                fog_density,
                exposure,
                sky_tint: [r, g, b],
            };
            ctx.scene.set_env(Some(env));
            Ok(format!(
                "env = fog:{fog_density:.3} exp:{exposure:.3} sky:({r:.3},{g:.3},{b:.3})"
            ))
        },
    );
    reg.add_command(
        "project.new",
        "清空当前场景并按模板新建工程：project.new [名称] [empty|studio|street]",
        |ctx, args| {
            if args.len() > 2 {
                return Err("用法：project.new [名称] [empty|studio|street]".to_string());
            }
            let proj_name = args
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("untitled");
            let tpl_raw = args.get(1).copied().unwrap_or("empty");
            let template = crate::engine::scene_io::ProjectTemplate::parse(tpl_raw)?;
            crate::engine::scene_io::apply_project_template(ctx.scene, proj_name, template)?;
            // 新工程：忘掉旧工程的存盘路径（否则 Ctrl+S 会把新工程写进旧文件）。
            ctx.scene.set_project_file(None);
            ctx.set_single_selection(None);
            ctx.project_loaded = true;
            Ok(format!(
                "project_new version={} name={proj_name} template={} entities={}",
                crate::engine::scene_io::PROJECT_VERSION,
                template.name(),
                ctx.scene.len()
            ))
        },
    );
    reg.add_command(
        "project.save",
        "保存工程文件（含版本与场景）：project.save [路径]（省略 = 上次的路径，Ctrl+S）",
        |ctx, args| {
            let path = match args.first() {
                Some(p) => (*p).to_string(),
                None => {
                    if true { // project_save_reuse_path
                        match ctx.scene.project_file() {
                            Some(p) => p.to_string_lossy().into_owned(),
                            None => {
                                return Err(
                                    "缺路径（还没有保存过工程）：project.save <路径>".to_string(),
                                )
                            }
                        }
                    } else {
                        return Err("缺路径".to_string());
                    }
                }
            };
            let text = crate::engine::scene_io::project_to_toml(ctx.scene)
                .map_err(|e| format!("导出工程失败：{e}"))?;
            crate::engine::scene_io::write_file_atomic(
                std::path::Path::new(&path[..]),
                text.as_bytes(),
            )?;
            if let Some(parent) = std::path::Path::new(&path[..])
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            {
                ctx.scene.set_project_base_dir(Some(parent.to_path_buf()));
            }
            ctx.scene
                .set_project_file(Some(std::path::PathBuf::from(&path[..])));
            Ok(format!(
                "project_saved entities={} path={path}",
                ctx.scene.len()
            ))
        },
    );
    reg.add_command(
        "project.load",
        "加载工程文件并替换当前场景：project.load [路径]（省略 = 上次的路径，Ctrl+O）",
        |ctx, args| {
            let path = match args.first() {
                Some(p) => (*p).to_string(),
                None => match ctx.scene.project_file() {
                    Some(p) => p.to_string_lossy().into_owned(),
                    None => {
                        return Err(
                            "缺路径（还没有工程路径）：project.load <路径>".to_string(),
                        )
                    }
                },
            };
            let path = path.as_str();
            let rep = crate::engine::scene_io::load_project_validated(ctx.scene, path)?;
            ctx.scene.set_project_file(Some(std::path::PathBuf::from(path)));
            ctx.set_single_selection(None);
            ctx.project_loaded = true;
            if rep.rejected_assets > 0 {
                Ok(format!(
                    "project_loaded entities={} rejected_assets={} path={path}",
                    rep.loaded, rep.rejected_assets
                ))
            } else {
                Ok(format!("project_loaded entities={} path={path}", rep.loaded))
            }
        },
    );
    reg.add_command(
        "project.export",
        "导出自包含工程包：project.export <目录> [--force] [--with-game]",
        |ctx, args| {
            if args.is_empty() || args.len() > 3 {
                return Err(
                    "用法：project.export <目录> [--force] [--with-game]".to_string(),
                );
            }
            let dest = args[0];
            let mut force = false;
            let mut with_game = false;
            for &flag in &args[1..] {
                match flag {
                    "--force" if !force => force = true,
                    "--with-game" if !with_game => with_game = true,
                    "--force" | "--with-game" => {
                        return Err(format!("重复参数 '{flag}'"));
                    }
                    other => {
                        return Err(format!(
                            "未知参数 '{other}'；用法：project.export <目录> [--force] [--with-game]"
                        ));
                    }
                }
            }
            let opts = crate::engine::scene_io::ExportOptions {
                with_game,
                active_map: ctx.active_map.clone(),
            };
            let rep = crate::engine::scene_io::export_project_with_options(
                ctx.scene,
                dest,
                force,
                ctx.command_count,
                &opts,
            )?;
            Ok(format!(
                "project_exported dir={} assets={} total_bytes={} project_sha256={} manifest_sha256={} with_game={} | 资产 {} 个 / 总字节 {} / manifest 校验和 {}",
                rep.dest_dir,
                rep.assets.len(),
                rep.total_bytes,
                rep.project_sha256,
                rep.manifest_sha256,
                rep.with_game,
                rep.assets.len(),
                rep.total_bytes,
                rep.manifest_sha256
            ))
        },
    );
    reg.add_command(
        "prefab.save",
        "将实体子树保存为预制体：prefab.save <名称> <root_id>",
        |ctx, args| {
            if args.len() != 2 {
                return Err("用法：prefab.save <名称> <root_id>".to_string());
            }
            let root = resolve_entity_arg(ctx.scene, args[1])?;
            let (path, count) =
                crate::engine::scene_io::save_prefab_file(ctx.scene, args[0], root)?;
            Ok(format!(
                "prefab_saved name={} entities={} path={}",
                args[0].trim(),
                count,
                path.display()
            ))
        },
    );
    reg.add_command(
        "prefab.instantiate",
        "实例化预制体子树：prefab.instantiate <名称> [x y z]",
        |ctx, args| {
            if args.len() != 1 && args.len() != 4 {
                return Err("用法：prefab.instantiate <名称> [x y z]".to_string());
            }
            let offset = if args.len() == 4 {
                let x: f32 = args[1]
                    .parse()
                    .map_err(|_| format!("x 不是数字：{}", args[1]))?;
                let y: f32 = args[2]
                    .parse()
                    .map_err(|_| format!("y 不是数字：{}", args[2]))?;
                let z: f32 = args[3]
                    .parse()
                    .map_err(|_| format!("z 不是数字：{}", args[3]))?;
                glam::Vec3::new(x, y, z)
            } else {
                glam::Vec3::ZERO
            };
            let (root, created) =
                crate::engine::scene_io::instantiate_prefab_file(ctx.scene, args[0], offset)?;
            ctx.set_single_selection(Some(root));
            Ok(format!(
                "prefab_instantiated name={} root=#{} count={}",
                args[0].trim(),
                ctx.scene.index_of(root),
                created.len()
            ))
        },
    );
    reg.add_command(
        "asset.import",
        "校验并导入资产为场景实体（按扩展名分派到已注册的导入器，plugin.list 可查）：asset.import <路径> [x y z] [yaw]",
        |ctx, args| {
            let path = args
                .first()
                .ok_or_else(|| "参数不足：需要资产路径".to_string())?;
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .unwrap_or_default();
            let Some(reg) = ctx.registry else {
                return Err(format!(
                    "asset.import: 导入器注册表未接入（PluginCtx.registry 为空；扩展名 .{ext}）"
                ));
            };
            let importer = if true { // importer_dispatch_by_ext
                reg.importer_for(&ext)
            } else {
                None
            };
            let Some(importer) = importer else {
                return Err(format!(
                    "未注册的导入器：.{ext}；已支持：{:?}",
                    reg.importer_extensions()
                ));
            };
            importer(ctx, args)
        },
    );
    reg.add_command(
        "asset.list",
        "列出工程依赖资产清单并可选导出 CSV：asset.list [--csv <路径>]",
        |ctx, args| {
            let mut csv_path: Option<&str> = None;
            let mut i = 0usize;
            while i < args.len() {
                match args[i] {
                    "--csv" => {
                        let p = args
                            .get(i + 1)
                            .copied()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| "用法：asset.list [--csv <路径>]".to_string())?;
                        csv_path = Some(p);
                        i += 2;
                    }
                    other => {
                        return Err(format!(
                            "未知参数 '{other}'；用法：asset.list [--csv <路径>]"
                        ));
                    }
                }
            }
            let report = crate::engine::scene_io::collect_asset_dependencies(
                ctx.scene,
                ctx.active_map.as_deref(),
            );
            let csv_suffix = if let Some(out) = csv_path {
                let p = std::path::Path::new(out);
                if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("创建 CSV 目录失败：{e}"))?;
                }
                let csv_text = crate::engine::scene_io::asset_dependencies_to_csv(&report);
                crate::engine::scene_io::write_file_atomic(p, csv_text.as_bytes())?;
                format!(" csv={out}")
            } else {
                String::new()
            };
            let rows: Vec<String> = report
                .entries
                .iter()
                .map(crate::engine::scene_io::format_asset_dep_pipe_line)
                .collect();
            let body = if rows.is_empty() {
                "-".to_string()
            } else {
                rows.join(" ; ")
            };
            Ok(format!(
                "total={} missing={}{csv_suffix} | {body}",
                report.entries.len(),
                report.missing_count
            ))
        },
    );
    reg.add_command(
        "asset.place",
        "按道具名放置到场景并对齐 AABB 底面到落点 y：asset.place <name> [x y z] [yaw] [scale]",
        |ctx, args| {
            let raw_name = args
                .first()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "参数不足：需要资产名 <name>".to_string())?;
            if raw_name.contains('/') || raw_name.contains('\\') || raw_name.contains("..") {
                return Err(format!("asset.place 仅接受裸资产名（stem）：{raw_name}"));
            }
            let stem = raw_name
                .strip_suffix(".glb")
                .or_else(|| raw_name.strip_suffix(".GLB"))
                .unwrap_or(raw_name);
            if stem.is_empty() {
                return Err("资产名不能为空".to_string());
            }
            let (pos, yaw, scale) = parse_pos_yaw_scale(
                args,
                "asset.place <name> <x> <y> <z> [yaw] [scale]",
                true,
            )?;
            let raw_path = format!("assets/props/{stem}.glb");
            let info = crate::engine::scene_io::validate_and_inspect_glb_with_base(
                ctx.scene.project_base_dir(),
                &raw_path,
            )?;
            let spawn_y = pos.y - info.bounds_min[1] * scale;
            let bottom_y = spawn_y + info.bounds_min[1] * scale;
            let id = ctx.scene.spawn(
                None,
                crate::engine::scene::Transform {
                    translation: glam::Vec3::new(pos.x, spawn_y, pos.z),
                    rotation: glam::Quat::from_rotation_y(yaw),
                    scale: glam::Vec3::splat(scale),
                },
            );
            ctx.scene.set_mesh(id, Some(info.rel_path.clone())).ok();
            ctx.scene
                .set_tint(id, crate::engine::scene::DEFAULT_PROP_TINT)
                .ok();
            ctx.set_single_selection(Some(id));
            let idx = ctx.scene.index_of(id);
            log::info!(
                "asset.place: {stem} -> #{idx} path={} target_y={:.4} spawn_y={:.4} bottom_y={:.4} scale={scale:.3}",
                info.rel_path, pos.y, spawn_y, bottom_y
            );
            Ok(format!(
                "placed #{idx} name={stem} path={} pos=({:.3},{:.3},{:.3}) target_y={:.4} bottom_y={:.4} scale={scale:.3} entities={}",
                info.rel_path,
                pos.x,
                spawn_y,
                pos.z,
                pos.y,
                bottom_y,
                ctx.scene.len()
            ))
        },
    );
    reg.add_command(
        "asset.reload",
        "编辑态热重载磁盘 GLB 并安全替换渲染缓冲：asset.reload [name]",
        |ctx, args| {
            if !ctx.edit_mode {
                return Err("asset.reload 仅允许在编辑态（RV3D_EDIT=1）触发".to_string());
            }
            if args.len() > 1 {
                return Err("用法：asset.reload [name]".to_string());
            }
            let mut candidates: Vec<String> = Vec::new();
            if let Some(raw) = args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                if raw.contains('/') || raw.contains('\\') || raw.ends_with(".glb") || raw.ends_with(".GLB") {
                    candidates.push(raw.to_string());
                } else {
                    for (id, _) in ctx.scene.iter_alive() {
                        if ctx.scene.is_readonly(id) {
                            continue;
                        }
                        if let Some(m) = ctx.scene.mesh_of(id) {
                            if crate::engine::props::PropSet::asset_stem(&m) == raw
                                && !candidates.contains(&m)
                            {
                                candidates.push(m);
                            }
                        }
                    }
                    if candidates.is_empty() {
                        candidates.push(format!("assets/props/{raw}.glb"));
                    }
                }
            } else if let Some(sel) = ctx.selection {
                if let Some(m) = ctx.scene.mesh_of(sel) {
                    candidates.push(m);
                }
            } else {
                for (id, _) in ctx.scene.iter_alive() {
                    if ctx.scene.is_readonly(id) {
                        continue;
                    }
                    if let Some(m) = ctx.scene.mesh_of(id) {
                        if !candidates.contains(&m) {
                            candidates.push(m);
                        }
                    }
                }
            }
            if candidates.is_empty() {
                return Err("asset.reload 未找到可重载资产（请指定资产名或先选中带网格实体）".to_string());
            }
            let mut reports = Vec::with_capacity(candidates.len());
            for path in &candidates {
                let info = crate::engine::scene_io::validate_and_inspect_glb_with_base(
                    ctx.scene.project_base_dir(),
                    path,
                )?;
                reports.push(info);
            }
            let mut summary = Vec::with_capacity(reports.len());
            for info in reports {
                summary.push(format!(
                    "{}(verts={},indices={})",
                    info.rel_path, info.vertices, info.indices
                ));
                if !ctx.reload_requests.contains(&info.rel_path) {
                    ctx.reload_requests.push(info.rel_path);
                }
            }
            Ok(format!("reloaded {}", summary.join(",")))
        },
    );
    reg.add_command(
        "scene.mesh",
        "绑定/解绑网格资产：scene.mesh <路径|clear>",
        |ctx, args| {
            let arg = args.first().ok_or_else(|| "缺路径（或 clear）".to_string())?;
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            let mesh = if *arg == "clear" {
                None
            } else {
                // 第 84 批（E3 资产管线）：规范化引用路径（绝对→相对/统一斜杠），
                // 缺失引用只统一斜杠保留原样（asset.list 仍能报 MISSING）。
                Some(crate::engine::scene_io::normalize_ref_path(ctx.scene, arg))
            };
            ctx.scene
                .set_mesh(sel, mesh.clone())
                .map_err(|_| "选中实体句柄失效".to_string())?;
            Ok(match mesh {
                Some(m) => format!("mesh #{} = {m}", ctx.scene.index_of(sel)),
                None => format!("mesh #{} cleared", ctx.scene.index_of(sel)),
            })
        },
    );

    // 删除选中实体（**级联**：子实体一起走）。撤销栈在 `run_command` 里统一记录，
    // 所以误删能按 Backspace 回来 —— 这也是"能放心给 Del 键"的前提。
    // 多选：全部选中实体一起删（第 26 批）；上级已删导致随之级联消失的项直接跳过。
    reg.add_command(
        "scene.despawn",
        "删除选中实体（多选全部删除，含子实体）：scene.despawn",
        |ctx, _args| {
            let targets = ctx.selected_ids();
            ensure_editable_targets(ctx.scene, &targets)?;
            let before = ctx.scene.len();
            let idxs: Vec<usize> = targets.iter().map(|&id| ctx.scene.index_of(id)).collect();
            for &id in &targets {
                // 上级先被删掉时，本项已被级联带走（句柄失效）⇒ 跳过，不报错。
                if ctx.scene.is_alive(id) { // multi_despawn_alive
                    ctx.scene
                        .despawn(id)
                        .map_err(|_| "选中实体句柄失效".to_string())?;
                }
            }
            let removed = before - ctx.scene.len();
            ctx.set_single_selection(None);
            if idxs.len() == 1 {
                Ok(format!("despawned #{}（连同子实体共 {removed} 个）", idxs[0]))
            } else {
                let list = idxs
                    .iter()
                    .map(|i| format!("#{i}"))
                    .collect::<Vec<_>>()
                    .join(",");
                Ok(format!("despawned [{list}]（连同子实体共 {removed} 个）"))
            }
        },
    );

    // 场景树过滤口径：编辑器用 `F` 键切，AI 用这条命令切。
    // 它**不改场景**，只改"看什么"，所以记录逻辑不会把它当改动（前后文本相同）。
    reg.add_command(
        "editor.filter",
        "场景树过滤口径（无参 = 切换，与 F 键同）：editor.filter [all|editable]",
        |ctx, args| {
            let f = match args.first() {
                Some(s) => crate::engine::editor::TreeFilter::parse(s)
                    .ok_or_else(|| "缺口径或口径非法（all/editable）".to_string())?,
                None => ctx.tree_filter.next(),
            };
            // 🔴 真改状态：第一版只 `emit` 一行、返回 `filter=all`，**场景里什么都没变** ——
            // 命令说成功、面板没变，是最坏的一类谎报。现在写进 `ctx.tree_filter`，
            // 由调用方在帧末写回 `App`（与 `selection` / `gizmo_mode` 同一套）。
            ctx.tree_filter = f;
            Ok(format!("filter={}", f.name()))
        },
    );

    // ---- 场景只读统计（与编辑器面板底端两行同源）----
    fn ctx_scene_stats(ctx: &PluginCtx<'_>) -> crate::engine::scene::SceneStats {
        let base = crate::engine::scene::SceneStats::from_scene(ctx.scene);
        if let Some((b, v, i, l)) = ctx.live_stats_offset {
            base.with_live_offset(b, v, i, l)
        } else {
            base
        }
    }
    reg.add_command(
        "scene.stats",
        "查询场景只读统计：scene.stats",
        |ctx, _args| Ok(ctx_scene_stats(ctx).format_kv()),
    );

    // ---- AI 侧的结构化场景转储 ----
    //
    // 差异化的核心是"AI 能拿到实时数据"，而在此之前只有 `entities=N` 这种计数。
    // 这条命令把每个实体一行、字段顺序固定地吐出来，外部程序能**定位具体实体**。
    reg.add_command(
        "scene.dump",
        "结构化转储场景（含多选列表与 #stats 摘要，一行一个实体）：scene.dump [最多条数]",
        |ctx, args| {
            let limit: usize = args
                .first()
                .and_then(|s| s.parse().ok())
                .unwrap_or(64);
            let all = crate::engine::scene_io::dump_lines(ctx.scene);
            let shown: Vec<&str> = all.iter().take(limit).map(|s| s.as_str()).collect();
            let sel = ctx.selected_ids();
            let sel_str = if sel.is_empty() {
                "-".to_string()
            } else {
                sel.iter()
                    .map(|id| format!("#{}", ctx.scene.index_of(*id)))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            let stats_line = format!("#stats {}", ctx_scene_stats(ctx).format_kv());
            let body = if shown.is_empty() {
                stats_line
            } else {
                format!("{} ; {stats_line}", shown.join(" ; "))
            };
            Ok(format!(
                "entities={} shown={} selected={sel_str} | {body}",
                ctx.scene.len(),
                shown.len()
            ))
        },
    );

    // 「对准选中实体」：算出 (eye, yaw, pitch) 并通过 `ctx` 交给 App 应用。
    // 相机不在 `Scene` 里，所以这里只**算**不**设** —— 与 `selection` / `tree_filter` 同一套模式。
    reg.add_command(
        "editor.focus",
        "把相机对准选中实体：editor.focus [距离米]",
        |ctx, args| {
            let dist: f32 = args
                .first()
                .and_then(|s| s.parse().ok())
                .unwrap_or(6.0);
            let sel = ctx.selection.ok_or_else(|| "没有选中实体".to_string())?;
            let world_pos = ctx
                .scene
                .world_matrix(sel)
                .map(|m| m.w_axis.truncate())
                .map_err(|_| "选中实体句柄失效".to_string())?;
            let view = ctx.view.ok_or_else(|| "当前没有相机视角".to_string())?;
            let (eye, yaw, pitch) =
                crate::engine::editor::focus_params(world_pos, &view, dist);
            ctx.focus_to = Some((eye, yaw, pitch));
            Ok(format!(
                "focus #{} eye=({:.2},{:.2},{:.2}) yaw={:.1}° pitch={:.1}°",
                ctx.scene.index_of(sel),
                eye.x,
                eye.y,
                eye.z,
                yaw.to_degrees(),
                pitch.to_degrees()
            ))
        },
    );

    // ---- 波次：读与写（P6 的"播放态波次仍能刷出"要有可判定的入口）----
    //
    // 光有"实体数"看不出波次在推进（每波都是 255 人，清了再刷），
    // 所以必须能**读波次号**、也**能主动推进**，否则外部无法验证这条性质。
    reg.add_command(
        "wave.info",
        "报告波次状态：wave.info",
        |ctx, _args| {
            let (w, n, t) = ctx.wave_info.ok_or_else(|| "玩法层未就绪".to_string())?;
            Ok(format!("wave={w} npcs={n} next_in={t:.1}s"))
        },
    );
    reg.add_command(
        "wave.spawn",
        "立即刷第 N 波：wave.spawn <N>",
        |ctx, args| {
            let n: u32 = args
                .first()
                .ok_or_else(|| "缺波次号".to_string())?
                .parse()
                .map_err(|_| "波次号不是整数".to_string())?;
            ctx.wave_spawn = Some(n);
            Ok(format!("wave_spawn_requested {n}"))
        },
    );

    reg.add_command(
        "npc.dump",
        "转储 NPC AI 状态与当前选中的骨骼动画 clip：npc.dump [最多条数]",
        |ctx, args| {
            let limit: usize = args
                .first()
                .and_then(|s| s.parse().ok())
                .unwrap_or(32)
                .clamp(1, 256);
            let clip_refs: Vec<&str> = ctx.soldier_clips.iter().map(String::as_str).collect();
            let mut rows = Vec::with_capacity(ctx.npc_states.len().min(limit));
            for &(id, st) in ctx.npc_states.iter().take(limit) {
                let (clip, fallback) = crate::engine::anim::select_npc_clip_for_state(st, &clip_refs);
                rows.push(format!(
                    "id={id} state={st:?} clip={clip} t={:.4} fallback={fallback}",
                    ctx.anim_clock
                ));
            }
            let body = if rows.is_empty() {
                "-".to_string()
            } else {
                rows.join(" ; ")
            };
            Ok(format!(
                "npcs={} clips=[{}] t={:.4} | {body}",
                ctx.npc_states.len(),
                ctx.soldier_clips.join(","),
                ctx.anim_clock
            ))
        },
    );

    reg.add_command(
        "npc.focus",
        "将自由相机对准第 i 个 NPC（仅切换观察视角，不中断仿真推进）：npc.focus [序号=0]",
        |ctx, args| {
            let idx: usize = args
                .first()
                .map(|s| s.parse::<usize>().map_err(|_| "NPC 序号必须是非负整数".to_string()))
                .transpose()?
                .unwrap_or(0);
            if ctx.npc_states.is_empty() {
                return Err("当前无存活 NPC".to_string());
            }
            if idx >= ctx.npc_states.len() {
                return Err(format!("NPC 序号越界: {idx} >= {}", ctx.npc_states.len()));
            }
            ctx.npc_focus_idx = Some(idx);
            Ok(format!("npc_focus #{idx} id={}", ctx.npc_states[idx].0))
        },
    );

    reg.add_command(
        "npc.state",
        "直接设定第 i 只 NPC 的 AI 状态（预览/取证；正常玩法会被感知重算）：npc.state <i> <Idle|Patrol|Chase|Attack>",
        |ctx, args| {
            let idx: usize = args
                .first()
                .ok_or_else(|| "缺 NPC 序号".to_string())?
                .parse()
                .map_err(|_| "NPC 序号必须是非负整数".to_string())?;
            let raw = args.get(1).ok_or_else(|| "缺状态名".to_string())?;
            let state = crate::engine::world::NpcState::from_name(raw)
                .ok_or_else(|| format!("未知状态: {raw}（可选 Idle/Patrol/Chase/Attack）"))?;
            if ctx.npc_states.is_empty() {
                return Err("当前无存活 NPC".to_string());
            }
            if idx >= ctx.npc_states.len() {
                return Err(format!("NPC 序号越界: {idx} >= {}", ctx.npc_states.len()));
            }
            let id = if true { // npc_state_cmd
                ctx.npc_state_req = Some((idx, state));
                ctx.npc_states[idx].0
            } else {
                0
            };
            Ok(format!("npc_state #{idx} id={id} -> {state:?}"))
        },
    );

    reg.add_command(
        "render.shot",
        "请求在本帧渲染后截图保存为 PNG：render.shot <路径>",
        |ctx, args| {
            let raw = args.first().ok_or_else(|| "缺截图路径".to_string())?;
            if raw.contains("..") || !raw.ends_with(".png") {
                return Err("截图路径必须以 .png 结尾且不含 '..'".to_string());
            }
            if !(raw.starts_with("/tmp/")
                || raw.starts_with("logs/")
                || raw.starts_with("screenshots/"))
            {
                return Err("截图路径只允许落在 /tmp/、logs/ 或 screenshots/".to_string());
            }
            ctx.shot_request = Some((*raw).to_string());
            Ok(format!("shot_queued {raw}"))
        },
    );

    // 自省命令（第 30 批）：`help [前缀]` 按前缀筛出命令 + 用法（单行 ` | ` 分隔）。
    // `plugin.list` 一次吐全部命令；这条让 AI / 编辑器按前缀查询（如 `help scene.`）。
    reg.add_command(
        "help",
        "自省命令表：help [前缀]（如 help scene. / help scene.spawn）",
        |ctx, args| {
            if args.len() > 1 {
                return Err("用法：help [前缀]".to_string());
            }
            let prefix = args.first().map(|s| s.trim()).unwrap_or("");
            let Some(reg) = ctx.registry else {
                return Err("help: 注册表未接入（PluginCtx.registry 为空）".to_string());
            };
            let rows = help_rows(reg.command_help(), prefix);
            if rows.is_empty() {
                return Err(format!("help: 没有匹配前缀的命令：{prefix}"));
            }
            Ok(format!(
                "commands={} prefix={prefix} | {}",
                rows.len(),
                rows.join(" | ")
            ))
        },
    );
    // 自描述命令：编辑器面板与 AI 接口都靠它发现"这个引擎能做什么"。
    // 它必须真的把 help 与插件名打出来 —— 否则 help 字段就只是装饰。
    // 第 49 批（E3 工具化：AIPC 批量回执）：一条命令里按独立 `;` token 顺序执行多条命令。
    // 外层不记撤销（`track` 排除），内层每条命令各自走 `run_command` 的撤销记录 ⇒ 语义与逐条发送一致。
    reg.add_command(
        "plugin.batch",
        "批量执行命令（`;` 分词分隔，逐步记撤销）：plugin.batch <cmd> [args] ; <cmd> [args] ...",
        |ctx, args| {
            let reg = ctx
                .registry
                .ok_or_else(|| "plugin.batch 需要注册表（ctx.registry 为空）".to_string())?;
            let mut steps: Vec<Vec<&str>> = Vec::new();
            let mut cur: Vec<&str> = Vec::new();
            for tok in args {
                if *tok == ";" {
                    if !cur.is_empty() {
                        steps.push(std::mem::take(&mut cur));
                    }
                } else {
                    cur.push(*tok);
                }
            }
            if !cur.is_empty() {
                steps.push(cur);
            }
            if steps.is_empty() {
                return Err("用法：plugin.batch <cmd> [args] ; <cmd> [args] ...".to_string());
            }
            let mut outs: Vec<String> = Vec::with_capacity(steps.len());
            for (i, step) in steps.iter().enumerate() {
                let inner = step[0];
                if inner == "plugin.batch" {
                    return Err(format!("batch: 第 {} 步不允许嵌套 plugin.batch", i + 1));
                }
                let argv = &step[1..];
                match reg.run_command(inner, argv, ctx) {
                    Ok(out) => outs.push(out),
                    Err(e) => {
                        return Err(format!(
                            "batch: 第 {} 步 {inner} 失败：{e}（前 {} 步已执行）",
                            i + 1,
                            i
                        ));
                    }
                }
            }
            Ok(format!("batch: {} 步 OK：{}", steps.len(), outs.join(" ; ")))
        },
    );
    reg.add_command("plugin.list", "列出已注册插件与命令", |_ctx, _args| {
        Ok(String::from("SELF"))
    });
}

/// 启动安装内置插件：`plugins/<name>/plugin.toml` 的 `enabled` 决定装不装，
/// 已装插件的 `commands` / `asset_types` 声明必须真的注册到了注册表里。
///
/// - 清单目录不存在 ⇒ 空清单 = 全部内置插件默认启用（向后兼容）；
/// - 清单里写了未知的内置插件名 ⇒ Err（防止拼错名字以为禁用了某个插件）；
/// - `enabled = false` ⇒ 不装该插件，也不做声明校验（它的命令本来就不该在表里）；
/// - 声明校验失败 ⇒ Err（调用方按 fail-closed 丢弃整个半成品注册表）。
pub fn install_builtin_plugins(
    reg: &mut PluginRegistry,
    plugins_dir: &std::path::Path,
) -> Result<Vec<String>, String> {
    let manifests = crate::engine::plugin_manifest::load_manifests(plugins_dir)?;
    for m in &manifests {
        if m.name != "debug" {
            return Err(format!(
                "未知的内置插件名：{}（plugins/{}/plugin.toml）",
                m.name, m.name
            ));
        }
    }
    let mut installed: Vec<String> = Vec::new();
    let enabled = if true { // manifest_enabled_gate
        manifests
            .iter()
            .find(|m| m.name == "debug")
            .map(|m| m.enabled)
            .unwrap_or(true)
    } else {
        true
    };
    if enabled {
        reg.install(&mut DebugPlugin);
        installed.push("debug".to_string());
    }
    for m in &manifests {
        if m.enabled && installed.iter().any(|n| *n == m.name) {
            crate::engine::plugin_manifest::validate_declaration(m, reg)?;
        }
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    /// 🔴 **`editor.filter` 必须真改状态**，不许只回一句 `filter=all`。
    ///
    /// 第一版就是这样：只 `emit` 一行、返回 `filter=all`，而场景里什么都没变 ——
    /// 命令说成功、面板没变，是最坏的一类谎报。判据直接看 `ctx.tree_filter`。
    ///
    /// 反向验证：把 `ctx.tree_filter = f;` 删掉（只返回字符串）⇒ 红。
    #[test]
    fn editor_filter_command_actually_changes_the_state() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        assert_eq!(
            ctx.tree_filter,
            crate::engine::editor::TreeFilter::Editable,
            "默认应是 editable（编辑器的工作对象）"
        );
        reg.run_command("editor.filter", &["all"], &mut ctx)
            .expect("应成功");
        assert_eq!(
            ctx.tree_filter,
            crate::engine::editor::TreeFilter::All,
            "命令必须真的改掉状态"
        );
        reg.run_command("editor.filter", &["editable"], &mut ctx)
            .expect("应成功");
        assert_eq!(ctx.tree_filter, crate::engine::editor::TreeFilter::Editable);
        // 非法口径要报错，且不许改状态
        assert!(reg.run_command("editor.filter", &["bogus"], &mut ctx).is_err());
        assert_eq!(ctx.tree_filter, crate::engine::editor::TreeFilter::Editable);
    }


    /// 🔴 **只读镜像实体不许被命令改**：报错要**说明原因**，且场景不变。
    ///
    /// 反向验证：把 `reject_readonly` 的调用删掉 ⇒ 命令成功、位置被改，红。
    #[test]
    fn readonly_entities_reject_edits_with_a_clear_reason() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let id = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        scene.set_readonly(id, true).unwrap();
        let before = scene.local(id).unwrap().translation;

        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.selection = Some(id);
        let err = reg
            .run_command("scene.set", &["9", "9", "9"], &mut ctx)
            .expect_err("改只读实体必须失败");
        assert!(err.contains("只读"), "错误里要说明是只读实体：{err}");
        assert!(
            (ctx.scene.local(id).unwrap().translation - before).length() < 1e-6,
            "失败时不许改场景"
        );
        // 删除同样被拒绝（否则镜像实体被删掉，玩法层下一帧又建一个，实体越积越多）
        assert!(reg.run_command("scene.despawn", &[], &mut ctx).is_err());
        assert!(ctx.scene.local(id).is_ok(), "实体必须还在");
    }


    /// 🔴 **删除要级联，且必须能被撤销回来**：
    /// 删上一级实体连子实体一起走；`scene.undo` 之后实体数回到删除前、字段也回来。
    ///
    /// 反向验证：把 `scene.despawn` 换成 `scene.visible 0`（只藏不删）⇒ 实体数不变，红。
    #[test]
    fn despawn_cascades_and_undo_restores() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let (root, child, other) = {
            let ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let root = ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
            let child = ctx.scene.spawn(Some(root), crate::engine::scene::Transform::IDENTITY);
            let other = ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
            (root, child, other)
        };
        let _ = (child, other);
        assert_eq!(scene.len(), 3);

        // 删上一级：子要跟着走
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.selection = Some(root);
            let msg = reg
                .run_command("scene.despawn", &[], &mut ctx)
                .expect("删除应成功");
            assert!(msg.contains("共 2 个"), "应删掉上一级+子两个：{msg}");
            assert_eq!(ctx.selection, None, "删完必须清空选中（句柄已失效）");
        }
        assert_eq!(scene.len(), 1, "只剩无关的那一个");

        // 撤销：三个实体全回来
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.undo", &[], &mut ctx).expect("撤销");
        }
        assert_eq!(scene.len(), 3, "撤销后实体数必须回到 3");
    }

    /// 没有选中时删除必须**报错**，不许猜一个实体去删。
    #[test]
    fn despawn_without_selection_is_an_error() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        assert!(
            reg.run_command("scene.despawn", &[], &mut ctx).is_err(),
            "没选中必须报错"
        );
        assert_eq!(ctx.scene.len(), 1, "报错时不许动场景");
    }


    /// 🔴 **P5 的严格核对**：`spawn → set → nudge → scale → save → load_into` 之后，
    /// **每个实体的每个字段逐一相等**（平移 / 旋转 / 缩放 / 上一层 / 可见性 / 网格）。
    ///
    /// 为什么不比 TOML 文本：文本相等能证明"存盘读回一致"，但不能证明"字段都对"——
    /// 两者都丢了同一个字段时，文本照样相等。这里比的是**字段值**。
    ///
    /// 反向验证：把 `apply_to` 里搬网格那两行删掉 ⇒ 网格字段不等，红。
    #[test]
    fn ai_roundtrip_matches_every_field_of_every_entity() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let path = std::env::temp_dir().join("steel_front_p5_roundtrip.toml");
        let path_s = path.to_string_lossy().to_string();

        // 通过命令表做全套改动（与 AI 接口同一条路）
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            // 视角：`gizmo.rotate` 要它（先摆好相机，再让实体出现在相机前方）
            ctx.view = Some(crate::engine::gizmo::ViewInfo {
                eye: glam::Vec3::new(0.0, 0.0, 5.0),
                forward: glam::Vec3::new(0.0, 0.0, -1.0),
                right: glam::Vec3::X,
                up: glam::Vec3::Y,
                half_fov_y: std::f32::consts::FRAC_PI_4,
                aspect: 1.0,
            });
            reg.run_command("scene.spawn", &[], &mut ctx).expect("spawn");
            // 🔴 必须**真的转一下**：不转的话"旋转字段相等"是恒真的
            // （注入 `rotation: IDENTITY` 居然是绿的 —— 因为两边都是恒等）。
            reg.run_command("scene.set", &["0", "0", "0"], &mut ctx).expect("set0");
            reg.run_command("gizmo.rotate", &["0.2", "0", "0", "0.2"], &mut ctx)
                .expect("rotate");
            // 第二条：证明多实体的字段也逐一对比（不是只有一条时凑巧相等）
            reg.run_command("scene.spawn", &[], &mut ctx).expect("spawn2");
            reg.run_command("scene.set", &["1.5", "-2.25", "3"], &mut ctx)
                .expect("set");
            reg.run_command("scene.nudge", &["Z", "4"], &mut ctx)
                .expect("nudge");
            reg.run_command("gizmo.scale", &["X", "1.0"], &mut ctx)
                .expect("scale");
            // 🔴 这两个字段必须**在测试里真的被设过**，否则"逐字段相等"覆盖不到它们
            // （第一版就是没设，注入"不搬网格/不搬可见性"居然然都绿）。
            reg.run_command("scene.mesh", &["assets/props/barrel_metal.glb"], &mut ctx)
                .expect("mesh");
            reg.run_command("scene.visible", &["0"], &mut ctx)
                .expect("visible");
            reg.run_command("scene.save", &[&path_s], &mut ctx)
                .expect("save");
        }

        // 逐字段快照
        #[derive(Debug, PartialEq)]
        struct Snap {
            t: glam::Vec3,
            r: glam::Quat,
            s: glam::Vec3,
            visible: bool,
            mesh: Option<String>,
            parent: Option<usize>,
        }
        let snap = |sc: &Scene| -> Vec<Snap> {
            sc.iter_alive()
                .map(|(id, local)| Snap {
                    t: local.translation,
                    r: local.rotation,
                    s: local.scale,
                    visible: sc.is_visible(id),
                    mesh: sc.mesh_of(id),
                    parent: sc.parent(id).ok().flatten().map(|p| sc.index_of(p)),
                })
                .collect()
        };
        let before = snap(&scene);
        assert!(before.len() >= 2, "至少要有根与新建实体");

        // 读回到**同一个**场景（AI 的实际用法）
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.load_into", &[&path_s], &mut ctx)
                .expect("load_into");
        }
        let after = snap(&scene);
        assert_eq!(before.len(), after.len(), "实体数必须一致");
        // 🔴 四元数**不能要求逐位相等**：`from_toml` 读回时会 `normalize()`（刻意行为 ——
        // 场景文件可能被手工编辑，非单位四元数必须被拉回），而 normalize 会动最后一位
        // （实测 `0.70710677` → `0.7071068`）。这条是我用"注入 rotation: IDENTITY"做正对照时
        // 顺手发现的：判据一开始就在比较浮点位，只是恰好没转过东西所以没暴露。
        //
        // 所以分两层判：
        //   ① 数值层：平移/缩放/旋转都用 1e-6 容差（这才是"字段相等"的合理口径）；
        //   ② 结构层：上一层 / 可见性 / 网格必须**完全相等**（它们是离散值，没有精度问题）。
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            assert!(
                (a.t - b.t).length() < 1e-6,
                "第 {i} 个实体的平移不等：{:?} vs {:?}",
                a.t,
                b.t
            );
            assert!(
                (a.s - b.s).length() < 1e-6,
                "第 {i} 个实体的缩放不等：{:?} vs {:?}",
                a.s,
                b.s
            );
            assert!(
                (a.r.normalize().to_array())
                    .iter()
                    .zip(b.r.normalize().to_array().iter())
                    .map(|(x, y)| (x - y).abs())
                    .fold(0.0f32, f32::max)
                    < 1e-6,
                "第 {i} 个实体的旋转不等：{:?} vs {:?}",
                a.r,
                b.r
            );
            assert_eq!(a.visible, b.visible, "第 {i} 个实体的可见性不等");
            assert_eq!(a.mesh, b.mesh, "第 {i} 个实体的网格不等");
            assert_eq!(a.parent, b.parent, "第 {i} 个实体的上一层不等");
        }
        std::fs::remove_file(&path).ok();
    }


    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Mutex;

    static ORDER: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    /// 🔴 **命令级的撤销链路**：改 → 撤销 → 场景回到原状（走命令表，与编辑器/AI 同一条路）。
    ///
    /// 反向验证：把 `run_command` 里的 `ctx.undo.record(before)` 删掉 ⇒ 撤销栈永远是空的，红。
    #[test]
    fn command_level_undo_restores_the_previous_scene() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let id = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let before = crate::engine::scene_io::to_toml(&scene).unwrap();
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.selection = Some(id);
            reg.run_command("scene.set", &["3", "4", "5"], &mut ctx)
                .expect("设置应成功");
            assert_eq!(ctx.undo.past_len(), 1, "改一次应记一步");
        }
        assert_ne!(
            crate::engine::scene_io::to_toml(&scene).unwrap(),
            before,
            "改动应真的落到场景里"
        );
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.undo", &[], &mut ctx).expect("撤销应成功");
        }
        assert_eq!(
            crate::engine::scene_io::to_toml(&scene).unwrap(),
            before,
            "撤销后必须回到改动前的逐字节状态"
        );
    }

    /// 🔴 **只读命令不许压栈**：否则用户按两次撤销却什么都没变。
    ///
    /// 反向验证：把 `after != before` 判断去掉（改成总是 record）⇒ 第一步就记了，红。
    #[test]
    fn read_only_commands_do_not_push_undo_steps() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("scene.count", &[], &mut ctx).expect("应成功");
        reg.run_command("plugin.list", &[], &mut ctx).expect("应成功");
        assert_eq!(ctx.undo.past_len(), 0, "只读命令不许压栈");
    }

    fn sys_a(_ctx: &mut PluginCtx<'_>) {
        ORDER.lock().unwrap().push("a");
    }
    fn sys_b(_ctx: &mut PluginCtx<'_>) {
        ORDER.lock().unwrap().push("b");
    }
    fn sys_c(_ctx: &mut PluginCtx<'_>) {
        ORDER.lock().unwrap().push("c");
    }

    /// 🔴 系统必须按**阶段顺序**执行，而不是按注册顺序。
    ///
    /// 注册顺序刻意打乱（PreRender 先注册、PreUpdate 最后注册），执行顺序仍须是
    /// `pre → update → post → pre_render`。反向验证：把 `run_frame` 改成按注册顺序遍历
    /// ⇒ 立刻红（顺序会变成 c,a,b）。
    #[test]
    fn plugin_systems_run_in_phase_order() {
        ORDER.lock().unwrap().clear();
        let mut reg = PluginRegistry::new();
        reg.add_system(Phase::PreRender, "c", sys_c);
        reg.add_system(Phase::Update, "a", sys_a);
        reg.add_system(Phase::PostUpdate, "b", sys_b);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_frame(&mut ctx);
        assert_eq!(
            *ORDER.lock().unwrap(),
            vec!["a", "b", "c"],
            "阶段顺序必须是 update → post_update → pre_render（与注册顺序无关）"
        );
    }

    /// 🔴 命令表是**唯一入口**：按名字查得到、参数照传、错误要带出已注册清单。
    /// 反向验证：把 `run_command` 改成"只认第一条"⇒ 第二条查不到会红。
    #[test]
    fn plugin_command_lookup_is_by_name_and_reports_failures() {
        let mut reg = PluginRegistry::new();
        static HITS: AtomicU32 = AtomicU32::new(0);
        fn take(_ctx: &mut PluginCtx<'_>, args: &[&str]) -> Result<String, String> {
            HITS.fetch_add(1, Ordering::Relaxed);
            Ok(format!("n={}", args.len()))
        }
        reg.add_command("t.a", "第一个", take);
        reg.add_command("t.b", "第二个", |_c, _a| Ok("b".to_string()));
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        assert_eq!(reg.command_names(), vec!["t.a", "t.b"]);
        assert_eq!(reg.run_command("t.a", &["x", "y"], &mut ctx), Ok("n=2".to_string()));
        assert_eq!(HITS.load(Ordering::Relaxed), 1);
        let err = reg.run_command("nope", &[], &mut ctx).unwrap_err();
        assert!(err.contains("没有这条命令：nope"), "错误要可读：{err}");
        assert!(err.contains("t.a"), "错误里要列出已注册命令：{err}");
    }

    /// 🔴 **AI 命令链：spawn → drag → save → load，字段逐一相等**（目标里的验收口径）。
    ///
    /// 这条把"命令表"和"存盘"串起来测，而不是各自测各自的：真实用法就是一条命令接着
    /// 一条命令（中间可能隔好几帧），所以**选中项必须跨命令存活** ——
    /// 曾经写成"每帧都重置成玩家"，结果 `spawn` 之后 `drag` 把玩家拖走了、
    /// 新实体留在原点：**两条命令的回执都对，存盘文件里是错的**。
    ///
    /// 反向验证：把 `scene.spawn` 里 `ctx.selection = Some(id)` 删掉 ⇒ drag 落到玩家身上，
    /// 读回来的 `t` 是 0 而断言要 4.0，立刻红。
    #[test]
    fn ai_command_chain_spawn_drag_save_load_roundtrips() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let path = std::env::temp_dir().join("steel_front_aipc_chain.toml");
        let path_str = path.to_string_lossy().to_string();
        {
            let mut undo = crate::engine::undo::UndoStack::new(64);
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let r = reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            assert!(r.contains("entities=1"), "spawn 回执：{r}");
            assert!(ctx.selection.is_some(), "spawn 必须接管选中项");
            let r = reg
                .run_command("gizmo.drag", &["Z", "0", "4.0"], &mut ctx)
                .unwrap();
            assert!(r.contains("delta=4.0000"), "drag 回执：{r}");
            let r = reg
                .run_command("scene.save", &[&path_str], &mut ctx)
                .unwrap();
            assert!(r.contains("entities=1"), "save 回执：{r}");
        }
        // 读回并核对字段（用的是命令背后同一个函数）
        let text = std::fs::read_to_string(&path).unwrap();
        let (back, map) = crate::engine::scene_io::from_toml(&text).unwrap();
        let (_, handle) = map[0];
        let t = back.local(handle).unwrap().translation;
        assert!((t.z - 4.0).abs() < 1e-6, "读回的 z 应为 4.0，实际 {t:?}");
        assert_eq!(t.x, 0.0);
        assert_eq!(t.y, 0.0);
        let _ = std::fs::remove_file(&path);
    }

    /// 内置调试插件必须真的注册上（否则 `RV3D_PLUGIN_CMD` 那条链路是空的）。
    #[test]
    fn debug_plugin_registers_commands_and_system() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        assert_eq!(reg.plugin_names(), &["debug"]);
        let names = reg.command_names();
        for need in ["scene.count", "scene.spawn", "plugin.list"] {
            assert!(names.contains(&need), "缺少命令 {need}：{names:?}");
        }
        // 命令真的能改场景：spawn 之后实体数 +1
        let mut scene = Scene::new();
        {
            let mut undo = crate::engine::undo::UndoStack::new(64);
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let _ = reg.run_command("scene.count", &[], &mut ctx).unwrap();
        }
        let before = scene.len();
        {
            let mut undo = crate::engine::undo::UndoStack::new(64);
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let _ = reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        }
        assert_eq!(scene.len(), before + 1, "scene.spawn 必须真的建实体");
    }

    /// 🔴 任务 1 单测 A：经命令表设 `tint`/`emissive` 后撤销 ⇒ 属性回初值且 `EntityId` generation 递增。
    ///
    /// 反向验证：在 `scene.undo` 里把 `crate::engine::scene_io::apply_to(ctx.scene, &prev)` 改成 `Ok::<usize, crate::engine::scene_io::SaveError>(ctx.scene.len())` ⇒ 撤销变成空操作、值与代号都不变，红。
    #[test]
    fn inspector_material_edit_and_undo_restores_value_and_bumps_generation() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let orig_id = ctx.selection.expect("spawn 必须接管选中");
        let orig_idx = ctx.scene.index_of(orig_id);
        let orig_gen = ctx.scene.generation_of(orig_id);
        assert_eq!(ctx.scene.tint_of(orig_id).unwrap(), crate::engine::scene::DEFAULT_TINT);
        assert_eq!(ctx.scene.emissive_of(orig_id).unwrap(), 0.0);

        reg.run_command("scene.set_tint", &["0.9", "0.2", "0.1"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_emissive", &["4.25"], &mut ctx)
            .unwrap();
        assert_eq!(ctx.scene.tint_of(orig_id).unwrap(), [0.9, 0.2, 0.1]);
        assert_eq!(ctx.scene.emissive_of(orig_id).unwrap(), 4.25);

        // 连撤两次回到初值（每次 apply_to 清空重建都会让槽位 generation +1）
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();

        assert!(
            ctx.scene.tint_of(orig_id).is_err(),
            "撤销重建后旧 EntityId 句柄必须失效"
        );
        let (restored_id, _) = ctx
            .scene
            .iter_alive()
            .find(|(id, _)| ctx.scene.index_of(*id) == orig_idx)
            .expect("原下标实体应已按初始快照重建");
        let new_gen = ctx.scene.generation_of(restored_id);
        assert_ne!(new_gen, orig_gen, "撤销后 EntityId generation 必须变化");
        assert!(new_gen > orig_gen, "generation 应递增：{orig_gen} -> {new_gen}");
        assert_eq!(
            ctx.scene.tint_of(restored_id).unwrap(),
            crate::engine::scene::DEFAULT_TINT,
            "撤销两次后材质 tint 必须回到初值"
        );
        assert_eq!(
            ctx.scene.emissive_of(restored_id).unwrap(),
            0.0,
            "撤销两次后自发光必须回到 0.0"
        );
    }

    fn scene_dump_hash(scene: &Scene) -> u64 {
        let text = crate::engine::scene_io::dump_lines(scene).join("\n");
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in text.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// 🔴 任务 2 工程往返：`project.save` → `project.load` ⇒ `dump_lines` 哈希与保存前逐字节一致。
    #[test]
    fn project_save_and_load_roundtrips_dump_lines_hash_identically() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let path = std::env::temp_dir().join("steel_front_project_roundtrip.toml");
        let path_s = path.to_string_lossy().to_string();

        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            reg.run_command("scene.set", &["1.5", "0.75", "-2.25"], &mut ctx)
                .unwrap();
            reg.run_command("scene.set_tint", &["0.875", "0.125", "0.5"], &mut ctx)
                .unwrap();
            reg.run_command("scene.set_emissive", &["2.75"], &mut ctx)
                .unwrap();
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            reg.run_command("scene.visible", &["0"], &mut ctx).unwrap();
            reg.run_command("project.save", &[&path_s], &mut ctx)
                .unwrap();
        }
        let saved_lines = crate::engine::scene_io::dump_lines(&scene);
        let saved_hash = scene_dump_hash(&scene);

        // 把当前场景破坏后再经 project.load 恢复
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            reg.run_command("scene.set", &["99", "99", "99"], &mut ctx)
                .unwrap();
        }
        assert_ne!(scene_dump_hash(&scene), saved_hash);

        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("project.load", &[&path_s], &mut ctx)
                .unwrap();
            assert!(ctx.selection.is_none(), "project.load 应清空旧选中句柄");
            // 坏文件再尝试加载一次：必须报错且当前场景哈希不许动
            let bad = reg.run_command(
                "project.load",
                &["/tmp/steel_front_nonexistent_cmd_999.toml"],
                &mut ctx,
            );
            assert!(bad.is_err());
        }
        assert_eq!(crate::engine::scene_io::dump_lines(&scene), saved_lines);
        assert_eq!(scene_dump_hash(&scene), saved_hash);
        let _ = std::fs::remove_file(&path);
    }

    /// 🔴 任务 1 变换与太阳撤销：改 `scene.set_transform` 与 `scene.set_sun` 均进入撤销栈，
    /// 撤销后回到初值，且实体重建使 `EntityId` generation 递增。
    ///
    /// 反向验证：在 `scene.undo` 里把 `crate::engine::scene_io::apply_to(ctx.scene, &prev)` 改成 `let n = ctx.scene.len();`（空操作） ⇒ 撤销后位置不变，断言红。
    #[test]
    fn transform_and_sun_edit_undo_restores_initial_values_and_increments_generation() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let orig_id = ctx.selection.unwrap();
        let orig_idx = ctx.scene.index_of(orig_id);
        let orig_gen = ctx.scene.generation_of(orig_id);
        let orig_local = ctx.scene.local(orig_id).unwrap();

        let idx_s = orig_idx.to_string();
        reg.run_command(
            "scene.set_transform",
            &[&idx_s, "12.5", "2.0", "-7.25", "1.125"],
            &mut ctx,
        )
        .unwrap();
        let edited = ctx.scene.local(orig_id).unwrap();
        assert!((edited.translation - glam::Vec3::new(12.5, 2.0, -7.25)).length() < 1e-6);
        let (yaw_after, _, _) = edited.rotation.to_euler(glam::EulerRot::YXZ);
        assert!((yaw_after - 1.125).abs() < 1e-5);

        let before_sun_hash = scene_dump_hash(ctx.scene);
        reg.run_command("scene.set_sun", &["45.0", "12.0"], &mut ctx)
            .unwrap();
        assert_eq!(ctx.scene.sun(), Some((45.0, 12.0)));
        assert_ne!(
            scene_dump_hash(ctx.scene),
            before_sun_hash,
            "设置太阳角必须让 dump_lines 哈希变化"
        );

        // 先撤一步：太阳角回到 None，变换仍在编辑后状态
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.sun(), None, "撤销后太阳角必须回到初值 None");

        // 再撤一步：实体位置与朝向回到初值，且旧句柄失效 / 新 generation 递增
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert!(
            ctx.scene.local(orig_id).is_err(),
            "撤销重建后旧 EntityId 必须失效"
        );
        let (restored_id, restored_local) = ctx
            .scene
            .iter_alive()
            .find(|(id, _)| ctx.scene.index_of(*id) == orig_idx)
            .expect("原实体应已恢复");
        let new_gen = ctx.scene.generation_of(restored_id);
        assert!(new_gen > orig_gen, "generation 必须递增：{orig_gen} -> {new_gen}");
        assert_eq!(
            restored_local.translation, orig_local.translation,
            "撤销后位置必须回到初值"
        );
        assert_eq!(
            restored_local.rotation, orig_local.rotation,
            "撤销后旋转必须回到初值"
        );
    }

    /// 🔴 任务 1 层级命令、成环拒绝与存盘往返：`scene.set_parent` 拒绝成环且哈希不变，重挂与解挂可撤销并可存盘恢复。
    ///
    /// 反向验证：在 `scene.rs` 里把 `if c == child {` 改成 `if false {` ⇒ A->B->A 成环未被拒绝，断言红。
    #[test]
    fn set_parent_command_rejects_cycles_and_preserves_dump_hash() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let path = std::env::temp_dir().join("steel_front_parent_roundtrip.toml");
        let path_s = path.to_string_lossy().to_string();
        let (a, b, c) = {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            let a = ctx.selection.unwrap();
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            let b = ctx.selection.unwrap();
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            let c = ctx.selection.unwrap();
            (a, b, c)
        };
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("scene.set_transform", &["0", "4.0", "0.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_transform", &["1", "1.0", "0.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_transform", &["2", "0.5", "2.0", "0.0"], &mut ctx)
            .unwrap();

        let h0 = scene_dump_hash(ctx.scene);
        reg.run_command("scene.set_parent", &["1", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["2", "1"], &mut ctx).unwrap();
        let h_tree = scene_dump_hash(ctx.scene);
        assert_ne!(h_tree, h0, "建立层级后 dump_lines 哈希必须改变");
        assert_eq!(
            ctx.scene.world_matrix(c).unwrap().w_axis.truncate(),
            glam::Vec3::new(5.5, 2.0, 0.0)
        );

        // A->B->A 必须报 Err 且哈希完全不变
        let cyc = reg.run_command("scene.set_parent", &["0", "2"], &mut ctx);
        assert!(cyc.is_err(), "把根节点挂到后代下必须报错");
        assert_eq!(scene_dump_hash(ctx.scene), h_tree, "成环报错后场景哈希必须完全不变");
        assert_eq!(ctx.scene.parent(a).unwrap(), None);
        assert_eq!(ctx.scene.parent(b).unwrap(), Some(a));

        // 工程保存与加载必须逐项保留层级链
        reg.run_command("project.save", &[&path_s], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["2", "-1"], &mut ctx).unwrap();
        assert_ne!(scene_dump_hash(ctx.scene), h_tree);
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(scene_dump_hash(ctx.scene), h_tree, "撤销解除上层后哈希应复原");

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("project.load", &[&path_s], &mut ctx).unwrap();
        assert_eq!(scene_dump_hash(ctx.scene), h_tree, "project.load 必须逐项还原层级链");
        let _ = std::fs::remove_file(&path);
    }

    /// 🔴 任务 2 多选批量位移/着色与原子撤销：一次撤销回退全部 3 个实体且 `dump_lines` 哈希还原。
    ///
    /// 反向验证：在 `scene_io.rs` 里把 `for &(old, new) in map.iter() {` 改成 `for &(old, new) in map.iter().take(1) {` ⇒ 批量着色撤销只回退第一个实体，哈希回不到原值，红。
    #[test]
    fn multi_select_nudge_and_tint_many_appear_in_dump_and_undo_atomically() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        let init_pos = [
            (1.0f32, 0.0f32, 0.0f32),
            (2.0, 1.5, -1.0),
            (-3.0, 0.25, 4.5),
        ];
        for i in 0..3 {
            reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
            let id_s = i.to_string();
            reg.run_command(
                "scene.set_transform",
                &[
                    &id_s,
                    &init_pos[i].0.to_string(),
                    &init_pos[i].1.to_string(),
                    &init_pos[i].2.to_string(),
                ],
                &mut ctx,
            )
            .unwrap();
            reg.run_command("scene.set_tint", &["0.1", "0.2", "0.3"], &mut ctx)
                .unwrap();
        }

        reg.run_command("scene.select_many", &["0,1,2"], &mut ctx).unwrap();
        let dump_out = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert!(
            dump_out.contains("selected=#0,#1,#2"),
            "scene.dump 必须包含当前选择集：{dump_out}"
        );

        let h_before_tint = scene_dump_hash(ctx.scene);
        reg.run_command("scene.set_tint_many", &["0.9", "0.2", "0.1"], &mut ctx)
            .unwrap();
        assert_ne!(
            scene_dump_hash(ctx.scene),
            h_before_tint,
            "批量着色后 dump_lines 哈希必须变化"
        );
        for i in 0..3 {
            let e = ctx.scene.entity_at_index(i).unwrap();
            assert_eq!(ctx.scene.tint_of(e).unwrap(), [0.9, 0.2, 0.1]);
        }

        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(
            scene_dump_hash(ctx.scene),
            h_before_tint,
            "一次撤销后全部实体颜色与 dump_lines 哈希必须完整回到原值"
        );
        for i in 0..3 {
            let e = ctx.scene.entity_at_index(i).unwrap();
            assert_eq!(ctx.scene.tint_of(e).unwrap(), [0.1, 0.2, 0.3]);
        }

        reg.run_command("scene.select_many", &["0,1,2"], &mut ctx).unwrap();
        reg.run_command("scene.nudge", &["5.5", "-2.0", "1.25"], &mut ctx)
            .unwrap();
        for i in 0..3 {
            let e = ctx.scene.entity_at_index(i).unwrap();
            let p = ctx.scene.local(e).unwrap().translation;
            assert!(
                (p.x - (init_pos[i].0 + 5.5)).abs() < 1e-6
                    && (p.y - (init_pos[i].1 - 2.0)).abs() < 1e-6
                    && (p.z - (init_pos[i].2 + 1.25)).abs() < 1e-6
            );
        }

        // 一次撤销必须回退全部 3 个位置与材质（逐位相等）
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        for i in 0..3 {
            let e = ctx.scene.entity_at_index(i).unwrap();
            let p = ctx.scene.local(e).unwrap().translation;
            assert_eq!(p.x.to_bits(), init_pos[i].0.to_bits());
            assert_eq!(p.y.to_bits(), init_pos[i].1.to_bits());
            assert_eq!(p.z.to_bits(), init_pos[i].2.to_bits());
            assert_eq!(ctx.scene.tint_of(e).unwrap(), [0.1, 0.2, 0.3]);
        }
    }

    /// 🔴 任务 3 骨骼动画时间轴驱动：编辑态推进 10 帧哈希不变，播放态推进 10 帧必变，且可存取往返。
    ///
    /// 反向验证：在 `scene.rs` 里把 `anim.time += dt * anim.speed;` 改成 `anim.time += 0.0;` ⇒ 播放态推进 10 帧后哈希仍不变，红。
    #[test]
    fn anim_playback_steps_in_play_and_freezes_in_edit_with_roundtrip() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_anim", &["0", "rigAction", "0.25", "1.5"], &mut ctx)
            .unwrap();
        let e0 = ctx.scene.entity_at_index(0).unwrap();
        let a0 = ctx.scene.anim_of(e0).unwrap().expect("应写入动画状态");
        assert_eq!(a0.clip, "rigAction");
        assert_eq!(a0.time.to_bits(), 0.25f32.to_bits());
        assert_eq!(a0.speed.to_bits(), 1.5f32.to_bits());

        // 存盘读回逐位一致
        let toml = crate::engine::scene_io::to_toml(ctx.scene).unwrap();
        let (back, _) = crate::engine::scene_io::from_toml(&toml).unwrap();
        let b0 = back.entity_at_index(0).unwrap();
        let ab = back.anim_of(b0).unwrap().unwrap();
        assert_eq!(ab.clip, "rigAction");
        assert_eq!(ab.time.to_bits(), 0.25f32.to_bits());
        assert_eq!(ab.speed.to_bits(), 1.5f32.to_bits());

        // 编辑态推进 10 帧：time 不动、dump_lines 哈希不变
        let h_edit = scene_dump_hash(ctx.scene);
        for _ in 0..10 {
            ctx.scene.step_animations(false, 0.016);
        }
        assert_eq!(scene_dump_hash(ctx.scene), h_edit, "编辑态推进 10 帧后哈希必须完全不变");

        // 播放态推进 10 帧：time 推进且 dump_lines 哈希必须改变
        for _ in 0..10 {
            ctx.scene.step_animations(true, 0.016);
        }
        assert_ne!(scene_dump_hash(ctx.scene), h_edit, "播放态推进 10 帧后哈希必须变化");
        let a_after = ctx.scene.anim_of(e0).unwrap().unwrap();
        assert!(
            (a_after.time - 0.49).abs() < 1e-5,
            "10 帧 × 0.016 × 1.5 期望 t=0.49，实际 {}",
            a_after.time
        );
    }

    /// 🔴 第 8 批任务 2（合法性校验防污染）：导入缺失文件 / 非 GLB / 越界路径必须报错且场景 `dump_lines` 哈希丝毫不改。
    ///
    /// 反向验证：把 `asset.import` 里 `let info = crate::engine::scene_io::validate_and_inspect_glb_asset(args[0])?;`
    /// 改成不校验的占位 `GlbInspectReport` ⇒ 非法输入仍往 `Scene` 写入实体，实体数与哈希改变，断言红。
    #[test]
    fn asset_import_rejects_invalid_inputs_without_mutating_scene() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let before_hash = scene_dump_hash(ctx.scene);
        let before_len = ctx.scene.len();

        for bad in [
            "assets/props/not_exist_import_999.glb",
            "tools/fixtures/minimal_project.toml",
            "../outside_repo_asset.glb",
            "/tmp/definitely_outside_repo_999.glb",
        ] {
            let res = reg.run_command("asset.import", &[bad], &mut ctx);
            assert!(res.is_err(), "非法资产 {bad} 必须报错拒绝，实际 {res:?}");
            assert_eq!(ctx.scene.len(), before_len, "拒绝 {bad} 后实体数不能改变");
            assert_eq!(
                scene_dump_hash(ctx.scene),
                before_hash,
                "拒绝 {bad} 后 dump_lines 哈希必须原样不变"
            );
        }
    }

    /// 🔴 第 8 批任务 2（导入、路径相对化、包围盒对齐与存盘读回）：
    /// 1) 导入 `assets/props/barrel_metal.glb`：实体数 +1，顶点数(654)/索引数/包围盒与 `glb_probe.py` 一致；
    /// 2) 传入仓库内绝对路径也必须被相对化为 `assets/props/barrel_metal.glb`（无绝对前缀）；
    /// 3) `project.save` → 清空 → `project.load` 后路径、位置、旋转、tint 逐位相等，且可 `scene.undo`。
    ///
    /// 反向验证：在 `scene_io.rs` 的 `normalize_repo_asset_path` 里把相对化调用替换成 `Ok(raw.to_string())`
    /// ⇒ 绝对路径被直接写进 `Scene` 与工程文件，相对路径断言红。
    #[test]
    fn asset_import_relativizes_path_matches_glb_probe_and_roundtrips_exact() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        let r0 = reg
            .run_command(
                "asset.import",
                &["assets/props/barrel_metal.glb", "2.5", "0.25", "-4.0", "0.75"],
                &mut ctx,
            )
            .unwrap();
        assert_eq!(ctx.scene.len(), 1);
        assert!(r0.contains("verts=654"), "barrel 顶点数应为 654：{r0}");
        assert!(
            r0.contains("bbox=(-0.300,0.000,-0.302)..(0.300,0.881,0.302)"),
            "包围盒必须与 glb_probe.py 一致：{r0}"
        );

        let abs_barrel = std::env::current_dir()
            .unwrap()
            .join("assets/props/barrel_metal.glb");
        let abs_s = abs_barrel.to_string_lossy().into_owned();
        reg.run_command("asset.import", &[&abs_s, "-1.0", "0.0", "3.0"], &mut ctx)
            .unwrap();
        assert_eq!(ctx.scene.len(), 2);
        let e1 = ctx.scene.entity_at_index(1).unwrap();
        let stored_path = ctx.scene.mesh_of(e1).unwrap();
        assert_eq!(
            stored_path,
            "assets/props/barrel_metal.glb",
            "绝对路径导入后必须相对化进场景，实际 {stored_path}"
        );

        let save_path = std::env::temp_dir().join("steel_front_t2_import_roundtrip.toml");
        let save_s = save_path.to_string_lossy().into_owned();
        reg.run_command("project.save", &[&save_s], &mut ctx).unwrap();

        let saved_toml = std::fs::read_to_string(&save_path).unwrap();
        assert!(
            !saved_toml.contains(&abs_s),
            "存盘工程中绝不能出现绝对路径"
        );

        let e0 = ctx.scene.entity_at_index(0).unwrap();
        let tr0 = ctx.scene.local(e0).unwrap();
        let tint0 = ctx.scene.tint_of(e0).unwrap();

        reg.run_command("project.new", &["tmp_clear"], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 0);
        reg.run_command("project.load", &[&save_s], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 2);

        let loaded0 = ctx.scene.entity_at_index(0).unwrap();
        let ltr0 = ctx.scene.local(loaded0).unwrap();
        assert_eq!(
            ctx.scene.mesh_of(loaded0).as_deref(),
            Some("assets/props/barrel_metal.glb")
        );
        assert_eq!(
            ltr0.translation.to_array().map(f32::to_bits),
            tr0.translation.to_array().map(f32::to_bits)
        );
        assert_eq!(
            ltr0.rotation.to_array().map(f32::to_bits),
            tr0.rotation.to_array().map(f32::to_bits)
        );
        assert_eq!(
            ctx.scene.tint_of(loaded0).unwrap().map(f32::to_bits),
            tint0.map(f32::to_bits)
        );

        // 单次 undo 回退到清空态（刚 project.load 的前一步是 project.new）
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 0);
        let _ = std::fs::remove_file(&save_path);
    }

    /// 🔴 第 8 批任务 3（从零新建空工程）：
    /// `project.new` 清空为 0 实体、只写工程头与默认太阳、可存取逐字节同哈希，并停用程序化城市绘制。
    ///
    /// 反向验证：在 `project.new` 里把 `ctx.project_loaded = true;` 改成 `ctx.project_loaded = false;`
    /// ⇒ 新建空工程后运行期仍画程序化城市，本判据红。
    #[test]
    fn project_new_clears_to_header_only_roundtrips_and_disables_procedural_city() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 2);

        let out = reg.run_command("project.new", &["empty_studio"], &mut ctx).unwrap();
        assert!(out.contains("entities=0") && out.contains("version=1"));
        assert_eq!(ctx.scene.len(), 0);
        assert!(
            ctx.project_loaded,
            "project.new 必须启用自定义工程接管，否则仍会画程序化城市"
        );

        let lines = crate::engine::scene_io::dump_lines(ctx.scene);
        assert_eq!(
            lines,
            vec![
                "#global project=v1 name=empty_studio".to_string(),
                "#global sun=220,45".to_string(),
            ],
            "空工程 dump_lines 必须只含工程头两行：{lines:?}"
        );
        let dump_out = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert!(
            dump_out.starts_with("entities=0 "),
            "project.new 后 scene.dump 实体数必须为 0：{dump_out}"
        );

        let h_empty = scene_dump_hash(ctx.scene);
        let save_path = std::env::temp_dir().join("steel_front_t3_project_new.toml");
        let save_s = save_path.to_string_lossy().into_owned();
        reg.run_command("project.save", &[&save_s], &mut ctx).unwrap();

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        assert_ne!(scene_dump_hash(ctx.scene), h_empty);
        reg.run_command("project.load", &[&save_s], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 0);
        assert_eq!(
            scene_dump_hash(ctx.scene),
            h_empty,
            "空工程存盘读回后哈希必须完全一致"
        );

        // project.new 前有 2 个实体 ⇒ 撤销可回到之前的场景
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 1);
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 0);
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 2, "应能从 project.new 撤销回原场景");
        let _ = std::fs::remove_file(&save_path);
    }

    /// 🔴 第 9 批任务 1（材质图集槽位往返与撤销）：`scene.set_atlas` 写入 `atlas_cell` / `uv_scale`，
    /// `project.save` / `project.load` 逐位还原、`scene.undo` 恢复原值，越界格或非正缩放报错且不污染场景。
    ///
    /// 反向验证：在 `scene_io.rs` 的 `replace_scene_from` 把
    /// `scene.set_atlas_cell(new, ac, uvs).ok();` 改成 `scene.set_atlas_cell(new, None, 1.0).ok();`
    /// ⇒ 存盘再加载丢失图集槽位，本判据红。
    #[test]
    fn scene_set_atlas_roundtrips_bitwise_and_undoes() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("project.new", &["atlas_rt"], &mut ctx).unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let e0 = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx.scene.atlas_cell_of(e0).unwrap(), None);
        assert_eq!(ctx.scene.uv_scale_of(e0).unwrap().to_bits(), 1.0f32.to_bits());

        let out = reg
            .run_command("scene.set_atlas", &["0", "1", "2", "2.375"], &mut ctx)
            .unwrap();
        assert!(out.contains("cell=(1,2)") && out.contains("scale=2.375"));
        assert_eq!(ctx.scene.atlas_cell_of(e0).unwrap(), Some((1, 2)));
        assert_eq!(
            ctx.scene.uv_scale_of(e0).unwrap().to_bits(),
            2.375f32.to_bits()
        );

        let before_hash = scene_dump_hash(ctx.scene);
        // 越界图集格与非正 uv_scale 必须报错且不改变场景哈希
        assert!(reg.run_command("scene.set_atlas", &["0", "4", "0"], &mut ctx).is_err());
        assert!(reg.run_command("scene.set_atlas", &["0", "0", "4"], &mut ctx).is_err());
        assert!(reg
            .run_command("scene.set_atlas", &["0", "1", "1", "0.0"], &mut ctx)
            .is_err());
        assert_eq!(scene_dump_hash(ctx.scene), before_hash);

        // project.save -> 清空 -> project.load：逐位还原 atlas_cell 与 uv_scale
        let path = std::env::temp_dir().join(format!(
            "rv3d_b9_atlas_rt_{}.toml",
            std::process::id()
        ));
        let path_s = path.to_string_lossy().into_owned();
        reg.run_command("project.save", &[&path_s], &mut ctx).unwrap();
        let toml_text = std::fs::read_to_string(&path).unwrap();
        assert!(
            toml_text.contains("atlas_cell = [1, 2]") && toml_text.contains("uv_scale = 2.375"),
            "TOML 必须包含 atlas_cell 与 uv_scale：\n{toml_text}"
        );

        reg.run_command("project.new", &["cleared"], &mut ctx).unwrap();
        reg.run_command("project.load", &[&path_s], &mut ctx).unwrap();
        let reloaded = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx.scene.atlas_cell_of(reloaded).unwrap(), Some((1, 2)));
        assert_eq!(
            ctx.scene.uv_scale_of(reloaded).unwrap().to_bits(),
            2.375f32.to_bits()
        );
        assert_eq!(scene_dump_hash(ctx.scene), before_hash);

        // 先切到 clear，再用 undo 逐级恢复到 Some((1, 2)) 再回到 None
        let _ = std::fs::remove_file(&path);
        let mut s2 = Scene::new();
        let mut u2 = crate::engine::undo::UndoStack::new(64);
        let mut ctx2 = PluginCtx::new(&mut s2, &mut u2, 0.0, 0.016);
        reg.run_command("scene.spawn", &[], &mut ctx2).unwrap();
        reg.run_command("scene.set_atlas", &["0", "1", "2", "2.375"], &mut ctx2).unwrap();
        reg.run_command("scene.set_atlas", &["0", "clear"], &mut ctx2).unwrap();
        let id2 = ctx2.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx2.scene.atlas_cell_of(id2).unwrap(), None);
        reg.run_command("scene.undo", &[], &mut ctx2).unwrap();
        let id2_u1 = ctx2.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx2.scene.atlas_cell_of(id2_u1).unwrap(), Some((1, 2)));
        assert_eq!(
            ctx2.scene.uv_scale_of(id2_u1).unwrap().to_bits(),
            2.375f32.to_bits()
        );
        reg.run_command("scene.undo", &[], &mut ctx2).unwrap();
        let id2_u2 = ctx2.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx2.scene.atlas_cell_of(id2_u2).unwrap(), None);
        assert_eq!(
            ctx2.scene.uv_scale_of(id2_u2).unwrap().to_bits(),
            1.0f32.to_bits()
        );
    }

    /// 🔴 第 9 批任务 2（子树复制重映射 + 单步原子撤销 + 内存剪贴板粘贴）：
    /// 复制含子层级与多级后代的实体后，实体数精确增加子树节点数，新下层实体的 `parent`
    /// 指向新复制出来的上一级而非旧实体；全字段逐位一致；单次 `scene.undo` 原封退回；`copy`/`paste` 全内存无写盘。
    ///
    /// 反向验证：在 `scene.rs` 把 `let mapped_parent = Self::remap_duplicated_parent(*orig_parent, &id_map);`
    /// 改成 `let mapped_parent = *orig_parent;` ⇒ 复制出来的下层仍指向旧实体，本判据红。
    #[test]
    fn duplicate_subtree_and_clipboard_remap_parent_and_undo_atomically() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut clip = Vec::new();
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);
        ctx.clipboard = Some(&mut clip);

        reg.run_command("asset.import", &["assets/props/barrel_metal.glb", "1.25", "0.5", "-2.0", "0.75"], &mut ctx)
            .unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["1", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["2", "1"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["1", "0.5", "1.25", "-0.75", "0.5"], &mut ctx)
            .unwrap();
        reg.run_command("scene.select_many", &["1"], &mut ctx).unwrap();
        reg.run_command("scene.set_tint", &["0.25", "0.5", "0.75"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_emissive", &["1.75"], &mut ctx).unwrap();
        reg.run_command("scene.set_atlas", &["1", "2", "3", "2.5"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_anim", &["1", "walk", "0.375", "1.25"], &mut ctx)
            .unwrap();

        assert_eq!(ctx.scene.len(), 3);
        let orig_0 = ctx.scene.entity_at_index(0).unwrap();
        let orig_1 = ctx.scene.entity_at_index(1).unwrap();
        let orig_2 = ctx.scene.entity_at_index(2).unwrap();
        let before_hash = scene_dump_hash(ctx.scene);

        let dup_out = reg.run_command("scene.duplicate", &["0"], &mut ctx).unwrap();
        assert!(dup_out.contains("created=3"), "输出应包含 created=3：{dup_out}");
        assert_eq!(ctx.scene.len(), 6, "3 节点子树复制后总数必须变为 6");

        let new_0 = ctx.scene.entity_at_index(3).unwrap();
        let new_1 = ctx.scene.entity_at_index(4).unwrap();
        let new_2 = ctx.scene.entity_at_index(5).unwrap();
        assert_eq!(ctx.scene.parent(new_0).unwrap(), None);
        assert_eq!(
            ctx.scene.parent(new_1).unwrap(),
            Some(new_0),
            "复制出来的子实体必须指向新复制的上一级（绝不能指向旧实体 {orig_0:?}）"
        );
        assert_eq!(
            ctx.scene.parent(new_2).unwrap(),
            Some(new_1),
            "下两级实体必须指向新复制的下级实体"
        );

        let tr_orig_1 = ctx.scene.local(orig_1).unwrap();
        let tr_new_1 = ctx.scene.local(new_1).unwrap();
        assert_eq!(
            tr_new_1.translation.to_array().map(f32::to_bits),
            tr_orig_1.translation.to_array().map(f32::to_bits)
        );
        assert_eq!(
            tr_new_1.scale.to_array().map(f32::to_bits),
            tr_orig_1.scale.to_array().map(f32::to_bits)
        );
        assert_eq!(
            ctx.scene.tint_of(new_1).unwrap().map(f32::to_bits),
            ctx.scene.tint_of(orig_1).unwrap().map(f32::to_bits)
        );
        assert_eq!(
            ctx.scene.emissive_of(new_1).unwrap().to_bits(),
            ctx.scene.emissive_of(orig_1).unwrap().to_bits()
        );
        assert_eq!(ctx.scene.atlas_cell_of(new_1).unwrap(), Some((2, 3)));
        assert_eq!(
            ctx.scene.uv_scale_of(new_1).unwrap().to_bits(),
            2.5f32.to_bits()
        );
        let a_new = ctx.scene.anim_of(new_1).unwrap().unwrap();
        assert_eq!(a_new.clip, "walk");
        assert_eq!(a_new.time.to_bits(), 0.375f32.to_bits());
        assert_eq!(a_new.speed.to_bits(), 1.25f32.to_bits());
        assert_eq!(
            ctx.scene.mesh_of(new_0).as_deref(),
            Some("assets/props/barrel_metal.glb")
        );
        let _ = orig_2;

        // 单次撤销必须原封退回 3 个实体且 dump 哈希完全一致
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 3, "单步 undo 必须整棵子树一起撤回");
        assert_eq!(scene_dump_hash(ctx.scene), before_hash);

        // 复制/粘贴走全内存剪贴板，连同子树一起粘贴并逐位保真 tint / atlas_cell / uv_scale / anim
        reg.run_command("scene.copy", &["1"], &mut ctx).unwrap();
        assert_eq!(ctx.clipboard.as_ref().unwrap().len(), 2);
        reg.run_command("scene.paste", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 5);
        let pasted = ctx.scene.entity_at_index(3).unwrap();
        let pasted_child = ctx.scene.entity_at_index(4).unwrap();
        let ext_0 = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx.scene.parent(pasted).unwrap(), Some(ext_0));
        assert_eq!(ctx.scene.parent(pasted_child).unwrap(), Some(pasted));
        assert_eq!(
            ctx.scene.tint_of(pasted).unwrap().map(f32::to_bits),
            [0.25f32.to_bits(), 0.5f32.to_bits(), 0.75f32.to_bits()]
        );
        assert_eq!(ctx.scene.emissive_of(pasted).unwrap().to_bits(), 1.75f32.to_bits());
        assert_eq!(ctx.scene.atlas_cell_of(pasted).unwrap(), Some((2, 3)));
        assert_eq!(ctx.scene.uv_scale_of(pasted).unwrap().to_bits(), 2.5f32.to_bits());
        let pa = ctx.scene.anim_of(pasted).unwrap().unwrap();
        assert_eq!(pa.clip, "walk");
        assert_eq!(pa.time.to_bits(), 0.375f32.to_bits());
        assert_eq!(pa.speed.to_bits(), 1.25f32.to_bits());
    }

    /// 🔴 第 9 批任务 3（自包含工程包导出）：
    /// `project.export` 只拷当前被引用的去重 GLB 与 `project.toml` / `manifest.toml`（含真实 SHA-256）；
    /// 目标非空不带 `--force` 时 fail-closed 且不改原目录；从导出包加载与原场景逐位一致。
    ///
    /// 反向验证：在 `scene_io.rs` 的 `export_project` 把
    /// `let assets = collect_exported_asset_paths(scene)?;` 改成
    /// `let assets = crate::engine::asset_source::global().list_dir("assets/props")?;`
    /// ⇒ 把全仓未引用 prop 全部拷进导出目录，本判据红。
    #[test]
    fn project_export_packages_only_referenced_assets_checksums_and_fails_closed() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let expected_cmd_count = reg.command_names().len();
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        reg.run_command("project.new", &["export_demo"], &mut ctx).unwrap();
        reg.run_command(
            "asset.import",
            &["assets/props/barrel_metal.glb", "0", "0", "0", "0.4"],
            &mut ctx,
        )
        .unwrap();
        reg.run_command(
            "asset.import",
            &["assets/props/barrel_metal.glb", "2.0", "0", "0", "0"],
            &mut ctx,
        )
        .unwrap();
        reg.run_command("scene.set_atlas", &["0", "1", "2", "4.0"], &mut ctx).unwrap();
        let expected_hash = scene_dump_hash(ctx.scene);

        let dest = std::env::temp_dir().join(format!("rv3d_b9_export_bundle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::create_dir_all(&dest).unwrap();
        let sentinel = dest.join("keep.txt");
        std::fs::write(&sentinel, b"must-stay-untouched").unwrap();

        let dest_s = dest.to_string_lossy().into_owned();
        let fail_non_empty = reg.run_command("project.export", &[&dest_s], &mut ctx);
        assert!(fail_non_empty.is_err(), "非空目录缺 --force 必须拒绝覆盖");
        assert_eq!(
            std::fs::read(&sentinel).unwrap(),
            b"must-stay-untouched",
            "被拒时原目录内容必须一丝不变"
        );

        let out = reg
            .run_command("project.export", &[&dest_s, "--force"], &mut ctx)
            .unwrap();
        assert!(out.contains("assets=1"), "去重后应只含 1 个引用资产：{out}");

        fn walk_rel_files(root: &std::path::Path, cur: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(cur).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk_rel_files(root, &p, out);
                } else {
                    let rel = p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
                    out.push(rel);
                }
            }
        }
        let mut files = Vec::new();
        walk_rel_files(&dest, &dest, &mut files);
        files.sort();
        assert_eq!(
            files,
            vec![
                "assets/props/barrel_metal.glb".to_string(),
                "manifest.toml".to_string(),
                "project.toml".to_string(),
            ],
            "导出包只能包含 project.toml / manifest.toml 与实际被引用的去重 GLB：{files:?}"
        );

        let manifest = std::fs::read_to_string(dest.join("manifest.toml")).unwrap();
        let proj_bytes = std::fs::read(dest.join("project.toml")).unwrap();
        let glb_bytes = std::fs::read(dest.join("assets/props/barrel_metal.glb")).unwrap();
        let proj_sha = crate::engine::scene_io::sha256_hex(&proj_bytes);
        let glb_sha = crate::engine::scene_io::sha256_hex(&glb_bytes);

        assert!(manifest.contains(&format!("engine_version = \"{}\"", env!("CARGO_PKG_VERSION"))));
        assert!(manifest.contains("project_version = 1"));
        assert!(manifest.contains(&format!("command_count = {expected_cmd_count}")));
        assert!(manifest.contains("asset_count = 1"));
        assert!(manifest.contains(&format!("project_sha256 = \"{proj_sha}\"")));
        assert!(manifest.contains("path = \"assets/props/barrel_metal.glb\""));
        assert!(manifest.contains(&format!("bytes = {}", glb_bytes.len())));
        assert!(manifest.contains(&format!("sha256 = \"{glb_sha}\"")));

        // 从导出包的 project.toml 自包含重读，dump 哈希与原场景逐位一致
        let mut reloaded = Scene::new();
        let rep = crate::engine::scene_io::load_project_validated(
            &mut reloaded,
            &dest.join("project.toml").to_string_lossy(),
        )
        .unwrap();
        assert_eq!(rep.loaded, 2);
        assert_eq!(rep.rejected_assets, 0);
        assert_eq!(reloaded.project_base_dir(), Some(dest.as_path()));
        assert_eq!(scene_dump_hash(&reloaded), expected_hash);
        let _ = std::fs::remove_dir_all(&dest);
    }

    /// 🔴 第 10 批任务 2（实例化底面对齐与缺资产拒绝）：
    /// `asset.place` 对 3 个不同资产均使渲染世界 AABB 底面 y 与落点 y 之差 `< 1e-3`（含 `min_y != 0` 资产如 `capture_flag`），
    /// 自动把资产写入工程引用集合；不存在的资产名返回 `Err` 且场景 `dump_lines` 哈希完全不变。
    ///
    /// 反向验证：在 `plugin.rs` 的 `asset.place` 把 `let spawn_y = pos.y - info.bounds_min[1] * scale;`
    /// 改成 `let spawn_y = pos.y;` ⇒ `capture_flag` 等非零底面资产浮空偏离超过 1e-3，本判据红。
    #[test]
    fn asset_place_aligns_bottom_y_within_1e3_and_rejects_missing_without_mutation() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("project.new", &["place_test"], &mut ctx).unwrap();
        let specs = [
            ("barrel_metal", 0.0f32, 0.0f32, 0.0f32, 0.0f32, 1.0f32),
            ("capture_flag", 2.0f32, 0.25f32, -1.0f32, 0.5f32, 1.5f32),
            ("rubble_pile", -2.0f32, -0.5f32, 1.5f32, 0.2f32, 2.0f32),
        ];
        for (idx, &(stem, x, target_y, z, yaw, scale)) in specs.iter().enumerate() {
            let xs = x.to_string();
            let ys = target_y.to_string();
            let zs = z.to_string();
            let yaws = yaw.to_string();
            let scs = scale.to_string();
            let out = reg
                .run_command("asset.place", &[stem, &xs, &ys, &zs, &yaws, &scs], &mut ctx)
                .unwrap();
            assert!(out.contains(&format!("name={stem}")));
            let eid = ctx.scene.entity_at_index(idx).unwrap();
            let mesh_path = ctx.scene.mesh_of(eid).unwrap();
            assert_eq!(mesh_path, format!("assets/props/{stem}.glb"));
            let info = crate::engine::scene_io::validate_and_inspect_glb_asset(&mesh_path).unwrap();
            let local = ctx.scene.local(eid).unwrap();
            let actual_bottom = local.translation.y + info.bounds_min[1] * local.scale.y;
            assert!(
                (actual_bottom - target_y).abs() < 1e-3,
                "{stem} 底面 y={actual_bottom} 应与落点 {target_y} 误差 < 1e-3（spawn_y={}, min_y={}）",
                local.translation.y,
                info.bounds_min[1]
            );
        }

        // 不存在资产必须 Err 且不改场景哈希
        let hash_before = scene_dump_hash(ctx.scene);
        assert!(reg
            .run_command("asset.place", &["no_such_prop_999", "0", "0", "0"], &mut ctx)
            .is_err());
        assert_eq!(ctx.scene.len(), 3);
        assert_eq!(scene_dump_hash(ctx.scene), hash_before);

        // 自动进入工程资产引用集合
        let refs = crate::engine::scene_io::collect_exported_asset_paths(ctx.scene).unwrap();
        assert_eq!(
            refs,
            vec![
                "assets/props/barrel_metal.glb".to_string(),
                "assets/props/capture_flag.glb".to_string(),
                "assets/props/rubble_pile.glb".to_string(),
            ]
        );
    }

    /// 🔴 第 10 批任务 2（`scene.duplicate count` 沿 +X 排开与单步撤销）：
    /// `scene.duplicate 0 3` 后实体精确 `+3`，沿 +X 等距 `1.5m`（落在 `1..2m` 内）排开，
    /// 单次 `scene.undo` 退回到 `0` 新增且 `dump_lines` 哈希完全还原。
    ///
    /// 反向验证：在 `plugin.rs` 的 `scene.duplicate` 把 `for copy_i in 1..=count {`
    /// 改成 `for copy_i in 1..=1usize.min(count) {` ⇒ `count=3` 时少生成 2 个，本判据红。
    #[test]
    fn duplicate_count_spaces_along_x_and_undoes_atomically() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("asset.place", &["barrel_metal", "-1.0", "0.0", "2.0"], &mut ctx)
            .unwrap();
        assert_eq!(ctx.scene.len(), 1);
        let before_hash = scene_dump_hash(ctx.scene);

        let out = reg.run_command("scene.duplicate", &["0", "3"], &mut ctx).unwrap();
        assert!(out.contains("created=3"));
        assert_eq!(ctx.scene.len(), 4, "count=3 后实体数必须 +3");

        let xs: Vec<f32> = (0..4)
            .map(|i| {
                let id = ctx.scene.entity_at_index(i).unwrap();
                let tr = ctx.scene.local(id).unwrap();
                assert!((tr.translation.y - 0.0).abs() < 1e-6);
                assert!((tr.translation.z - 2.0).abs() < 1e-6);
                tr.translation.x
            })
            .collect();
        for w in xs.windows(2) {
            let step = w[1] - w[0];
            assert!(
                (1.0..=2.0).contains(&step) && (step - 1.5).abs() < 1e-4,
                "相邻副本沿 +X 间距必须为 1.5m（1..2m 内），实际 {xs:?}"
            );
        }

        // 单步 undo 必须一次退回所有 3 个复制实体
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 1, "单步 undo 必须回到 0 新增");
        assert_eq!(scene_dump_hash(ctx.scene), before_hash);

        // 也验证选中态下的 `scene.duplicate count=2`
        reg.run_command("scene.select_many", &["0"], &mut ctx).unwrap();
        reg.run_command("scene.duplicate", &["count=2"], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 3);
    }

    /// 🔴 第 10 批任务 3（编辑态热重载、容量同步与失败保旧）：
    /// 播放态调用 `asset.reload` 报错；编辑态重载改动后的 GLB 副本使 `dump_lines` 哈希不变、
    /// `PropSet` 与合并/上传缓冲顶点数与新容量精确对齐；喂入坏 GLB 或超上限 GLB 时返回 `Err` 且继续用旧网格。
    ///
    /// 反向验证：在 `props.rs` 的 `reload_mesh_from_bytes` 把
    /// `Err(e) => return Err(format!("热重载校验失败：{e}")),`
    /// 改成 `Err(e) => { self.meshes.clear(); return Err(format!("热重载校验失败：{e}")); }`
    /// ⇒ 热重载失败时把旧网格清空导致续用顶点数归零，本判据红。
    #[test]
    fn asset_reload_gates_edit_mode_updates_buffers_and_preserves_old_on_failure() {
        fn build_valid_grid_glb(tri_pairs: usize) -> Vec<u8> {
            // 每对三角 4 顶点 + 6 索引，可精确构造任意顶点数（含 > 65_536 触发扩容）
            let vcount = tri_pairs * 4;
            let icount = tri_pairs * 6;
            let mut bin = Vec::with_capacity(vcount * 12 + icount * 4);
            for p in 0..tri_pairs {
                let x = (p % 64) as f32 * 0.05;
                let z = (p / 64) as f32 * 0.05;
                for [vx, vy, vz] in [
                    [x, 0.0f32, z],
                    [x + 0.04, 0.0, z],
                    [x + 0.04, 0.5, z],
                    [x, 0.5, z],
                ] {
                    bin.extend_from_slice(&vx.to_le_bytes());
                    bin.extend_from_slice(&vy.to_le_bytes());
                    bin.extend_from_slice(&vz.to_le_bytes());
                }
            }
            let idx_offset = bin.len();
            for p in 0..tri_pairs {
                let b = (p * 4) as u32;
                for idx in [b, b + 1, b + 2, b, b + 2, b + 3] {
                    bin.extend_from_slice(&idx.to_le_bytes());
                }
            }
            while bin.len() % 4 != 0 {
                bin.push(0);
            }
            let max_x = ((tri_pairs.min(64) as f32) * 0.05).max(0.05);
            let max_z = (((tri_pairs / 64) as f32 + 1.0) * 0.05).max(0.05);
            let json = format!(
                r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{}}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{}}},{{"buffer":0,"byteOffset":{},"byteLength":{}}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{},"type":"VEC3","min":[0,0,0],"max":[{max_x:.3},0.5,{max_z:.3}]}},{{"bufferView":1,"componentType":5125,"count":{},"type":"SCALAR"}}],"meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"indices":1}}]}}]}}"#,
                bin.len(),
                idx_offset,
                idx_offset,
                icount * 4,
                vcount,
                icount
            );
            let mut jb = json.into_bytes();
            while jb.len() % 4 != 0 {
                jb.push(b' ');
            }
            let total = 12 + 8 + jb.len() + 8 + bin.len();
            let mut out = Vec::with_capacity(total);
            out.extend_from_slice(b"glTF");
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&(total as u32).to_le_bytes());
            out.extend_from_slice(&(jb.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
            out.extend_from_slice(&jb);
            out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x004E4942u32.to_le_bytes());
            out.extend_from_slice(&bin);
            out
        }

        let dir = std::env::temp_dir().join(format!("rv3d_b10_reload_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("assets/props")).unwrap();
        let copy_glb = dir.join("assets/props/barrel_metal.glb");
        std::fs::copy("assets/props/barrel_metal.glb", &copy_glb).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.edit_mode = true;
        ctx.scene.set_project_base_dir(Some(dir.clone()));

        reg.run_command("project.new", &["reload_demo"], &mut ctx).unwrap();
        ctx.scene.set_project_base_dir(Some(dir.clone()));
        reg.run_command("asset.place", &["barrel_metal", "0", "0", "0"], &mut ctx)
            .unwrap();
        let saved_path = dir.join("project.toml");
        reg.run_command("project.save", &[&saved_path.to_string_lossy()], &mut ctx)
            .unwrap();
        reg.run_command("project.load", &[&saved_path.to_string_lossy()], &mut ctx)
            .unwrap();

        let mut props = crate::engine::props::PropSet::default();
        assert!(props.ensure_imported_mesh_with_base(
            "assets/props/barrel_metal.glb",
            Some(dir.as_path())
        ));
        let pls_old = vec![crate::engine::props::PropPlacement::new(
            0, 0.0, 0.0, 0.0, 1.0, false,
        )];
        let merged_old = crate::engine::props::merge_binned(&props, &pls_old, 10.0, |_, _| 0.0);
        let old_verts = merged_old.verts.len();
        assert_eq!(old_verts, 654);

        // 播放态必须拒接 asset.reload
        ctx.edit_mode = false;
        let play_err = reg
            .run_command("asset.reload", &["barrel_metal"], &mut ctx)
            .expect_err("播放态必须拒接 asset.reload");
        assert!(play_err.contains("编辑态"), "错误应提示编辑态：{play_err}");

        // 写回改动后的 GLB（顶点数 654 -> 66,000，跨越 65,536 触发扩容）
        ctx.edit_mode = true;
        let hash_before = scene_dump_hash(ctx.scene);
        let large_glb = build_valid_grid_glb(16_500);
        std::fs::write(&copy_glb, &large_glb).unwrap();

        let reload_ok = reg
            .run_command("asset.reload", &["barrel_metal"], &mut ctx)
            .unwrap();
        assert!(reload_ok.contains("verts=66000"), "{reload_ok}");
        assert_eq!(
            scene_dump_hash(ctx.scene),
            hash_before,
            "热重载后 dump_lines 哈希必须一丝不变"
        );
        assert_eq!(
            ctx.reload_requests,
            vec!["assets/props/barrel_metal.glb".to_string()]
        );

        let (rv, ri) = props
            .reload_mesh_with_base("assets/props/barrel_metal.glb", Some(dir.as_path()))
            .unwrap();
        assert_eq!(rv, 66_000);
        assert_eq!(ri, 99_000);
        let merged_new = crate::engine::props::merge_binned(&props, &pls_old, 10.0, |_, _| 0.0);
        assert_eq!(merged_new.verts.len(), 66_000);
        let (growing, cap_v, cap_i) = crate::engine::renderer::plan_prop_buffer_capacity(
            merged_new.verts.len() as u32,
            merged_new.indices.len() as u32,
            65_536,
            65_536,
            true,
        );
        assert!(growing);
        assert_eq!(cap_v, 131_072);
        assert_eq!(cap_i, 131_072);

        // 喂入坏 GLB：命令层与 PropSet 层必须都返回 Err 且继续用旧网格（66,000 顶点，不能清零）
        std::fs::write(&copy_glb, b"broken-not-a-glb").unwrap();
        ctx.reload_requests.clear();
        assert!(
            reg.run_command("asset.reload", &["barrel_metal"], &mut ctx).is_err(),
            "损坏 GLB 必须报错拒绝"
        );
        assert!(ctx.reload_requests.is_empty());
        assert!(
            props
                .reload_mesh_with_base("assets/props/barrel_metal.glb", Some(dir.as_path()))
                .is_err()
        );
        let merged_after_err = crate::engine::props::merge_binned(&props, &pls_old, 10.0, |_, _| 0.0);
        assert_eq!(
            merged_after_err.verts.len(),
            66_000,
            "失败后渲染几何必须继续沿用旧网格（66000 顶点，绝不能变 0）"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 🔴 第 11 批任务 1（World Settings 持久化、撤销与转储哈希）：
    /// `scene.set_env` 写入雾/曝光/天空色调，进 `to_toml`/`from_toml`（逐位相等）与 `undo` 栈，
    /// 且 `env` 变化必须改变 `dump_lines` 哈希。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 里把 `.filter(|_| true) { // dump_env_global`
    /// 改成 `.filter(|_| false) {` ⇒ `env` 变化不再进入 `dump_lines`，断言红。
    #[test]
    fn scene_env_roundtrips_bitwise_undoes_and_changes_dump_hash() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let h_default = scene_dump_hash(ctx.scene);
        assert_eq!(ctx.scene.env(), None);

        reg.run_command("scene.set_env", &["2.75", "1.45", "0.85", "0.9", "1.1"], &mut ctx)
            .unwrap();
        let h_custom = scene_dump_hash(ctx.scene);
        assert_ne!(h_custom, h_default, "修改 env 后 dump_lines 哈希必须改变");

        let env = ctx.scene.env().expect("应已写入场景 env");
        let toml = crate::engine::scene_io::to_toml(ctx.scene).unwrap();
        let (loaded, _) = crate::engine::scene_io::from_toml(&toml).unwrap();
        let back = loaded.env().expect("读回后应保留 env");
        assert_eq!(back.fog_density.to_bits(), env.fog_density.to_bits());
        assert_eq!(back.exposure.to_bits(), env.exposure.to_bits());
        for i in 0..3 {
            assert_eq!(back.sky_tint[i].to_bits(), env.sky_tint[i].to_bits());
        }

        // 撤销回到 None，再重做恢复原值
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.env(), None, "撤销后 env 必须回到 None");
        assert_eq!(scene_dump_hash(ctx.scene), h_default);
        reg.run_command("scene.redo", &[], &mut ctx).unwrap();
        let redone = ctx.scene.env().expect("重做后应恢复 env");
        assert_eq!(redone.fog_density.to_bits(), env.fog_density.to_bits());
        assert_eq!(redone.exposure.to_bits(), env.exposure.to_bits());
        for i in 0..3 {
            assert_eq!(redone.sky_tint[i].to_bits(), env.sky_tint[i].to_bits());
        }
    }

    /// 🔴 第 11 批任务 1（World Settings 渲染 Uniform 传导）：
    /// 默认情况下 `env_params`/`env_sky_tint` 严格全零（与基线逐位一致），
    /// 切换 `hazy` 或自定义曝光后 `LightUniform` 的 `env_params` / `env_sky_tint` 同步更新。
    ///
    /// 反向验证：在 `src/engine/game/view.rs` 里把 `// env_uniform_write` 这一行
    /// 改成 `lu.env_params = glam::Vec4::ZERO;` ⇒ 曝光变化不再进入 uniform，断言红。
    #[test]
    fn env_settings_propagate_to_light_uniform_and_default_stays_zero() {
        let mut game = crate::game::game::Game::new();
        let base_lu = game.light_uniform([0.0, 1.7, 0.0], 0.0);
        assert_eq!(base_lu.env_params, glam::Vec4::ZERO, "默认 env_params 增量必须全零");
        assert_eq!(base_lu.env_sky_tint, glam::Vec4::ZERO, "默认 env_sky_tint 增量必须全零");

        // explicit clear 与默认逐位一致
        let clear = crate::engine::scene::ENV_PRESETS[0].1;
        game.scene.set_env(Some(clear));
        let clear_lu = game.light_uniform([0.0, 1.7, 0.0], 0.0);
        assert_eq!(clear_lu.env_params, glam::Vec4::ZERO);
        assert_eq!(clear_lu.env_sky_tint, glam::Vec4::ZERO);

        // hazy 预设与自定义曝光必须真实写入 uniform 增量
        let hazy = crate::engine::scene::ENV_PRESETS[1].1;
        game.scene.set_env(Some(hazy));
        let hazy_lu = game.light_uniform([0.0, 1.7, 0.0], 0.0);
        assert!((hazy_lu.env_params.x - (hazy.fog_density - 1.0)).abs() < 1e-6);
        assert!((hazy_lu.env_params.y - (hazy.exposure - 1.0)).abs() < 1e-6);
        assert!((hazy_lu.env_sky_tint.x - (hazy.sky_tint[0] - 1.0)).abs() < 1e-6);
        assert!((hazy_lu.env_sky_tint.y - (hazy.sky_tint[1] - 1.0)).abs() < 1e-6);
        assert!((hazy_lu.env_sky_tint.z - (hazy.sky_tint[2] - 1.0)).abs() < 1e-6);
    }

    /// 🔴 第 11 批任务 2（Gizmo 网格/角度吸附、转储上下文与检视面板数值直填）：
    /// 1) `scene.set_snap 1` 下 `scene.nudge X 0.37` 对齐到 `0.0`，`0.6` 对齐到 `1.0`；关吸附保持 `0.37`；
    /// 2) `scene.set_snap_angle 45` 下按就近整倍数规则，`+20°` 对齐到 `0°`、`+25°` 对齐到 `45°`；
    /// 3) 吸附状态进入 `scene.dump`；检视面板数值直填走 `scene.set_transform` 保持精确值。
    ///
    /// 反向验证：在 `scene.nudge` 里把 `// snap_nudge_gate` 这一行
    /// 改成 `let snapped = local.translation + delta_vec;` ⇒ 开吸附 1m 后 `nudge 0.37` 仍停在 `0.37`，断言红。
    #[test]
    fn snap_nudge_and_drag_align_translation_and_rotation_and_dump_state() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::new(0.0, 2.0, 6.0),
            forward: Vec3::new(0.0, -0.3, -1.0).normalize(),
            right: Vec3::X,
            up: Vec3::new(0.0, 1.0, -0.3).normalize(),
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 16.0 / 9.0,
        };
        ctx.view = Some(view);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let e = ctx.selection.unwrap();

        // 1) 关吸附：保持精确 0.37
        reg.run_command("scene.set_snap", &["0"], &mut ctx).unwrap();
        reg.run_command("scene.nudge", &["X", "0.37"], &mut ctx).unwrap();
        let p_off = ctx.scene.local(e).unwrap().translation;
        assert!((p_off.x - 0.37).abs() < 1e-6, "关吸附应保留 0.37，实际 {}", p_off.x);

        // 复位原点，开 1m 吸附：0.37 -> 0.0，0.60 -> 1.0；再验证 0.5m 与 0.25m
        let idx_s = ctx.scene.index_of(e).to_string();
        reg.run_command("scene.set_transform", &[&idx_s, "0", "0", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_snap", &["1"], &mut ctx).unwrap();
        reg.run_command("scene.nudge", &["X", "0.37"], &mut ctx).unwrap();
        let p_s1a = ctx.scene.local(e).unwrap().translation;
        assert!((p_s1a.x - 0.0).abs() < 1e-6, "1m 吸附下 0.37 应落回 0.0，实际 {}", p_s1a.x);

        reg.run_command("scene.nudge", &["X", "0.60"], &mut ctx).unwrap();
        let p_s1b = ctx.scene.local(e).unwrap().translation;
        assert!((p_s1b.x - 1.0).abs() < 1e-6, "1m 吸附下 0.60 应落到 1.0，实际 {}", p_s1b.x);

        reg.run_command("scene.set_snap", &["0.5"], &mut ctx).unwrap();
        reg.run_command("scene.nudge", &["X", "0.37"], &mut ctx).unwrap();
        assert!((ctx.scene.local(e).unwrap().translation.x - 1.5).abs() < 1e-6);

        reg.run_command("scene.set_snap", &["0.25"], &mut ctx).unwrap();
        reg.run_command("scene.nudge", &["X", "0.14"], &mut ctx).unwrap();
        assert!((ctx.scene.local(e).unwrap().translation.x - 1.75).abs() < 1e-6);

        // 2) 角度吸附 45°（按就近整倍数规则）：从 0° 转 +20° 落回 0°，转 +25° 落到 45°
        reg.run_command("scene.set_transform", &[&idx_s, "0", "0", "0", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_snap_angle", &["45"], &mut ctx).unwrap();
        let (cx, cy) = crate::engine::gizmo::project_to_ndc(&view, Vec3::ZERO).unwrap();
        let r = 0.25f32;
        let pt_at_deg = |deg: f32| -> (String, String) {
            let a = deg.to_radians();
            (format!("{:.6}", cx + r * a.cos()), format!("{:.6}", cy + r * a.sin()))
        };
        let (x0, y0) = pt_at_deg(0.0);
        let (x20, y20) = pt_at_deg(20.0);
        reg.run_command("gizmo.rotate", &[&x0, &y0, &x20, &y20], &mut ctx).unwrap();
        let (yaw20, _, _) = ctx.scene.local(e).unwrap().rotation.to_euler(glam::EulerRot::YXZ);
        assert!(yaw20.abs() < 1e-4, "45° 吸附下 +20° 应就近落到 0°，实际 {:.2}°", yaw20.to_degrees());

        let (x25, y25) = pt_at_deg(25.0);
        reg.run_command("gizmo.rotate", &[&x0, &y0, &x25, &y25], &mut ctx).unwrap();
        let (yaw25, _, _) = ctx.scene.local(e).unwrap().rotation.to_euler(glam::EulerRot::YXZ);
        assert!(
            (yaw25.to_degrees().abs() - 45.0).abs() < 1e-2,
            "45° 吸附下 +25° 应就近落到 ±45°，实际 {:.2}°",
            yaw25.to_degrees()
        );

        // 3) dump_lines 必须含吸附上下文；数值直填经 scene.set_transform 写精确值
        let dump_out = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert!(
            dump_out.contains("snap=grid:0.25,angle:45"),
            "scene.dump 必须含吸附状态：\n{dump_out}"
        );
        let args = crate::engine::editor::build_set_transform_args_for_field(
            ctx.scene,
            e,
            crate::engine::editor::InspectorField::PosX,
            2.37,
        )
        .unwrap();
        let argv: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        reg.run_command("scene.set_transform", &argv, &mut ctx).unwrap();
        assert!((ctx.scene.local(e).unwrap().translation.x - 2.37).abs() < 1e-6);
    }

    /// 🔴 第 11 批任务 3（播放控制：暂停 / 单帧步进 / 时间缩放 / 编辑态门控）：
    /// 1) 编辑态下 `sim.*` 全部返回 Err；
    /// 2) `sim.pause` 后连续两帧 `dump_lines` 哈希完全不变；
    /// 3) `sim.step` 一次在暂停态推进**恰好一帧**（`FIXED_STEP_DT = 1/60s`），连续两次 step 姿态不同，
    ///    步进 `N` 次后 `anim.time == N * FIXED_STEP_DT`；
    /// 4) `sim.time_scale 0.5` 下推进 1s（60 帧），`anim.time` 增加 `0.5s`。
    ///
    /// 反向验证：两条独立注入均已验证 ——
    /// - 在 `src/engine/mode.rs` 把 `if self.paused { // sim_pause_gate` 改成 `if false {` ⇒ 暂停后仍在推进，红；
    /// - 在 `src/engine/mode.rs` 把 `return (true, FIXED_STEP_DT); // sim_step_dt` 改成 `return (true, FIXED_STEP_DT * 2.0);` ⇒ step 推进多于 1 帧，红。
    #[test]
    fn sim_pause_step_and_time_scale_control_animation_playback() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_anim", &["0", "rigAction", "0.0", "1.0"], &mut ctx)
            .unwrap();
        let e0 = ctx.scene.entity_at_index(0).unwrap();

        // 1) 编辑态下四个命令均返回 Err
        ctx.edit_mode = true;
        for (cmd, args) in [
            ("sim.pause", &[][..]),
            ("sim.resume", &[][..]),
            ("sim.step", &[][..]),
            ("sim.time_scale", &["0.5"][..]),
        ] {
            assert!(
                reg.run_command(cmd, args, &mut ctx).is_err(),
                "编辑态下 {cmd} 必须报错拒绝"
            );
        }
        ctx.edit_mode = false;

        // 2) sim.pause 后连续两帧哈希完全一致
        reg.run_command("sim.pause", &[], &mut ctx).unwrap();
        let h_paused = scene_dump_hash(ctx.scene);
        for _ in 0..2 {
            let (adv, dt) = ctx.tick_sim(1.0 / 60.0);
            assert!(!adv && dt == 0.0, "暂停态不得推进玩法帧");
        }
        assert_eq!(scene_dump_hash(ctx.scene), h_paused, "暂停后连续两帧哈希必须一致");

        // 3) sim.step 每次推进恰好一帧（FIXED_STEP_DT = 1/60s），连续两次姿态不同，N 次总计 N * FIXED_STEP_DT
        let n_steps = 5usize;
        let mut prev_hash = h_paused;
        for step_idx in 1..=n_steps {
            reg.run_command("sim.step", &[], &mut ctx).unwrap();
            let (adv, dt) = ctx.tick_sim(1.0 / 60.0);
            assert!(adv && (dt - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-7);
            let h_now = scene_dump_hash(ctx.scene);
            assert_ne!(h_now, prev_hash, "第 {step_idx} 次 sim.step 姿态哈希必须变化");
            // 步进完毕后续停帧不得继续推进
            let (adv2, dt2) = ctx.tick_sim(1.0 / 60.0);
            assert!(!adv2 && dt2 == 0.0, "单帧步进后下一帧必须回到静止");
            assert_eq!(scene_dump_hash(ctx.scene), h_now);
            prev_hash = h_now;
        }
        let t_after_steps = ctx.scene.anim_of(e0).unwrap().unwrap().time;
        let expect_steps = n_steps as f32 * crate::engine::mode::FIXED_STEP_DT;
        assert!(
            (t_after_steps - expect_steps).abs() < 1e-5,
            "步进 {n_steps} 次期望 anim_time={expect_steps}，实际 {t_after_steps}"
        );

        // 4) sim.time_scale 0.5 下恢复并推进 1s（60 帧），anim_time 增加 0.5s
        reg.run_command("sim.time_scale", &["0.5"], &mut ctx).unwrap();
        reg.run_command("sim.resume", &[], &mut ctx).unwrap();
        for _ in 0..60 {
            let (adv, _) = ctx.tick_sim(1.0 / 60.0);
            assert!(adv);
        }
        let t_final = ctx.scene.anim_of(e0).unwrap().unwrap().time;
        assert!(
            ((t_final - t_after_steps) - 0.5).abs() < 1e-4,
            "time_scale=0.5 推进 1s 应增加 0.5s，实际增加 {}",
            t_final - t_after_steps
        );
    }

    /// 🔴 第 11 批任务 3（`sim.step` 严格步进固定 1 帧、`FIXED_STEP_DT = 1/60s`）：
    /// 连续 N 次 `sim.step` 后的时间增长必须恰好等于 `N * FIXED_STEP_DT`，不多也不少。
    ///
    /// 反向验证：在 `src/engine/mode.rs` 把 `return (true, FIXED_STEP_DT); // sim_step_dt`
    /// 改成 `return (true, FIXED_STEP_DT * 2.0);` ⇒ 步进量翻倍，断言红。
    #[test]
    fn sim_step_multiple_dt_guard() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_anim", &["0", "rigAction", "0.0", "1.0"], &mut ctx)
            .unwrap();
        let e0 = ctx.scene.entity_at_index(0).unwrap();

        reg.run_command("sim.pause", &[], &mut ctx).unwrap();
        reg.run_command("sim.step", &[], &mut ctx).unwrap();
        let (adv, dt) = ctx.tick_sim(1.0 / 60.0);
        assert!(adv);
        assert!(
            (dt - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-7,
            "单次 sim.step 必须恰好推进 FIXED_STEP_DT={}，实际 {dt}",
            crate::engine::mode::FIXED_STEP_DT
        );
        let t1 = ctx.scene.anim_of(e0).unwrap().unwrap().time;
        assert!((t1 - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-7);
    }

    /// 🔴 第 12 批任务 1（实体行为闭环：`spin` / `bob` / `orbit` / `pulse_tint`、`rate` 序列化与撤销）：
    /// 1) 设 behavior 与 rate → save/from_toml/undo/dump_lines 逐位相等，BEH+ 预设表合法；
    /// 2) `spin` 在 `dt=1s` 后角度精确增加 `2π * rate`；`pulse_tint` 在两次采样间颜色变化；`bob`/`orbit` 产生预期位移；
    /// 3) 播放态推进 10 帧后 `dump_lines` 哈希变化，暂停态不动。
    ///
    /// 反向验证：在 `src/engine/scene.rs` 把 `match beh { // behavior_step_body` 改成 `match "_" {` ⇒ 行为不再推进，本判据红。
    #[test]
    fn scene_behavior_roundtrips_undoes_and_steps_play_vs_edit() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let out = reg
            .run_command("scene.set_behavior", &["0", "spin", "0.25"], &mut ctx)
            .unwrap();
        assert!(out.contains("spin") && out.contains("0.25"));
        let e0 = ctx.scene.entity_at_index(0).unwrap();
        let dump_set = crate::engine::scene_io::dump_lines(ctx.scene).join("\n");
        assert!(dump_set.contains("beh=spin@0.25"), "dump_lines 必须可见 behavior 与 rate：{dump_set}");

        // toml 存盘与读回逐位一致
        let toml = crate::engine::scene_io::to_toml(ctx.scene).unwrap();
        let (reloaded, _) = crate::engine::scene_io::from_toml(&toml).unwrap();
        let r0 = reloaded.entity_at_index(0).unwrap();
        assert_eq!(reloaded.behavior_of(r0).unwrap().as_deref(), Some("spin"));
        assert_eq!(
            reloaded.behavior_rate_of(r0).unwrap().to_bits(),
            0.25f32.to_bits()
        );
        assert_eq!(scene_dump_hash(ctx.scene), scene_dump_hash(&reloaded));

        // 无效行为名必须返回 Err 且不破坏原值
        assert!(reg.run_command("scene.set_behavior", &["0", "fly_away"], &mut ctx).is_err());
        assert_eq!(ctx.scene.behavior_of(e0).unwrap().as_deref(), Some("spin"));

        // 单步撤销回到无行为，redo 恢复
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(ctx.scene.behavior_of(ctx.scene.entity_at_index(0).unwrap()).unwrap(), None);
        reg.run_command("scene.redo", &[], &mut ctx).unwrap();
        let e0 = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx.scene.behavior_of(e0).unwrap().as_deref(), Some("spin"));

        // spin: dt=1.0s 时角度增加 2π * rate (= π/2)
        let q0 = ctx.scene.local(e0).unwrap().rotation;
        let h_before_play = scene_dump_hash(ctx.scene);
        for _ in 0..10 {
            let (adv, dt) = ctx.tick_sim(0.1);
            assert!(adv && (dt - 0.1).abs() < 1e-6);
        }
        let q1 = ctx.scene.local(e0).unwrap().rotation;
        let angle = q0.angle_between(q1);
        let want_angle = std::f32::consts::TAU * 0.25;
        assert!(
            (angle - want_angle).abs() < 1e-4,
            "spin dt=1s 后角度应增加 2π*rate={want_angle}，实际 {angle}"
        );
        assert_ne!(scene_dump_hash(ctx.scene), h_before_play, "播放态推进 10 帧后 dump 哈希必须变化");

        // 暂停态推进不再变化
        reg.run_command("sim.pause", &[], &mut ctx).unwrap();
        let h_paused = scene_dump_hash(ctx.scene);
        for _ in 0..5 {
            let (adv, _) = ctx.tick_sim(0.1);
            assert!(!adv);
        }
        assert_eq!(scene_dump_hash(ctx.scene), h_paused);
        reg.run_command("sim.resume", &[], &mut ctx).unwrap();

        // pulse_tint 两次采样颜色不同；bob/orbit 位移非零
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_tint", &["1", "1.0", "0.8", "0.4"], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["1", "pulse_tint", "1.0"], &mut ctx).unwrap();
        let e1 = ctx.scene.entity_at_index(1).unwrap();
        let t_a = ctx.scene.tint_of(e1).unwrap();
        for _ in 0..25 {
            ctx.tick_sim(0.01);
        }
        let t_b = ctx.scene.tint_of(e1).unwrap();
        assert_ne!(t_a, t_b, "pulse_tint 两次采样颜色必须不同");

        reg.run_command("scene.set_behavior", &["1", "bob", "1.0"], &mut ctx).unwrap();
        let y0 = ctx.scene.local(e1).unwrap().translation.y;
        for _ in 0..25 {
            ctx.tick_sim(0.01);
        }
        let y1 = ctx.scene.local(e1).unwrap().translation.y;
        assert!((y1 - y0 - 0.35).abs() < 1e-4, "bob 0.25s 应上浮 0.35m，实际 {}", y1 - y0);

        reg.run_command("scene.set_behavior", &["1", "orbit", "1.0"], &mut ctx).unwrap();
        let p0 = ctx.scene.local(e1).unwrap().translation;
        for _ in 0..25 {
            ctx.tick_sim(0.01);
        }
        let p1 = ctx.scene.local(e1).unwrap().translation;
        assert!((p1 - p0).length() > 0.5, "orbit 0.25s 应产生显著水平位移");
    }

    /// 🔴 第 12 批任务 1（编辑态门控）：
    /// 编辑态下推进 10 帧（含直接调用 `step_behaviors(false, 0.05)` 与经 `tick_sim` 推进），`dump_lines` 哈希与实体行为属性必须保持逐位不动；切换播放态同条件必须前进。
    ///
    /// 反向验证：在 `src/engine/scene.rs` 把 `if !play { // behavior_edit_gate` 改成 `if false {` ⇒ 编辑态误推行为，本判据红。
    #[test]
    fn scene_behavior_edit_mode_gate_guard() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["0", "spin", "0.5"], &mut ctx).unwrap();
        ctx.edit_mode = true;
        let h_edit = scene_dump_hash(ctx.scene);
        for _ in 0..10 {
            let (adv, dt) = ctx.tick_sim(0.05);
            assert!(!adv && dt == 0.0, "编辑态不得推进行为");
            ctx.scene.step_behaviors(!ctx.edit_mode, 0.05);
        }
        assert_eq!(scene_dump_hash(ctx.scene), h_edit, "编辑态推进 10 帧后哈希必须完全不变");

        ctx.edit_mode = false;
        for _ in 0..10 {
            let (adv, dt) = ctx.tick_sim(0.05);
            assert!(adv && (dt - 0.05).abs() < 1e-6);
        }
        assert_ne!(scene_dump_hash(ctx.scene), h_edit, "播放态同条件 10 帧后哈希必须变化");
    }

    /// 🔴 第 12 批任务 2（预制体保存、严格校验、实例化平移、单步撤销与打包）：
    /// 1) 2 层子树（上层 + 2 子，含 transform / tint / atlas / anim / behavior）→ prefab.save → 清空 → prefab.instantiate ⇒ 实体数、层级链、全属性逐位相等；
    /// 2) 整体平移 `(dx, dy, dz)` 后根节点与子节点世界坐标给出精确平移；
    /// 3) `prefab.instantiate` 单步 `scene.undo` 全部撤回；
    /// 4) 手工截断或损坏 prefab 文件 ⇒ `Err`（含行号）且当前场景 `dump_lines` 哈希完全不变；
    /// 5) `project.export` 一并打包 `prefabs/*.toml` 且写入 `manifest.toml`。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 的 `instantiate_prefab_file` 把
    /// `if let Some(np) = mapped_parent.filter(|_| true) { // prefab_parent_remap` 改成 `if let Some(np) = mapped_parent.filter(|_| false) {`
    /// ⇒ 子节点丢失重映射后的层级链，本判据红。
    #[test]
    fn prefab_save_instantiate_roundtrips_remaps_parent_translates_fails_closed_and_exports() {
        let base = std::env::temp_dir().join(format!("rv3d_b12_prefab_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let proj_dir = base.join("proj");
        std::fs::create_dir_all(&proj_dir).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        scene.set_project_base_dir(Some(proj_dir.clone()));
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // 构造 2 层子树：root(#0) -> childA(#1), childB(#2)
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["0", "1.5", "2.0", "-3.0", "0.5"], &mut ctx).unwrap();
        reg.run_command("scene.set_tint", &["0", "0.9", "0.2", "0.1"], &mut ctx).unwrap();
        reg.run_command("scene.set_atlas", &["0", "2", "1", "3.0"], &mut ctx).unwrap();
        reg.run_command("scene.set_anim", &["0", "idle", "0.25", "1.5"], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["0", "spin", "0.75"], &mut ctx).unwrap();

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["1", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["1", "2.0", "0.0", "0.0", "0.0"], &mut ctx).unwrap();
        reg.run_command("scene.set_tint", &["1", "0.1", "0.8", "0.3"], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["1", "bob", "2.0"], &mut ctx).unwrap();

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["2", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["2", "0.0", "1.25", "-1.0", "1.0"], &mut ctx).unwrap();
        reg.run_command("scene.set_emissive", &["2", "2.5"], &mut ctx).unwrap();

        let src_dump = crate::engine::scene_io::dump_lines(ctx.scene);
        let src_hash = scene_dump_hash(ctx.scene);
        let save_out = reg.run_command("prefab.save", &["turret", "0"], &mut ctx).unwrap();
        assert!(save_out.contains("entities=3"));
        let prefab_path = proj_dir.join("prefabs/turret.toml");
        assert!(prefab_path.exists());

        // 清空并零偏移实例化：实体数、层级链与全属性必须逐位相等
        ctx.scene.clear();
        ctx.scene.set_project_base_dir(Some(proj_dir.clone()));
        reg.run_command("prefab.instantiate", &["turret", "0", "0", "0"], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 3);
        assert_eq!(scene_dump_hash(ctx.scene), src_hash, "清空重建后 dump_lines 必须逐位一致");
        assert_eq!(crate::engine::scene_io::dump_lines(ctx.scene), src_dump);
        let r0 = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(ctx.scene.children(r0).unwrap().len(), 2);

        // 再实例一份并整体平移 (+10, -2, +5)：验证新 id、层级链重映射、预期坐标与单步撤销
        let before_second = scene_dump_hash(ctx.scene);
        reg.run_command("prefab.instantiate", &["turret", "10", "-2", "5"], &mut ctx).unwrap();
        assert_eq!(ctx.scene.len(), 6);
        let r_new = ctx.scene.entity_at_index(3).unwrap();
        let c1_new = ctx.scene.entity_at_index(4).unwrap();
        let c2_new = ctx.scene.entity_at_index(5).unwrap();
        assert_eq!(ctx.scene.parent(r_new).unwrap(), None);
        assert_eq!(ctx.scene.parent(c1_new).unwrap(), Some(r_new));
        assert_eq!(ctx.scene.parent(c2_new).unwrap(), Some(r_new));
        let wt_root = ctx.scene.world_transform(r_new).unwrap().translation;
        assert!(
            (wt_root - glam::Vec3::new(11.5, 0.0, 2.0)).length() < 1e-5,
            "整体平移 (+10,-2,+5) 后根世界坐标期望 (11.5, 0.0, 2.0)，实际 {wt_root:?}"
        );
        let wt_c1_origin = ctx.scene.world_transform(r0).unwrap().matrix().transform_point3(glam::Vec3::new(2.0, 0.0, 0.0));
        let wt_c1_moved = ctx.scene.world_transform(c1_new).unwrap().translation;
        assert!(
            (wt_c1_moved - (wt_c1_origin + glam::Vec3::new(10.0, -2.0, 5.0))).length() < 1e-5,
            "子节点世界坐标也应精确平移 (10,-2,5)：期望 {:?} 实际 {wt_c1_moved:?}",
            wt_c1_origin + glam::Vec3::new(10.0, -2.0, 5.0)
        );
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(scene_dump_hash(ctx.scene), before_second, "instantiate 必须支持单步撤销");

        // 截断损坏文件 ⇒ Err（含行号）且场景哈希不变
        let orig_toml = std::fs::read_to_string(&prefab_path).unwrap();
        let bad_toml: String = orig_toml.lines().take(6).collect::<Vec<_>>().join("\n");
        std::fs::write(&prefab_path, &bad_toml).unwrap();
        let h_before_err = scene_dump_hash(ctx.scene);
        let err = reg
            .run_command("prefab.instantiate", &["turret", "0", "0", "0"], &mut ctx)
            .expect_err("截断 prefab 必须 fail-closed");
        assert!(err.contains("第 ") && err.contains(" 行"), "错误信息必须带行号：{err}");
        assert_eq!(scene_dump_hash(ctx.scene), h_before_err, "失败后场景不得有任何修改");
        std::fs::write(&prefab_path, &orig_toml).unwrap();

        // project.export 必须一并打包 prefabs 目录并进入 manifest.toml
        let dest = base.join("exported");
        let dest_s = dest.to_string_lossy().into_owned();
        reg.run_command("project.export", &[&dest_s], &mut ctx).unwrap();
        let exported_prefab = dest.join("prefabs/turret.toml");
        assert!(exported_prefab.exists(), "导出包必须包含 prefabs/turret.toml");
        let manifest = std::fs::read_to_string(dest.join("manifest.toml")).unwrap();
        assert!(manifest.contains("path = \"prefabs/turret.toml\""), "manifest 必须列出 prefab：{manifest}");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 🔴 第 12 批任务 3（游戏与工程一体化交付包：`project.export --with-game`）：
    /// 1) 不带 `--with-game` 时清单**绝对不含**关卡地图/枪械/士兵/图集与启动脚本，防止体积膨胀；
    /// 2) 带 `--with-game` 时清单包含地图/枪/士兵/图集四类且每项 SHA-256 与源文件一致，含来源与类别标注及体积报告；
    /// 3) 导出包内包含可执行的 `run.sh`（说明 `RV3D_PROJECT=project.toml ./steel-front`），且导出包 `project.toml` 可自包含重读逐位一致。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 把 `if true { // export_with_game_atlas`
    /// 改成 `if false {` ⇒ `--with-game` 漏掉 `prop_atlas.png`，本判据红。
    #[test]
    fn project_export_with_game_bundles_four_game_categories_runner_and_checksums() {
        let base = std::env::temp_dir().join(format!("rv3d_b12_withgame_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        reg.run_command("project.new", &["game_bundle"], &mut ctx).unwrap();
        reg.run_command(
            "asset.import",
            &["assets/props/barrel_metal.glb", "0", "0", "0", "0.4"],
            &mut ctx,
        )
        .unwrap();
        reg.run_command("scene.set_atlas", &["0", "1", "2", "4.0"], &mut ctx).unwrap();
        let expected_hash = scene_dump_hash(ctx.scene);

        // 1) 不带 --with-game：只打包工程本身引用资产，不含地图/枪/士兵/图集与 run.sh
        let plain_dir = base.join("plain");
        let plain_s = plain_dir.to_string_lossy().into_owned();
        let out_plain = reg
            .run_command("project.export", &[&plain_s], &mut ctx)
            .unwrap();
        assert!(out_plain.contains("with_game=false"), "{out_plain}");
        assert!(out_plain.contains("资产 1 个"), "{out_plain}");
        let plain_manifest = std::fs::read_to_string(plain_dir.join("manifest.toml")).unwrap();
        assert!(!plain_manifest.contains("assets/maps/"));
        assert!(!plain_manifest.contains("assets/guns/"));
        assert!(!plain_manifest.contains("assets/soldier/"));
        assert!(!plain_manifest.contains("prop_atlas.png"));
        assert!(!plain_dir.join("run.sh").exists());

        // 2) 带 --with-game：打包地图 / 枪 / 士兵 / 图集四类 + run.sh / run.bat + 校验和 + 体积报告
        let full_dir = base.join("full_game");
        let full_s = full_dir.to_string_lossy().into_owned();
        let out_full = reg
            .run_command("project.export", &[&full_s, "--with-game"], &mut ctx)
            .unwrap();
        assert!(out_full.contains("with_game=true"), "{out_full}");
        assert!(out_full.contains("资产 5 个 / 总字节 "), "缺少体积报告：{out_full}");
        assert!(out_full.contains("manifest 校验和 "), "缺少 manifest 校验和：{out_full}");

        let manifest_bytes = std::fs::read(full_dir.join("manifest.toml")).unwrap();
        let manifest_sha = crate::engine::scene_io::sha256_hex(&manifest_bytes);
        assert!(
            out_full.contains(&manifest_sha),
            "返回报告的 manifest 校验和应与磁盘一致：{out_full} vs {manifest_sha}"
        );
        let full_manifest = String::from_utf8(manifest_bytes).unwrap();
        assert!(full_manifest.contains("with_game = true"));

        let expected_game = [
            ("game_map", "assets/maps/street_fight.toml"),
            ("game_gun", "assets/guns/ak12.glb"),
            ("game_soldier", "assets/soldier/soldier.glb"),
            ("game_atlas", "assets/textures/prop_atlas.png"),
        ];
        for (kind, rel) in expected_game {
            assert!(full_dir.join(rel).is_file(), "导出包缺少 {rel}");
            let src_sha = crate::engine::scene_io::sha256_hex(&std::fs::read(rel).unwrap());
            let dst_sha = crate::engine::scene_io::sha256_hex(&std::fs::read(full_dir.join(rel)).unwrap());
            assert_eq!(dst_sha, src_sha, "{rel} 导出后 SHA-256 必须与源文件一致");
            assert!(full_manifest.contains(&format!("kind = \"{kind}\"")), "manifest 缺 kind={kind}");
            assert!(full_manifest.contains(&format!("source = \"{rel}\"")), "manifest 缺 source={rel}");
            assert!(full_manifest.contains(&format!("sha256 = \"{src_sha}\"")), "manifest 缺 sha256={src_sha}");
        }

        let run_sh = std::fs::read_to_string(full_dir.join("run.sh")).unwrap();
        assert!(
            run_sh.contains("RV3D_PROJECT=project.toml ./steel-front"),
            "run.sh 必须给出标准启动方式：{run_sh}"
        );
        assert!(full_dir.join("run.bat").is_file());

        // 从 --with-game 包重读工程必须逐位一致
        let mut reloaded = Scene::new();
        let rep = crate::engine::scene_io::load_project_validated(
            &mut reloaded,
            &full_dir.join("project.toml").to_string_lossy(),
        )
        .unwrap();
        assert_eq!(rep.loaded, 1);
        assert_eq!(rep.rejected_assets, 0);
        assert_eq!(scene_dump_hash(&reloaded), expected_hash);

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 🔴 第 13 批任务 1a（局部可组合行为 + `orbit_local` 层级公转）：
    /// 1) 上层旋转 90° 后子级 `bob` / `orbit_local` 均作用于 `Slot.local`，经 `parent_world * local` 合成为世界位移，
    ///    实测世界位移向量与 `parent_rot * local_delta` 逐分量一致；
    /// 2) `orbit_local` 有上层时绕上层局部原点旋转，无上层时与 `orbit` 等价；支持 `save`/`load` 往返与撤销。
    ///
    /// 反向验证：在 `src/engine/scene.rs` 把 `let beh_frame = Quat::IDENTITY; // behavior_local_transform`
    /// 改成 `let beh_frame = _parent_rot.inverse(); // behavior_local_transform` ⇒ 行为被抵消回世界轴向，本判据红。
    #[test]
    fn composable_local_behaviors_follow_parent_transform() {
        use std::f32::consts::FRAC_PI_2;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // #0: parent_yaw (偏航 90°)；#1: child orbit_local @ (1.5, 0.25, 0.0)
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let p_yaw = ctx.scene.entity_at_index(0).unwrap();
        ctx.scene
            .set_local(
                p_yaw,
                crate::engine::scene::Transform {
                    translation: glam::Vec3::new(5.0, 0.0, 2.0),
                    rotation: glam::Quat::from_rotation_y(FRAC_PI_2),
                    scale: glam::Vec3::ONE,
                },
            )
            .unwrap();

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["1", "0"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["1", "1.5", "0.25", "0.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_behavior", &["1", "orbit_local", "1.0"], &mut ctx)
            .unwrap();
        let c_orbit = ctx.scene.entity_at_index(1).unwrap();

        // #2: parent_roll (滚转 90°，+Y 局部轴转向 -X)；#3: child bob
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let p_tilt = ctx.scene.entity_at_index(2).unwrap();
        ctx.scene
            .set_local(
                p_tilt,
                crate::engine::scene::Transform {
                    translation: glam::Vec3::new(0.0, 4.0, -3.0),
                    rotation: glam::Quat::from_rotation_z(FRAC_PI_2),
                    scale: glam::Vec3::ONE,
                },
            )
            .unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["3", "2"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["3", "0.0", "0.0", "0.5", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_behavior", &["3", "bob", "1.0"], &mut ctx)
            .unwrap();
        let c_bob = ctx.scene.entity_at_index(3).unwrap();

        // #4 / #5: 无上层时 orbit_local 与 orbit 等价
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["4", "orbit_local", "1.0"], &mut ctx)
            .unwrap();
        let solo_ol = ctx.scene.entity_at_index(4).unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_behavior", &["5", "orbit", "1.0"], &mut ctx)
            .unwrap();
        let solo_ref = ctx.scene.entity_at_index(5).unwrap();

        let l_orb0 = ctx.scene.local(c_orbit).unwrap().translation;
        let w_orb0 = ctx.scene.world_matrix(c_orbit).unwrap().w_axis.truncate();
        let w_bob0 = ctx.scene.world_matrix(c_bob).unwrap().w_axis.truncate();

        ctx.edit_mode = false;
        ctx.scene.step_behaviors(true, 0.25);

        let l_orb1 = ctx.scene.local(c_orbit).unwrap().translation;
        let w_orb1 = ctx.scene.world_matrix(c_orbit).unwrap().w_axis.truncate();
        let w_bob1 = ctx.scene.world_matrix(c_bob).unwrap().w_axis.truncate();

        // orbit_local 绕上层局部 Y 轴转 90°：(1.5, 0.25, 0) -> (0, 0.25, -1.5)
        let expect_local = glam::Quat::from_rotation_y(FRAC_PI_2) * l_orb0;
        assert!(
            (l_orb1 - expect_local).length() < 1e-4,
            "orbit_local 局部坐标应绕上层 Y 旋转：{l_orb1:?} vs {expect_local:?}"
        );
        let expect_w_orb_delta = glam::Quat::from_rotation_y(FRAC_PI_2) * (l_orb1 - l_orb0);
        assert!(
            ((w_orb1 - w_orb0) - expect_w_orb_delta).length() < 1e-4,
            "orbit_local 世界位移必须随上层旋转：{:?} vs {:?}",
            w_orb1 - w_orb0,
            expect_w_orb_delta
        );

        // 滚转 90° 的上层 + bob：期望世界位移 (-0.35, 0, 0)
        let expect_w_bob_delta = glam::Quat::from_rotation_z(FRAC_PI_2) * glam::Vec3::new(0.0, 0.35, 0.0);
        assert!(
            ((w_bob1 - w_bob0) - expect_w_bob_delta).length() < 1e-4,
            "tilt 上层下 bob 世界位移必须沿 -X：{:?} vs {:?}",
            w_bob1 - w_bob0,
            expect_w_bob_delta
        );

        // 无上层时 orbit_local == orbit
        assert!(
            (ctx.scene.local(solo_ol).unwrap().translation - ctx.scene.local(solo_ref).unwrap().translation)
                .length()
                < 1e-5,
            "无上层时 orbit_local 必须与 orbit 等价"
        );
    }

    /// 🔴 第 13 批任务 1b（`face_camera` 仅绕 Y 轴朝向相机：编辑态视觉随动但绝不改写转储哈希，播放态静止稳定）：
    ///
    /// 反向验证：在 `src/engine/scene.rs` 的 `sync_face_camera` 把 `if !play { // face_camera_no_edit_writeback`
    /// 改为 `if false { // face_camera_no_edit_writeback` ⇒ 编辑态把相机朝向写回 `Slot.local`，`dump_lines` 哈希变脏，本判据红。
    #[test]
    fn face_camera_orients_visually_without_mutating_edit_dump_and_is_stable_in_play() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // #0：代理方块，(2, 0, -3) + face_camera
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["0", "2.0", "0.0", "-3.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_behavior", &["0", "face_camera", "1.0"], &mut ctx)
            .unwrap();
        let id0 = ctx.scene.entity_at_index(0).unwrap();

        // #1：上层(1, 0, -1) 下的子实体 #2(-4, 0, 1) -> 世界(-3, 0, 0)
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["1", "1.0", "0.0", "-1.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_parent", &["2", "1"], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["2", "-4.0", "0.0", "1.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_behavior", &["2", "face_camera", "1.0"], &mut ctx)
            .unwrap();
        let id2 = ctx.scene.entity_at_index(2).unwrap();

        ctx.edit_mode = true;
        let edit_dump0 = crate::engine::scene_io::dump_lines(ctx.scene);
        let edit_hash0 = scene_dump_hash(ctx.scene);

        let cams = [
            glam::Vec3::new(10.0, 2.0, 0.0),
            glam::Vec3::new(0.0, 2.5, 10.0),
            glam::Vec3::new(-8.0, 3.0, -7.0),
        ];
        let mut seen_yaws = Vec::new();
        for cam in cams {
            let (adv, dt) = ctx.tick_sim_with_camera(0.05, cam);
            assert!(!adv && dt == 0.0);
            assert_eq!(
                scene_dump_hash(ctx.scene),
                edit_hash0,
                "编辑态相机移动到 {cam:?} 不得改写 dump_lines 哈希"
            );
            assert_eq!(crate::engine::scene_io::dump_lines(ctx.scene), edit_dump0);

            let view = crate::engine::scene_view::SceneView::extract_for_camera(ctx.scene, Some(cam));
            let pos0 = glam::Vec3::new(2.0, 0.0, -3.0);
            let item0 = view
                .items
                .iter()
                .find(|it| (it.model.w_axis.truncate() - pos0).length() < 1e-4)
                .expect("SceneView 应包含 #0");
            let fwd_xz = glam::Vec3::new(item0.model.z_axis.x, 0.0, item0.model.z_axis.z).normalize();
            let to_cam_xz = glam::Vec3::new(cam.x - pos0.x, 0.0, cam.z - pos0.z).normalize();
            assert!(
                fwd_xz.dot(to_cam_xz) > 0.9999,
                "编辑态渲染提取期必须仅绕 Y 朝向相机：fwd={fwd_xz:?} want={to_cam_xz:?}"
            );
            seen_yaws.push(item0.model.z_axis.x.atan2(item0.model.z_axis.z));

            let wt2 = ctx.scene.world_transform_for_camera(id2, Some(cam)).unwrap();
            let pos2 = wt2.translation;
            let expect_yaw2 = (cam.x - pos2.x).atan2(cam.z - pos2.z);
            let fwd2 = wt2.rotation * glam::Vec3::Z;
            assert!((fwd2.x - expect_yaw2.sin()).abs() < 1e-4 && (fwd2.z - expect_yaw2.cos()).abs() < 1e-4);
            assert!(fwd2.y.abs() < 1e-5, "face_camera 仅绕 Y 轴：{fwd2:?}");
        }
        assert!(
            (seen_yaws[0] - seen_yaws[1]).abs() > 0.2 && (seen_yaws[1] - seen_yaws[2]).abs() > 0.2,
            "不同相机方位必须产生不同的视觉 Y 朝向：{seen_yaws:?}"
        );

        // 播放态静止相机：连续帧的 Y 朝向稳定保持一致
        ctx.edit_mode = false;
        let still_cam = glam::Vec3::new(6.0, 1.8, 4.0);
        let mut play_yaws = Vec::new();
        for _ in 0..5 {
            let (adv, _) = ctx.tick_sim_with_camera(0.016, still_cam);
            assert!(adv);
            let fwd = ctx.scene.world_transform(id0).unwrap().rotation * glam::Vec3::Z;
            play_yaws.push(fwd.x.atan2(fwd.z));
        }
        let expect_play = (still_cam.x - 2.0f32).atan2(still_cam.z - (-3.0f32));
        for (k, y) in play_yaws.iter().enumerate() {
            let diff = (*y - expect_play).sin().hypot((*y - expect_play).cos() - 1.0);
            assert!(diff < 1e-4, "播放态第 {k} 帧应稳定朝向相机：{y} vs {expect_play}");
            assert!((*y - play_yaws[0]).abs() < 1e-5, "静止相机连续帧必须一致");
        }
    }

    /// 🔴 第 13 批任务 2（场景统计 `scene.stats`、`scene.dump` `#stats` 与面板 2 行统计）：
    /// 1) 同场景连续两次 `scene.stats` 逐字节相等；
    /// 2) 新增实体 / 绑定 GLB / 改 `atlas_cell` / 改自发光 ⇒ `entities`+1、桶数/顶点/索引/材质数/光源数同步更新；
    /// 3) `scene.dump` 包含 `#stats ...`；编辑态刷面板前后 `dump_lines` 哈希保持冻结；
    ///
    /// 反向验证：在 `src/engine/scene.rs` 的 `SceneStats::from_scene` 把 `if true { // scene_stats_sync`
    /// 改为 `if false { // scene_stats_sync` ⇒ 统计与实际实体/桶数脱节，本判据立即红。
    #[test]
    fn scene_stats_consistent_updates_and_preserves_edit_dump_hash() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.edit_mode = true;

        let s_empty_1 = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        let s_empty_2 = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        assert_eq!(s_empty_1, s_empty_2, "同场景两次 scene.stats 必须完全一致");
        assert_eq!(
            s_empty_1,
            "entities=0 prop_buckets=0 vertices=0 indices=0 material_variants=0 lights=1"
        );

        // #0：可见代理盒 @(0, 0, 0)
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let s1_a = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        let s1_b = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        assert_eq!(s1_a, s1_b, "同场景两次 scene.stats 必须逐字符相等");
        assert_eq!(
            s1_a,
            "entities=1 prop_buckets=1 vertices=24 indices=36 material_variants=1 lights=1",
            "新增 1 个代理盒后的统计：{s1_a}"
        );

        // #1：隔开 25m 的 GLB 实体 + 独立 atlas_cell + 自发光
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_transform", &["1", "25.0", "0.0", "0.0", "0.0"], &mut ctx)
            .unwrap();
        reg.run_command("scene.mesh", &["assets/props/barrel_metal.glb"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_atlas", &["1", "2", "1", "1.5"], &mut ctx)
            .unwrap();
        reg.run_command("scene.set_emissive", &["1", "2.0"], &mut ctx)
            .unwrap();

        let st2 = crate::engine::scene::SceneStats::from_scene(ctx.scene);
        assert_eq!(st2.entities, 2, "entities 必须再 +1");
        assert_eq!(st2.prop_buckets, 2, "跨 10m 桶必须计 2 个桶");
        assert_eq!(st2.material_variants, 2, "None 与 (2,1) 应去重为 2 种材质变体");
        assert_eq!(st2.lights, 2, "太阳光 + 1 个自发光实体 = 2");
        assert!(st2.vertices > 24 && st2.indices > 36, "GLB 顶点/索引必须计入：{st2:?}");

        let stats_out = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        assert_eq!(stats_out, st2.format_kv());

        let dump_out = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert!(
            dump_out.contains(&format!("#stats {stats_out}")),
            "scene.dump 必须包含 #stats 摘要：{dump_out}"
        );

        // 编辑态刷检视面板与统计时，RV3D_EDIT_PROOF 所用的 dump_lines 哈希必须冻结不动
        let h_edit = scene_dump_hash(ctx.scene);
        let id0 = ctx.scene.entity_at_index(0).unwrap();
        let panel_lines = crate::engine::editor::inspector_stats_lines(&st2);
        assert_eq!(panel_lines.len(), 2);
        assert!(
            panel_lines.iter().all(|l| !l.is_empty() && l.len() <= 25),
            "面板统计 2 行须紧凑不越宽：{panel_lines:?}"
        );
        let _quads = crate::engine::editor::panel_quads_with_stats(
            ctx.scene,
            &[id0],
            crate::engine::editor::TreeFilter::All,
            0,
            1280.0,
            720.0,
            1.0,
            None,
            Some(&st2),
        );
        let _ = reg.run_command("scene.stats", &[], &mut ctx).unwrap();
        let _ = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert_eq!(
            scene_dump_hash(ctx.scene),
            h_edit,
            "编辑态查询 stats 与刷面板不得改动 dump_lines 哈希"
        );
    }

    /// 🔴 第 14 批任务 1（场景模板 `empty` / `studio` / `street`、往返一致性、导出可运行、缺资产 fail-closed）：
    /// 1) 三个模板各自的实体数 / 光照数 / 资产引用集合精确一致：
    ///    - `empty`: entities=0, lights=1(太阳), refs=[]
    ///    - `studio`: entities=6, lights=4(太阳+3点光代理), refs=[barrel_metal, crate_military]
    ///    - `street`: entities=5, lights=2(太阳+路灯), refs=[crate_wood, street_lamp, wall_brick]
    /// 2) `studio` 经 `project.save` → 清空 → `project.load` 与 `dump_lines` 哈希逐位相等，且 `project.export --with-game` 可重建运行；
    /// 3) 隔离工作区内重命名模板所需资产 ⇒ `project.new` 返回 `Err` 且原场景哈希与实体数保持不动。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 的 `verify_template_assets` 把
    /// `if true { // template_asset_validation` 改为 `if false { // template_asset_validation`
    /// ⇒ 缺资产时仍放行建出半成品场景，本判据立即红。
    #[test]
    fn project_templates_validate_assets_roundtrip_and_fail_closed() {
        let base = std::env::temp_dir().join(format!("rv3d_b14_tpl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // 未知模板拒绝且不改当前场景
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let h_before_bad = scene_dump_hash(ctx.scene);
        assert!(reg.run_command("project.new", &["bad", "moon"], &mut ctx).is_err());
        assert_eq!(scene_dump_hash(ctx.scene), h_before_bad);

        // 1a) empty
        let out_empty = reg.run_command("project.new", &["t_empty", "empty"], &mut ctx).unwrap();
        assert!(out_empty.contains("template=empty entities=0"), "{out_empty}");
        assert_eq!(crate::engine::scene::SceneStats::from_scene(ctx.scene).lights, 1);
        assert!(crate::engine::scene_io::collect_exported_asset_paths(ctx.scene).unwrap().is_empty());

        // 1b) studio (6 entities, 4 lights = 1 sun + 3 point proxies, 2 GLB refs)
        let out_studio = reg.run_command("project.new", &["t_studio", "studio"], &mut ctx).unwrap();
        assert!(out_studio.contains("template=studio entities=6"), "{out_studio}");
        let st_studio = crate::engine::scene::SceneStats::from_scene(ctx.scene);
        assert_eq!(st_studio.entities, 6);
        assert_eq!(st_studio.lights, 4);
        assert_eq!(
            crate::engine::scene_io::collect_exported_asset_paths(ctx.scene).unwrap(),
            vec![
                "assets/props/barrel_metal.glb".to_string(),
                "assets/props/crate_military.glb".to_string(),
            ]
        );
        let h_studio = scene_dump_hash(ctx.scene);
        let studio_toml = base.join("studio_proj.toml");
        let studio_toml_s = studio_toml.to_string_lossy().into_owned();
        reg.run_command("project.save", &[&studio_toml_s], &mut ctx).unwrap();

        // 1c) street (5 entities, 2 lights = 1 sun + street lamp, 3 GLB refs)
        let out_street = reg.run_command("project.new", &["t_street", "street"], &mut ctx).unwrap();
        assert!(out_street.contains("template=street entities=5"), "{out_street}");
        let st_street = crate::engine::scene::SceneStats::from_scene(ctx.scene);
        assert_eq!(st_street.entities, 5);
        assert_eq!(st_street.lights, 2);
        assert_eq!(
            crate::engine::scene_io::collect_exported_asset_paths(ctx.scene).unwrap(),
            vec![
                "assets/props/crate_wood.glb".to_string(),
                "assets/props/street_lamp.glb".to_string(),
                "assets/props/wall_brick.glb".to_string(),
            ]
        );

        // 2) studio save -> load 逐位相等 + export --with-game 后读回一致
        reg.run_command("project.load", &[&studio_toml_s], &mut ctx).unwrap();
        assert_eq!(scene_dump_hash(ctx.scene), h_studio, "studio save/load 哈希必须一致");
        let export_dir = base.join("studio_bundle");
        let export_s = export_dir.to_string_lossy().into_owned();
        let exp_out = reg.run_command("project.export", &[&export_s, "--with-game"], &mut ctx).unwrap();
        assert!(exp_out.contains("with_game=true"), "{exp_out}");
        assert!(export_dir.join("run.sh").is_file() && export_dir.join("project.toml").is_file());
        let mut reloaded = Scene::new();
        let rep = crate::engine::scene_io::load_project_validated(
            &mut reloaded,
            &export_dir.join("project.toml").to_string_lossy(),
        )
        .unwrap();
        assert_eq!(rep.rejected_assets, 0);
        assert_eq!(scene_dump_hash(&reloaded), h_studio);

        // 3) 隔离工程目录内重命名模板所需资产 ⇒ fail-closed 且原场景保持完全不变
        let iso_dir = base.join("iso_studio");
        std::fs::create_dir_all(iso_dir.join("assets/props")).unwrap();
        std::fs::copy("assets/props/crate_military.glb", iso_dir.join("assets/props/crate_military.glb")).unwrap();
        std::fs::copy("assets/props/barrel_metal.glb", iso_dir.join("assets/props/barrel_metal.glb")).unwrap();
        let mut iso_scene = Scene::new();
        iso_scene.set_project_base_dir(Some(iso_dir.clone()));
        let mut iso_undo = crate::engine::undo::UndoStack::new(32);
        let mut iso_ctx = PluginCtx::new(&mut iso_scene, &mut iso_undo, 0.0, 0.016);
        reg.run_command("project.new", &["ok_studio", "studio"], &mut iso_ctx).unwrap();
        let h_ok = scene_dump_hash(iso_ctx.scene);
        assert_eq!(iso_ctx.scene.len(), 6);

        std::fs::rename(
            iso_dir.join("assets/props/barrel_metal.glb"),
            iso_dir.join("assets/props/barrel_metal.glb.bak"),
        )
        .unwrap();
        let fail_res = reg.run_command("project.new", &["broken_studio", "studio"], &mut iso_ctx);
        assert!(fail_res.is_err(), "缺少模板资产时必须返回 Err：{fail_res:?}");
        assert_eq!(iso_ctx.scene.len(), 6, "失败时原场景实体数不得变化");
        assert_eq!(scene_dump_hash(iso_ctx.scene), h_ok, "失败时原场景哈希必须完全不动");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 🔴 第 14 批任务 2（`asset.list` 依赖清单、缺失 `MISSING` 标出与计数、确定性、CSV 按 kind/refs 排序）：
    /// 1) 含 3 条资产引用（其中 1 条磁盘不存在）的工程 ⇒ 行数 = 3、`MISSING` 计数 = 1；
    /// 2) 同一工程连续两次 `asset.list` 返回逐字节相等；
    /// 3) `--csv <path>` 导出 4 行（表头 + 3 行），字段为 `kind,path,bytes,refs,origin` 且按 `kind` 升序、`refs` 降序。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 的 `collect_asset_dependencies` 把
    /// `let keep_missing = true; // asset_list_keep_missing` 改为 `let keep_missing = false;`
    /// ⇒ 缺失引用被静默跳过，行数少 1 且 `MISSING` 计数归零，本判据立即红。
    #[test]
    fn asset_list_tracks_missing_csv_sort_and_determinism() {
        let base = std::env::temp_dir().join(format!("rv3d_b14_deps_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("project.new", &["dep_proj", "empty"], &mut ctx).unwrap();

        // 引用 1（内置 prop，被 2 个实体引用 => refs=2）：barrel_metal.glb
        reg.run_command("asset.place", &["barrel_metal", "0", "0", "0"], &mut ctx).unwrap();
        reg.run_command("asset.place", &["barrel_metal", "2", "0", "0"], &mut ctx).unwrap();
        // 引用 2（内置 gun，refs=1）：assets/guns/ak12.glb
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.mesh", &["assets/guns/ak12.glb"], &mut ctx).unwrap();
        // 引用 3（不存在的自定义路径，MISSING，refs=1）：assets/props/missing_phantom_prop.glb
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.mesh", &["assets/props/missing_phantom_prop.glb"], &mut ctx)
            .unwrap();

        let list_a = reg.run_command("asset.list", &[], &mut ctx).unwrap();
        let list_b = reg.run_command("asset.list", &[], &mut ctx).unwrap();
        assert_eq!(list_a, list_b, "同一工程两次 asset.list 必须逐字节一致");
        assert!(list_a.starts_with("total=3 missing=1 | "), "实际：{list_a}");
        let rows_part = list_a.split(" | ").nth(1).unwrap();
        let pipe_rows: Vec<&str> = rows_part.split(" ; ").collect();
        assert_eq!(pipe_rows.len(), 3, "行数必须为 3：{pipe_rows:?}");
        let missing_rows: Vec<&&str> = pipe_rows.iter().filter(|r| r.contains("|MISSING|")).collect();
        assert_eq!(missing_rows.len(), 1, "必须恰有 1 行 MISSING：{pipe_rows:?}");

        let csv_path = base.join("logs/deps.csv");
        let csv_s = csv_path.to_string_lossy().into_owned();
        let csv_cmd_out = reg.run_command("asset.list", &["--csv", &csv_s], &mut ctx).unwrap();
        assert!(csv_cmd_out.contains(&format!("csv={csv_s}")), "{csv_cmd_out}");
        let csv_text = std::fs::read_to_string(&csv_path).unwrap();
        let csv_lines: Vec<&str> = csv_text.lines().collect();
        assert_eq!(csv_lines.len(), 4, "CSV 应含 1 行表头 + 3 行数据：{csv_lines:?}");
        assert_eq!(csv_lines[0], "kind,path,bytes,refs,origin");

        // 排序断言：gun (refs=1) -> prop (barrel_metal refs=2, builtin) -> prop (missing refs=1, imported)
        let r1: Vec<&str> = csv_lines[1].split(',').collect();
        let r2: Vec<&str> = csv_lines[2].split(',').collect();
        let r3: Vec<&str> = csv_lines[3].split(',').collect();
        assert_eq!((r1[0], r1[1], r1[3], r1[4]), ("gun", "assets/guns/ak12.glb", "1", "builtin"));
        assert!(r1[2].parse::<usize>().is_ok_and(|n| n > 0));
        assert_eq!((r2[0], r2[1], r2[3], r2[4]), ("prop", "assets/props/barrel_metal.glb", "2", "builtin"));
        assert!(r2[2].parse::<usize>().is_ok_and(|n| n > 0));
        assert_eq!(
            (r3[0], r3[1], r3[2], r3[3], r3[4]),
            ("prop", "assets/props/missing_phantom_prop.glb", "MISSING", "1", "imported")
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 🔴 第 15 批任务 1（NPC AI 状态驱动骨骼动画切换 + `sim.pause` 冻结 + `sim.step` 精确 1 帧）：
    /// 1) 含 `idle`/`walk`/`run`/`aim` 剪辑时：`Idle -> "idle"`、`Patrol -> "walk"`、`Chase -> "run"`、`Attack -> "aim"`；
    ///    缺 `run` 时 `Chase -> "walk"`、缺 `walk` 时 `Patrol -> "run"`；单剪辑 GLB（`skinned_bar.glb` 的 `["rigAction"]`）不崩且回退首个 clip (`fallback=true`)；
    /// 2) `npc.dump` 在 `Idle -> Chase` 后输出的 `clip=` 字段真实变化（`idle` → `walk`）；
    /// 3) `sim.pause` 下连续两帧 `dump_lines` 同哈希且关节缓冲逐字节不变；`sim.step` 后时间推进恰好 `1/60s` 且骨骼缓冲变化。
    ///
    /// 反向验证：在 `src/engine/anim.rs` 的 `select_npc_clip_for_state` 把 `if true { // npc_clip_state_switch`
    /// 改成 `if false { // npc_clip_state_switch` ⇒ 全部状态恒选 `"idle"`，`Idle -> Chase` 时 clip 不切换，本判据红。
    #[test]
    fn npc_state_switches_animation_clip_and_freezes_on_pause() {
        use crate::engine::world::NpcState;
        let full_clips = ["idle", "walk", "aim"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Idle, &full_clips), ("idle", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Patrol, &full_clips), ("walk", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Chase, &full_clips), ("walk", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Attack, &full_clips), ("aim", false));

        let run_clips = ["idle", "run", "aim"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Chase, &run_clips), ("run", false));

        // 第 17 批：四 clip 齐备时 Patrol 用 walk、Chase 用 run（两者各有 fallback 到对方）。
        let four_clips = ["idle", "walk", "run", "aim"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Patrol, &four_clips), ("walk", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Chase, &four_clips), ("run", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Idle, &four_clips), ("idle", false));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Attack, &four_clips), ("aim", false));
        let no_walk = ["idle", "run", "aim"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Patrol, &no_walk), ("run", false));
        let no_run = ["idle", "walk", "aim"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Chase, &no_run), ("walk", false));

        let fallback_clips = ["rigAction"];
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Chase, &fallback_clips), ("rigAction", true));
        assert_eq!(crate::engine::anim::select_npc_clip_for_state(NpcState::Idle, &[]), ("default", true));

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(32);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        reg.run_command("scene.set_anim", &["0", "rigAction", "0.0", "1.0"], &mut ctx).unwrap();
        ctx.soldier_clips = vec!["idle".to_string(), "walk".to_string(), "aim".to_string()];
        ctx.npc_states = vec![(1, NpcState::Idle)];
        let dump_idle = reg.run_command("npc.dump", &[], &mut ctx).unwrap();
        ctx.npc_states = vec![(1, NpcState::Chase)];
        let dump_chase = reg.run_command("npc.dump", &[], &mut ctx).unwrap();
        assert!(dump_idle.contains("state=Idle clip=idle"), "{dump_idle}");
        assert!(dump_chase.contains("state=Chase clip=walk"), "{dump_chase}");
        assert_ne!(dump_idle, dump_chase);

        reg.run_command("sim.pause", &[], &mut ctx).unwrap();
        let h0 = scene_dump_hash(ctx.scene);
        let (_, dt_p1) = ctx.tick_sim(1.0 / 30.0);
        let h1 = scene_dump_hash(ctx.scene);
        let (_, dt_p2) = ctx.tick_sim(1.0 / 30.0);
        let h2 = scene_dump_hash(ctx.scene);
        assert_eq!((dt_p1, dt_p2), (0.0, 0.0));
        assert_eq!((h0, h1, h2), (h0, h0, h0));

        let anim_before = ctx.scene.anim_of(ctx.scene.entity_at_index(0).unwrap()).unwrap().unwrap();
        reg.run_command("sim.step", &[], &mut ctx).unwrap();
        let (adv, dt_s) = ctx.tick_sim(1.0);
        assert!(adv);
        assert!((dt_s - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-6);
        let anim_after = ctx.scene.anim_of(ctx.scene.entity_at_index(0).unwrap()).unwrap().unwrap();
        assert!((anim_after.time - anim_before.time - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-6);
    }

    /// 🔴 第 17 批（`npc.state` 状态预览命令）：
    /// 1) `npc.state 0 Chase` 写入 `ctx.npc_state_req = Some((0, Chase))`，回执含 `npc_state #0 id=...`；
    /// 2) 状态名大小写不敏感；未知状态 / 越界序号 / 无 NPC 一律 Err 且不写请求；
    /// 3) `NpcStateMachine::set_state` 立即生效，随后 `update(默认感知)` 仍按感知重算（Attack→Idle）。
    ///
    /// 反向验证：把 `if true { // npc_state_cmd` 改成 `if false {` ⇒ 请求永不写入，第 1 条红。
    #[test]
    fn npc_state_command_sets_request_and_rejects_bad_args() {
        use crate::game::ai::{NpcPerception, NpcState, NpcStateMachine};
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(32);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        assert!(reg.run_command("npc.state", &["0", "Chase"], &mut ctx).is_err());
        ctx.npc_states = vec![(7, NpcState::Idle), (8, NpcState::Idle)];
        let ok = reg.run_command("npc.state", &["1", "chase"], &mut ctx).unwrap();
        assert!(ok.contains("npc_state #1 id=8"), "{ok}");
        assert_eq!(ctx.npc_state_req, Some((1, NpcState::Chase)));

        ctx.npc_state_req = None;
        assert!(reg.run_command("npc.state", &["2", "Chase"], &mut ctx).is_err());
        assert!(reg.run_command("npc.state", &["0", "Bogus"], &mut ctx).is_err());
        assert_eq!(ctx.npc_state_req, None);

        let mut sm = NpcStateMachine::new();
        sm.set_state(NpcState::Attack);
        assert_eq!(sm.state(), NpcState::Attack);
        let after = sm.update(NpcPerception::default());
        assert_eq!(after, NpcState::Idle);
    }

    /// 🔴 第 15 批任务 2（`anim.list` 与检视面板 `anim` 行 / `ANIM+` 切换 clip / `T±` / 撤销）：
    /// 1) `anim.list` 对 `assets/soldier/soldier.glb` 返回 0 个 clip、对 `tools/fixtures/skinned_bar.glb` 返回 `rigAction` (`~1.0417s`, `6` 通道)，均与 `parse_glb_clips` 一致；
    /// 2) 缺失或损坏 GLB 返回 `Err` 且不改场景哈希；
    /// 3) `ANIM+`（`inspector_anim_plus_args`）切换 clip 与 `T±`（±0.1s）推进均改变 `dump_lines` 并反映到 `inspector_lines` 的 `anim` 行，`scene.undo` 回退原值。
    ///
    /// 反向验证：在 `src/engine/editor.rs` 的 `next_clip_name` 把 `if true { // anim_plus_cycle_clip`
    /// 改成 `if false {` ⇒ `ANIM+` 不切换 clip，本判据立即红。
    #[test]
    fn inspector_anim_list_and_anim_plus_cycle_undo() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(32);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        reg.run_command("scene.spawn", &[], &mut ctx).unwrap();
        let e = ctx.scene.entity_at_index(0).unwrap();
        let base_hash = scene_dump_hash(ctx.scene);

        // 1) soldier.glb (0 clips) & skinned_bar.glb (rigAction, 1.0417s, 6 channels)
        let soldier_raw = crate::engine::anim::parse_glb_clips(&std::fs::read("assets/soldier/soldier.glb").unwrap()).unwrap();
        assert!(soldier_raw.is_empty());
        let out_soldier = reg.run_command("anim.list", &["assets/soldier/soldier.glb"], &mut ctx).unwrap();
        assert_eq!(out_soldier, "asset=assets/soldier/soldier.glb clips=0 | -");

        let bar_raw = crate::engine::anim::parse_glb_clips(&std::fs::read("tools/fixtures/skinned_bar.glb").unwrap()).unwrap();
        assert_eq!(bar_raw.len(), 1);
        assert_eq!(bar_raw[0].name, "rigAction");
        assert!((bar_raw[0].duration - 25.0 / 24.0).abs() < 1e-4);
        assert_eq!(bar_raw[0].channels.len(), 6);
        let out_bar = reg.run_command("anim.list", &["tools/fixtures/skinned_bar.glb"], &mut ctx).unwrap();
        assert!(
            out_bar.contains("clips=1 | rigAction 1.0417s ch=6"),
            "skinned_bar.glb 输出：{out_bar}"
        );

        // 2) 缺失 / 损坏 GLB 严格 Err 且不污染场景
        assert!(reg.run_command("anim.list", &["assets/props/no_such_999.glb"], &mut ctx).is_err());
        let bad_dir = std::env::temp_dir().join(format!("rv3d_b15_badglb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&bad_dir);
        std::fs::create_dir_all(bad_dir.join("assets")).unwrap();
        std::fs::write(bad_dir.join("assets/broken.glb"), b"not-a-valid-glb").unwrap();
        ctx.scene.set_project_base_dir(Some(bad_dir.clone()));
        assert!(reg.run_command("anim.list", &["assets/broken.glb"], &mut ctx).is_err());
        assert_eq!(scene_dump_hash(ctx.scene), base_hash);
        ctx.scene.set_project_base_dir(None);
        let _ = std::fs::remove_dir_all(&bad_dir);

        // 3) ANIM+ 切换 clip、面板 anim 行更新、T+ / T- 与撤销还原
        reg.run_command("scene.set_anim", &["0", "idle", "0.0", "1.0"], &mut ctx).unwrap();
        let h_idle = scene_dump_hash(ctx.scene);
        assert_eq!(
            crate::engine::editor::inspector_lines(ctx.scene, Some(e))[14],
            "anim idle 0.00 x1.00"
        );

        let a1 = crate::engine::editor::inspector_anim_plus_args(ctx.scene, e, &["idle", "walk", "aim"]);
        reg.run_command("scene.set_anim", &[&a1[0], &a1[1], &a1[2], &a1[3]], &mut ctx).unwrap();
        let h_walk = scene_dump_hash(ctx.scene);
        assert_ne!(h_walk, h_idle, "ANIM+ 切换后 dump_lines 必须变化");
        assert_eq!(
            crate::engine::editor::inspector_lines(ctx.scene, Some(e))[14],
            "anim walk 0.00 x1.00"
        );

        let t_up = crate::engine::editor::inspector_anim_time_args(ctx.scene, e, 0.1, "walk");
        reg.run_command("scene.set_anim", &[&t_up[0], &t_up[1], &t_up[2], &t_up[3]], &mut ctx).unwrap();
        assert_eq!(
            crate::engine::editor::inspector_lines(ctx.scene, Some(e))[14],
            "anim walk 0.10 x1.00"
        );
        let t_dn = crate::engine::editor::inspector_anim_time_args(ctx.scene, e, -0.1, "walk");
        reg.run_command("scene.set_anim", &[&t_dn[0], &t_dn[1], &t_dn[2], &t_dn[3]], &mut ctx).unwrap();
        assert_eq!(
            crate::engine::editor::inspector_lines(ctx.scene, Some(e))[14],
            "anim walk 0.00 x1.00"
        );

        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        reg.run_command("scene.undo", &[], &mut ctx).unwrap();
        assert_eq!(scene_dump_hash(ctx.scene), h_idle, "连续 undo 必须精确回到 idle");
        let e_after = ctx.scene.entity_at_index(0).unwrap();
        assert_eq!(
            crate::engine::editor::inspector_lines(ctx.scene, Some(e_after))[14],
            "anim idle 0.00 x1.00"
        );
    }

    /// 🔴 第 15 批任务 3（独立导出包资产缺损 fail-closed 且不静默回退仓库）：
    /// 将 `studio` 通过 `project.export --with-game` 导成自包含包后，改名包内 `assets/props/barrel_metal.glb`：
    /// 重载 `bundle/project.toml` 不崩溃且明确拒绝该坏资产实体（`rejected_assets == 1`、`errors` 点名 `barrel_metal.glb`），
    /// 并保留其余有效实体（5 个）。
    ///
    /// 反向验证：在 `src/engine/scene_io.rs` 的 `validate_glb_asset_with_base` 把
    /// `if true { // delivery_asset_fail_closed` 改成 `if false {`
    /// ⇒ 从包路径重载时悄悄回退全局仓库 `assets/props/barrel_metal.glb` 导致 `rejected_assets == 0`，本判据红。
    #[test]
    fn exported_bundle_fails_closed_on_missing_asset_without_panic() {
        let base = std::env::temp_dir().join(format!("rv3d_b15_deliver_fc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(32);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("project.new", &["deliver_demo", "studio"], &mut ctx).unwrap();
        let bundle_dir = base.join("bundle");
        let bundle_s = bundle_dir.to_string_lossy().into_owned();
        reg.run_command("project.export", &[&bundle_s, "--with-game"], &mut ctx).unwrap();

        // 破坏导出包内的一项 GLB 资产名
        let barrel = bundle_dir.join("assets/props/barrel_metal.glb");
        let renamed = bundle_dir.join("assets/props/barrel_metal.glb.renamed");
        std::fs::rename(&barrel, &renamed).unwrap();

        let mut reloaded = Scene::new();
        let rep = crate::engine::scene_io::load_project_validated(
            &mut reloaded,
            &bundle_dir.join("project.toml").to_string_lossy(),
        )
        .expect("损坏单个导出资产不应崩掉工程加载");
        assert_eq!(rep.rejected_assets, 1, "缺失资产实体必须被严格拒绝：{rep:?}");
        assert_eq!(rep.loaded, 5, "其余 5 个有效实体必须保留：{rep:?}");
        assert!(
            rep.errors.iter().any(|e| e.contains("barrel_metal.glb")),
            "错误明细必须点名缺失资产：{:?}",
            rep.errors
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    fn mock_tst_importer(ctx: &mut PluginCtx<'_>, args: &[&str]) -> Result<String, String> {
        let id = ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        ctx.set_single_selection(Some(id));
        Ok(format!("mock-imported {} entities={}", args[0], ctx.scene.len()))
    }

    /// 🔴 第 19 批（P7b 导入器插件化）：`asset.import` 按扩展名分派到注册表。
    /// 1) 自定义扩展名 `.tst`（大小写不敏感）走 mock 导入器；2) 未注册扩展名 Err 且列出已支持；
    /// 3) `ctx.registry` 为空显式报错（不回退内置）；4) `plugin.list` 自描述含 importers。
    ///
    /// 反向验证：把 `plugin.rs` 里 `let importer = if true { // importer_dispatch_by_ext`
    /// 改成 `if false {` ⇒ 分派恒为 None，`.tst` 导入失败，本判据红。
    #[test]
    fn importer_registry_dispatches_by_extension_and_lists_supported() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        assert_eq!(reg.importer_extensions(), vec!["glb"]);
        reg.add_importer("tst", mock_tst_importer);
        assert!(reg.importer_for("GLB").is_some(), "扩展名查找必须大小写不敏感");

        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        let out = reg
            .run_command("asset.import", &["foo.TST"], &mut ctx)
            .expect("自定义扩展名应分派到 mock 导入器");
        assert!(out.contains("mock-imported foo.TST"), "{out}");
        assert_eq!(ctx.scene.len(), 1);

        let err = reg
            .run_command("asset.import", &["x.zzz"], &mut ctx)
            .expect_err("未注册扩展名必须报错");
        assert!(
            err.contains("未注册的导入器") && err.contains("tst") && err.contains("glb"),
            "{err}"
        );
        assert_eq!(ctx.scene.len(), 1, "拒绝导入不得改场景");

        let list = reg.run_command("plugin.list", &[], &mut ctx).unwrap();
        assert!(list.contains("importers=[\"glb\", \"tst\"]"), "{list}");

        let mut scene2 = Scene::new();
        let mut undo2 = crate::engine::undo::UndoStack::new(8);
        let mut ctx2 = PluginCtx::new(&mut scene2, &mut undo2, 0.0, 0.016);
        let err = reg
            .run_command("asset.import", &["assets/props/barrel_metal.glb"], &mut ctx2)
            .expect_err("registry 未接入必须显式报错");
        assert!(err.contains("registry"), "{err}");
        assert_eq!(ctx2.scene.len(), 0);
    }

    fn test_plugin_row(ctx: &mut PluginCtx<'_>) -> Option<String> {
        Some(format!("plugrow ents={}", ctx.scene.len()))
    }

    /// 🔴 第 19 批（P7c 编辑器行扩展点）：插件注册的行真的进入检视面板。
    /// 1) `editor_rows` 返回内置 `debug.sim` 行与测试插件行（顺序 = 注册顺序）；
    /// 2) `inspector_lines_with_edit_and_extra` 把扩展行追加在内置行之后；
    /// 3) `panel_quads_with_stats_and_rows` 的 quad 数严格多于不带扩展行（真的画出来了）。
    ///
    /// 反向验证：把 `editor_rows` 里 `if true { // editor_rows_hook` 改成 `if false {`
    /// ⇒ 扩展行列表恒空，本判据红。
    #[test]
    fn editor_rows_hook_appends_plugin_rows_to_inspector_panel() {
        use crate::engine::editor::{panel_quads_with_stats_and_rows, TreeFilter};
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        assert!(reg.editor_row_names().contains(&"debug.sim"));
        reg.add_editor_row("test.row", test_plugin_row);

        let mut scene = Scene::new();
        let e = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let rows = reg.editor_rows(&mut ctx);
        assert!(rows.iter().any(|r| r == "plugrow ents=1"), "{rows:?}");
        assert!(rows.iter().any(|r| r.starts_with("sim ")), "{rows:?}");

        let base = panel_quads_with_stats_and_rows(
            ctx.scene,
            &[e],
            TreeFilter::Editable,
            0,
            1280.0,
            720.0,
            1.0,
            None,
            None,
            &[],
        );
        let with_rows = panel_quads_with_stats_and_rows(
            ctx.scene,
            &[e],
            TreeFilter::Editable,
            0,
            1280.0,
            720.0,
            1.0,
            None,
            None,
            &rows,
        );
        assert!(
            with_rows.len() > base.len(),
            "扩展行必须真的画进面板：base={} with={}",
            base.len(),
            with_rows.len()
        );
        let lines = crate::engine::editor::inspector_lines_with_edit_and_extra(
            ctx.scene,
            Some(e),
            None,
            &rows,
        );
        assert_eq!(&lines[lines.len() - rows.len()..], rows.as_slice());
        assert!(lines.iter().any(|l| l == "plugrow ents=1"));
    }


    struct MockTraitPlugin;
    impl EnginePlugin for MockTraitPlugin {
        fn name(&self) -> &'static str {
            "mock_trait"
        }
        fn register(&mut self, reg: &mut PluginRegistry) {
            reg.add_command("mock.ping", "mock 插件命令", |_ctx, _args| {
                Ok("pong".to_string())
            });
        }
    }

    /// 🔴 第 21 批（P7 收尾 `EnginePlugin` trait）：`Registry::install` 登记名字并真的调 `register`。
    /// 1) `install` 后 `plugin_names` 含该名字；2) 命令真能跑；3) 同名二次安装 panic。
    ///
    /// 反向验证：把 `plugin.rs` 里 `if true { // install_runs_register` 改成 `if false {`
    /// ⇒ `register` 不被调用、命令不存在，本判据红。
    #[test]
    fn engine_plugin_trait_registers_and_rejects_duplicate_install() {
        let mut reg = PluginRegistry::new();
        reg.install(&mut DebugPlugin);
        assert_eq!(reg.plugin_names(), &["debug"]);
        reg.install(&mut MockTraitPlugin);
        assert!(reg.plugin_names().contains(&"mock_trait"));

        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        assert_eq!(
            reg.run_command("mock.ping", &[], &mut ctx).unwrap(),
            "pong"
        );

        let dup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            reg.install(&mut MockTraitPlugin);
        }));
        assert!(dup.is_err(), "同名二次安装必须 panic");
    }

    /// 🔴 第 21 批（P7 收尾 清单 `plugins/<name>/plugin.toml`）：数据驱动启停 + 声明校验。
    /// 1) 没有 plugins 目录 ⇒ 内置 debug 默认装上、命令可用；
    /// 2) `enabled = false` ⇒ 不安装（plugin_names 空、命令连不上）；
    /// 3) 声明了未注册的命令 / 未注册的资产类型 ⇒ Err 且都列出；
    /// 4) 清单写未知的内置插件名 ⇒ Err（防止名字拼错以为禁用了）。
    ///
    /// 反向验证：把 `plugin.rs` 里 `let enabled = if true { // manifest_enabled_gate` 改成 `if false {`
    /// ⇒ 禁用清单被无视、debug 照样装上，第 2 条红。
    #[test]
    fn plugin_manifest_controls_enablement_and_validates_declarations() {
        let base = std::env::temp_dir().join(format!("sf_plugin_enable_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        // 1) 没有清单目录 = 默认启用
        let mut reg = PluginRegistry::new();
        let names = install_builtin_plugins(&mut reg, &base.join("absent")).unwrap();
        assert_eq!(names, vec!["debug".to_string()], "无清单时应默认装上内置插件");

        // 2) enabled = false ⇒ 不装
        let off = base.join("off");
        std::fs::create_dir_all(off.join("debug")).unwrap();
        std::fs::write(
            off.join("debug/plugin.toml"),
            "name = \"debug\"\nenabled = false\n",
        )
        .unwrap();
        let mut reg = PluginRegistry::new();
        let names = install_builtin_plugins(&mut reg, &off).unwrap();
        assert!(names.is_empty(), "enabled=false 的插件不得安装");
        assert!(reg.plugin_names().is_empty());
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let e = reg
            .run_command("scene.count", &[], &mut ctx)
            .expect_err("没装 debug 插件时命令必须不存在");
        assert!(e.contains("没有这条命令"), "{e}");

        // 3) 声明校验：未注册命令 + 未注册资产类型 ⇒ Err 一次列全
        let bad = base.join("bad");
        std::fs::create_dir_all(bad.join("debug")).unwrap();
        std::fs::write(
            bad.join("debug/plugin.toml"),
            "name = \"debug\"\ncommands = [\"no.such_cmd\"]\nasset_types = [\"obj\"]\n",
        )
        .unwrap();
        let mut reg = PluginRegistry::new();
        let err = install_builtin_plugins(&mut reg, &bad).unwrap_err();
        assert!(
            err.contains("no.such_cmd") && err.contains("资产类型 obj"),
            "{err}"
        );

        // 4) 未知插件名
        let unknown = base.join("unknown");
        std::fs::create_dir_all(unknown.join("ghost")).unwrap();
        std::fs::write(unknown.join("ghost/plugin.toml"), "name = \"ghost\"\n").unwrap();
        let mut reg = PluginRegistry::new();
        let err = install_builtin_plugins(&mut reg, &unknown).unwrap_err();
        assert!(err.contains("ghost"), "{err}");

        let _ = std::fs::remove_dir_all(&base);
    }

    /// 仓库的 `plugins/debug/plugin.toml` 必须与内置 debug 插件当前注册面**逐项一致**
    /// （命令全集 + 导入器扩展名）—— 加/删命令时清单要跟着改，否则这份数据驱动声明会过期说谎。
    #[test]
    fn debug_manifest_matches_registered_surface() {
        let dir = std::path::Path::new("plugins");
        let manifests = crate::engine::plugin_manifest::load_manifests(dir)
            .expect("仓库 plugins/ 清单必须合法");
        let m = manifests
            .iter()
            .find(|m| m.name == "debug")
            .expect("仓库应有 plugins/debug/plugin.toml");
        let mut reg = PluginRegistry::new();
        install_builtin_plugins(&mut reg, dir).expect("仓库清单应可安装");
        let mut reg_cmds: Vec<String> = reg.command_names().into_iter().map(str::to_string).collect();
        reg_cmds.sort();
        let mut man_cmds = m.commands.clone();
        man_cmds.sort();
        assert_eq!(
            man_cmds, reg_cmds,
            "plugins/debug/plugin.toml 的 commands 必须等于当前注册的全部命令（加/删命令要同步清单）"
        );
        let mut man_ext = m.asset_types.clone();
        man_ext.sort();
        assert_eq!(
            man_ext,
            vec!["glb".to_string()],
            "plugins/debug/plugin.toml 的 asset_types 必须等于内置导入器扩展名"
        );
        assert!(m.enabled, "仓库的 debug 清单必须 enabled = true（默认启用）");
    }



    /// 🔴 第 25 批（E3 工具化：检视面板可编辑缩放）：
    /// 1) `InspectorField` 循环包含 ScaleX/ScaleY/ScaleZ（label SX/SY/SZ）；
    /// 2) `build_set_transform_args_for_field` 对缩放字段生成 8 参数（id x y z yaw sx sy sz）→
    ///    `scene.set_transform` 逐轴写回 `Transform.scale`；`field_value` 能读回缩放；
    /// 3) 5 参数 `scene.set_transform` 保持 scale 不变；
    /// 4) 非正 / NaN 缩放（命令与 builder）一律拒绝；
    /// 5) 检视面板 16 行，末行显示 `scale x y z`（旧索引 0..14 不动）。
    ///
    /// 反向验证：把 `editor.rs` 里的 `if true { // inspector_scale_args` 改成 `if false {`
    /// ⇒ builder 不再附带 sx sy sz，`scene.set_transform` 只收到 5 个参数，scale 不变，本判据红。
    #[test]
    fn inspector_scale_fields_edit_transform_scale_through_set_transform() {
        use crate::engine::editor::{
            build_set_transform_args_for_field, inspector_lines, InspectorField,
            InspectorNumericEdit,
        };
        use crate::engine::scene::Transform;

        // 1) 字段循环
        let mut f = InspectorField::PosX;
        let mut seen = Vec::new();
        for _ in 0..7 {
            seen.push(f);
            f = f.next();
        }
        assert_eq!(
            seen,
            vec![
                InspectorField::PosX,
                InspectorField::PosY,
                InspectorField::PosZ,
                InspectorField::Yaw,
                InspectorField::ScaleX,
                InspectorField::ScaleY,
                InspectorField::ScaleZ
            ]
        );
        assert_eq!(f, InspectorField::PosX, "7 步后回到 PosX");
        assert_eq!(InspectorField::ScaleX.label(), "SX");
        assert_eq!(InspectorField::ScaleY.label(), "SY");
        assert_eq!(InspectorField::ScaleZ.label(), "SZ");

        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let e = scene.spawn(None, Transform::IDENTITY);
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // 2) builder：ScaleY → 8 参数；命令写回 scale (1, 2.5, 1)
        let args = build_set_transform_args_for_field(ctx.scene, e, InspectorField::ScaleY, 2.5)
            .expect("缩放字段应能生成参数");
        assert_eq!(
            args.len(),
            8,
            "缩放字段应是 8 参数（id x y z yaw sx sy sz）：{args:?}"
        );
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        reg.run_command("scene.set_transform", &argv, &mut ctx).unwrap();
        let sc = ctx.scene.local(e).unwrap().scale;
        assert!(
            (sc - glam::Vec3::new(1.0, 2.5, 1.0)).length() < 1e-6,
            "{sc:?}"
        );
        assert_eq!(
            InspectorNumericEdit::field_value(ctx.scene, e, InspectorField::ScaleY),
            Some(2.5)
        );

        // 3) 5 参数调用保持 scale 不变
        reg.run_command(
            "scene.set_transform",
            &["0", "1.0", "2.0", "3.0", "0.5"],
            &mut ctx,
        )
        .unwrap();
        assert!(
            (ctx.scene.local(e).unwrap().scale - glam::Vec3::new(1.0, 2.5, 1.0)).length() < 1e-6
        );

        // 4) 非正 / NaN 缩放拒绝（命令）
        for bad in [
            vec!["0", "0", "0", "0", "0", "0", "1", "1"],
            vec!["0", "0", "0", "0", "0", "1", "-1", "1"],
            vec!["0", "0", "0", "0", "0", "1", "NaN", "1"],
        ] {
            let r = reg.run_command("scene.set_transform", &bad, &mut ctx);
            assert!(r.is_err(), "{bad:?} 必须被拒");
        }
        // builder 也拒绝非正缩放
        assert!(
            build_set_transform_args_for_field(ctx.scene, e, InspectorField::ScaleX, 0.0).is_err()
        );
        assert!(
            build_set_transform_args_for_field(ctx.scene, e, InspectorField::ScaleX, -2.0).is_err()
        );
        assert!(
            (ctx.scene.local(e).unwrap().scale - glam::Vec3::new(1.0, 2.5, 1.0)).length() < 1e-6
        );

        // 5) 检视面板：16 行，末行是 scale
        let lines = inspector_lines(ctx.scene, Some(e));
        assert_eq!(lines.len(), 16, "{lines:?}");
        assert_eq!(lines[15], "scale 1.000 2.500 1.000");
    }


    /// 🔴 第 26 批（E3 工具化：多选批量操作）：多选后 `scene.despawn` 删全部选中（上级+子级联不重复报错）、
    /// `scene.visible`、`scene.set_emissive` 都作用于全部选中；只读成员混入多选时原子拒绝；
    /// 单选中输出与旧格式一致。
    ///
    /// 反向验证：把 `scene.despawn` 循环里的 `if ctx.scene.is_alive(id) { // multi_despawn_alive`
    /// 改成 `if false {` ⇒ 多选删除一个都不删，本判据红。
    #[test]
    fn multi_selection_despawn_visible_emissive_operate_on_all_selected() {
        use crate::engine::scene::Transform;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        {
            let ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let root = ctx.scene.spawn(None, Transform::IDENTITY);
            let _child = ctx.scene.spawn(Some(root), Transform::IDENTITY);
            let _a = ctx.scene.spawn(None, Transform::IDENTITY);
            let _b = ctx.scene.spawn(None, Transform::IDENTITY);
        }
        // 多选 #0(根)+#1(子)+#3 → despawn：根级联带走 #1，#3 单独删，共 3 个；#2 留下
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.select_many", &["0,1,3"], &mut ctx).unwrap();
            let msg = reg.run_command("scene.despawn", &[], &mut ctx).expect("多选删除应成功");
            assert!(msg.contains("#0,#1,#3"), "输出应列出全部选中：{msg}");
            assert!(msg.contains("共 3 个"), "级联计数：{msg}");
            assert_eq!(ctx.scene.len(), 1, "只应剩 #2：{msg}");
            assert!(
                ctx.selection.is_none() && ctx.selected_ids().is_empty(),
                "删完清空选中"
            );
        }
        // 撤销回到 4 个
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.undo", &[], &mut ctx).expect("撤销");
            assert_eq!(ctx.scene.len(), 4, "撤销后实体数回 4");
        }
        // visible 多选
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.select_many", &["2,3"], &mut ctx).unwrap();
            let msg = reg.run_command("scene.visible", &["0"], &mut ctx).unwrap();
            assert!(msg.contains("2 entities"), "{msg}");
            let i2 = ctx.scene.entity_at_index(2).unwrap();
            let i3 = ctx.scene.entity_at_index(3).unwrap();
            assert!(!ctx.scene.is_visible(i2) && !ctx.scene.is_visible(i3), "两个都要隐藏");
            // 单选恢复 #2 → #3 保持隐藏；单选输出保持旧格式
            reg.run_command("scene.select_many", &["2"], &mut ctx).unwrap();
            let msg = reg.run_command("scene.visible", &["1"], &mut ctx).unwrap();
            assert!(msg.contains("#2 = true"), "单选输出保持旧格式：{msg}");
            assert!(ctx.scene.is_visible(i2) && !ctx.scene.is_visible(i3), "单选只恢复 #2");
        }
        // emissive 多选 + 只读原子拒绝
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("scene.select_many", &["2,3"], &mut ctx).unwrap();
            let msg = reg.run_command("scene.set_emissive", &["2.5"], &mut ctx).unwrap();
            assert!(msg.contains("2 entities"), "{msg}");
            let i2 = ctx.scene.entity_at_index(2).unwrap();
            let i3 = ctx.scene.entity_at_index(3).unwrap();
            assert!((ctx.scene.emissive_of(i2).unwrap() - 2.5).abs() < 1e-6);
            assert!((ctx.scene.emissive_of(i3).unwrap() - 2.5).abs() < 1e-6);
            // 单选格式（旧行为）
            reg.run_command("scene.select_many", &["2"], &mut ctx).unwrap();
            let msg = reg.run_command("scene.set_emissive", &["0.5"], &mut ctx).unwrap();
            assert!(msg.contains("emissive #2 = 0.500"), "{msg}");
            // 只读混入多选 → 整批拒绝，一个都不改
            ctx.scene.set_readonly(i3, true).unwrap();
            reg.run_command("scene.select_many", &["2,3"], &mut ctx).unwrap();
            let err = reg
                .run_command("scene.set_emissive", &["9.0"], &mut ctx)
                .expect_err("只读成员必须拒绝");
            assert!(err.contains("只读"), "{err}");
            let i2 = ctx.scene.entity_at_index(2).unwrap();
            assert!(
                (ctx.scene.emissive_of(i2).unwrap() - 0.5).abs() < 1e-6,
                "拒绝了就不许改 #2"
            );
            // 多选删除同样原子拒绝
            let err = reg
                .run_command("scene.despawn", &[], &mut ctx)
                .expect_err("多选里有只读必须拒绝删除");
            assert!(err.contains("只读"), "{err}");
            assert_eq!(ctx.scene.len(), 4, "拒绝后实体数不变");
        }
    }


    /// 🔴 第 30 批（E3 工具化：命令自省 `help` + 编辑器路径注入注册表）：
    /// 1) `help` 无参列出全部命令（单行、含 `help = ` 自身与 `scene.count = `）；
    /// 2) `help scene.` 只出 scene.*、不含 asset.*；3) `help scene.count` 恰好一条；
    /// 4) 未知前缀 / 未注入注册表都报 Err 并点名原因；5) `help_rows` 纯函数按前缀筛；
    /// 6) `run_editor_command` 必须注入 `ctx.registry = Some(&self.plugins)`（否则 asset.import / help
    ///    在编辑器路径报「注册表未接入」，与 AIPC 路径能力分叉）。
    ///
    /// 反向验证：把 `plugin.rs` 里 `if true { // help_prefix_gate` 改成 `if false {`
    /// ⇒ `help scene.` 不再按前缀筛（混进 asset.*），本判据红。
    #[test]
    fn help_command_lists_prefix_filtered_commands_and_editor_path_has_registry() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.registry = Some(&reg);

        // 1) 全量
        let all = reg.run_command("help", &[], &mut ctx).unwrap();
        assert!(!all.contains('\n'), "help 输出必须单行（AIPC OK 一行）");
        assert!(all.contains("help = "), "help 必须列出自己");
        assert!(all.contains("scene.count = "));
        assert!(all.contains(&format!("commands={}", reg.command_names().len())));

        // 2) 前缀过滤
        let sc = reg.run_command("help", &["scene."], &mut ctx).unwrap();
        assert!(sc.contains("scene.count = "));
        assert!(!sc.contains("asset."), "prefix 过滤失效，混进了 asset.*：{sc:.300}");
        assert!(sc.contains("prefix=scene."));
        let rows: Vec<&str> = sc.split(" | ").skip(1).collect();
        assert!(rows.len() > 10, "scene.* 应有多条：{}", rows.len());
        assert!(rows.iter().all(|r| r.starts_with("scene.")), "{rows:?}");

        // 3) 精确名
        let one = reg.run_command("help", &["scene.count"], &mut ctx).unwrap();
        assert!(one.contains("commands=1 prefix=scene.count"), "{one:.200}");
        assert!(one.contains("scene.count = "));

        // 4) 未知前缀 / 未注入注册表
        let err = reg
            .run_command("help", &["zzz."], &mut ctx)
            .expect_err("未知前缀必须 Err");
        assert!(err.contains("没有匹配"), "{err}");
        let mut ctx2 = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let err = reg.run_command("help", &[], &mut ctx2).expect_err("无注册表必须 Err");
        assert!(err.contains("registry"), "{err}");

        // 5) 纯函数
        let rows = help_rows(reg.command_help(), "gizmo.");
        assert!(!rows.is_empty());
        assert!(rows.iter().all(|r| r.starts_with("gizmo.")));

        // 6) 编辑器入口注入 registry（结构扫描）
        let ev = include_str!("../app_events.rs");
        let start = ev
            .find("fn run_editor_command")
            .expect("找不到 run_editor_command");
        let rest = &ev[start..];
        let end = rest.find("\n    }").unwrap_or(rest.len());
        let body = &rest[..end];
        assert!(
            body.contains("ctx.registry = Some(&self.plugins);"),
            "run_editor_command 未注入 ctx.registry（编辑器路径会缺注册表）"
        );
    }


    /// 🔴 第 31 批（E3 工具化：资产资产列表过滤）：`asset.browse` / `asset.count` / `asset.step`
    /// 第三参数可选「路径子串」（大小写不敏感）；过滤后仍保留分屏/选中语义；
    /// 过滤空表提示「无匹配（…）」与「空目录」区分（三态约定）。
    /// 反向验证：把 `asset_browser.rs` 里 `if true { // asset_filter_match` 改成 `if false {`
    /// ⇒ filtered 恒返回全部条目 ⇒ `asset.count barrier` 的数量断言红，本判据红。
    #[test]
    fn asset_browser_commands_filter_by_substring_and_preserve_paging() {
        use crate::engine::asset_browser::AssetBrowser;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);

        // 期望值：直接按 scan 结果数（不硬编码资产数量）
        let all = AssetBrowser::scan("assets/props", 8).expect("扫描 assets/props");
        assert!(all.len() > 10, "仓库 props 应有多条 GLB");
        let expect_barrier = (0..all.len())
            .filter(|i| all.entry_at(*i).unwrap().path.contains("barrier"))
            .count();
        assert!(expect_barrier >= 2, "barrier 应匹配多条：{expect_barrier}");

        // 1) count：无过滤 vs 过滤（大小写不敏感）
        let c0 = reg.run_command("asset.count", &[], &mut ctx).unwrap();
        assert!(c0.contains(&format!("assets={}", all.len())), "{c0}");
        assert!(!c0.contains("filter="), "无过滤时不该出现 filter=：{c0}");
        let c1 = reg.run_command("asset.count", &["barrier"], &mut ctx).unwrap();
        assert!(
            c1.contains(&format!("assets={expect_barrier}")) && c1.contains("filter=barrier"),
            "{c1}"
        );
        let c2 = reg.run_command("asset.count", &["BARRIER"], &mut ctx).unwrap();
        assert!(c2.contains(&format!("assets={expect_barrier}")), "大小写不敏感：{c2}");

        // 2) browse：过滤后各行只含匹配项、带 filter 回显；未过滤时无 filter=
        let b1 = reg
            .run_command("asset.browse", &["0", "64", "barrier"], &mut ctx)
            .unwrap();
        assert!(b1.contains("filter=barrier") && b1.contains("barrier"), "{b1:.200}");
        assert!(!b1.contains("crate") && !b1.contains("building"), "混入未匹配条目：{b1:.300}");
        let b0 = reg.run_command("asset.browse", &["0", "64"], &mut ctx).unwrap();
        assert!(!b0.contains("filter="), "{b0:.200}");
        assert!(b0.contains("crate") || b0.contains("building"), "未过滤应含全部类：{b0:.200}");

        // 3) 无匹配：与"空目录"区分
        let z = reg.run_command("asset.count", &["zzz-no-such"], &mut ctx).unwrap();
        assert!(z.contains("assets=0") && z.contains("empty=true"), "{z}");
        let bz = reg
            .run_command("asset.browse", &["0", "8", "zzz-no-such"], &mut ctx)
            .unwrap();
        assert!(bz.contains("无匹配（zzz-no-such）"), "{bz}");
        assert!(!bz.contains("空目录"), "过滤空表不该说空目录：{bz}");

        // 4) step：过滤后选中的路径仍属匹配集；空表 selected=None
        let st = reg.run_command("asset.step", &["0", "1", "barrier"], &mut ctx).unwrap();
        assert!(st.contains("selected=1") && st.contains("assets/props/barrier"), "{st}");
        let stz = reg.run_command("asset.step", &["0", "0", "zzz-no-such"], &mut ctx).unwrap();
        assert!(stz.contains("path=None"), "{stz}");

        // 5) 纯函数：filtered 保持排序、空串=不过滤、分屏语义在新表上
        let b = AssetBrowser::from_paths(
            vec![
                "assets/props/barrel_metal.glb".to_string(),
                "assets/props/crate_wood.glb".to_string(),
                "assets/props/barrel_red.glb".to_string(),
            ],
            2,
        );
        let f = b.filtered("BARREL");
        assert_eq!(f.len(), 2);
        assert_eq!(f.entry_at(0).unwrap().name, "barrel_metal.glb");
        assert_eq!(f.entry_at(1).unwrap().name, "barrel_red.glb");
        assert_eq!(b.filtered("").len(), 3, "空串不过滤");
        let mut f2 = f.clone();
        f2.move_selection(1);
        assert_eq!(f2.selected_index(), 1);
        assert_eq!(f2.page(), 0, "选中跟随到所在屏");
    }


    /// 第 32 批：`gizmo.mouse_drag`（AIPC 路径）多选时其余顶层选中项同量平移，相对位置保持。
    #[test]
    fn gizmo_mouse_drag_moves_all_selected_top_level_entities() {
        use crate::engine::scene::Transform;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let view = crate::engine::gizmo::ViewInfo {
            eye: glam::Vec3::new(0.0, 0.0, 5.0),
            forward: glam::Vec3::new(0.0, 0.0, -1.0),
            right: glam::Vec3::X,
            up: glam::Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let (a, b, c) = {
            let ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let a = ctx
                .scene
                .spawn(None, Transform::from_translation(glam::Vec3::new(0.0, 0.0, -3.0)));
            let b = ctx
                .scene
                .spawn(None, Transform::from_translation(glam::Vec3::new(2.0, 0.0, -3.0)));
            let c = ctx
                .scene
                .spawn(None, Transform::from_translation(glam::Vec3::new(-2.0, 0.0, -3.0)));
            (a, b, c)
        };
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        ctx.view = Some(view);
        ctx.set_multi_selection(vec![a, b, c]);
        let from =
            crate::engine::gizmo::project_to_ndc(&view, glam::Vec3::new(0.0, 0.5, -3.0)).unwrap();
        let to = (from.0, from.1 + 0.2);
        let out = reg
            .run_command(
                "gizmo.mouse_drag",
                &[
                    &format!("{:.6}", from.0),
                    &format!("{:.6}", from.1),
                    &format!("{:.6}", to.0),
                    &format!("{:.6}", to.1),
                ],
                &mut ctx,
            )
            .unwrap();
        assert!(out.contains("moved=3"), "应带动 3 个选中项：{out}");
        let ta = ctx.scene.local(a).unwrap().translation;
        let tb = ctx.scene.local(b).unwrap().translation;
        let tc = ctx.scene.local(c).unwrap().translation;
        assert!(ta.y > 0.05, "{ta:?}");
        assert!(
            (tb.y - ta.y).abs() < 1e-5 && (tb.x - 2.0).abs() < 1e-5,
            "{tb:?}"
        );
        assert!(
            (tc.y - ta.y).abs() < 1e-5 && (tc.x + 2.0).abs() < 1e-5,
            "{tc:?}"
        );
    }


    /// 🔴 第 33 批（E3 工具化：存盘路径记忆 + Ctrl+S / Ctrl+O）：
    /// 1) 没保存过时 `project.save` / `project.load` 无参报错（点明缺路径）；
    /// 2) 带路径保存后记住该路径；改场景再 `project.save` 无参 ⇒ 写回同一路径（内容更新）；
    /// 3) `project.load` 无参 ⇒ 按记下的路径重新载入（实体数回到存盘时数量）；
    /// 4) `project.new` 清掉记忆（新工程不会 Ctrl+S 覆盖旧工程）；
    /// 5) 路由：编辑态 Ctrl+S → SaveProject、Ctrl+O → ReloadProject；无 Ctrl / 播放态 / 抬起 → None；
    /// 6) app_events 接线扫描（KeyS/KeyO 映射 + 两个动作 + 无参命令调用）。
    ///
    /// 反向验证：把 `plugin.rs` 里 `if true { // project_save_reuse_path` 改成 `if false {`
    /// ⇒ `project.save` 无参又变回「缺路径」，本判据红。
    #[test]
    fn project_save_load_without_path_reuse_last_and_ctrl_s_routes() {
        use crate::engine::mode::Mode;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(16);
        let proj = std::env::temp_dir().join(format!("rv3d_b33_proj_{}.toml", std::process::id()));
        let proj_s = proj.to_string_lossy().into_owned();
        let _ = std::fs::remove_file(&proj);

        // 1) 没保存过：无参必须报错
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let err = reg
                .run_command("project.save", &[], &mut ctx)
                .expect_err("没路径必须报错");
            assert!(err.contains("缺路径"), "{err}");
            let err = reg
                .run_command("project.load", &[], &mut ctx)
                .expect_err("没路径必须报错");
            assert!(err.contains("缺路径"), "{err}");
        }
        // 带路径保存：记住路径，实体 1 个
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
            let out = reg.run_command("project.save", &[&proj_s], &mut ctx).unwrap();
            assert!(out.contains("entities=1"), "{out}");
            assert_eq!(
                ctx.scene
                    .project_file()
                    .map(|p| p.to_string_lossy().into_owned()),
                Some(proj_s.clone())
            );
        }
        assert!(proj.exists(), "工程文件应落盘");
        // 2) 再改场景 → 无参存盘写回同一文件
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
            let out = reg.run_command("project.save", &[], &mut ctx).unwrap();
            assert!(out.contains("entities=2") && out.contains(&proj_s), "{out}");
        }
        // 3) 再改场景 → 无参读回 ⇒ 回到 2 个
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
            assert_eq!(ctx.scene.len(), 3);
            let out = reg.run_command("project.load", &[], &mut ctx).unwrap();
            assert!(out.contains("entities=2") && out.contains(&proj_s), "{out}");
            assert_eq!(ctx.scene.len(), 2);
            assert_eq!(
                ctx.scene
                    .project_file()
                    .map(|p| p.to_string_lossy().into_owned()),
                Some(proj_s.clone())
            );
        }
        // 4) project.new 清掉记忆
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            reg.run_command("project.new", &[], &mut ctx).unwrap();
            assert!(ctx.scene.project_file().is_none(), "新工程必须忘掉旧路径");
            let err = reg
                .run_command("project.save", &[], &mut ctx)
                .expect_err("新工程无参存盘必须报错");
            assert!(err.contains("缺路径"), "{err}");
        }
        // 5) 路由
        use crate::engine::editor::{key_action_with_mods, KeyAction, KeyKind};
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::S, true, true),
            Some(KeyAction::SaveProject)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::O, true, true),
            Some(KeyAction::ReloadProject)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::S, false, true),
            None
        );
        assert_eq!(
            key_action_with_mods(Mode::Play, KeyKind::S, true, true),
            None
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::O, true, false),
            None
        );
        // 6) 接线扫描
        let ev = include_str!("../app_events.rs");
        assert!(ev.contains("KeyCode::KeyS => KeyKind::S"), "KeyS 未映射");
        assert!(ev.contains("KeyCode::KeyO => KeyKind::O"), "KeyO 未映射");
        assert!(ev.contains("KeyAction::SaveProject") && ev.contains("KeyAction::ReloadProject"));
        assert!(
            ev.contains("\"project.save\", &[]"),
            "Ctrl+S 未走无参 project.save"
        );
        assert!(
            ev.contains("\"project.load\", &[]"),
            "Ctrl+O 未走无参 project.load"
        );
        let _ = std::fs::remove_file(&proj);
    }


    /// 第 48 批（E3 工具化）：`scene.select_step <+1|-1>` 按 `ctx.tree_filter` 的可见行步进选中
    /// （与编辑器 ↑/↓ 共用 `tree_rows` / `step_tree_selection`）：两端回绕、无选中向下选第一行/
    /// 向上选最后一行、非法步进报错且不改选中；Editable 过滤跳过只读、All 过滤包含只读；
    /// 选中不是场景内容 ⇒ 不压撤销栈。
    ///
    /// 反向验证：把命令里的 `tree_rows(ctx.scene, ctx.tree_filter)` 改成
    /// `tree_rows(ctx.scene, crate::engine::editor::TreeFilter::All)` ⇒ Editable 断言红。
    #[test]
    fn scene_select_step_walks_visible_rows_and_respects_filter() {
        use crate::engine::editor::TreeFilter;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let a = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let b = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let ro = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        scene.set_readonly(ro, true).unwrap();
        let mut undo = crate::engine::undo::UndoStack::new(16);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.tree_filter = TreeFilter::Editable;
            reg.run_command("scene.select_step", &["+1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(a), "无选中 +1 应选第一行");
            assert_eq!(ctx.selections, vec![a]);
            reg.run_command("scene.select_step", &["+1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(b), "Editable 过滤应跳过只读 ro");
            reg.run_command("scene.select_step", &["-1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(a), "-1 回到 a");
            reg.run_command("scene.select_step", &["-1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(b), "两端回绕：a 的上一行是 b");
            ctx.selection = None;
            ctx.selections.clear();
            reg.run_command("scene.select_step", &["-1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(b), "无选中 -1 应选最后一行");
            ctx.selection = Some(a);
            ctx.selections = vec![a];
            assert!(
                reg.run_command("scene.select_step", &["0"], &mut ctx).is_err(),
                "步进 0 必须报错"
            );
            assert_eq!(ctx.selection, Some(a), "报错不得改选中");
            ctx.tree_filter = TreeFilter::All;
            ctx.selection = Some(b);
            ctx.selections = vec![b];
            reg.run_command("scene.select_step", &["+1"], &mut ctx).unwrap();
            assert_eq!(ctx.selection, Some(ro), "All 过滤下应走到只读实体 ro");
        }
        assert_eq!(undo.past_len(), 0, "步进选中不是场景改动，不许压撤销栈");
    }

    /// 第 49 批（E3 工具化：AIPC 批量回执）：`plugin.batch` 按独立 `;` token 顺序执行多条命令，
    /// 回执合并；第 k 步失败时 Err 带步号/命令名与「前 k-1 步已执行」；嵌套 plugin.batch 拒绝；
    /// 外层不压撤销（内层每条各自记录，撤销语义与逐条发送一致）；无注册表明确报错。
    ///
    /// 反向验证：把 `run_command` 里 `&& name != "plugin.batch"` 改成 `&& true`
    /// ⇒ 外层也记一笔（`past_len` 变 2 而非 1），本判据红。
    #[test]
    fn plugin_batch_runs_commands_in_order_and_stops_on_error() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(16);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.registry = Some(&reg);
            let out = reg
                .run_command("plugin.batch", &["scene.spawn", ";", "scene.count"], &mut ctx)
                .expect("两步都应成功");
            assert!(out.starts_with("batch: 2 步 OK："), "{out}");
            assert_eq!(ctx.scene.len(), 1, "scene.spawn 应生效");
            assert_eq!(ctx.undo.past_len(), 1, "批量本身不许再记一层撤销");
            let err = reg
                .run_command(
                    "plugin.batch",
                    &["scene.spawn", ";", "scene.set_transform", "999", "1", "1", "1"],
                    &mut ctx,
                )
                .expect_err("第 2 步应失败");
            assert!(
                err.contains("第 2 步") && err.contains("scene.set_transform"),
                "{err}"
            );
            assert!(err.contains("前 1 步已执行"), "{err}");
            assert_eq!(ctx.scene.len(), 2, "第 1 步的 spawn 应已执行");
            let err = reg
                .run_command("plugin.batch", &["plugin.batch", "scene.count"], &mut ctx)
                .expect_err("嵌套应被拒绝");
            assert!(err.contains("嵌套"), "{err}");
            assert_eq!(ctx.scene.len(), 2, "嵌套拒绝不改场景");
            assert!(
                reg.run_command("plugin.batch", &[";"], &mut ctx).is_err(),
                "纯分号应报用法"
            );
            assert!(
                reg.run_command("plugin.batch", &[], &mut ctx).is_err(),
                "空参数应报用法"
            );
        }
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let err = reg
                .run_command("plugin.batch", &["scene.count"], &mut ctx)
                .expect_err("无注册表必须报错");
            assert!(err.contains("注册表"), "{err}");
        }
    }
    /// 第 51 批（E3）：`asset.step` 在 `ctx.asset_browser` 有实时列表时直接驱动它
    /// （AI 与编辑器面板同一份状态）；无实时列表时退回磁盘扫描。
    ///
    /// 反向验证：把 `src/engine/plugin.rs` 里 `asset.step` 的 `b.move_selection(shift);`
    /// 改成 `if false { b.move_selection(shift); }` ⇒ 实时列表的选中/屏号断言红。
    #[test]
    fn asset_step_drives_the_live_editor_browser_when_attached() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let paths: Vec<String> = (0..9).map(|i| format!("assets/props/m{i:02}.glb")).collect();
        let mut live = crate::engine::asset_browser::AssetBrowser::from_paths(paths, 4);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let out = reg
                .run_command("asset.step", &["0", "5"], &mut ctx)
                .expect("asset.step 应成功");
            assert!(out.contains("selected=5"), "选中回执不对：{out}");
            assert!(out.contains("page=1"), "屏号回执不对：{out}");
        }
        assert_eq!(live.selected_index(), 5, "实时列表的选中必须真动了");
        assert_eq!(live.page(), 1, "屏必须跟着选中项走");
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let out = reg
                .run_command("asset.step", &["0", "-2"], &mut ctx)
                .expect("asset.step 应成功");
            assert!(out.contains("selected=3") && out.contains("page=0"), "回执不对：{out}");
        }
        assert_eq!(live.selected_index(), 3);
        assert_eq!(live.page(), 0);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("asset.step", &["0", "0", "m08"], &mut ctx)
                .expect("asset.step 带过滤应成功");
        }
        assert_eq!(live.len(), 1, "带过滤子串时必须换成过滤后的实时列表");
        // 无实时列表：仍按磁盘扫描（旧行为不丢）。
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let out = reg
            .run_command("asset.step", &["0", "1"], &mut ctx)
            .expect("无面板时按磁盘扫描应成功");
        assert!(out.contains("selected=1"), "无面板退回扫描的回执不对：{out}");
    }

    /// 第 57 批（E3）：`asset.step` 的实时列表过滤是可清的：换过滤 / 清过滤时按面板同一路径
    /// 重扫全表（`filtered()` 有损，不能拿已过滤的列表二次过滤）；未过滤时按子串过滤不读盘。
    ///
    /// 反向验证：把 `src/engine/plugin.rs` 里 asset.step 的 `if live.has_filter() {`
    /// 改成 `if false {` ⇒ 换过滤后 live.len()==0，断言红。
    #[test]
    fn asset_step_rescans_when_changing_or_clearing_a_live_filter() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let paths: Vec<String> = (0..9).map(|i| format!("assets/props/m{i:02}.glb")).collect();
        let mut live = crate::engine::asset_browser::AssetBrowser::from_paths(paths, 4);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("asset.step", &["0", "0", "m08"], &mut ctx)
                .expect("asset.step 应成功");
        }
        assert_eq!(live.len(), 1, "未过滤的实时列表按子串过滤不读盘");
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("asset.step", &["0", "0", "barrier"], &mut ctx)
                .expect("asset.step 应成功");
        }
        assert!(
            live.has_filter() && live.len() >= 1,
            "换过滤必须按全表重扫，实际 len={}",
            live.len()
        );
        assert!(
            live.panel_lines().iter().skip(1).all(|l| l.contains("barrier")),
            "过滤后应只剩命中项"
        );
        let filtered = live.len();
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("asset.step", &["0", "0"], &mut ctx)
                .expect("asset.step 应成功");
        }
        assert!(!live.has_filter(), "不带过滤应清掉过滤");
        assert!(
            live.len() > filtered,
            "清过滤要回到全表（{} vs {filtered}）",
            live.len()
        );
    }

    /// 第 65 批（E3 资产管线）：`asset.browse` / `asset.count` / `asset.step` 的扫盘回退
    /// 必须和编辑器面板走同一份工程基准目录（`project_dir_or_default(scene.project_base_dir(), "assets/props")`），
    /// 自定义工程里不能还去扫进程相对路径。
    ///
    /// 反向验证：把 `asset.count` 的 `AssetBrowser::scan(&dir, 8)` 改回 `scan("assets/props", 8)`
    /// ⇒ 临时工程里数不到 2 条资产，断言红。
    #[test]
    fn asset_commands_scan_the_project_base_dir_like_the_editor_panel() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let base = std::env::temp_dir().join(format!(
            "steel_front_proj65_{}",
            std::process::id()
        ));
        let props = base.join("assets").join("props");
        std::fs::create_dir_all(&props).unwrap();
        std::fs::write(props.join("alpha_prop65.glb"), b"x").unwrap();
        std::fs::write(props.join("beta_prop65.glb"), b"x").unwrap();
        scene.set_project_base_dir(Some(base.clone()));
        let count;
        let browse;
        let step;
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            count = reg
                .run_command("asset.count", &["prop65"], &mut ctx)
                .expect("asset.count 应成功");
            browse = reg
                .run_command("asset.browse", &["0", "8", "prop65"], &mut ctx)
                .expect("asset.browse 应成功");
            step = reg
                .run_command("asset.step", &["0", "0", "prop65"], &mut ctx)
                .expect("asset.step 应成功");
        }
        let _ = std::fs::remove_dir_all(&base);
        assert!(count.contains("assets=2"), "asset.count 应扫工程基准目录：{count}");
        assert!(
            browse.contains("alpha_prop65.glb") && browse.contains("beta_prop65.glb"),
            "asset.browse 应看到工程基准目录里的资产：{browse}"
        );
        assert!(
            step.contains("alpha_prop65.glb"),
            "asset.step 的扫盘回退应同源：{step}"
        );
    }

    /// 第 66 批（E3 AI 控制面）：`editor.filter` / `gizmo.mode` 无参时与编辑器 F / TAB 键同语义
    /// （循环切换），显式参数与非法参数报错语义不变。
    ///
    /// 反向验证：把 `editor.filter` 的 `None => ctx.tree_filter.next(),` 改成
    /// `None => ctx.tree_filter,` ⇒ 无参切换断言红。
    #[test]
    fn editor_filter_and_gizmo_mode_toggle_without_arguments() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        // editor.filter：Editable → All → Editable
        assert_eq!(ctx.tree_filter, crate::engine::editor::TreeFilter::Editable);
        let out = reg.run_command("editor.filter", &[], &mut ctx).unwrap();
        assert!(out.contains("filter=all"), "无参应切到 all：{out}");
        assert_eq!(ctx.tree_filter, crate::engine::editor::TreeFilter::All);
        reg.run_command("editor.filter", &[], &mut ctx).unwrap();
        assert_eq!(ctx.tree_filter, crate::engine::editor::TreeFilter::Editable);
        assert!(reg.run_command("editor.filter", &["bogus"], &mut ctx).is_err());
        // gizmo.mode：Translate → Rotate → Scale → Translate；显式参数仍生效
        let m0 = ctx.gizmo_mode;
        let out = reg.run_command("gizmo.mode", &[], &mut ctx).unwrap();
        assert!(out.contains(m0.next().name()), "无参应循环到下一模式：{out}");
        assert_eq!(ctx.gizmo_mode, m0.next());
        reg.run_command("gizmo.mode", &[], &mut ctx).unwrap();
        reg.run_command("gizmo.mode", &[], &mut ctx).unwrap();
        assert_eq!(ctx.gizmo_mode, m0, "三次循环回到原模式");
        reg.run_command("gizmo.mode", &["rotate"], &mut ctx).unwrap();
        assert_eq!(ctx.gizmo_mode, crate::engine::gizmo::Mode::Rotate);
        assert!(reg.run_command("gizmo.mode", &["bogus"], &mut ctx).is_err());
    }

    /// 第 68 批（E3 场景树操作）：AIPC 清空选中 —— `scene.select_many none|clear|-1`
    /// （编辑器点空白清选的命令面；清空后 selection 与 selections 都为空）。
    ///
    /// 反向验证：把 `scene.select_many` 的 `return Ok("selection cleared".to_string());`
    /// 改成 `return Ok("selection nothing".to_string());` ⇒ 回执断言红。
    #[test]
    fn scene_select_many_none_clears_the_selection() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        reg.run_command("scene.select_many", &["0,1"], &mut ctx)
            .expect("选中 0,1 应成功");
        assert_eq!(ctx.selected_ids().len(), 2);
        for tok in ["none", "clear", "-1"] {
            reg.run_command("scene.select_many", &["0,1"], &mut ctx)
                .expect("选中 0,1 应成功");
            let out = reg
                .run_command("scene.select_many", &[tok], &mut ctx)
                .expect("清空选中应成功");
            assert!(out.contains("cleared"), "{tok}: 回执应说明已清空：{out}");
            assert!(ctx.selection.is_none(), "{tok}: selection 应清空");
            assert!(ctx.selections.is_empty(), "{tok}: selections 应清空");
        }
        let dump = reg.run_command("scene.dump", &[], &mut ctx).unwrap();
        assert!(
            dump.contains("selected=-"),
            "清空后 dump 不应带选中：{dump}"
        );
    }

    /// 第 74 批（E3 资产管线）：工程基准目录变化（project.save 换路径 / project.load 换工程）后，
    /// 实时资产面板按新基准目录重扫（保留每屏数），不再指着上一个工程的资产。
    ///
    /// 反向验证：把 `plugin.rs` 里 `run_command` 的
    /// `if ret.is_ok() && ctx.scene.project_base_dir() != base_before.as_deref() {`
    /// 改成 `if false {` ⇒ 保存/加载后资产面板还是旧列表，断言红。
    #[test]
    fn asset_panel_rescans_when_the_project_base_dir_changes() {
        use crate::engine::asset_browser::{rescan_for_project_base, AssetBrowser};
        let root = std::env::temp_dir().join("steel_front_b74_plugin");
        let base_a = root.join("proj_a");
        let base_b = root.join("proj_b");
        let _ = std::fs::remove_dir_all(&root);
        for (base, file) in [
            (&base_a, "alpha_only74.glb"),
            (&base_b, "beta_only74.glb"),
        ] {
            let props = base.join("assets").join("props");
            std::fs::create_dir_all(&props).expect("建临时 props 目录");
            std::fs::write(props.join(file), b"").expect("写占位 GLB");
        }
        // 1) 纯函数：基准目录 A→B 的重扫结果只含 B 的资产
        let old = rescan_for_project_base(Some(&base_a), 3).expect("扫 A 工程");
        assert!(
            old.panel_lines().iter().any(|l| l.contains("alpha_only74")),
            "A 工程应列出自己的资产：{:?}",
            old.panel_lines()
        );
        let new = rescan_for_project_base(Some(&base_b), 4).expect("扫 B 工程");
        assert!(
            new.panel_lines().iter().any(|l| l.contains("beta_only74")),
            "B 工程应列出自己的资产：{:?}",
            new.panel_lines()
        );
        assert!(
            !new.panel_lines().iter().any(|l| l.contains("alpha_only74")),
            "B 工程不该列出 A 的资产：{:?}",
            new.panel_lines()
        );
        assert_eq!(new.per_page(), 4);
        // 2) project.save 换基准目录：run_command 把实时面板重扫到新目录（保留每屏数）
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut live = AssetBrowser::from_paths(
            vec!["assets/props/old_only74.glb".to_string()],
            3,
        );
        let save_path = base_b.join("b74_project.toml");
        let save_s = save_path.to_str().expect("临时路径是 UTF-8").to_string();
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("project.save", &[save_s.as_str()], &mut ctx)
                .expect("project.save 应成功");
        }
        assert_eq!(live.per_page(), 3, "重扫保留每屏数");
        assert!(
            live.panel_lines().iter().any(|l| l.contains("beta_only74")),
            "保存换基准目录后资产面板应重扫到新工程资产：{:?}",
            live.panel_lines()
        );
        assert!(
            !live.panel_lines().iter().any(|l| l.contains("old_only74")),
            "旧列表不该留在新基准目录的面板：{:?}",
            live.panel_lines()
        );
        // 3) project.load 换基准目录（从 A 指到 B）：同样重扫
        scene.set_project_base_dir(Some(base_a.clone()));
        live = AssetBrowser::from_paths(
            vec!["assets/props/stale_only74.glb".to_string()],
            5,
        );
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            reg.run_command("project.load", &[save_s.as_str()], &mut ctx)
                .expect("project.load 应成功");
        }
        assert_eq!(live.per_page(), 5, "重扫保留每屏数");
        assert!(
            live.panel_lines().iter().any(|l| l.contains("beta_only74")),
            "加载换基准目录后资产面板应重扫到新工程资产：{:?}",
            live.panel_lines()
        );
        assert!(
            !live.panel_lines().iter().any(|l| l.contains("stale_only74")),
            "加载后旧列表不该留在面板：{:?}",
            live.panel_lines()
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 第 75 批（E3 资产管线）：`asset.step` 回执报出执行后的过滤子串——实时面板带过滤时写
    /// `panel_filter=<子串>`，清掉过滤后不再带；无面板扫盘回退写 `filter=<子串>`。
    ///
    /// 反向验证：把 `plugin.rs` 里 asset.step 的 `if had_live {`
    /// 改成 `if !had_live {` ⇒ 实时面板过滤时回执变成 `filter=` 而不是 `panel_filter=`，断言红。
    #[test]
    fn asset_step_reports_the_resulting_filter() {
        use crate::engine::asset_browser::AssetBrowser;
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let paths: Vec<String> = (0..9).map(|i| format!("assets/props/m{i:02}.glb")).collect();
        let mut live = AssetBrowser::from_paths(paths, 4);
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let out = reg
                .run_command("asset.step", &["0", "0", "m08"], &mut ctx)
                .expect("asset.step 带过滤应成功");
            assert!(
                out.contains("panel_filter=m08"),
                "实时面板过滤后回执应带 panel_filter=：{out}"
            );
            assert!(
                !out.contains(" filter=m08"),
                "实时面板不该回落成扫盘键 filter=：{out}"
            );
        }
        assert!(live.has_filter() && live.len() == 1, "实时列表应真的过滤了");
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let out = reg
                .run_command("asset.step", &["0", "0"], &mut ctx)
                .expect("asset.step 清过滤应成功");
            assert!(
                !out.contains("panel_filter="),
                "清掉过滤后回执不该带 panel_filter=：{out}"
            );
        }
        assert!(
            !live.has_filter() && live.len() > 1,
            "实时列表应清掉过滤并恢复全表：len={}",
            live.len()
        );
        // 无面板：扫盘回退按本次过滤子串输出 filter=
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let out = reg
                .run_command("asset.step", &["0", "1", "barrier"], &mut ctx)
                .expect("无面板扫盘应成功");
            assert!(
                out.contains("filter=barrier") && !out.contains("panel_filter="),
                "无面板回执应带 filter=barrier：{out}"
            );
        }
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            let out = reg
                .run_command("asset.step", &["0", "1"], &mut ctx)
                .expect("无面板不过滤应成功");
            assert!(
                !out.contains("filter=") && !out.contains("panel_filter="),
                "无过滤回执不该带过滤键：{out}"
            );
        }
    }


    /// 第 77 批（E3 资产管线）：`scene.instantiate` 按工程基准目录解析资产并规范化路径——
    /// 自定义工程里相对路径/面板给的绝对路径都能读；场景里存的是相对路径（存档不带机器路径）。
    ///
    /// 反向验证：把 `plugin.rs` 里 `scene.instantiate` 的
    /// `let (path, bytes) = crate::engine::scene_io::resolve_project_asset_bytes(...)` 那一行
    /// 换成旧的 `let (path, bytes) = (raw.to_string(), crate::engine::asset_source::global().read(raw)?);`
    /// ⇒ 自定义工程专属资产读不到（相对路径）/存成绝对路径（绝对路径），断言红。
    #[test]
    fn scene_instantiate_resolves_assets_against_the_project_base_dir() {
        let root = std::env::temp_dir().join("steel_front_b77_instantiate");
        let _ = std::fs::remove_dir_all(&root);
        let props = root.join("assets").join("props");
        std::fs::create_dir_all(&props).expect("建临时 props 目录");
        let src = std::fs::read("assets/props/capture_flag.glb").expect("读仓库样本 GLB");
        std::fs::write(props.join("b77_only.glb"), &src).expect("写工程专属 GLB");
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(16);
        scene.set_project_base_dir(Some(root.clone()));
        let abs = props.join("b77_only.glb");
        let abs_s = abs.to_str().expect("临时路径是 UTF-8").to_string();
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            // 1) 相对路径：旧实现走 cwd 找不到 b77_only.glb；现在从工程基准目录读
            reg.run_command("scene.instantiate", &["assets/props/b77_only.glb"], &mut ctx)
                .expect("自定义工程里按相对路径实例化应成功");
            // 2) 绝对路径（面板扫描给的形态）：要规范化成相对路径再存
            reg.run_command("scene.instantiate", &[abs_s.as_str()], &mut ctx)
                .expect("自定义工程里按绝对路径实例化应成功");
        }
        let mut meshes = Vec::new();
        for (id, _) in scene.iter_alive() {
            if let Some(m) = scene.mesh_of(id) {
                meshes.push(m.to_string());
            }
        }
        assert_eq!(
            meshes,
            vec![
                "assets/props/b77_only.glb".to_string(),
                "assets/props/b77_only.glb".to_string()
            ],
            "两条路径都应存规范化后的相对资产路径：{meshes:?}"
        );
        let dumped = crate::engine::scene_io::dump_lines(&scene).join("\n");
        assert!(
            dumped.contains("m=assets/props/b77_only.glb"),
            "场景里应是相对路径：{dumped}"
        );
        assert!(
            !dumped.contains(&root.to_string_lossy().to_string()),
            "场景转储不该夹带临时绝对路径：{dumped}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }


    /// 第 84 批（E3 资产管线）：`scene.mesh` 写入口规范化引用路径——仓库内存在的绝对路径存成
    /// 相对路径（存档可移植），缺失引用只统一反斜杠、保留原样（asset.list 仍能报 MISSING）。
    ///
    /// 反向验证：把 `plugin.rs` 里 `scene.mesh` 的
    /// `Some(crate::engine::scene_io::normalize_ref_path(ctx.scene, arg))` 改回 `Some(arg.to_string())`
    /// ⇒ 绝对路径原样落库，断言红。
    #[test]
    fn scene_mesh_normalizes_refs_and_keeps_missing() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let id = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let abs = std::env::current_dir()
            .expect("cwd")
            .join("assets")
            .join("props")
            .join("barrel_metal.glb");
        assert!(abs.is_file(), "样本资产应存在：{}", abs.display());
        let abs_s = abs.to_str().expect("路径是 UTF-8").to_string();
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.selection = Some(id);
            let out = reg
                .run_command("scene.mesh", &[abs_s.as_str()], &mut ctx)
                .expect("绑定仓库内绝对路径应成功");
            assert!(
                out.contains("assets/props/barrel_metal.glb")
                    && !out.contains(&abs_s),
                "回执应是规范化后的相对路径：{out}"
            );
            assert_eq!(
                ctx.scene.mesh_of(id).as_deref(),
                Some("assets/props/barrel_metal.glb"),
                "绝对路径应归一成相对路径"
            );
            // 缺失引用：只统一斜杠，保留可报 MISSING 的原样
            reg.run_command("scene.mesh", &["assets\\props\\phantom84.glb"], &mut ctx)
                .expect("缺失引用仍允许绑定");
            assert_eq!(
                ctx.scene.mesh_of(id).as_deref(),
                Some("assets/props/phantom84.glb"),
                "反斜杠引用应统一成 /"
            );
        }
    }


}
    /// 第 70 批（E3 资产管线）：编辑器面板挂着实时资产列表时，`asset.browse` / `asset.count`
    /// 读的就是面板这份列表（与 `asset.step` 同一原则：AI 与用户看同一份状态），不再另行扫盘。
    ///
    /// 反向验证：把 `plugin.rs` 里 `asset.count` 的 `Some(live) => live.filtered(filter),`
    /// 改成 `Some(live) => live.filtered("no_such_asset_zzz"),` ⇒ 计数断言红。
    #[test]
    fn asset_browse_and_count_read_the_live_panel_list() {
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(64);
        let paths: Vec<String> = (0..5)
            .map(|i| format!("assets/props/live_only70_{i:02}.glb"))
            .collect();
        let mut live = crate::engine::asset_browser::AssetBrowser::from_paths(paths, 2);
        live.move_selection(3);
        let (page0, sel0) = (live.page(), live.selected_index());
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let c = reg
                .run_command("asset.count", &[], &mut ctx)
                .expect("asset.count 应成功");
            assert!(c.contains("assets=5"), "有实时列表时应按面板计数：{c}");
            let cf = reg
                .run_command("asset.count", &["live_only70_03"], &mut ctx)
                .expect("asset.count 过滤应成功");
            assert!(cf.contains("assets=1"), "过滤应作用在面板列表上：{cf}");
            let b = reg
                .run_command("asset.browse", &["0", "2"], &mut ctx)
                .expect("asset.browse 应成功");
            assert!(
                b.contains("live_only70_00") && b.contains("live_only70_01"),
                "应列面板列表：{b}"
            );
            let b2 = reg
                .run_command("asset.browse", &["1", "2"], &mut ctx)
                .expect("asset.browse 翻屏应成功");
            assert!(
                b2.contains("live_only70_02") && b2.contains("live_only70_03"),
                "第二屏应对：{b2}"
            );
            let bf = reg
                .run_command("asset.browse", &["0", "8", "live_only70_04"], &mut ctx)
                .expect("asset.browse 过滤应成功");
            assert!(
                bf.contains("live_only70_04") && !bf.contains("live_only70_00"),
                "过滤应只留命中：{bf}"
            );
        }
        assert_eq!(
            (live.page(), live.selected_index()),
            (page0, sel0),
            "browse/count 不该改面板状态"
        );
        // 无实时列表：仍走磁盘扫描（旧行为不丢）
        let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
        let disk = reg
            .run_command("asset.count", &[], &mut ctx)
            .expect("无面板应走磁盘");
        assert!(disk.contains("assets="), "{disk}");
        assert!(
            !disk.contains("live_only70"),
            "无面板不该出现面板专属条目：{disk}"
        );
    }


    /// 第 71 批（E3 资产管线）：实时面板带过滤时，面板表头与 `asset.browse` / `asset.count`
    /// 回执都带出当前过滤子串（过滤后的少量条目不再被当成「工程里就这些」）。
    ///
    /// 反向验证：把 `asset_browser.rs` 里 `if let Some(f) = &self.filter {`
    /// 改成 `if let Some(f) = None::<&String> {` ⇒ 表头过滤标记断言红。
    #[test]
    fn asset_panel_shows_and_reports_its_active_filter() {
        use crate::engine::asset_browser::AssetBrowser;
        let paths: Vec<String> = (0..9).map(|i| format!("assets/props/m{i:02}.glb")).collect();
        let b = AssetBrowser::from_paths(paths.clone(), 4).filtered("m08");
        let head = &b.panel_lines()[0];
        assert!(head.contains("[m08]"), "过滤中的面板表头应标出过滤子串：{head}");
        assert!(head.contains("1/1 屏"), "表头仍要带屏码：{head}");
        assert!(
            crate::ui::text_width(head, 2.0) <= crate::engine::editor::ASSET_PANEL_INNER_W,
            "带过滤的表头越出面板内容区：{head}"
        );
        // 未过滤：不带过滤标记（旧表头不变）
        let plain = AssetBrowser::from_paths(paths.clone(), 4);
        assert!(
            !plain.panel_lines()[0].contains('['),
            "未过滤不该带过滤标记：{}",
            plain.panel_lines()[0]
        );
        // 面板过滤的实时列表：命令回执也带 panel_filter=
        let mut reg = PluginRegistry::new();
        register_debug_plugin(&mut reg);
        let mut scene = Scene::new();
        let mut undo = crate::engine::undo::UndoStack::new(8);
        let mut live = AssetBrowser::from_paths(paths, 4).filtered("m08");
        {
            let mut ctx = PluginCtx::new(&mut scene, &mut undo, 0.0, 0.016);
            ctx.asset_browser = Some(&mut live);
            let c = reg
                .run_command("asset.count", &[], &mut ctx)
                .expect("asset.count 应成功");
            assert!(
                c.contains("assets=1") && c.contains("panel_filter=m08"),
                "count 应报面板过滤：{c}"
            );
            let br = reg
                .run_command("asset.browse", &["0", "8"], &mut ctx)
                .expect("asset.browse 应成功");
            assert!(
                br.contains("panel_filter=m08") && br.contains("m08"),
                "browse 应报面板过滤：{br}"
            );
        }
        assert_eq!(live.len(), 1, "只读命令不该改面板过滤列表");
    }


