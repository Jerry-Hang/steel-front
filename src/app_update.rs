// 由 src/lib.rs 拆出（2026-11-12，纯移动 + 仅加 pub(crate)）：每帧的**逻辑更新**。
//
// 这是游戏规则真正跑起来的地方：输入 → 玩家移动/射击 → 波次与 AI → 目标点 → HUD 状态。
// 先整体搬出（`lib.rs` 曾 6320 行），后续可按"玩家/武器/波次/HUD"再切内部几段。
use std::time::Instant;

use crate::engine::camera::CameraMode;
use crate::{env_f32, env_truthy, last_fg_pid, my_pid, GameApp, GameState, Particle};

impl GameApp {
    /// 第 56 批（E3 布局）：场景树当前可见行数（与绘制同源的 `editor::tree_visible_rows`：
    /// 检视块行数含插件扩展行，与 `app_render` 取法一致；可编辑选中时底部 18 按钮还会压高度）。
    pub(crate) fn editor_tree_visible_rows(&mut self) -> usize {
        let (time, dt) = (self.game.time, self.game.last_dt.max(1e-4));
        let (sw, sh, raw_sc) = (
            self.game.hud.screen_w,
            self.game.hud.screen_h,
            self.game.hud.ui_scale(),
        );
        let sc = crate::engine::editor::editor_ui_scale(raw_sc, sw, sh);
        let mut pctx = crate::engine::plugin::PluginCtx::new(
            &mut self.game.scene,
            &mut self.undo,
            time,
            dt,
        );
        pctx.sim = self.sim;
        let plugin_rows = self.plugins.editor_rows(&mut pctx);
        let lines = crate::engine::editor::inspector_lines_with_edit_and_extra(
            pctx.scene,
            self.selection,
            Some(&self.inspector_edit),
            &plugin_rows,
        )
        .len();
        let can_edit_mat = self
            .selection
            .is_some_and(|id| pctx.scene.is_alive(id) && !pctx.scene.is_readonly(id));
        drop(pctx);
        crate::engine::editor::tree_visible_rows(
            sh,
            sc,
            lines + 2,
            self.selection.is_some(),
            can_edit_mat,
        )
    }

    /// 第 53 批（E3）：选中项变化后让场景树滚到它（AIPC 选中命令不经过编辑器按键分支，
    /// 旧实现 `tree_scroll` 只在↑/↓与滚轮里更新 ⇒ 选中窗口外的实体像没选中）。
    /// 只在 `selection` 变化时动作，不抢用户手动滚轮。第 56 批：窗口行数按动态可见行数算。
    pub(crate) fn reveal_tree_selection(&mut self, prev_selection: Option<crate::engine::scene::EntityId>) {
        if self.selection == prev_selection {
            return;
        }
        // 第 85 批（E3 撤销/存盘）：选中被 AIPC / 命令（或撤销清选中）换掉时若正在拖拽，先收尾
        // 拖拽（有变化照常记一步撤销）——否则拖拽继续作用在旧实体上、松手快照还会混进后续状态。
        self.finish_editor_drag_if_active();
        // 第 59 批：选中变了 ⇒ 退出数值直填（输入属于旧实体；面板不再显示编辑态，
        // Enter 也不会提交到新选中上——commit_target 是第二道保险）。
        self.inspector_edit
            .cancel_if_selection_changed(prev_selection, self.selection);
        self.scroll_tree_to_selection();
    }

    /// 第 61 批（E3）：把当前选中滚进树窗口（**不要求选中变化**——过滤口径换了行号会变，
    /// 旧实现只在选中变化时滚，F 键切换过滤 / AIPC `editor.filter` 后高亮行可能跑到窗口外）。
    pub(crate) fn scroll_tree_to_selection(&mut self) {
        let Some(id) = self.selection else {
            return;
        };
        let max_rows = self.editor_tree_visible_rows();
        let rows = crate::engine::editor::tree_rows(self.game.scene(), self.tree_filter);
        self.tree_scroll = crate::engine::editor::reveal_tree_selection(
            self.tree_scroll, &rows, Some(id), max_rows,
        );
    }

    /// `RV3D_EDIT_PROOF=1`：每 60 帧对 `dump_lines` 求 FNV-1a 哈希，验证冻结或推进态。
    pub(crate) fn maybe_log_edit_proof(&mut self) {
        if crate::syscfg::flag("RV3D_EDIT_PROOF") {
            self.edit_proof_frames += 1;
            if self.edit_proof_frames % 60 == 0 {
                let text = crate::engine::scene_io::dump_lines(self.game.scene()).join("\n");
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for b in text.as_bytes() {
                    h ^= *b as u64;
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
                let n = self.game.scene().len();
                log::info!(
                    "edit-proof mode={:?} frame={} entities={n} bytes={} hash={h:016x}",
                    self.mode,
                    self.edit_proof_frames,
                    text.len()
                );
            }
        }
    }

    fn snapshot_npc_anim_inputs(
        game: &crate::game::game::Game,
    ) -> (Vec<(usize, crate::game::ai::NpcState)>, Vec<String>) {
        let npc_states = game
            .npcs
            .iter()
            .map(|n| (n.id, n.state_machine.state()))
            .collect();
        let soldier_clips =
            Self::load_soldier_asset_with_base(game.scene.project_base_dir())
                .and_then(|a| a.skin_data)
                .map(|sd| sd.clips.into_iter().map(|c| c.name).collect())
                .unwrap_or_default();
        (npc_states, soldier_clips)
    }

    /// 更新逻辑（每帧调用）
    /// 当前相机视角快照（取点命令要用）。抽成一个函数：三处 ctx 构造都必须同源，
    /// 少填一处就会出现"某个入口取点不准"。
    pub(crate) fn view_info(&self) -> crate::engine::gizmo::ViewInfo {
        let aspect = if self.game.hud.screen_h > 0.0 {
            self.game.hud.screen_w / self.game.hud.screen_h
        } else {
            16.0 / 9.0
        };
        crate::engine::gizmo::ViewInfo {
            eye: self.camera.position(),
            forward: self.camera.forward(),
            right: self.camera.right(),
            up: self.camera.up(),
            half_fov_y: self.camera.fov * 0.5,
            aspect,
        }
    }

    pub(crate) fn update(&mut self) {
        // 引擎化 P7a/P5：**插件系统与 AI 接口必须先于一切早退分支**。
        //
        // 这里踩过一次：这两个块原来放在 `RV3D_BOOM_AT` 附近（约 390 行），
        // 而调试机位分支在 204 行就 `return` 了 —— 于是 **`RV3D_CAM` 下插件系统与 AI 接口
        // 全部不跑**，而 P7a 的注释却写着"放在前段所以调试机位下也会跑"。
        // 发现方式：用 `RV3D_CAM` 取证时 `RV3D_PLUGIN_CMD=scene.spawn` 一条日志都没有。
        // ⇒ 凡是"每帧必须发生"的东西，都放在所有 early-return 之前。
        // 插件系统（引擎化 P7a）：每帧按阶段跑完四个阶段。
        //
        // 放在 `update()` 的**前段**：调试机位（`RV3D_CAM`）会在下面提前 return，
        // 插件系统不该因为"在调试机位下"就静默不跑 —— 那会让 `RV3D_PLUGIN_CMD` 的
        // 联通性自检在最常用的取景方式下失效。
        {
            let dt = self.game.last_dt.max(1e-4);
            let time = self.game.time;
            let view = self.view_info();
            // 先取标量（Copy），再借 scene —— 否则 `wave_info()` 与 `&mut game.scene` 撞车
            let wave_now = self.game.wave_info();
            let active_map = self.game.map_path().map(str::to_string);
            let selections = self.selections.clone();
            let prev_selection = self.selection;
            let prev_tree_filter = self.tree_filter;
            let mut ctx =
                crate::engine::plugin::PluginCtx::new(&mut self.game.scene, &mut self.undo, time, dt);
            ctx.selection = self.selection;
            ctx.selections = selections;
            ctx.gizmo_mode = self.gizmo_mode;
            ctx.tree_filter = self.tree_filter;
            ctx.wave_info = Some(wave_now);
            ctx.view = Some(view);
            ctx.clipboard = Some(&mut self.editor_clipboard);
            ctx.edit_mode = self.mode.is_edit();
            ctx.sim = self.sim;
            ctx.active_map = active_map;
            ctx.registry = Some(&self.plugins);
            ctx.asset_browser = self.asset_browser.as_mut();
            self.plugins.run_frame(&mut ctx);
            self.selections = ctx.selected_ids();
            self.selection = ctx.selection.or_else(|| self.selections.first().copied());
            self.gizmo_mode = ctx.gizmo_mode;
            self.tree_filter = ctx.tree_filter;
            self.sim = ctx.sim;
            let bakes = std::mem::take(&mut ctx.bake_requests);
            let reloads = std::mem::take(&mut ctx.reload_requests);
            let focus = std::mem::take(&mut ctx.focus_to);
            let wave = std::mem::take(&mut ctx.wave_spawn);
            let proj_loaded = ctx.project_loaded;
            for line in &ctx.out {
                log::info!("{line}");
            }
            drop(ctx);
            if proj_loaded {
                self.game.custom_project_active = true;
                self.prop_map_gen = u64::MAX;
                self.cancel_editor_drag();
            }
            self.reveal_tree_selection(prev_selection);
            if self.tree_filter != prev_tree_filter {
                self.scroll_tree_to_selection();
            }
            self.apply_bake_requests(bakes);
            self.apply_reload_requests(reloads);
            self.apply_focus(focus);
            if let Some(n) = wave {
                self.game.force_wave(n);
            }
        }
        // AI 控制面（P5）：把排队的 AI 命令交给**与编辑器同一个**命令表执行，并推上报。
        //
        // 顺序：先跑完本帧的插件系统与场景同步，再处理 AI 命令（`pump`），最后才 `push_telemetry`
        // —— 回执反映本帧执行完的状态，而回执后紧跟的第一条 TEL 可能还带着**上一帧**的
        // `t=`/`entities=`（最多旧一帧；2026-12-15 复核 F-02：旧注释写「回执与上报同一个世界
        // 状态」过强）。需要严格同帧对齐的客户端应以回执为操作结果、把 TEL 当「最近一次上报」。
        let mut pending_bakes = Vec::new();
        let mut pending_reloads = Vec::new();
        let mut pending_focus = None;
        let mut pending_npc_focus = None;
        let mut pending_npc_state = None;
        let mut pending_shot = None;
        let mut pending_wave = None;
        let prev_selection = self.selection;
        let prev_tree_filter = self.tree_filter;
        // 第 69 批：pick 回执行挪到 `aipc` 块外再合并进上报包（上报改到滚动状态更新之后发）。
        let mut pick_tel: Option<String> = None;
        if let Some(aipc) = self.aipc.as_mut() {
            // 先把要用的标量取出来（都是 Copy），避免同时借 `game` 的两块。
            let time = self.game.time;
            let dt = self.game.last_dt.max(1e-4);
            let edit_mode = self.mode.is_edit();
            let plugins = &self.plugins;
            let view = crate::engine::gizmo::ViewInfo {
                eye: self.camera.position(),
                forward: self.camera.forward(),
                right: self.camera.right(),
                up: self.camera.up(),
                half_fov_y: self.camera.fov * 0.5,
                aspect: if self.game.hud.screen_h > 0.0 {
                    self.game.hud.screen_w / self.game.hud.screen_h
                } else {
                    16.0 / 9.0
                },
            };
            let wave_now = self.game.wave_info();
            let active_map = self.game.map_path().map(str::to_string);
            let selections = self.selections.clone();
            let (npc_states, soldier_clips) = Self::snapshot_npc_anim_inputs(&self.game);
            let anim_clock = self.anim_clock;
            let mut ctx = crate::engine::plugin::PluginCtx::new(&mut self.game.scene, &mut self.undo, time, dt);
            ctx.selection = self.selection;
            ctx.selections = selections;
            ctx.gizmo_mode = self.gizmo_mode;
            ctx.tree_filter = self.tree_filter;
            ctx.wave_info = Some(wave_now);
            ctx.view = Some(view);
            ctx.clipboard = Some(&mut self.editor_clipboard);
            ctx.edit_mode = edit_mode;
            ctx.sim = self.sim;
            ctx.active_map = active_map;
            ctx.npc_states = npc_states;
            ctx.soldier_clips = soldier_clips;
            ctx.anim_clock = anim_clock;
            ctx.registry = Some(plugins);
            ctx.asset_browser = self.asset_browser.as_mut();
            ctx.live_stats_offset = if !self.game.custom_project_active {
                Some(self.city_stats_offset)
            } else {
                None
            };
            aipc.pump(|name, args| {
                let argv: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
                let r = plugins.run_command(name, &argv, &mut ctx);
                if name == "pick.at" {
                    if let Ok(out) = &r {
                        pick_tel = crate::engine::aipc::pick_telemetry_from_reply(out);
                    }
                }
                r
            });
            // 命令可能改了选中项（`scene.spawn` 会接管）与 gizmo 模式 —— 写回持久状态。
            self.selections = ctx.selected_ids();
            self.selection = ctx.selection.or_else(|| self.selections.first().copied());
            self.gizmo_mode = ctx.gizmo_mode;
            self.tree_filter = ctx.tree_filter;
            self.sim = ctx.sim;
            let bakes = std::mem::take(&mut ctx.bake_requests);
            let reloads = std::mem::take(&mut ctx.reload_requests);
            pending_focus = std::mem::take(&mut ctx.focus_to);
            pending_npc_focus = ctx.npc_focus_idx.take();
            pending_npc_state = ctx.npc_state_req.take();
            pending_shot = ctx.shot_request.take();
            pending_wave = std::mem::take(&mut ctx.wave_spawn);
            let proj_loaded = ctx.project_loaded;
            drop(ctx);
            if proj_loaded {
                self.game.custom_project_active = true;
                self.prop_map_gen = u64::MAX;
                self.cancel_editor_drag();
            }
            pending_bakes = bakes;
            pending_reloads = reloads;
            if let Some(t) = pick_tel {
                self.last_pick_tel = Some(t);
            }
        }
        self.reveal_tree_selection(prev_selection);
        if self.tree_filter != prev_tree_filter {
            self.scroll_tree_to_selection();
        }
        // 上报：多行上报包（一个包 = 一份当前状态；每行 `tel.<类型> key=value ...`）。
        // `tel.scene` 的 `world=` 与 `RV3D_SCENE_DIAG` 同源同义（玩家实体世界矩阵平移）。
        // 第 69 批：改到选中/过滤的滚动跟随**之后**发，带 `scroll=`/`rows=`/`sel_row=`（树窗口）。
        if self.aipc.is_some() {
            let tree_visible = self.editor_tree_visible_rows();
            let rows_now =
                crate::engine::editor::tree_rows(self.game.scene(), self.tree_filter);
            let scroll_now = crate::engine::editor::clamp_scroll_n(
                self.tree_scroll,
                rows_now.len(),
                tree_visible,
            );
            let sel_row = self
                .selection
                .and_then(|id| rows_now.iter().position(|&r| r == id));
            let e = self.game.player_entity();
            let world = self
                .game
                .scene()
                .world_matrix(e)
                .map(|m| m.w_axis.truncate())
                .unwrap_or_default();
            let primary = self.selection.and_then(|id| {
                let sc = self.game.scene();
                sc.is_alive(id).then(|| sc.index_of(id))
            });
            let frame = crate::engine::aipc::TelemetryFrame {
                fps: self.last_fps as f32,
                frame_us: self.frame_dt_us,
                sim_time: self.game.time,
                edit_mode: self.mode.is_edit(),
                sim_paused: self.sim.paused,
                time_scale: self.sim.time_scale,
                entities: self.game.scene().len(),
                selected: self.selections.len(),
                primary,
                undo_past: self.undo.past_len(),
                undo_future: self.undo.future_len(),
                player_world: [world.x, world.y, world.z],
                filter: self.tree_filter.name(),
                gizmo: self.gizmo_mode.name(),
                scroll: scroll_now,
                rows: tree_visible,
                sel_row,
                matched: rows_now.len(),
            };
            let mut payload = frame.format();
            // 第 73 批（E3 AI 控制面）：编辑器资产面板存在时追加 `tel.asset`（当前屏/屏数/总数/
            // 选中下标/是否过滤）；AI 读面板状态不必经 `asset.step` 这类会改过滤的写入口。
            if let Some(b) = self.asset_browser.as_ref() {
                payload.push('\n');
                payload.push_str(&crate::engine::aipc::asset_telemetry_line(
                    b.page(),
                    b.per_page(),
                    b.page_count(),
                    b.len(),
                    b.selected_index(),
                    b.has_filter(),
                ));
            }
            if let Some(lp) = &self.last_pick_tel {
                payload.push('\n');
                payload.push_str(lp);
            }
            if let Some(aipc) = self.aipc.as_mut() {
                aipc.push_telemetry(payload);
            }
        }
        self.apply_bake_requests(pending_bakes);
        self.apply_reload_requests(pending_reloads);
        self.apply_focus(pending_focus);
        self.apply_npc_focus(pending_npc_focus);
        self.apply_npc_state(pending_npc_state);
        if let Some(p) = pending_shot {
            self.pending_shot = Some(std::path::PathBuf::from(p));
        }
        if let Some(n) = pending_wave {
            self.game.force_wave(n);
        }
        // `RV3D_PLUGIN_CMD="<命令> [参数...]"`：启动后执行一次并打印结果。
        // 这是命令表的**第二个入口**（第一个是编辑器按钮、第三个将是 AI 接口）——
        // 三者调的是同一张表里的同一个函数，不允许有"只有 API 能做"的暗路。
        if !self.plugin_cmd_done {
            self.plugin_cmd_done = true;
            if let Some(cmd) = crate::syscfg::cfg("RV3D_PLUGIN_CMD") {
                // 支持用 `;` 串多条：`scene.spawn; gizmo.drag Z 0 -4`
                // —— 取证时经常需要"先造再挪"，一条命令做不到。
                let view = self.view_info();
                let time = self.game.time;
                let dt = self.game.last_dt.max(1e-4);
                let wave_now = self.game.wave_info();
                let active_map = self.game.map_path().map(str::to_string);
                let selections = self.selections.clone();
                let prev_selection = self.selection;
                let prev_tree_filter = self.tree_filter;
                let (npc_states, soldier_clips) = Self::snapshot_npc_anim_inputs(&self.game);
                let anim_clock = self.anim_clock;
                let mut ctx =
                    crate::engine::plugin::PluginCtx::new(&mut self.game.scene, &mut self.undo, time, dt);
                ctx.selection = self.selection;
                ctx.selections = selections;
                ctx.gizmo_mode = self.gizmo_mode;
                ctx.wave_info = Some(wave_now);
                ctx.tree_filter = self.tree_filter;
                ctx.view = Some(view);
                ctx.clipboard = Some(&mut self.editor_clipboard);
                ctx.edit_mode = self.mode.is_edit();
                ctx.sim = self.sim;
                ctx.active_map = active_map;
                ctx.npc_states = npc_states;
                ctx.soldier_clips = soldier_clips;
                ctx.anim_clock = anim_clock;
                ctx.registry = Some(&self.plugins);
                ctx.asset_browser = self.asset_browser.as_mut();
                for one in cmd.split(';') {
                    let mut it = one.split_whitespace();
                    let name = it.next().unwrap_or("");
                    if name.is_empty() {
                        continue;
                    }
                    let argv: Vec<&str> = it.collect();
                    ctx.view = Some(view);
                    match self.plugins.run_command(name, &argv, &mut ctx) {
                        Ok(msg) => log::info!("plugin-cmd: {name} → {msg}"),
                        Err(e) => log::warn!("plugin-cmd: {name} 失败：{e}"),
                    }
                }
                self.selections = ctx.selected_ids();
                self.selection = ctx.selection.or_else(|| self.selections.first().copied());
                self.gizmo_mode = ctx.gizmo_mode;
                self.tree_filter = ctx.tree_filter;
                self.sim = ctx.sim;
                let bakes = std::mem::take(&mut ctx.bake_requests);
                let reloads = std::mem::take(&mut ctx.reload_requests);
                let focus = std::mem::take(&mut ctx.focus_to);
                let npc_focus = ctx.npc_focus_idx.take();
                let npc_state = ctx.npc_state_req.take();
                let shot_req = ctx.shot_request.take();
                let proj_loaded = ctx.project_loaded;
                drop(ctx);
                if proj_loaded {
                    self.game.custom_project_active = true;
                    self.prop_map_gen = u64::MAX;
                    self.cancel_editor_drag();
                }
                self.reveal_tree_selection(prev_selection);
                if self.tree_filter != prev_tree_filter {
                    self.scroll_tree_to_selection();
                }
                self.apply_bake_requests(bakes);
                self.apply_reload_requests(reloads);
                self.apply_focus(focus);
                self.apply_npc_focus(npc_focus);
                self.apply_npc_state(npc_state);
                if let Some(p) = shot_req {
                    self.pending_shot = Some(std::path::PathBuf::from(p));
                }
            }
        }
        // RV3D_NPC_CAM=<i>：把调试机位吸附到第 i 个 NPC 的斜前方（坐标由程序算）。
        let npc_cam = crate::syscfg::cfg("RV3D_NPC_CAM")
            .and_then(|s| s.parse::<usize>().ok());
        // RV3D_CAM=fly:x,y,z:yaw_deg,pitch_deg：调试固定机位（地图/场景检查用）
        // 两个变量都给时**必须一起进这个分支**（否则 cam_override 为 None 时分支根本不跑），
        // 且 NPC 机位要在 cam_override **之后**应用才不会被覆盖。
        if self.cam_override.is_some() || npc_cam.is_some() {
            // 🔴 固定机位分支 early-return 早于 update() 的 autostart 段
            // （2026-10-21 画质取景时发现：只给 RV3D_CAM 时永远停在菜单，截到的全是
            // "PRESS ANY KEY" 覆盖层）。调试机位需要真实游戏态才有 NPC/波次/枪模。
            if self.game.state() == GameState::StartMenu && env_truthy("RV3D_AUTOSTART") {
                self.game.on_any_key();
            }
            // 仍推进帧时间/HUD FPS（避免调试机位下 HUD 恒 0 显像为“卡死”）
            let now = Instant::now();
            let dt = now.duration_since(self.last_frame).as_secs_f32();
            self.last_frame = now;
            if dt > 1e-6 {
                self.last_fps = 1.0 / dt.min(0.1) as f64;
            }
            let (advance, sim_dt) = self.sim.next_step(self.mode, dt);
            if advance {
                self.anim_clock += sim_dt;
            }
            self.game.scene.step_animations(advance, sim_dt);
            self.game.scene.step_behaviors(advance, sim_dt);
            self.camera.mode = CameraMode::Flight;
            // RV3D_NPC_CAM=<i>：把调试机位**吸附到第 i 个 NPC 的斜前方**，坐标由程序算。
            // 存在的理由：我按 `RV3D_NPC_POS` 打出的坐标手算过 13 次机位，全部失败
            // （见 docs/PROGRESS.md 第 8–16 轮）。这些坐标程序本来就有 —— 该由程序算，
            // 不该由我猜。`pitch` 取正 = 低头（与鼠标 dy>0 同号，见铁律 C）。
            if let Some((p, yaw, pitch, yaw_rate)) = self.cam_override {
                self.camera.set_flight_pos(p);
                if yaw_rate != 0.0 {
                    // 受控匀速旋转（运动向量解析验证专用）。用**帧内真实 dt** 累加，
                    // 与着色器里用的 `view` 矩阵同源 ⇒ 期望值可以精确算出来。
                    self.cam_spin += yaw_rate * dt;
                    self.camera.yaw = yaw + self.cam_spin;

                } else {
                    self.camera.yaw = yaw;
                }
                self.camera.pitch = pitch;
            }
            self.game
                .scene
                .sync_face_camera(advance, self.camera.position());
            // 🔴 NPC 机位**必须放在 cam_override 之后**：否则同时给 `RV3D_CAM` 时，
            // 上面那段 fly: 会把它整个覆盖掉 —— 第 16 轮就是这么白跑一次的
            // （无告警、没报错，画面一直是 fly: 那个远景）。
            if let Some(i) = npc_cam {
                // 🔴 本分支的 early-return **早于** `update()` 里调用 `on_any_key()` 的
                // autostart 段 ⇒ 不补这一步，游戏会停在菜单态、**NPC 永远不会生成**。
                // 13 次取景失败里有相当一部分就是这个（我一直在对着没有士兵的世界摆机位）。
                if self.game.state() == GameState::StartMenu {
                    self.game.on_any_key();
                }
                match self.game.npcs.get(i) {
                    Some(n) => {
                        let (dx, dz, yaw) = Self::best_npc_vantage(&self.game, n.position);
                        let (bx, bz) = (n.position[0], n.position[2]);
                        self.camera
                            .set_flight_pos(glam::Vec3::new(bx + dx, n.position[1] + 1.6, bz + dz));
                        self.camera.yaw = yaw.to_radians();
                        self.camera.pitch = 10.0_f32.to_radians();
                        if crate::syscfg::is_set("RV3D_NPC_POS") {
                            // 假设验证（第 21 轮）：NPC 的 y 恒为 0，而该处地形可能高于 0
                            // ⇒ 士兵被地形埋掉。用**与地形渲染同一个** `terrain_height`，
                            // 不另写一套判据。差 > 1m 即假设成立。
                            let th = crate::engine::renderer::terrain_height(bx, bz);
                            // 一致性对照（第 24 轮）：在**同一组采样点**上各跑一次
                            // `standable`（导航网格）与 `point_in_body`（建筑刚体 AABB）。
                            // 两者不一致 ⇒ 导航网格缺建筑，也就是未结案 4 的根因，
                            // 同时解释了"六个采样点全 standable 却仍看不到人"。
                            let (mut n_nav, mut n_body, mut n_mismatch) = (0u32, 0u32, 0u32);
                            for k in 1..=6 {
                                let f = k as f32 / 7.0;
                                let (px, pz) = (bx + dx * f, bz + dz * f);
                                let nav = self.game.standable(px, pz);
                                let body = self.game.point_in_body(px, 1.0, pz);
                                if nav {
                                    n_nav += 1;
                                }
                                if body {
                                    n_body += 1;
                                }
                                if nav && body {
                                    n_mismatch += 1;
                                }
                            }
                            // 最后一道未验证环节：把**相机自己的读数**打出来。
                            // 前面所有推理都建立在"机位就是 (bx+dx, +1.6, bz+dz)"这个假设上，
                            // 而它是本轮唯一还没被验证过的东西（pitch 符号、NPC 是否生成、
                            // 是否被埋、是否尸体、是否有墙 —— 都已逐个否掉）。
                            let cp = self.camera.position();
                            let cf = self.camera.forward();
                            log::info!(
                                "npc_cam: 目标 #{} npc=({:.1},{:.1},{:.1}) hp={:.0} state={:?} 地形高={th:.1} 机位=({:.1},{:.1},{:.1}) offset=({dx:.0},{dz:.0}) | 采样6点: 导航可走={n_nav} 建筑体内={n_body} 两者矛盾={n_mismatch} | 相机读数=({:.1},{:.1},{:.1}) 朝向=({:.2},{:.2},{:.2})",
                                n.id,
                                n.position[0], n.position[1], n.position[2],
                                n.hp,
                                n.state_machine.state(),
                                bx + dx, n.position[1] + 1.6, bz + dz,
                                cp.x, cp.y, cp.z,
                                cf.x, cf.y, cf.z
                            );
                            // 🔴 2026-09-12 第④条补：**离相机最近的 3 个 NPC**。
                            // 理由：`npc=` 与 `机位=` 两条读数各自都对（#8 在 x=65.0，
                            // 机位在 x=61.0，朝向 +X），但实机截图里 4m 正前方**没有士兵**，
                            // 画面里那个人在 ~19m 外。两者不能同时成立 ⇒
                            // 直接问"相机附近到底有没有人"，而不是继续推坐标。
                            let mut near: Vec<(f32, usize)> = self
                                .game
                                .npcs
                                .iter()
                                .enumerate()
                                .map(|(k, q)| {
                                    let d = glam::Vec3::new(
                                        q.position[0] - cp.x,
                                        q.position[1] - cp.y,
                                        q.position[2] - cp.z,
                                    )
                                    .length();
                                    (d, k)
                                })
                                .collect();
                            near.sort_by(|a, b| {
                                a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
                            });
                            let s: Vec<String> = near
                                .iter()
                                .take(3)
                                .map(|(d, k)| format!("#{k} d={d:.1}m"))
                                .collect();
                            log::info!("npc_cam: 距相机最近 3 人 = {}", s.join(" / "));
                        }
                    }
                    // 找不到**必须**打日志。本轮的核心教训就是"静默失败"：相机没生效、
                    // NPC 不存在、pitch 反了，三者都只有画面能看出来，而画面又要靠它们
                    // 才能取到 —— 于是必须让失败自己浮出来。
                    None => log::warn!(
                        "npc_cam: 第 {i} 个 NPC 不存在（当前 {} 个），机位未覆盖",
                        self.game.npcs.len()
                    ),
                }
            }
            // HUD 那行大号青色 FPS 由 `game.update()` 里的滑动窗口算出（game.rs
            // `self.hud.fps = frames / window_secs`），而本分支直接 return、不跑玩法帧，
            // 于是 hud.fps 永远停在初值 0 —— 表现成"游戏 0 帧"，而同一帧 HUD 上
            // `VULKAN: 150 FPS`（渲染器自己的计数）和 logs 里的 fps=146~152 都是正常的。
            // 调试机位下用刚量到的 last_fps 直接补上，别让取证截图显示一个假 0。
            self.game.hud.fps = self.last_fps as f32;
            // 🔴 剔除眼位必须在这里设（2026-09-12 第④条修）：**本分支下面立刻 return**，
            // 放在常规更新路径里的赋值根本跑不到（第一次就栽在这，实测 npc 仍是 288）。
            // `npc_occluded` 原本硬取 `player_eye()`；调试相机移离玩家后，
            // "相机眼前的人"会被按"从玩家位置看不到"整片剔掉。
            self.game.cull_eye_override = Some(self.camera.position());
            self.maybe_log_edit_proof();
            return;
        }
        // 枪械检视模式：不跑游戏逻辑，仅 Orbit 相机绕枪模（鼠标拖拽旋转/滚轮缩放，
        // 事件处理已有 orbit 控制）；首次进入设置相机朝向。
        // 用 `if let` 绑住槽位号，替掉原来"外层 is_some() + 日志里 unwrap()"的写法：
        // 那对组合靠两处代码之间的距离保证不 panic，改一处就可能漏另一处。
        if let Some(inspect_w) = self.inspect_weapon {
            self.camera.mode = CameraMode::Orbit;
            if !self.inspect_armed {
                self.inspect_armed = true;
                self.camera.target = glam::Vec3::new(0.0, 1.0, 0.0);
                self.camera.yaw = std::f32::consts::FRAC_PI_2; // 正侧视：枪口朝左
                self.camera.pitch = 0.08;
                self.camera.fov = 45.0_f32.to_radians();
                // 产品照式取景：远距离 + 长焦（弱透视，近远端大小接近，同真枪照片）
                self.camera.distance = 2.0;
                if let Some(n) = self.inspect_weapon {
                    if let Some(spec) = crate::game::weapon_data::spec_by_number(n) {
                        if let Some(gm) = crate::engine::guns::gun_mesh_by_key(spec.key) {
                            let mut mn = [f32::MAX; 3];
                            let mut mx = [f32::MIN; 3];
                            for v in &gm.verts {
                                for i in 0..3 {
                                    mn[i] = mn[i].min(v.pos[i]);
                                    mx[i] = mx[i].max(v.pos[i]);
                                }
                            }
                            let e = [mx[0] - mn[0], mx[1] - mn[1], mx[2] - mn[2]];
                            let diag = (e[0] * e[0] + e[1] * e[1] + e[2] * e[2]).sqrt();
                            // 距离 = 4.5× 对角线：近端/远端大小差 <25%（之前 1.36m 时差达 2 倍，
                            // 广角微距式变形就是 1-4/1-5 里“这不像枪”的根源）
                            let dist = (diag * 4.5).max(2.0);
                            self.camera.distance = dist;
                            // 长焦 fov：按距离反推，保证整枪入画（1.15 余量）
                            self.camera.fov = (2.0 * ((diag * 0.5 * 1.15) / dist).atan())
                                .to_degrees()
                                .to_radians();
                            log::info!(
                                "inspect: bbox=[{:.3},{:.3},{:.3}]..[{:.3},{:.3},{:.3}] ext=[{:.3},{:.3},{:.3}] diag={:.3} dist={:.3}",
                                mn[0], mn[1], mn[2], mx[0], mx[1], mx[2],
                                e[0], e[1], e[2], diag, self.camera.distance
                            );
                        }
                    }
                }
                log::info!(
                    "inspect: 枪械检视模式（武器 #{}）——拖拽旋转 / 滚轮缩放",
                    inspect_w
                );
            }
            // 🔬 取证用：检视模式**自动旋转**（弧度/秒），便于无人值守拍多角度。
            // 缺省不转（`RV3D_INSPECT_SPIN` 未设 ⇒ 行为与之前逐字节相同）。
            // 用帧内真实 dt 累加，与着色器用的 view 矩阵同源 ⇒ 角度可精确复算。
            if let Some(spin) = crate::syscfg::parse::<f32>("RV3D_INSPECT_SPIN") {
                if spin.is_finite() && spin.abs() > 1e-6 {
                    // 这里是取证开关，**不需要精确时间基**：用固定 1/60 s 步长即可
                    // （`dt` 不在该作用域内，而为此把时间基一路传进来不值得）。
                    // 目的只是"拍几张不同角度的图"，角度偏差几度无影响。
                    self.camera.yaw += spin * (1.0 / 60.0);
                }
            }
            return;
        }
        // RV3D_AUTOSTART=1：测试用自动开始（绕过键盘，进 Playing 复现/冒烟）
        use std::sync::atomic::{AtomicBool, Ordering};
        static AUTO_STARTED: AtomicBool = AtomicBool::new(false);
        if !AUTO_STARTED.swap(true, Ordering::SeqCst)
            && env_truthy("RV3D_AUTOSTART")
        {
            let st = self.game.state();
            if st == GameState::StartMenu || st == GameState::LoadingMap {
                log::info!("autostart: RV3D_AUTOSTART=1 自动开始");
                self.game.on_any_key();
            }
            // RV3D_SWITCH_WEAPON=n：进入后自动切到 n 号武器（复现切枪崩溃用）；
            // RV3D_SWITCH_WEAPON_AFTER=秒：延迟切枪（模拟玩一会儿再切）
            let after = env_f32("RV3D_SWITCH_WEAPON_AFTER");
            let (target, switch_at) = match crate::syscfg::cfg("RV3D_SWITCH_WEAPON") {
                Some(n) => (n.parse::<usize>().ok(), after.unwrap_or(0.0)),
                None => (None, 0.0),
            };
            if let Some(n) = target {
                if switch_at <= 0.0 {
                    log::info!("autostart: 自动切枪 #{}", n);
                    self.game.switch_weapon(n.saturating_sub(1));
                } else {
                    self.switch_weapon_at = Some((n, self.anim_clock + switch_at));
                }
            }
        }
        // 延迟自动切枪（测试用）
        if let Some((n, at)) = self.switch_weapon_at {
            if self.anim_clock >= at && self.game.state() == GameState::Playing {
                log::info!("autostart: 延迟切枪 #{}", n);
                self.game.switch_weapon(n.saturating_sub(1));
                self.switch_weapon_at = None;
            }
        }
        // RV3D_DIAG_NPC_FRONT=1：把 npc[0] 放到玩家正前方 20m 固定（弹道诊断隔离实验）
        static DIAG_NPC_FRONT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *DIAG_NPC_FRONT.get_or_init(|| {
            env_truthy("RV3D_DIAG_NPC_FRONT")
        }) && self.game.state() == GameState::Playing
        {
            // 相机 yaw=0 时 forward 方向（与 fire 弹道同源），NPC 放前方 20m
            let fwd = self.camera.forward();
            let pos = self.camera.position();
            let nx = pos.x + fwd.x * 20.0;
            let nz = pos.z + fwd.z * 20.0;
            let ny = crate::engine::renderer::terrain_height_at(nx, nz);
            self.game.diag_place_npc([nx, ny, nz]);
        }
        // RV3D_AUTOFIRE=1：自动开火（诊断射击链路：fire 是否发射、弹道是否命中）
        //
        // 🔴 2026-11-20 补**自动瞄准**（`RV3D_AUTO_AIM=1`）：只开火不瞄准的话，弹道永远指向
        // 相机正前方，而 NPC 是从 40–80 m 的**环上**走过来的 —— 实测无人值守 240 s
        // 一次波次都清不掉（`wave 1 spawned 6 enemies` 反复重开）。加上瞄准之后才能覆盖
        // "清空波次 → 胜利 → 换关"这条路径。
        // 两者都**默认关**，只影响无人值守诊断跑，不改变玩家体验。
        static AUTO_FIRE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        static AUTO_AIM: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *AUTO_FIRE.get_or_init(|| env_truthy("RV3D_AUTOFIRE"))
            && self.game.state() == GameState::Playing
        {
            if *AUTO_AIM.get_or_init(|| env_truthy("RV3D_AUTO_AIM")) {
                self.auto_aim_at_nearest_npc();
            }
            // 🔴 2026-11-20：**弹匣空了要自己换弹**。不加这一步的话 AUTOFIRE 打满 30 发
            // 就彻底哑火（换弹要按键），实测无人值守里 6 个敌人只杀掉 2 个就停火、然后被围死
            // —— 这跟瞄准没关系，是"火力断了"。换弹是玩家本来就有的动作，这里只是替按一下键。
            if self.game.magazine_is_empty() {
                self.game.request_reload();
            }
            self.fire_requested = true;
        }
        self.maybe_log_edit_proof();

        // `RV3D_SCENE_DIAG=1`：每秒打一行场景层状态（**引擎化 P0 的第一条上报通道**）。
        //
        // 它同时是"场景层被真正读取"的证据：编辑器将来显示的世界坐标、AI 接口将来的
        // `tel.scene` 推流，读的都是这一张表。日志格式刻意做成机读的 key=value，
        // 以后 aipc 复用同一份序列化，不另发明第二套。
        if crate::syscfg::flag("RV3D_SCENE_DIAG") {
            use std::sync::atomic::{AtomicU32, Ordering};
            static LAST: AtomicU32 = AtomicU32::new(0);
            let now = (self.game.time * 10.0) as u32;
            if now != LAST.load(Ordering::Relaxed) {
                LAST.store(now, Ordering::Relaxed);
                let e = self.game.player_entity();
                match self.game.scene().world_matrix(e) {
                    Ok(m) => {
                        let p = m.w_axis.truncate();
                        let sc = self.game.scene();
                        let kids = sc.children(self.game.world_root()).map(|c| c.len()).unwrap_or(0);
                        let l = sc.local(e).map(|t| t.translation).unwrap_or_default();
                        log::info!(
                            "scene: entities={} root_children={} local=({:.2},{:.2},{:.2}) world=({:.2},{:.2},{:.2})",
                            sc.len(),
                            kids,
                            l.x,
                            l.y,
                            l.z,
                            p.x,
                            p.y,
                            p.z
                        );
                    }
                    Err(err) => log::warn!("scene: 玩家实体句柄失效 {err:?}"),
                }
            }
        }
        // 引擎化 P3c：**编辑态用自由相机**（`CameraMode::Flight`）。
        //
        // 编辑器的相机不该是玩家眼睛：玩家身体受物理约束，而编辑器要能飞出地面看整张场景。
        // 第一次进编辑态时把相机摆到玩家眼位，视角不跳；之后由现有的 Flight 输入
        // （WASD + 鼠标/右键拖拽）驱动，不再每帧被玩家位置覆盖。
        if self.mode == crate::engine::mode::Mode::Edit
            && self.camera.mode != crate::engine::camera::CameraMode::Flight
        {
            let eye = self.game.player_body_eye();
            self.camera.set_flight_pos(eye);
            self.camera.mode = crate::engine::camera::CameraMode::Flight;
            log::info!(
                "editor: 切到自由相机 eye=({:.2},{:.2},{:.2})",
                eye.x,
                eye.y,
                eye.z
            );
        }
        // `RV3D_BOOM_AT=<秒>`：在指定时刻于相机正前方 8 m 生成一发爆炸（**视觉 A/B 专用**）。
        //
        // 存在理由：用户报"爆炸是个巨大的橙色多面体"。要把它做成可量化的修复，
        // 必须先能在无头渲染里**稳定复现**同一帧。这个钩子配合 `RV3D_SHOT_AT=<秒+0.1>`
        // 就能截到火球膨胀的第 1~3 帧，A/B 两版用同一机位、同一时刻，差异只来自火球几何。
        // 伤害传 0、击退 false ⇒ 只出视觉，不改玩法状态。
        // 默认关（不设这个变量就完全不进这条分支）。
        // ⚠️ `RV3D_BOOM_AT=<周期秒>` 是**周期**（不是"只发一次"）：火球寿命只有 0.35 s，
        // 只发一次几乎不可能恰好截到（实测三次运行全部错过）。周期 0.20 s ⇒ 任意一帧都有一发。
        static BOOM_PERIOD: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
        static NEXT_BOOM: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if let Some(period) = *BOOM_PERIOD.get_or_init(|| crate::syscfg::parse::<f32>("RV3D_BOOM_AT")) {
            use std::sync::atomic::Ordering;
            let next = f32::from_bits(NEXT_BOOM.load(Ordering::Relaxed));
            if self.game.time >= next {
                NEXT_BOOM.store((self.game.time + period.max(0.05)).to_bits(), Ordering::Relaxed);
                let pos = self.camera.position();
                let fwd = self.camera.forward();
                let (x, z) = (pos.x + fwd.x * 8.0, pos.z + fwd.z * 8.0);
                let y = crate::engine::renderer::terrain_height_at(x, z) + 1.2;
                self.game.spawn_explosion([x, y, z], 8.0, 0.0, false);
                // 🔴 `RV3D_BOOM_NO_SHAKE=1`：**关掉爆炸触发的屏幕抖动**（视觉 A/B 专用）。
                //
                // 存在理由（2026-11-21 实测，教训 27 的又一形态）：8m 处引爆会落在
                // `SHAKE_RADIUS` 内 ⇒ `shake_timer` 被拉满 ⇒ **整帧都在晃**。
                // 于是"改动像素占比"这个指标量到的主要是**抖动**而不是爆炸多大：
                // 逐层置零时四层加起来只解释 ~1.1 个百分点，而总数是 12.45%
                // —— 差额全是抖动把整个画面挪了位。
                // 这个开关只清抖动，不改爆炸几何，A/B 才只反映"爆炸占多少屏幕"。
                if crate::syscfg::flag("RV3D_BOOM_NO_SHAKE") {
                    self.game.clear_shake();
                }
            }
        }
        // 🔴 `RV3D_AUTO_RESTART=1`：**无人值守长跑**用（2026-11-20）。
        //
        // 存在理由：无头长跑（`RV3D_HEADLESS=1` + `RV3D_AUTOSTART=1` + 验证层）没人按键，
        // 玩家一死就永远停在结算态 —— 实测 300 秒日志里 `hp=0/100`、`ai_us=0`、
        // `enemies=204` 一直不变 ⇒ **后续波次、换关那几条路径一次都没跑到**。
        // 而"覆盖波次清空/死亡/换关"正是验收要的东西。
        //
        // 语义（与手动一致，不新增游戏逻辑）：死亡 ⇒ 重开本关；胜利 ⇒ 进下一关。
        // 只在**结算态**触发，进入 Playing 后自然不再命中。
        static AUTO_RESTART: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *AUTO_RESTART.get_or_init(|| env_truthy("RV3D_AUTO_RESTART")) {
            match self.game.state() {
                GameState::GameOver | GameState::Defeat => {
                    log::info!("autorestart: 死亡 ⇒ 重开本关");
                    self.game.request_restart();
                    self.reset_session_transients();
                }
                GameState::Victory(_) => {
                    if self.game.advance_level() {
                        log::info!("autorestart: 胜利 ⇒ 进入下一关");
                        self.reset_session_transients();
                    } else {
                        log::info!("autorestart: 已通关（最后一关完成）");
                    }
                }
                _ => {}
            }
        }
        // 同步光标捕获状态（Playing + 聚焦 = 捕获；菜单/结算/失焦 = 释放）
        self.sync_cursor();

        // 计算帧时间差
        let now = Instant::now();
        let delta_time = now.duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        // 未夹取的**真实帧间隔**（微秒）：只喂给性能日志。上面那句 `min(0.1)` 是给玩法用的
        // （防卡顿大跳），拿它去量帧率会把 1 秒的长卡记成 100ms；而窗口帧率本身由
        // `perf_log` 按"窗口内帧数 / 窗口时长"算，不受这里影响。
        self.frame_dt_us = (delta_time * 1e6) as u64;

        // 确保 delta_time 不会太大（防止卡顿时大跳）
        let delta_time = delta_time.min(0.1);
        if delta_time > 1e-6 {
            self.last_fps = 1.0 / delta_time as f64;
        }
        // NPC 动画时钟（步态/后坐相位）与尸体/粒子推进（受 SimControl 暂停/缩放/单步控制）
        let (sim_advance, sim_dt) = self.sim.next_step(self.mode, delta_time);
        if sim_advance {
            self.anim_clock += sim_dt;
            for c in self.corpses.iter_mut() {
                c.3 += sim_dt;
            }
            self.corpses.retain(|c| c.3 < 10.0); // 尸体 10 秒后消退
            while self.corpses.len() > 20 {
                self.corpses.remove(0); // 上限 20 具（NPC 槽位容量见 renderer.rs::MAX_NPC_INSTANCES = 3072）
            }
            // 粒子推进：弹壳重力下落 + 落地停止；超龄移除
            for p in self.particles.iter_mut() {
                p.age += sim_dt;
                if p.kind == 1 {
                    p.vel[1] -= 18.0 * sim_dt; // 弹壳重力
                    p.pos[0] += p.vel[0] * sim_dt;
                    p.pos[1] += p.vel[1] * sim_dt;
                    p.pos[2] += p.vel[2] * sim_dt;
                    if p.pos[1] <= 0.05 {
                        p.pos[1] = 0.05;
                        p.vel = [0.0, 0.0, 0.0];
                        p.life = p.life.min(0.4); // 落地后最多停留 0.4s
                    }
                }
            }
            self.particles.retain(|p| p.age < p.life);
            while self.particles.len() > 48 {
                self.particles.remove(0); // 上限 48 颗粒子
            }
        }

        // 更新相机（双模式：轨道/飞行，含惯性速度与边界 clamp）
        self.camera.update(&self.key_state, delta_time);
        // 开镜瞄准：FOV 平滑过渡（70° 腰射 → 55° 开镜，步枪 ADS 轻微收窄而非狙击 zoom）
        // + 锚点混合度（枪模腰射右下 → 开镜居中，0.2s 指数平滑）
        let ads_target = if self.ads_active {
            55.0_f32.to_radians()
        } else {
            70.0_f32.to_radians()
        };
        let fov_delta = ads_target - self.camera.fov;
        if fov_delta.abs() > 1e-4 {
            self.camera.fov += fov_delta * (1.0 - (-10.0 * delta_time).exp());
        }
        let ads_blend_target = if self.ads_active { 1.0 } else { 0.0 };
        self.ads_blend +=
            (ads_blend_target - self.ads_blend) * (1.0 - (-10.0 * delta_time).exp());
        // 开镜状态硬化：非 Playing/菜单/设置打开时强制复位（防右键状态卡死 → 准星变小/消失）
        let ads_valid = self.ads_active
            && self.camera.mode == CameraMode::FirstPerson
            && self.game.state() == GameState::Playing
            && !self.game.settings_open()
            && !self.game.hud.esc_menu_open;
        self.game.hud.ads = ads_valid;
        // 🔴 剔除眼位（2026-09-12 第④条修）：`npc_occluded` 原本硬取 `player_eye()`。
        // 正常玩法相机就在玩家眼位 ⇒ 下面的距离判定为 0 ⇒ **恒为 None，行为完全不变**。
        // 只有 `RV3D_CAM` / `RV3D_NPC_CAM` 把相机移离玩家时（> 1m）才改用相机 ——
        // 否则"相机眼前的人"会被按"从玩家位置看不到"整片剔掉
        // （实测关剔除前 npc=288 ≈16 人，开后 4590 = 255 人 × 18 段）。
        let cam_pos = self.camera.position();
        let eye_pos = self.game.player_eye();
        self.game.cull_eye_override = if cam_pos.distance(eye_pos) > 1.0 {
            Some(cam_pos)
        } else {
            None
        };
        // 小地图朝向（旋转地图使玩家前方朝上）
        self.game.hud.mm_yaw = self.camera.yaw;
        if !ads_valid {
            self.ads_active = false;
        }

        // 更新游戏逻辑（物理、武器、AI 等）
        // 先把本帧开火意图转发给网络层（客户端模式随 Input 上报服务端）
        self.game.set_net_fire(self.fire_requested);
        // V3.0 散射：开镜时散布缩小到 30%（腰射 100%）
        self.game.set_spread_scale(1.0 - self.ads_blend * 0.7);
        // 引擎化 P6：**这一帧要不要推进玩法，只问这一个纯函数**。
        //
        // 编辑态 `advance=false, dt=0` —— 依赖"每帧被调用"的系统（HUD 计时、上报）
        // 仍按正常节奏走，只是游戏时间不前进。把判断散在调用点会出现"物理跑了但 AI 没跑"
        // 这种半推进状态，是编辑器里最难查的一类 bug。
        self.game.scene.step_animations(sim_advance, sim_dt);
        self.game.scene.step_behaviors(sim_advance, sim_dt);
        self.game
            .scene
            .sync_face_camera(sim_advance, self.camera.position());
        if sim_advance {
            self.game.update(sim_dt, &self.camera);
        }
        // 模式诊断：**两种模式都打**，这样 `t` 可以直接 A/B。
        //
        // ⚠️ 两条必须记住的坑：① 节流只能按**帧数**，不能按 `game.time` —— 编辑态时间恒为 0，
        // 用它做条件会让这行**一次都不打**；② 只在编辑态打的话，"播放态 t 在涨"
        // 只能靠间接推断，而 `wave: npc` 行数**没有区分度**（那几行全来自建关时刷第一波，
        // 实测两模式都是 6 行）。
        {
            use std::sync::atomic::{AtomicU32, Ordering};
            static FRAMES: AtomicU32 = AtomicU32::new(0);
            let n = FRAMES.fetch_add(1, Ordering::Relaxed);
            if n % 60 == 0 {
                log::info!("mode: {} t={:.2}", self.mode.name(), self.game.time);
            }
        }

        // 基准挂钩：RV3D_BENCH_YAW / RV3D_BENCH_PITCH（度）每帧强制相机朝向，
        // 供性能基准固定视角用（与 RV3D_NPC_SCALE / RV3D_STRESS_AI 同类的测试环境变量，
        // 不设置则完全不影响正常游玩）。鼠标/后坐力每帧会被覆盖，基准时无需 bot 拖视角。
        if let Some(yaw) = crate::syscfg::cfg("RV3D_BENCH_YAW") {
            if let Ok(y) = yaw.parse::<f32>() {
                self.camera.yaw = y.to_radians();
            }
        }
        if let Some(pitch) = crate::syscfg::cfg("RV3D_BENCH_PITCH") {
            if let Ok(p) = pitch.parse::<f32>() {
                self.camera.pitch = p.to_radians().clamp(
                    -crate::engine::camera::PITCH_LIMIT,
                    crate::engine::camera::PITCH_LIMIT,
                );
            }
        }

        // 第一人称：玩家身体位置 → 相机眼睛（FP 相机不自己移动），并同步灵敏度
        if self.camera.mode == CameraMode::FirstPerson {
            // 爆炸震屏：本帧抖动偏移叠加到眼睛位置（无震屏时偏移为 0）
            let mut eye = self.game.player_eye();
            let (sx, sz) = self.game.camera_shake_offset();
            eye.x += sx;
            eye.z += sz;
            self.camera.set_first_person_eye(eye);
            self.camera.set_mouse_sens(self.game.sensitivity_rads());
        }

        // 开火：按开火模式分发（Semi=edge 单发 / Burst3=edge 三连发 / Auto=按住连发）。
        // 按住状态 fire_requested 保持 true，由武器 fire_cooldown 控制射速。
        let pos = self.camera.position();
        let dir = self.camera.forward();
        let mut fired = 0u32;
        match self.game.fire_mode() {
            crate::game::game::FireMode::Semi => {
                if self.fire_edge {
                    let ok = self
                        .game
                        .fire_player([pos.x, pos.y, pos.z], [dir.x, dir.y, dir.z]);
                    if ok {
                        fired = 1;
                        self.last_shot_at = self.anim_clock;
                    }
                }
            }
            crate::game::game::FireMode::Burst2 | crate::game::game::FireMode::Burst3 => {
                if self.fire_edge {
                    // 发数由档位决定（双发=2 / 三连发=3），共用同一条连打路径
                    fired = self.game.fire_burst_player(
                        [pos.x, pos.y, pos.z],
                        [dir.x, dir.y, dir.z],
                        self.game.fire_mode().burst_rounds(),
                    );
                    if fired > 0 {
                        self.last_shot_at = self.anim_clock;
                    }
                }
            }
            crate::game::game::FireMode::Auto => {
                if self.fire_requested {
                    let ok = self
                        .game
                        .fire_player([pos.x, pos.y, pos.z], [dir.x, dir.y, dir.z]);
                    if ok {
                        fired = 1;
                        self.last_shot_at = self.anim_clock;
                    }
                }
            }
        }
        self.fire_edge = false;
        // 枪口焰 + 弹壳粒子（每实际发射一发生成一组）
        for _ in 0..fired {
            let muzzle = [
                pos.x + dir.x * 0.5,
                pos.y - 0.25,
                pos.z + dir.z * 0.5,
            ];
            self.particles.push(Particle {
                pos: muzzle,
                vel: [0.0, 0.0, 0.0],
                age: 0.0,
                life: 0.09,
                size: 0.18,
                tint: [1.0, 0.75, 0.25, 1.0], // 橙黄枪口焰
                kind: 0,
            });
            self.particles.push(Particle {
                pos: muzzle,
                vel: [dir.z * 1.5 + 0.4, 2.2, -dir.x * 1.5], // 侧向抛出
                age: 0.0,
                life: 1.4,
                size: 0.06,
                tint: [0.72, 0.55, 0.18, 1.0], // 黄铜弹壳
                kind: 1,
            });
        }

        // 伤害飘字：本帧命中伤害入列（0.6s 衰减淡出）。
        // 同帧同值合并（霰弹一次开火 8 弹丸命中只显示一条伤害），
        // 上限 3 条滚动——超出丢最旧，新伤害补进来（不出现"一次命中刷屏"）。
        {
            let mut seen = std::collections::HashSet::new();
            for dmg in self.game.take_hit_damages() {
                if seen.insert(dmg.to_bits()) {
                    self.hit_damage_popups.push((dmg, 0.6));
                }
            }
            if self.hit_damage_popups.len() > 3 {
                let overflow = self.hit_damage_popups.len() - 3;
                self.hit_damage_popups.drain(0..overflow);
            }
        }
        // 衰减（iter_mut 可修改）→ 过滤（retain 只读判断，闭包参数为 &T）
        for (_, t) in self.hit_damage_popups.iter_mut() {
            *t -= delta_time;
        }
        self.hit_damage_popups.retain(|item| item.1 > 0.0);
        // 命中火花：本帧命中点在目标处生成小火花粒子（受击反馈增强）
        for hp in self.game.take_hit_points() {
            for _ in 0..5 {
                self.particles.push(Particle {
                    pos: hp,
                    vel: [
                        (hp[0] * 13.7).fract() * 2.0 - 1.0,
                        ((hp[0] + hp[2]) * 7.3).fract() * 1.4,
                        (hp[2] * 11.3).fract() * 2.0 - 1.0,
                    ],
                    age: 0.0,
                    life: 0.18,
                    size: 0.03,
                    tint: [1.0, 0.85, 0.3, 1.0], // 橙黄火花
                    kind: 0,
                });
            }
        }
        // 武器后坐力：取走本帧开火累计的 kick 施加到相机（指数衰减由 camera.update 处理）
        let (kick_pitch, kick_yaw) = self.game.drain_kick();
        if kick_pitch != 0.0 || kick_yaw != 0.0 {
            self.camera.add_recoil(kick_pitch, kick_yaw);
        }

        // S9：已删掉 net_look 死分支。原注释写明"客户端输入视角驱动本机相机"，但全仓没有
        // 任何写入点（声明与实现不符）；若按注释接线，同网段客户端就能强行转动房主视角。

        // 第一人称枪摆动状态积分（2026-09-01）。
        // 速度取自**玩家脚底的实际位移 / dt**，不用 `game.player_speed()`：后者读
        // PlayerBody.vel，而玩家移动走的是 `PlayerBody::try_move()`（直接改 pos，
        // 从不写 vel）→ vel 恒为 0 → 旧摆动分支实际上一次都没执行过。这里改成
        // 自带估计后，摆动不再依赖那个通道（game.rs/physics.rs 的 vel 修复另行提出）。
        {
            let p = self.game.player_pos();
            // dt 下限 1e-4 s：卡帧后 delta_time 被 clamp 到 0.1，正常帧约 6 ms；
            // 只有 0（同一时刻重复调用）会越过硬下限，此时按静止处理
            let dt = delta_time.max(1e-4);
            // 前向取**水平投影后归一化**：与 game.rs move_first_person 计算位移用的
            // 同一个基向量一致（俯仰时 forward 含 y 分量，直接点乘水平位移会低估前向
            // 速度，抬头/低头时前向摆动会莫名变小）。pitch 被 clamp 在 ±89°，
            // 水平分量最小 cos(89°)=0.0175，归一化不会退化。
            let f = self.camera.forward();
            let fwd = glam::Vec3::new(f.x, 0.0, f.z).normalize_or_zero();
            let right = self.camera.right();
            self.gun_sway.tick(dt, p, right, fwd, fired > 0, self.game.sprinting());
        }

        // 相机参数日志（默认 1 秒一条；`RV3D_NPC_POS=1` 时跟随 `RV3D_NPC_POS_HZ`）。
        // 🔴 2026-09-25：注入 harness 的瞄准环**拿这一行做回读**（注入像素 → 读回 yaw/pitch →
        // 再算误差），1 Hz 的回报让每轮 0.5s 的闭环经常读到同一行 ⇒ 重复注入 ⇒ 过冲/假收敛。
        // 同频到 10 Hz 之后，闭环才真的闭合。判据见 `game::diagnostic_period_secs` 的文档。
        if self.last_cam_log.elapsed().as_secs_f32()
            >= crate::game::game::diagnostic_period_secs()
        {
            let (yaw, pitch, dist) = self.camera.orbit_params();
            // `spread` = 腰射准星扩散（第⑤条）。打在这里是为了**能脱离截图做验收** ——
            // 像素测量会被"两次运行场景不同 / 蹲下相机高度不同"混杂（第 65、76 轮实测），
            // 而这个值是确定的：站立 0.30 / 蹲 0.18 / 趴 0.10（+冲刺 +开火）。
            // 🔴 2026-09-13：加上**输入状态**（用户实测"鼠标抓不住、只有左右键能用"）。
            // 原先这行没有这几项，导致我只能靠推理猜是哪一环挂了 —— 按教训 20，
            // 卡住就去加埋点：这一行现在能直接区分
            //   ① focused=false ⇒ 窗口没拿到焦点 ⇒ 根本不抓（want 的第一个条件）
            //   ② captured=false ⇒ 抓取调用失败
            //   ③ locked=true  ⇒ 走了 Locked（Windows 上等于视角失效）
            //   ④ dragging     ⇒ 未捕获时的拖拽转视角路径有没有被置位
            log::info!(
                "cam: yaw={:.1} pitch={:.1} dist={:.1} mode={:?} spread={:.2} \
                 focus={} cap={} lock={} drag={} rdrag={} absbase={} \
                 fgpid={} mypid={} \
                 mouse={} eaten={} tp={} at=({:.0},{:.0}) cyc={} upd={} ren={}",
                yaw.to_degrees(),
                pitch.to_degrees(),
                dist,
                self.camera.mode,
                self.game.crosshair_spread(),
                self.focused,
                self.cursor_captured,
                self.cursor_locked,
                self.dragging,
                self.right_dragging,
                self.abs_baseline_valid,
                last_fg_pid().load(std::sync::atomic::Ordering::Relaxed),
                my_pid(),
                self.cursor_evt_count,
                self.cursor_evt_eaten,
                self.cursor_evt_teleport,
                self.cursor_evt_last.0,
                self.cursor_evt_last.1,
                self.last_cycle_us,
                self.last_update_us,
                self.last_render_us
            );
            self.last_cam_log = Instant::now();
        }
    }
}


impl GameApp {
    /// 把相机朝向最近的可攻击 NPC（仅 `RV3D_AUTO_AIM=1` 时由 AUTOFIRE 调用）。
    ///
    /// 用**与开火同源**的约定：`Camera::forward()` = `-direction()`，
    /// 水平前向 = `(-sin yaw, -cos yaw)`（见 `apply_net_player_input` 的长注释）。
    /// ⇒ `yaw = atan2(-dx, -dz)`，`pitch = asin(dy / dist)`。
    /// 只给无人值守诊断用；不参与任何玩家路径。
    fn auto_aim_at_nearest_npc(&mut self) {
        let Some((dx, dy, dz)) = self
            .game
            .npcs
            .iter()
            .filter(|n| n.hp > 0.0)
            .map(|n| {
                (
                    n.position[0] - self.camera.position().x,
                    n.position[1] - self.camera.position().y,
                    n.position[2] - self.camera.position().z,
                )
            })
            .min_by(|a, b| {
                let la = a.0 * a.0 + a.2 * a.2;
                let lb = b.0 * b.0 + b.2 * b.2;
                la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal)
            })
        else {
            return;
        };
        let horiz = (dx * dx + dz * dz).sqrt();
        if horiz < 1e-3 {
            return;
        }
        self.camera.yaw = (-dx).atan2(-dz);
        self.camera.pitch = (dy / horiz).atan().clamp(-0.9, 0.9);
    }

    /// 挑一个沿相机→NPC 线段全程可站立且无遮挡的正交观察偏置 `(dx, dz, yaw_deg)`。
    fn best_npc_vantage(game: &crate::game::game::Game, pos: [f32; 3]) -> (f32, f32, f32) {
        const DIRS: [(f32, f32, f32); 4] = [
            (0.0, 4.0, 0.0),
            (0.0, -4.0, 180.0),
            (4.0, 0.0, 90.0),
            (-4.0, 0.0, -90.0),
        ];
        let (bx, bz) = (pos[0], pos[2]);
        let los_clear = |ox: f32, oz: f32| -> bool {
            (1..=6).all(|k| {
                let f = k as f32 / 7.0;
                game.standable(bx + ox * f, bz + oz * f)
            })
        };
        DIRS.iter()
            .copied()
            .find(|(dx, dz, _)| los_clear(*dx, *dz))
            .unwrap_or((0.0, 4.0, 0.0))
    }

    /// 应用 `npc.state <idx> <状态>`：只改这只 NPC 的状态机状态（预览/取证）。
    /// 固定机位分支不跑 `game.update`，所以设定后保持；正常玩法下一帧 AI 仍按感知重算。
    fn apply_npc_state(&mut self, req: Option<(usize, crate::game::ai::NpcState)>) {
        let Some((idx, state)) = req else {
            return;
        };
        let Some(n) = self.game.npcs.get_mut(idx) else {
            log::warn!("npc.state: 第 {idx} 只 NPC 不存在，请求忽略");
            return;
        };
        n.state_machine.set_state(state);
        log::info!("npc.state: 第 {idx} 只 (#{}) 状态置为 {:?}", n.id, state);
    }

    /// 应用 `npc.focus <idx>` 请求：把自由相机摆到该 NPC 正前方并锁定焦点 id，但不退出正常仿真循环。
    fn apply_npc_focus(&mut self, req: Option<usize>) {
        let Some(idx) = req else {
            return;
        };
        let Some(n) = self.game.npcs.get(idx) else {
            return;
        };
        let pos = n.position;
        self.focused_npc_id = Some(n.id);
        let (dx, dz, yaw_deg) = Self::best_npc_vantage(&self.game, pos);
        let eye = glam::Vec3::new(pos[0] + dx, pos[1] + 1.6, pos[2] + dz);
        self.camera.mode = CameraMode::Flight;
        self.camera.set_flight_pos(eye);
        self.camera.yaw = yaw_deg.to_radians();
        self.camera.pitch = 10.0_f32.to_radians();
        self.game.cull_eye_override = Some(eye);
    }
}
