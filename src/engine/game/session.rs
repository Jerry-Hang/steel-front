// 由 src/engine/game.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `game` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

impl Game {
    /// 创建游戏中枢：初始化物理演示场景
    pub(crate) fn new() -> Self {
        // 场景层（引擎化 P0）：先把玩家实体建出来，再在下面把它塞进 `Game`。
        // 顺序不能反 —— 结构体字面量里没法"spawn 之后把句柄存进同一行"。
        let mut scene = crate::engine::scene::Scene::new();
        // 标准形态：一个世界根节点，玩家就挂在它下面。
        let world_root = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let player_entity = scene.spawn(
            None,
            crate::engine::scene::Transform::from_translation(glam::Vec3::ZERO),
        );
        scene
            .set_parent(player_entity, Some(world_root))
            .expect("刚建的两个实体必然有效");
        // 世界根与玩家**不进渲染快照**：它们是场景结构，不是要画的物体
        // （玩家由第一人称相机表示；根节点没有几何）。编辑器放的新实体会默认可见。
        scene.set_visible(world_root, false).ok();
        scene.set_visible(player_entity, false).ok();
        let mut world = physics::World::new();
        world.gravity = 9.8;
        // 地形中央 60×60 区域已压平到 y=0（renderer.rs flatten_mask）；障碍刚体由关卡布局生成
        world.ground_y = 0.0;
        let event_buf = Arc::new(Mutex::new(Vec::new()));
        world.add_listener(Box::new(EventBuffer(event_buf.clone())));
        // NPC 出生点：集中在中心 ±40m（相机默认在原点附近，可触发 Chase）
        let spawns = [
            (-30.0, -20.0),
            (-20.0, 15.0),
            (-10.0, -35.0),
            (0.0, 25.0),
            (15.0, -15.0),
            (25.0, 20.0),
            (35.0, -30.0),
            (40.0, 10.0),
        ];
        let mut npcs = Vec::with_capacity(NPC_COUNT);
        for (id, (x, z)) in spawns.iter().enumerate().take(NPC_COUNT) {
            npcs.push(Npc {
                id,
                position: [*x, terrain_height_at(*x, *z), *z],
                speed: 4.0,
                attack_range: 12.0,
                home: [*x, *z],
                state_machine: NpcStateMachine::new(),
                perception: NpcPerception::default(),
                path: Vec::new(),
                path_index: 0,
                direct_goal: false,
                direct_x: 0.0,
                direct_z: 0.0,
                last_goal: [0.0, 0.0],
                aidiag_bucket: u64::MAX,
                attack_timer: 0.0,
                reposition: None,                hp: 100.0,
                max_hp: 100.0,
                role: TacticalRole::Rusher,
                tactic: Tactic::Advance,
                dodge_timer: 0.0,
                hit_cooldown: 0.0,
                last_hp: 100.0,
                team: Team::Red,
                facing: 0.0,
                fire_accum: 0.0,
                knockback: [0.0, 0.0],
                grenade_timer: 0.0,
            });
        }
        let mut game = Self {
            npc_entities: std::collections::HashMap::new(),
            scene,
            player_entity,
            world_root,
            world,
            collisions: Vec::new(),
            total_collisions: 0,
            time: 0.0,
            last_dt: 0.0,
            event_buf,
            last_event_log_time: 0.0,
            wave_started_at: 0.0,
            reinforcement_done: false,
            weapons: WeaponRack::new(
                ALL_WEAPONS
                    .iter()
                    .map(|spec| (spec.name_zh.to_string(), build_firearm(spec)))
                    .collect(),
                0.6,
            ),
            grenades: 2,
            grenades_max: 2,
            medkits: 2,
            medkits_max: 2,
            heal_timer: 0.0,
            grenades_vec: Vec::new(),
            pending_kick: (0.0, 0.0),
            // 碰撞半径 0.35（真人肩宽 ~0.7m）：0.5 太胖，视觉"离障碍还有距离就卡住"
        player_body: PlayerBody::new(Pv::new(0.0, 0.0, 0.0), 0.35, 1.6),
            move_forward: false,
            jump_pressed: false,
            stance: Stance::Standing,
            sprint_held: false,
            jump_vel: 0.0,
            jump_hvel: glam::Vec3::ZERO,
            move_backward: false,
            move_left: false,
            move_right: false,
            footstep_timer: 0.0,
            sfx: SfxBank::new(48_000),
            projectiles: Vec::new(),
            explosions: Vec::new(),
            last_blast_center: [0.0; 3],
            shake_timer: 0.0,
            shake_strength: 0.0,
            fire_cooldown: 0.0,
            spread_scale: 1.0,
            cull_eye_override: None,
            occl_cache: Vec::new(),
            occl_cache_ids: Vec::new(),
            occl_cache_age: 0,
            occl_us: std::cell::Cell::new(0),
            occl_calls: std::cell::Cell::new(0),
            npc_vis: Vec::new(),
            npc_vis_frame: 0,
            npc_vis_scans: std::cell::Cell::new(0),
            fire_mode: FireMode::Auto,
            auto_heat: 0.0,
            npc_hit_flash: std::collections::HashMap::new(),
            hit_points: Vec::new(),
            impact_marks: Vec::new(),
            hit_damages: Vec::new(),
            shots: 0,
            hits: 0,
            grid: GridMap::new(GRID_SIZE, GRID_SIZE),
            npcs,
            ai_log_time: 0.0,
            ai_diag_prev: Vec::new(),
            ai_diag_prev_t: 0.0,
            charge_active: false,
            npc_scale: {
                let v = crate::syscfg::cfg("RV3D_NPC_SCALE")
                    .and_then(|s| s.parse::<f32>().ok())
                    .unwrap_or(1.0);
                v.max(0.5)
            },
            // 大战场判定：变量存在且值非 "0"/"off" → 大战场；无变量/0/off → 波次模式
            // （main.rs 未设置时默认注入 "64"；测试环境无变量 → wave 模式，勿反转）
            stress: !matches!(
                crate::syscfg::cfg("RV3D_STRESS_AI").as_deref(),
                None | Some("0") | Some("off")
            ),
            // 2026-08-22：默认 128v128（用户要求：以海量 NPC 逼近真人联机压力）
            stress_sides: crate::syscfg::cfg("RV3D_STRESS_AI")
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|&n| n >= 4)
                .unwrap_or(128),
            stress_round: 0,
            command: None,
            llm: crate::llm_cmd::LlmCommander::from_env(),
            player_invincible: {
                let llm_on = crate::syscfg::cfg("RV3D_LLM")
                    .map(|v| !(v.is_empty() || v == "0" || v == "off"))
                    .unwrap_or(false);
                let inv = crate::syscfg::cfg("RV3D_INVINCIBLE")
                    .map(|v| v == "1" || v == "on" || v == "true")
                    .unwrap_or(false);
                inv || llm_on
            },
            round_reset_at: -1.0,
            round_winner: None,
            round_started_at: -1.0,
            round_kills_red: 0,
            round_kills_blue: 0,
            command_log_at: 0.0,
            ai_parallel: crate::syscfg::cfg("RV3D_AI_PARALLEL")
                .map(|v| v != "off")
                .unwrap_or(true),
            stage_physics_us: 0,
            stage_ai_us: 0,
            stage_audio_us: 0,
            stage_net_us: 0,
            stage_proj_us: 0,
            stage_ai_only_us: 0,
            stage_wave_us: 0,
            stage_obj_us: 0,
            acc_proj_us: 0,
            acc_ai_only_us: 0,
            acc_wave_us: 0,
            acc_obj_us: 0,
            explosion_sim: crate::syscfg::cfg("RV3D_EXPLOSION_SIM")
                .is_some_and(|v| v == "1" || v == "true"),
            shock_points: Vec::new(),
            bench_points: Vec::new(),
            shock_out: Vec::new(),
            stage_explosion_us: 0,
            last_explosion_log: 0.0,
            explosion_path: "scalar",
            last_damage_time: 0.0,
            hud: HudState::new(WINDOW_WIDTH as f32, WINDOW_HEIGHT as f32),
            frames: 0,
            frame_no: 0,
            fps_window_start: Instant::now(),
            audio_sample_rate: 48_000,
            level: 1,
            map_generation: 0,
            map: LevelMap::default(),
            audio: {
                // 🔴 **测试环境绝不打开真实声卡**（2026-10-19 实测事故）：
                // `src/engine/game/tests.rs` 会 `Game::new()`，而这里原来无条件 `open_default_sink`
                // ⇒ **每跑一次 `cargo test` 都会在用户耳机里循环播放环境风声**（多次投诉"游戏声音太大"实为此）。
                // 测试走 `SilentSink`（丢弃样本、不碰设备）。判据 = `tests_never_open_the_real_audio_device`。
                let sink = if cfg!(test) {
                    crate::audio_out::open_silent_sink(48_000, 2)
                } else {
                    crate::audio_out::open_default_sink(48_000, 2)
                };
                let mut player = AudioPlayer::new(sink);
                // 初始 0.9 也走感知曲线：否则"还没进设置"那几秒会明显偏响
                player
                    .mixer_mut()
                    .set_master(crate::audio::perceptual_volume(0.9));
                player.mixer_mut().set_channel_volume(Channel::Sfx, 1.0);
                // 环境风：DSP 慢速调制噪声（真实声卡输出）
                player
                    .synth_mut()
                    .set_ambient(glam::Vec3::new(0.0, 2.0, 0.0), 0.35);
                player
            },
            net_demo: {
                let enabled = crate::syscfg::cfg("RV3D_NET")
                    .map(|v| v == "1" || v == "demo")
                    .unwrap_or(false);
                if !enabled {
                    None
                } else {
                    match Self::init_network_demo() {
                        Ok(demo) => {
                            log::info!("net: loopback demo enabled (in-process server+client)");
                            Some(demo)
                        }
                        Err(e) => {
                            log::warn!("net: 环回演示初始化失败，已禁用: {}", e);
                            None
                        }
                    }
                }
            },
            net_server: None,
            net_client: None,
            net_players: Vec::new(),
            net_input_seq: 0,
            net_snap_seq: 0,
            net_bcast: crate::net::SnapshotBroadcaster::new(crate::syscfg::flag("RV3D_NET_DELTA_SNAP")),
            net_fire_pending: false,
            // S9：net_look 已删。
            last_net_log: 0.0,
            game_state: GameState::StartMenu,
            custom_project_active: false,
            wave: 1,
            wave_timer: 0.0,
            score: 0,
            next_npc_id: NPC_COUNT as u32,
            last_status_log: 0.0,
            last_npcpos_log: 0.0,
            objective: MissionObjective::new(0),
            map_mgr: None,
            map_sun: None,
            rain: crate::syscfg::flag("RV3D_RAIN"),
            flashlight: true,
            battery: crate::syscfg::parse::<f32>("RV3D_BATTERY")
                .unwrap_or(1.0)
                .clamp(0.0, 1.0),
            map_path: None,
            level_list: Vec::new(),
            level_idx: 0,
            obj_state: None,
        };
        // 关卡系统初始化：RV3D_MAP=<单关 toml> 或 RV3D_MAPS=<index.toml 关卡列表>
        // 启用时替换程序化地图；未设置 → None（程序化地图，默认行为零回归）
        game.init_map_system();
        // 初始关卡布局（level 1，种子 = 1）：物理刚体 + AI 网格 + 玩家安全区复位
        game.apply_level(1);
        game
    }
    /// 当前游戏状态（供 main.rs 控制光标捕获等输入行为）
    pub(crate) fn state(&self) -> GameState {
        self.game_state
    }
    /// 初始化关卡系统（Game::new 调用一次）：
    /// - `RV3D_MAP=<assets/maps/xxx.toml>`：加载单张地图（关卡列表为空）
    /// - `RV3D_MAPS=<assets/maps/index.toml>`：加载关卡列表，进入第一关
    /// 两者皆未设置 → 保持 None（程序化地图 + StartMenu，默认行为与测试基线零回归）。
    /// 加载失败仅告警并回退程序化地图（不 panic、不中断启动）。
    pub(crate) fn init_map_system(&mut self) {
        let single = crate::syscfg::cfg("RV3D_MAP").filter(|p| !p.is_empty());
        let index = crate::syscfg::cfg("RV3D_MAPS").filter(|p| !p.is_empty());
        let (path, list) = if let Some(p) = single {
            (p, Vec::new())
        } else if let Some(idx) = index {
            match crate::engine::map::load_map_list(&idx) {
                Ok(list) if !list.is_empty() => (list[0].clone(), list),
                Ok(_) => {
                    log::warn!("map: 关卡列表 {} 为空，回退程序化地图", idx);
                    return;
                }
                Err(e) => {
                    log::warn!("map: 关卡列表加载失败 {}: {}，回退程序化地图", idx, e);
                    return;
                }
            }
        } else {
            return;
        };
        match crate::engine::map::MapManager::load(&path) {
            Ok(mgr) => {
                // 🔴 **不再内联构建据点状态**（2026-10-15，外部复核指出第 9 条）：
                // 这里原来自己写了一整份"从 mgr 建 rule + points"的逻辑，而
                // `reload_current_map` 里也有一份、`advance_level` 那份干脆没有 ——
                // **同一件事三处实现**（本仓最贵的缺陷形态）。
                // 现在统一走 `rebuild_obj_state_from_map()`。
                //
                // ⚠️ **顺序要紧**：必须**先把 `map_mgr` 装上去**，共用函数才读得到新地图；
                // 而原来那段内联逻辑在 `self.map_mgr = Some(mgr)` **之前**跑，
                // 并且用 `self.obj_state.as_ref()`（**旧值**）去推旗杆碰撞体
                // ⇒ 首次调用时它是 `None`（**那段旗杆一次都没生效过**），
                // 第二次调用时它已经是上一张地图的（**用错数据**）。
                let map_sun = mgr.sun();
                let map_rain = mgr.rain();
                self.map_mgr = Some(mgr);
                self.map_sun = map_sun;
                self.rain = map_rain || crate::syscfg::flag("RV3D_RAIN");
                self.map_path = Some(path);
                self.level_list = list;
                self.level_idx = 0;
                self.rebuild_obj_state_from_map();
                // 据点立柱碰撞体（旗杆 0.4m 宽 × 4m 高）：玩家不可穿过据点标记
                // —— 用**本次刚建好的** `obj_state.points`
                if let Some(obj) = self.obj_state.as_ref() {
                    for pt in &obj.points {
                        self.world.bodies.push(Body::new_static(
                            Pv::new(pt.x, 2.0, pt.z),
                            Pv::new(0.2, 2.0, 0.2),
                        ));
                    }
                }
                log::info!(
                    "map: 关卡系统启用 {}（{} 出生点 / {} 障碍 / {} 目标）",
                    self.map_mgr.as_ref().map(|m| m.data().name.clone()).unwrap_or_default(),
                    self.map_mgr.as_ref().map(|m| m.data().spawn_points.len()).unwrap_or(0),
                    self.map_mgr.as_ref().map(|m| m.data().obstacles.len()).unwrap_or(0),
                    self.obj_state.as_ref().map(|o| o.points.len()).unwrap_or(0),
                );
                // 加载完成 → LoadingMap 态（按任意键开玩）
                self.game_state = GameState::LoadingMap;
            }
            Err(e) => {
                log::warn!("map: 关卡加载失败 {}: {}，回退程序化地图", path, e);
            }
        }
    }
    /// 开始菜单任意键：进入游戏（开始/重开一局）
    pub(crate) fn on_any_key(&mut self) {
        if self.game_state == GameState::StartMenu || self.game_state == GameState::LoadingMap {
            self.start_run();
        }
    }
    /// 死亡/失败结算界面 R：重开一局（重开本关）
    pub(crate) fn request_restart(&mut self) {
        match self.game_state {
            GameState::GameOver | GameState::Victory(_) | GameState::Defeat => {
                self.start_run();
            }
            _ => {}
        }
    }
    /// 开始一局：复位血量/弹药/分数/波次/关卡，重建第 1 关地图，清掉残留 NPC 后生成第 1 波
    /// ⚠️ **不再收 `player` 参数**（2026-10-15）：它原来只用来当刷怪中心，
    /// 而那是**重置前**的相机位置 ⇒ 死亡重开时第 1 波会按"死亡地点"刷怪。
    /// 现在一律用 `self.player_body.pos`（本函数内部刚重置好的真实出生点）。
    /// **参数删掉的好处是：以后没人能再误传一个旧坐标进来。**
    pub(crate) fn start_run(&mut self) {
        // 「重开一局」= 从第 1 关开始（保持既有语义；`advance_level` 走 `start_run_at`）
        self.start_run_at(1);
    }

    /// 从**指定关卡**开始一局：`start_run`（= 第 1 关重开）与 `advance_level`（下一关）共用。
    ///
    /// 🔴 2026-10-20（第 14 批复核第 1 条）：原来 `start_run` 内部硬编码 `apply_level(1)`，
    /// 而 `advance_level` 又调 `start_run` ⇒ **进下一关后关卡号被重置回 1**：HUD 永远 LEVEL 1、
    /// `effective_wave` 的跨关难度加成全部失效，同一张图还会先被 `advance_level`
    /// `apply_level` 建一遍、再被 `start_run` 建一遍。
    pub(crate) fn start_run_at(&mut self, level: u32) {
        self.hud.health = self.hud.max_health;
        self.hud.ammo = self.hud.max_ammo;
        self.hud.reserve = self.weapons.active_firearm_ref().reserve();
        self.hud.settings_open = false;
        self.hud.confirm_quit = false;
        // 🔴 **ESC 菜单也必须复位**（2026-10-20 自查发现）：
        // `update()` 在菜单打开时**照样推进**（没有暂停语义），所以玩家可以"开着菜单被打死"
        // → 结算界面按 R 重开 ⇒ `esc_menu_open` 残留到新一局：遮罩盖着新局、光标不抓取、
        // 菜单项还高亮在上一局的位置。`settings_open`/`confirm_quit` 早就复位了，这条漏了。
        self.hud.esc_menu_open = false;
        self.hud.esc_menu_selection = 0;
        self.hud.victory_banner = None;
        // 🔴 2026-09-22 复查补：击杀提示是**每局**的事件流。不清它，上一局的
        // "你被击杀了" / 击杀行会跟到新一局（最多 6s，`KILL_FEED_DURATION`），
        // 而重开时 score 已归零 —— 读数自相矛盾。`victory_banner` 同理（上一行）。
        self.hud.kill_feed.clear();
        self.hud.cancel_rebind();
        self.score = 0;
        self.wave = 1;
        self.wave_timer = 0.0;
        self.fire_cooldown = 0.0;
        self.weapons.reset_all_ammo();
        self.fire_mode = FireMode::Auto;
        self.auto_heat = 0.0;
        self.npc_hit_flash.clear();
        self.hit_points.clear();
        self.hit_damages.clear();
        self.impact_marks.clear();
        self.pending_kick = (0.0, 0.0);
        // ⚠️ 入参 `player` 是**调用方（相机）的位置**，不是下面重置后的出生点。
        // 原来 `spawn_wave(1, player)` 直接用它 ⇒ **死亡重开时第 1 波按"死亡地点"刷怪**
        //（2026-10-15，外部复核指出第 9 条，已对着代码确认）。
        // ⇒ 末尾统一改用 `self.player_body.pos`（重置后的真实出生点）。
        // 重开一局 = 从第 1 关全新地图开始（同时把玩家拉回原点安全区）；
        // `advance_level` 传的是下一关号
        self.apply_level(level);
        // 关卡系统：玩家出生点用地图 Blue 出生点（未启用时保持原点）
        if let Some(mgr) = self.map_mgr.as_ref() {
            if let Some((sx, sy, sz)) = mgr.spawn_point("blue") {
                self.player_body.pos = Pv::new(sx, sy, sz);
            } else {
                self.player_body.pos = Pv::new(0.0, 0.0, 0.0);
            }
        } else {
            self.player_body.pos = Pv::new(0.0, 0.0, 0.0);
        }
        self.player_body.vel = Pv::ZERO;
        // 🔴 2026-09-22 复查补：跳跃状态必须一起复位。玩家可以在**空中**被打死
        // （NPC 伤害每秒结算一次，不看你在不在空中），此时 `jump_vel`（上升速度）与
        // `jump_hvel`（冲刺跳的水平惯性）会带进新一局 —— 重开瞬间凭空弹起/继续滑行；
        // `jump_pressed`（一直按着空格不松）则会"落地即起跳"。
        // ⚠️ 必须在这里清：`move_first_person` 里只要 `jump_vel != 0` 就跳过落地分支，
        // 残留的上升速度不会自己消失（`jump_hvel` 才会）。
        self.jump_vel = 0.0;
        self.jump_hvel = glam::Vec3::ZERO;
        self.jump_pressed = false;
        // 🔴 **每局状态在重开时必须复位**（2026-10-20 第 14 批复核第 1 条）：
        // 原来只清了跳跃/移动，姿态、冲刺、打药计时、战术道具库存会带进新一局 ——
        // 重开后"趴在地上开局"、"手雷/医疗包用光后永久为 0"、"打药计时从上一局继续"。
        self.stance = Stance::Standing;
        self.player_body.eye_height = Stance::Standing.eye_height();
        self.sprint_held = false;
        self.heal_timer = 0.0;
        self.grenades = self.grenades_max;
        self.medkits = self.medkits_max;
        // 每帧由 lib 重算；置 None 防止重开首帧按"上一局相机位置"做剔除眼位
        self.cull_eye_override = None;
        self.move_forward = false;
        self.move_backward = false;
        self.move_left = false;
        self.move_right = false;
        self.footstep_timer = 0.0;
        self.projectiles.clear();
        // 🔴 2026-09-22 复查补：重开/换图必须连**在飞的手榴弹与爆炸**一起清。
        // 否则"投掷后死亡（或通关），再按 R 重开"时，上一局的手榴弹会留在场上并进入新一局 ——
        // 它在新的第 1 波里爆炸，会多算击杀得分，还可能伤到玩家。
        // （`grenades_vec` 只在爆炸后由 `retain` 清，不会自己过期。）
        self.grenades_vec.clear();
        self.explosions.clear();
        self.shake_timer = 0.0;
        self.shots = 0;
        self.hits = 0;
        self.total_collisions = 0;
        self.last_damage_time = 0.0;
        self.stress_round = 0;
        if !self.npcs.is_empty() {
            log::info!("game: purged {} leftover npcs on run start", self.npcs.len());
            self.npcs.clear();
        }
        if self.stress {
            // 用**重置后**的出生点，不用入参（见上面的说明）
            let spawn_center = glam::Vec3::new(
                self.player_body.pos.x,
                self.player_body.pos.y,
                self.player_body.pos.z,
            );
            self.spawn_stress_battle(&spawn_center);
        } else {
            let spawn_center = glam::Vec3::new(
                self.player_body.pos.x,
                self.player_body.pos.y,
                self.player_body.pos.z,
            );
            self.spawn_wave(1, &spawn_center);
        }
        // 关卡系统：重开本关 → 据点进度/归属/推进方归零（rule 保持当前地图的规则）
        if let Some(obj) = self.obj_state.as_mut() {
            for pt in obj.points.iter_mut() {
                pt.reset(); // 归属 + 进度 + 推进方一起清（单一定义在 objective.rs）
            }
            obj.kills = 0;
            obj.elapsed = 0.0;
            obj.won_team = None;
        }
        self.game_state = GameState::Playing;
        log::info!("game: run started (wave 1)");
    }
    /// 累计有效波次：跨关不回落（level 2 第 1 波 ≈ 原第 4 波强度）
    pub(crate) fn effective_wave(&self, wave: u32) -> u32 {
        wave + (self.level.saturating_sub(1)) * WAVES_PER_LEVEL
    }
    /// 应用关卡布局：重建物理障碍刚体 + AI 导航网格（确定性，种子 = 关卡号）。
    ///
    /// 由 new() / start_run() / 升关时调用；同时把玩家拉回原点安全区，防止卡进障碍。
    pub(crate) fn apply_level(&mut self, level: u32) {
        self.level = level;
        self.map_generation += 1;
        // 地图来源：关卡系统启用（RV3D_MAP/RV3D_MAPS）→ TOML 障碍；否则程序化生成（默认行为）。
        // 关卡系统地图已在 init_map_system / advance_level / reload_current_map 加载到 map_mgr。
        if let Some(mgr) = self.map_mgr.as_ref() {
            let mut obstacles = Vec::new();
            for def in mgr.obstacles() {
                let (kind, x, z, half_w, half_d) =
                    crate::engine::map::obstacle_to_map_obstacle(def);
                let max_hp = obstacle_max_hp(kind);
                // TOML 障碍贴地：y = half_h = 1.2（def.y 仅作提示位，实际贴地渲染）
                obstacles.push(MapObstacle {
                    x,
                    z,
                    half_w,
                    half_d,
                    y: 1.2,
                    half_h: 1.2,
                    kind,
                    tint: None,
                    max_hp,
                    hp: max_hp,
                    shape: Shape::Legacy,
                });
            }
            self.map = LevelMap { obstacles, decor: Vec::new(), props: Vec::new(), lamps: Vec::new() };
        } else {
            // 地图：默认手绘现代城市（不再随机种子生成；RV3D_PROC_MAP=1 回退程序化生成用于 A/B）
            // 生成换核执行（线程优化第 3 步）：走 ai_pool（AMD CCD1 / Intel E-core / 小核），
            // 生成计算不吃主线程所在簇；join 语义保证返回时地图已就绪。
            if crate::syscfg::cfg("RV3D_PROC_MAP").as_deref() == Some("1") {
                self.map =
                    crate::engine::cpu::ai_pool().run_sync(move || generate_level_map(level));
            } else {
                self.map = crate::engine::city::generate_city();
            }
        }
        // 任务目标：普通波次 = 本关 WAVES_PER_LEVEL 波出场总数（含援军）；
        // 压力模式 = 歼灭一队即本轮胜利（spawn_stress_battle 每轮重置）
        self.objective = MissionObjective::new(if self.stress {
            self.stress_sides as u32
        } else {
            self.level_objective_target(level)
        });
        self.hud.victory_banner = None;
        // 物理世界：清掉上一关障碍，重建为当前关卡障碍盒（贴地 AABB，供玩家碰撞/投射物拦截）。
        // 刚体 AABB = (x, 1.2, z) ± (half_w, 1.2, half_d) 与渲染 marker 严格同尺寸
        // （renderer.rs WorldMarker::for_obstacle：平移 (x,1.2,z) × 缩放 2·half_w/2.4/2·half_d），
        // 水平足迹逐米一致 —— 玩家被挡距离只由玩家胶囊半径（0.5m）决定（见 physics.rs）。
        self.world.bodies.clear();
        self.world.spheres.clear();
        for ob in &self.map.obstacles {
            // 2026-08-23：地图障碍 = 静态刚体（不沉地/不被撞动）
            // 注意：这里**不能**按条件跳过元素。`hit_obstacle_index` 返回的是
            // world.bodies 下标，而 `damage_obstacle` 拿它当 map.obstacles 下标用
            // （两表按下标严格一一对应并在摧毁时同步 remove）。装饰件走
            // LevelMap::decor 独立表，不要在这里加 filter —— 那会让伤害结算打到
            // 错误的障碍上。
            self.world.bodies.push(Body::new_static(
                Pv::new(ob.x, ob.y, ob.z),
                Pv::new(ob.half_w, ob.half_h, ob.half_d),
            ));
        }
        // AI 网格：**唯一**建网规则 = `block_obstacle_cells`（NPC 寻路绕行 / 掩体点判定共用）
        let mut grid = GridMap::new(GRID_SIZE, GRID_SIZE);
        let mut blocked_cells = 0usize;
        for ob in &self.map.obstacles {
            blocked_cells += block_obstacle_cells(&mut grid, ob);
        }
        self.grid = grid;
        // 升关/重开时把玩家拉回原点安全区（中央环带无阻碍，见 MAP_RING_INNER 注释）
        self.player_body.pos = Pv::new(0.0, 0.0, 0.0);
        self.player_body.vel = Pv::ZERO;
        // 障碍种类分布统计（供日志/调试；渲染 marker 颜色由 main.rs 按 kind 映射）
        let mut kind_counts = [0u32; 6];
        for ob in &self.map.obstacles {
            kind_counts[match ob.kind {
                ObstacleKind::Wall => 0,
                ObstacleKind::Block => 1,
                ObstacleKind::Barrier => 2,
                ObstacleKind::Tree => 3,
                ObstacleKind::Building => 4,
                ObstacleKind::Ruin => 5,
            }] += 1;
        }
        log::info!(
            "map: level {} generated: {} obstacle bodies (wall={} block={} barrier={} tree={} building={} ruin={}), {} grid cells blocked",
            level,
            self.map.obstacles.len(),
            kind_counts[0],
            kind_counts[1],
            kind_counts[2],
            kind_counts[3],
            kind_counts[4],
            kind_counts[5],
            blocked_cells
        );
    }
    /// 本关任务目标：本关出场敌人总数（含援军；count 按
    /// RV3D_NPC_SCALE 缩放后四舍五入，与 spawn_wave 的出生数量逐波一致）。
    ///
    /// 🔴 **survive 规则的波数 = `rule.waves`，可以长于 `WAVES_PER_LEVEL`**（`defense_line`
    /// 是 5）⇒ 目标数必须同源，否则第 3 波刚打完就报「本关敌军全灭」。2026-09-25 真机抓到：
    /// wave 3 清完那一刻 `objective: 普通模式本关 歼灭全部敌人达成（26 击杀）→ victory`，
    /// 而后面还有第 4、5 波（实际通关是 52 杀）。
    pub(crate) fn level_objective_target(&self, level: u32) -> u32 {
        let mut total = 0u32;
        let waves = if self.is_survive_rule() {
            self.survive_total_waves()
        } else {
            WAVES_PER_LEVEL
        };
        for w in 1..=waves {
            let effective = w + (level.saturating_sub(1)) * WAVES_PER_LEVEL;
            let profile = wave_profile(effective);
            let count = (profile.count as f32 * self.npc_scale).round().max(1.0) as u32;
            total += count + profile.reinforcement_count;
        }
        total.max(1)
    }
    /// 任务目标达成：一次性胜利日志 + HUD 横幅（游戏继续，不阻断波次生成/补员逻辑）
    pub(crate) fn on_objective_complete(&mut self) {
        self.hud.victory_banner = Some(if self.stress {
            "VICTORY — 本轮敌军全灭".to_string()
        } else {
            "VICTORY — 本关敌军全灭".to_string()
        });
        log::info!(
            "objective: {} 歼灭全部敌人达成（{} 击杀）→ victory",
            if self.stress {
                "压力模式本轮"
            } else {
                "普通模式本关"
            },
            self.objective.eliminated
        );
    }
    /// 地图代号。渲染层据此判断道具几何是否需要重传（见 `Renderer::set_props`）。
    pub(crate) fn map_generation(&self) -> u64 {
        self.map_generation
    }
    /// 当前关卡地图路径（若使用程序化默认地图则为 `None`）。
    pub(crate) fn map_path(&self) -> Option<&str> {
        self.map_path.as_deref()
    }
    /// 本关的 GLB 道具摆放列表（见 [`LevelMap::props`]）。
    pub(crate) fn prop_placements(&self) -> &[crate::engine::props::PropPlacement] {
        &self.map.props
    }
    /// 渲染与路径追踪应绘制的全部几何 = 障碍 + 装饰件（见 [`LevelMap::decor`]）。
    /// 顺序恒为 obstacles 在前、decor 在后，所以 marker 下标与刚体下标在前 N 个一致。
    /// 清掉屏幕抖动（**只给视觉 A/B 诊断用**，见 `app_update` 的 `RV3D_BOOM_NO_SHAKE`）。
    ///
    /// 为什么需要：爆炸在 8m 内会拉满 `shake_timer` ⇒ 整帧位移 ⇒ "改动像素占比"量到的是抖动。
    pub(crate) fn clear_shake(&mut self) {
        self.shake_timer = 0.0;
    }

    pub(crate) fn render_geometry(&self) -> impl Iterator<Item = &MapObstacle> {
        self.map.render_geometry()
    }
    /// 每帧推进所有已接入系统
    /// 把玩家当前脚底位置写进场景层（引擎化 P0 的第一条真实数据流）。
    ///
    /// ⚠️ 现阶段**玩家体仍是权威**，场景层是它的镜像；等 P1 把渲染改成读 `SceneView`
    /// 之后方向会反过来。这条镜像存在的意义是：让"改场景 = 改世界"这条链路先跑通，
    /// 并且让编辑器/AI 接口有一个稳定句柄可以指着玩家。
    /// 死亡重开时重置场景里的玩家实体（**这是 `despawn` 的真实使用者**：
    /// 免得旧句柄在重建后指向一个已经不存在的身体）。
    pub(crate) fn respawn_player_entity(&mut self) {
        let _ = self.scene.despawn(self.player_entity);
        let t = crate::engine::scene::Transform::from_translation(glam::Vec3::ZERO);
        self.player_entity = self.scene.spawn(None, t);
        self.scene.set_parent(self.player_entity, Some(self.world_root)).ok();
    }

    pub(crate) fn sync_player_to_scene(&mut self) {
        let t = crate::engine::scene::Transform::from_translation(glam::Vec3::new(
            self.player_body.pos.x,
            self.player_body.pos.y,
            self.player_body.pos.z,
        ));
        // 句柄恒有效；真失效了说明有人误删了玩家实体 —— 这里重建而不是静默吞掉。
        if self.scene.set_local(self.player_entity, t).is_err() {
            self.player_entity = self.scene.spawn(None, t);
            self.scene.set_visible(self.player_entity, false).ok();
        }
    }

    /// 把 NPC 镜像进场景层（只读、不可见、挂在世界根下）。
    ///
    /// 用 `Npc.id`（全局唯一且稳定）做键，**不用下标**：`partition_ai_tiers` 每帧
    /// 会把 `self.npcs` 重排，下标语义不稳定（那条注释就在 `npcs` 字段上）。
    ///
    /// 死掉的 NPC 要把实体一起收掉，否则场景会越跑越大。
    pub(crate) fn sync_npcs_to_scene(&mut self) {
        let root = self.scene.is_alive(self.world_root).then_some(self.world_root);
        let mut live: Vec<(usize, [f32; 3])> = Vec::with_capacity(self.npcs.len());
        for n in &self.npcs {
            live.push((n.id, n.position));
        }
        for (id, pos) in &live {
            let t = crate::engine::scene::Transform::from_translation(glam::Vec3::new(
                pos[0], pos[1], pos[2],
            ));
            match self.npc_entities.get(id).copied() {
                Some(e) if self.scene.set_local(e, t).is_ok() => {}
                _ => {
                    let e = self.scene.spawn(root, t);
                    // 渲染仍走 NPC 自己的路径 ⇒ 场景层这条不许画（否则会多出一堆盒子）
                    self.scene.set_visible(e, false).ok();
                    self.scene.set_readonly(e, true).ok();
                    self.npc_entities.insert(*id, e);
                }
            }
        }
        // 收掉已阵亡的
        if self.npc_entities.len() != live.len() {
            let alive: std::collections::HashSet<usize> = live.iter().map(|(id, _)| *id).collect();
            let dead: Vec<usize> = self
                .npc_entities
                .keys()
                .copied()
                .filter(|id| !alive.contains(id))
                .collect();
            for id in dead {
                if let Some(e) = self.npc_entities.remove(&id) {
                    self.scene.despawn(e).ok();
                }
            }
        }
    }

    /// 场景层只读视图（编辑器 / AI 接口 / 判据都从这里读）。
    pub fn scene(&self) -> &crate::engine::scene::Scene {
        &self.scene
    }

    /// 玩家眼位（编辑器切自由相机时的初始位置；也是取点与上报里的"人眼"）。
    pub fn player_body_eye(&self) -> glam::Vec3 {
        glam::Vec3::new(
            self.player_body.pos.x,
            self.player_body.pos.y + self.player_body.eye_height,
            self.player_body.pos.z,
        )
    }

    /// 玩家在场景里的实体句柄。
    pub fn player_entity(&self) -> crate::engine::scene::EntityId {
        self.player_entity
    }

    /// 世界根节点句柄。
    pub fn world_root(&self) -> crate::engine::scene::EntityId {
        self.world_root
    }

    pub(crate) fn update(&mut self, dt: f32, camera: &Camera) {
        self.frame_no = self.frame_no.wrapping_add(1);
        self.last_dt = dt;
        self.time += dt;
        // 场景层镜像（引擎化 P0）：自定义工程接管时不往场景里硬塞玩家/NPC 镜像。
        if !self.custom_project_active {
            self.sync_player_to_scene();
            // `RV3D_NO_NPC_MIRROR=1` 是逐像素 A/B 的对照臂：关掉镜像后画面必须一模一样
            if !crate::syscfg::flag("RV3D_NO_NPC_MIRROR") {
                self.sync_npcs_to_scene();
            }
        }
        // 手电电量：夜间开灯才耗电（白天灯不亮也不耗），关灯缓慢回充。
        {
            let night = self.night_vision_factor() < 0.95;
            let on_secs = crate::syscfg::parse::<f32>("RV3D_BATTERY_SECS").unwrap_or(180.0);
            let draining = self.flashlight && night;
            let before = self.battery;
            self.battery = super::lighting::battery_step(self.battery, draining, dt, on_secs, 240.0);
            if draining && before > 0.0 && self.battery <= 0.0 {
                self.flashlight = false;
                log::info!("flashlight: 电量耗尽，自动关闭（关灯回充中）");
            }
        }
        // 据点电源：站在**任意据点范围内**可快速回充（20 s 充满）——用现成据点几何，
        // 不新增资产/按键；离开据点就停。
        {
            let cp = camera.position();
            self.recharge_battery_near_points([cp.x, cp.z], dt);
        }
        self.fire_cooldown = (self.fire_cooldown - dt).max(0.0);
        // 武器架切换计时/换弹计时 + HUD 武器/弹药/换弹状态同步
        self.weapons.update(dt);
        // 连发热量衰减（停火后枪口上扬恢复）
        self.auto_heat = (self.auto_heat - dt * 0.9).max(0.0);
        // NPC 受击闪白衰减
        self.npc_hit_flash.retain(|_, t| {
            *t -= dt;
            *t > 0.0
        });
        self.hud.ammo = self.weapons.active_firearm_ref().magazine();
        self.hud.max_ammo = self.weapons.active_firearm_ref().max_magazine();
        self.hud.reserve = self.weapons.active_firearm_ref().reserve();
        self.hud.reloading = self.weapons.active_firearm_ref().is_reloading();
        self.hud.reload_progress = self.weapons.active_firearm_ref().reload_progress();
        self.hud.weapon_name = self.weapons.active_name().to_string();
        self.hud.switching = self.weapons.is_switching();
        self.hud.grenades = self.grenades;
        self.hud.crosshair_spread = self.crosshair_spread();
        self.hud.medkits = self.medkits;
        self.hud.heal_progress = self.heal_progress();
        // 打药推进（计时归零那一帧一次性回血）
        self.update_heal(dt);
        // 手榴弹推进（抛物线 + 引信）
        self.update_grenades(dt);
        // 关卡号同步（由关卡推进 / 重开写入，供 HUD 显示）
        self.hud.level = self.level;
        // 命中标记衰减 + 音量同步
        self.hud.tick(dt);
        // 🔉 感知曲线（见 `audio::perceptual_volume`）：滑块 0.5 ⇒ 实际 0.25（−12 dB）。
        // 用户在耳机上把音量调到 50% 仍然偏大，就是因为旧接线是**线性**的。
        self.audio
            .mixer_mut()
            .set_master(crate::audio::perceptual_volume(self.hud.volume));
        // 音乐通道独立音量（设置面板 MUSIC 项，0..=1）
        self.audio
            .mixer_mut()
            .set_channel_volume(Channel::Music, crate::audio::perceptual_volume(self.hud.music_volume));
        // 程序化环境音乐：战斗状态开大、菜单/结算调小（1.5s 淡入淡出由 audio 内部插值）
        let music_target = match self.game_state {
            GameState::Playing => 1.0,
            _ => 0.3,
        };
        self.audio.set_music_target(music_target);
        // 第一人称玩家移动（WASD + 碰撞）
        if self.game_state == GameState::Playing && camera.mode == CameraMode::FirstPerson {
            self.move_first_person(camera, dt);
        }
        // fps 统计（1 秒窗口）
        self.frames += 1;
        let window_secs = self.fps_window_start.elapsed().as_secs_f32();
        if window_secs >= 1.0 {
            self.hud.fps = self.frames as f32 / window_secs;
            self.frames = 0;
            self.fps_window_start = Instant::now();
        }
        let t0 = std::time::Instant::now();
        self.world.step(dt);
        self.drain_collisions();
        self.stage_physics_us = t0.elapsed().as_micros() as u64;
        let t0 = std::time::Instant::now();
        match self.game_state {
            GameState::StartMenu => {
                // 菜单吸引模式：世界照常运行（NPC 游走/追击），不结算伤害与波次
                let t = std::time::Instant::now();
                self.update_projectiles(dt, true);
                self.stage_proj_us = t.elapsed().as_micros() as u64;
                let t = std::time::Instant::now();
                self.update_ai(dt, camera);
                self.stage_ai_only_us = t.elapsed().as_micros() as u64;
                self.stage_wave_us = 0;
                self.stage_obj_us = 0;
            }
            GameState::LoadingMap => {
                // 关卡加载为同步操作（init_map_system 已载入），此态仅作状态机过渡
            }
            GameState::Playing => {
                let t = std::time::Instant::now();
                self.update_projectiles(dt, true);
                self.stage_proj_us = t.elapsed().as_micros() as u64;
                let t = std::time::Instant::now();
                self.update_ai(dt, camera);
                self.stage_ai_only_us = t.elapsed().as_micros() as u64;
                let t = std::time::Instant::now();
                self.update_waves(dt, &camera.position());
                self.stage_wave_us = t.elapsed().as_micros() as u64;
                // 关卡系统：每帧推进据点占领 + 胜负判定（未启用时无操作）
                let t = std::time::Instant::now();
                self.update_objectives(dt, &camera.position());
                self.stage_obj_us = t.elapsed().as_micros() as u64;
            }
            GameState::GameOver
            | GameState::Victory(_)
            | GameState::Defeat => {
                // 冻结玩法：AI/伤害/波次停止；投射物继续飞行但不再判定命中/击杀
                self.update_projectiles(dt, false);
            }
        }
        self.stage_ai_us = t0.elapsed().as_micros() as u64;
        // 爆炸实体生命周期 + 震屏衰减（生成在 update_projectiles 内，AoE 已即时结算）
        self.step_explosions(dt);
        // 冲击波/爆炸 SIMD 实测（默认关；RV3D_EXPLOSION_SIM=1 时每帧推进压力场并输出加速比）
        if self.explosion_sim {
            self.step_explosion_sim();
        }
        // 状态日志（1 秒一条，冒烟断言 game: wave= 序列用）
        if self.time - self.last_status_log >= 1.0 {
            self.last_status_log = self.time;
            // 玩法分项计时累计（见 `stage_proj_us` 段注释）：`ai_us` 那一格是整段，不是 AI。
            self.acc_proj_us += self.stage_proj_us as u64;
            self.acc_ai_only_us += self.stage_ai_only_us as u64;
            self.acc_wave_us += self.stage_wave_us as u64;
            self.acc_obj_us += self.stage_obj_us as u64;
            // 寻路诊断（**独立一行**，只在 RV3D_AI_DIAG=1 时打）：
            // 未结案 #25 的验收要"数 find_path 返回 None 的比例"，而上面那行状态日志的字段顺序
            // 是被冒烟/survive harness 解析的，**不能往里塞字段** ⇒ 另起一行。
            if ai_diag() {
                let calls = crate::engine::ai::astar_calls_take();
                let fails = crate::engine::ai::astar_fails_take();
                let (f_start, f_goal, f_ex) = crate::engine::ai::astar_fail_reasons_take();
                let partial = crate::engine::ai::astar_partial_take();
                let unstuck = NOTE_NPC_UNSTUCK.swap(0, std::sync::atomic::Ordering::Relaxed);
                let (expanded, expanded_max, pushed) = crate::engine::ai::astar_work_take();
                let ord = std::sync::atomic::Ordering::Relaxed;
                let mv_step = NOTE_MOVE_STEP.swap(0, ord);
                let mv_undone = NOTE_MOVE_UNDONE.swap(0, ord);
                let sep_pushed = NOTE_SEP_PUSHED.swap(0, ord);
                let sep_big = NOTE_SEP_BIG.swap(0, ord);
                // 移动归因（#17 定位工具）：Chase 群上一秒的**真实速度** = Δ位移/Δt。
                // 判据：`state` 与路点进度都正常、速度却 ≈0 ⇒ 移动被抵消，再看上面四个计数
                // 是"障碍推回"还是"邻居分离力"。
                let dt_win = (self.time - self.ai_diag_prev_t).max(1e-3);
                let pp = self.player_pos();
                let mut chase = 0u32;
                let mut measured = 0u32;
                let mut stalled = 0u32;
                let mut sum_v = 0.0f32;
                // (离玩家距离, id, 速度, 目标, 路点, 路点总数, 速度设定, 战术)
                let mut far: Vec<(f32, u32, f32, [f32; 2], usize, usize, f32, Tactic)> = Vec::new();
                for npc in &self.npcs {
                    if npc.state_machine.state() != NpcState::Chase {
                        continue;
                    }
                    chase += 1;
                    let dx = npc.position[0] - pp.x;
                    let dz = npc.position[2] - pp.z;
                    let d_player = (dx * dx + dz * dz).sqrt();
                    let Some((_, px, pz)) = self
                        .ai_diag_prev
                        .iter()
                        .find(|(id, _, _)| *id == npc.id as u32)
                    else {
                        far.push((
                            d_player,
                            npc.id as u32,
                            -1.0,
                            npc.last_goal,
                            npc.path_index,
                            npc.path.len(),
                            npc.speed,
                            npc.tactic,
                        ));
                        continue;
                    };
                    let v = ((npc.position[0] - px).powi(2) + (npc.position[2] - pz).powi(2)).sqrt()
                        / dt_win;
                    measured += 1;
                    sum_v += v;
                    if v < 0.5 {
                        stalled += 1;
                    }
                    far.push((
                        d_player,
                        npc.id as u32,
                        v,
                        npc.last_goal,
                        npc.path_index,
                        npc.path.len(),
                        npc.speed,
                        npc.tactic,
                    ));
                }
                // 列**离玩家最远的 3 只**：波次清不掉就是它们（有路径、有速度、却永远不靠近）。
                far.sort_by(|a, b| b.0.total_cmp(&a.0));
                let mut farthest = String::new();
                for (d, id, v, g, idx, len, sp, tac) in far.iter().take(3) {
                    farthest.push_str(&format!(
                        " #{} d={:.1} v={:.2}/{:.1} tac={:?} goal=({:.1},{:.1}) wp={}/{}",
                        id, d, v, sp, tac, g[0], g[1], idx, len
                    ));
                }
                let avg = if measured > 0 {
                    format!("{:.2}", sum_v / measured as f32)
                } else {
                    "--".to_string()
                };
                // 🔴 2026-09-26 加：**战术分布**按秒打一行。
                // 为什么：AGENTS 未结案 #18 挂着"CoverSeek 占比偏低（压力模式 4%，另一次 0）"，
                // 但那个数字**没有一把留在仓库里的尺子** —— `aidiag: move` 只打"最远 3 只"的战术。
                // 想判断"是掩体不够，还是触发条件太窄"，先把整场的分布量出来（先量再改）。
                // `Tactic` 是 8 个取值，直接数一遍（NPC 数百，1 Hz，可忽略）。
                {
                    use crate::engine::ai::Tactic;
                    let mut t = [0u32; 8];
                    for n in self.npcs.iter() {
                        let i = match n.tactic {
                            Tactic::Advance => 0,
                            Tactic::Flank => 1,
                            Tactic::Ambush => 2,
                            Tactic::Suppress => 3,
                            Tactic::CoverAdvance => 4,
                            Tactic::Retreat => 5,
                            Tactic::Hold => 6,
                            Tactic::CoverSeek => 7,
                        };
                        t[i] += 1;
                    }
                    let total: u32 = t.iter().sum();
                    let pct = |v: u32| {
                        if total == 0 {
                            0.0
                        } else {
                            v as f32 * 100.0 / total as f32
                        }
                    };
                    log::info!(
                        "aidiag: tactic 1s Advance={}({:.0}%) Flank={}({:.0}%) Ambush={}({:.0}%) Suppress={}({:.0}%) CoverAdvance={}({:.0}%) Retreat={}({:.0}%) Hold={}({:.0}%) CoverSeek={}({:.0}%) 共{}",
                        t[0], pct(t[0]), t[1], pct(t[1]), t[2], pct(t[2]), t[3], pct(t[3]),
                        t[4], pct(t[4]), t[5], pct(t[5]), t[6], pct(t[6]), t[7], pct(t[7]), total
                    );
                }
                log::info!(
                    "aidiag: move 1s Chase={} 实测均速={} m/s 停滞(<0.5m/s)={}；想走={} 被障碍抵消={}；分离推={} 推>半步={}；最远{}",
                    chase,
                    avg,
                    stalled,
                    mv_step,
                    mv_undone,
                    sep_pushed,
                    sep_big,
                    farthest
                );
                self.ai_diag_prev.clear();
                self.ai_diag_prev.extend(
                    self.npcs
                        .iter()
                        .map(|n| (n.id as u32, n.position[0], n.position[2])),
                );
                self.ai_diag_prev_t = self.time;
                log::info!(
                    "aidiag: astar 1s 内 calls={} fails={} partial={}（起点阻挡={} 目标阻挡={} 连通域穷尽={}）；NPC 站在阻挡格里被挪回={}；展开={}（单次最大={}）入队={}",
                    calls,
                    fails,
                    partial,
                    f_start,
                    f_goal,
                    f_ex,
                    unstuck,
                    expanded,
                    expanded_max,
                    pushed
                );
                // 玩法分项（未结案 #25 的"AI 花在哪"）：`game:` 行的 `ai_us` 是**整段**
                // （投掷物 + AI + 波次 + 据点）⇒ 这里给每秒累计值，四段互不相交。
                log::info!(
                    "aidiag: stage 1s proj={}us ai={}us wave={}us obj={}us（合计={}us，占 ai_us 的一格）",
                    self.acc_proj_us,
                    self.acc_ai_only_us,
                    self.acc_wave_us,
                    self.acc_obj_us,
                    self.acc_proj_us + self.acc_ai_only_us + self.acc_wave_us + self.acc_obj_us
                );
            }
            // 累计值**无条件**清零（不依赖诊断开关，否则关掉 diag 时会一直累加）
            self.acc_proj_us = 0;
            self.acc_ai_only_us = 0;
            self.acc_wave_us = 0;
            self.acc_obj_us = 0;
            let enemy_hp = self.npcs.first().map(|n| n.max_hp).unwrap_or(0.0);
            // 玩家位置入状态行：survive harness 走位支持需要它算相对方位角
            let pp = self.player_pos();
            // `hits=` = 玩家弹丸**命中 NPC** 的累计次数（打墙/打友军不计，见结算循环）。
            // 🔴 2026-09-25 加：harness 想知道"打中率"此前只能拿 `kills/shots` 反推，
            // 而那里面混着"打了掩体"和"残局空点" ⇒ 无法判"改瞄法到底有没有用"。
            log::info!(
                "game: wave={} enemies={} enemy_hp={:.0} hp={:.0}/{:.0} score={} pos=({:.1},{:.1}) phys_us={} ai_us={} audio_us={} net_us={} hits={}",
                self.wave,
                self.npcs.len(),
                enemy_hp,
                self.hud.health,
                self.hud.max_health,
                self.score,
                pp.x,
                pp.z,
                self.stage_physics_us,
                self.stage_ai_us,
                self.stage_audio_us,
                self.stage_net_us,
                self.hits()
            );
        }
        // 机器可读的**活靶**位置（`RV3D_NPC_POS=1`）：默认每秒每只 NPC 一行，
        // `RV3D_NPC_POS_HZ` 可提到最高 30 Hz（harness 打移动靶的命中率取决于**样本年龄**：
        // 1 Hz 意味着它可能瞄一个 1 秒前的位置，而 NPC 是 4–5 m/s，见 `npc_pos_period`）。
        //
        // 🔴 2026-09-25 加：注入 harness 此前只能从 `npc: #N stand (x,y,z)` 取目标位置，
        // 而那行是**进入 Attack 那一刻**的快照 —— 移动靶/反复进出 Attack 的目标全程打空
        // （实测 12 发/杀、残局 8 分钟零命中）。这一行让 harness 打"当前位置"。
        // 与 `RV3D_AI_DIAG` 分开：harness 要的是位置，不需要 AI 归因那一堆统计。
        if npc_pos_log() && self.time - self.last_npcpos_log >= npc_pos_period(npc_pos_hz()) {
            self.last_npcpos_log = self.time;
            // 玩家位置同频发一行：harness 的角度是**以玩家位置为基准**算的，而它走路 6 m/s
            // ⇒ 1 Hz 的 `game:` 行会让"收敛好的准星"指向错的目标点
            // （弹道埋点：过期弹 117/118 差最近 NPC 有 2m 以上，见 PROGRESS §21.21）。
            let pp = self.player_pos();
            log::info!("playerpos: {:.2} {:.2}", pp.x, pp.z);
            for (i, n) in self.npcs.iter().enumerate() {
                // `vis=0/1`：玩家眼位能不能看到它（= 这一枪的射线有没有被障碍挡）。
                // 🔴 2026-09-25 加：埋点量出**33% 的子弹打在掩体上**（§21.18），
                // 而 harness 拿不到遮挡信息、只能乱选目标 ⇒ 把判据直接发给它
                // （`npc_occluded` 是既有真源，别再写第二套）。
                log::info!(
                    "npcpos: #{} {:.2} {:.2} {:.2} {:?} vis={}",
                    n.id,
                    n.position[0],
                    n.position[1],
                    n.position[2],
                    n.state_machine.state(),
                    if self.npc_occluded(i) { 0 } else { 1 }
                );
            }
        }
        // 音频：每帧按 dt 渲染样本（SilentSink 丢弃输出，混音/衰减链路真实运行）
        let t0 = std::time::Instant::now();
        let frames = ((self.audio_sample_rate as f32) * dt) as usize;
        self.audio
            .tick(&AudioListener::new(camera.position()), frames.min(8192));
        self.stage_audio_us = t0.elapsed().as_micros() as u64;
        let t0 = std::time::Instant::now();
        self.update_net(camera);
        self.step_net(camera);
        self.stage_net_us = t0.elapsed().as_micros() as u64;
    }
    /// 关卡系统每帧推进（仅 Playing 态调用；未启用时直接返回）：
    /// 1. 据点占领：玩家（Blue 阵营）站在据点内且无 Red NPC 在场 → 进度增长；
    ///    有敌对 NPC 在场 → 压制衰减；玩家撤离 → 缓慢消散。
    /// 2. 胜负判定：规则达成 → 切换 GameState::Victory(team) / Defeat（幂等，只触发一次）。
    /// 3. 限时统计同步给 ObjectiveState。
    pub(crate) fn update_objectives(&mut self, dt: f32, player: &glam::Vec3) {
        let Some(obj) = self.obj_state.as_mut() else { return };
        let player_team = crate::engine::ai::Team::Blue; // 玩家恒为 Blue 阵营
        for pt in obj.points.iter_mut() {
            let inside = pt.is_inside(player.x, player.z);
            let has_enemy = self
                .npcs
                .iter()
                .any(|n| n.team != player_team && pt.is_inside(n.position[0], n.position[2]));
            let players_inside: Vec<crate::engine::ai::Team> =
                if inside { vec![player_team] } else { Vec::new() };
            crate::engine::objective::update_point(pt, dt, &players_inside, has_enemy);
        }
        obj.elapsed += dt as f64;
        match obj.evaluate() {
            crate::engine::objective::WinState::Victory(team) => {
                obj.won_team = Some(team);
                self.game_state = GameState::Victory(team);
                // 🔴 **必须给玩家一个可见的胜利提示**（2026-10-20 第 14 批复核第 6 条）：
                // `view.rs` 把 `Victory` 映射到 `HudScreen::Game` 并在非 Playing 时提前返回，
                // 只有 `victory_banner` 能显示文字；不置它 ⇒ 画面冻结、无声无息，玩家以为卡死。
                self.hud.victory_banner = Some(if self.level_list.is_empty() {
                    "VICTORY — 关卡目标达成（按 R 重开）".to_string()
                } else {
                    "VICTORY — 关卡目标达成（按 N 下一关 / R 重开）".to_string()
                });
                log::info!("objective: 关卡胜利，获胜方 {:?}", team);
            }
            crate::engine::objective::WinState::Defeat => {
                obj.won_team = Some(player_team.opposite());
                self.game_state = GameState::Defeat;
                // 失败由 GAME OVER 结算屏负责；清掉可能残留的胜利横幅
                self.hud.victory_banner = None;
                log::info!("objective: 关卡失败（时间到/据点尽失）");
            }
            crate::engine::objective::WinState::None => {}
        }
    }
    /// 关卡系统击杀计数：普通波次击杀（damage_npc）调用，KillCount 规则用
    pub(crate) fn objective_register_kill(&mut self) {
        if let Some(obj) = self.obj_state.as_mut() {
            obj.kills = obj.kills.saturating_add(1);
        }
    }
    /// 是否启用 survive（防守波次）规则
    pub(crate) fn is_survive_rule(&self) -> bool {
        matches!(
            self.obj_state.as_ref().map(|o| o.rule),
            Some(crate::engine::objective::GameRule::Survive { .. })
        )
    }
    /// survive 总波数（默认 0 = 非 survive）
    pub(crate) fn survive_total_waves(&self) -> u32 {
        match self.obj_state.as_ref().map(|o| o.rule) {
            Some(crate::engine::objective::GameRule::Survive { waves }) => waves,
            _ => 0,
        }
    }
    /// survive 波间补给窗口：血量回复 50% + 当前武器弹匣补满 + 手榴弹补满
    pub(crate) fn supply_survive_break(&mut self) {
        self.hud.health = (self.hud.health + self.hud.max_health * 0.5).min(self.hud.max_health);
        self.weapons.active_firearm().reset();
        self.grenades = self.grenades_max;
        self.medkits = self.medkits_max;
        self.heal_timer = 0.0;
        log::info!(
            "survive: 波间补给（血量 {:.0}% + 弹药补满 + 手榴弹 {}）",
            self.hud.health / self.hud.max_health * 100.0,
            self.grenades
        );
    }
    /// 置位关卡胜负归属（幂等：已判定则不覆盖）
    pub(crate) fn set_won_team(&mut self, team: crate::engine::ai::Team) {
        if let Some(obj) = self.obj_state.as_mut() {
            if obj.won_team.is_none() {
                obj.won_team = Some(team);
            }
        }
    }
    /// 关卡系统据点数据（供 main.rs 渲染世界标记）：(id, x, z, 归属, 进度 0..=1)。
    /// 未启用关卡系统或无据点 → 空列表。
    ///
    /// 🔴 返回值里**必须带 `radius`**：占领底盘是**视觉**，它必须等于**玩法**的占领判定半径。
    /// 早先这里只给 `(id,x,z,owner,progress)`，渲染侧拿不到 radius，于是 `main.rs` 把底盘
    /// 写成了硬编码 `from_scale(10.0, …)` —— 而立方体模板是 ±1、`from_scale` 传的是
    /// **半尺寸**，结果底盘画成半径 10m，对 `street_fight`(5.0) / `bridgehead`(5.0/6.0)
    /// 是**真实占领圈的两倍**，对 `defense_line`(12.0) 又**反而小一圈**。
    /// 玩家据此判断"我进圈了没有"，是玩法级的误导，不只是好看问题。
    pub(crate) fn capture_points(
        &self,
    ) -> Vec<(String, f32, f32, f32, Option<crate::engine::ai::Team>, f32)> {
        self.obj_state
            .as_ref()
            .map(|o| {
                o.points
                    .iter()
                    .map(|p| (p.id.clone(), p.x, p.z, p.radius, p.owner, p.progress))
                    .collect()
            })
            .unwrap_or_default()
    }
    /// 关卡系统热重载（F5）：重新读取当前地图 TOML 并重建物理/AI 网格/据点
    /// **按当前 `map_mgr` 重建据点状态**（规则 + 占领点）。
    ///
    /// 🔴 存在理由（2026-10-15，外部复核指出第 9 条，已对着代码确认）：
    /// 原来"切地图"有三个入口，**只有两个重建了 `obj_state`**：
    /// * `init_map_system` ✅ 建；
    /// * `reload_current_map` ✅ 建（就是下面这段被抽出来的逻辑）；
    /// * **`advance_level`（按 N 进下一关）❌ 没建** —— 它只换了 `map_mgr` 就调
    ///   `start_run`，于是**第 2 关继续用第 1 关的胜负规则与据点位置**。
    ///
    /// 抽成一个函数之后三个入口调用同一份逻辑 —— 这正是"多入口必须同构"。
    fn rebuild_obj_state_from_map(&mut self) {
        let rule = {
            let d = self.map_mgr.as_ref().map(|m| &m.data().rule);
            match d.map(|r| r.kind.as_str()) {
                Some("kill") => crate::engine::objective::GameRule::KillCount {
                    target: d.map(|r| r.target).unwrap_or(0),
                },
                Some("time") => crate::engine::objective::GameRule::TimeLimit {
                    seconds: d.map(|r| r.seconds).unwrap_or(0.0),
                },
                Some("survive") => crate::engine::objective::GameRule::Survive {
                    waves: d.map(|r| r.waves.max(1)).unwrap_or(1),
                },
                _ => crate::engine::objective::GameRule::CapturePoints {
                    required: d.map(|r| r.required.max(1)).unwrap_or(1),
                },
            }
        };
        let mut obj = crate::engine::objective::ObjectiveState::new(rule);
        obj.points = self
            .map_mgr
            .as_ref()
            .map(|m| {
                m.data()
                    .objectives
                    .iter()
                    .filter(|o| o.kind.eq_ignore_ascii_case("capture"))
                    .map(|o| {
                        crate::engine::objective::CapturePoint::new(
                            o.id.clone(),
                            o.x,
                            o.z,
                            o.radius,
                            o.capture_time,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.obj_state = Some(obj);
    }

    pub(crate) fn reload_current_map(&mut self) -> Result<(), String> {
        let Some(path) = self.map_path.clone() else {
            return Ok(()); // 未启用关卡系统：无事可做
        };
        {
            let Some(mgr) = self.map_mgr.as_mut() else {
                return Ok(());
            };
            mgr.reload(&path)?;
        }
        // 重建物理/AI 网格（复用 apply_level 的障碍→刚体/网格逻辑）
        self.apply_level(self.level);
        // 重建据点（进度归零，规则沿用新地图的 rule）—— 与另外两个入口共用同一份逻辑
        self.rebuild_obj_state_from_map();
        log::info!("map: 热重载完成（{}）", path);
        Ok(())
    }
    /// 关卡系统下一关（胜利结算 N 键）：进入列表下一张地图；已到最后一关 → 返回 false（通关）
    ///
    /// 2026-09-08：删掉夹在这里的 `player_speed()`——它是一次误插入（把本注释和函数体
    /// 隔开了），且无人调用：持枪摆动取的是玩家脚底实际位移 / dt，见 `main.rs` 那条说明。
    pub(crate) fn advance_level(&mut self) -> bool {
        if self.level_list.is_empty() {
            return false; // 单关模式（RV3D_MAP）：无下一关
        }
        if self.level_idx + 1 >= self.level_list.len() {
            return false; // 最后一关通关
        }
        self.level_idx += 1;
        let path = self.level_list[self.level_idx].clone();
        match crate::engine::map::MapManager::load(&path) {
            Ok(mgr) => {
                let map_sun = mgr.sun();
                let map_rain = mgr.rain();
                self.map_mgr = Some(mgr);
                self.map_sun = map_sun;
                self.rain = map_rain || crate::syscfg::flag("RV3D_RAIN");
                self.map_path = Some(path);
                // 🔴 不再"先 apply_level 再 start_run"（2026-10-20 第 14 批复核第 1 条）：
                // `start_run()` 固定从第 1 关开始 ⇒ 关卡号被重置、地图白建两次。
                // 这里只需要重建据点状态，然后从"下一关"开始一局。
                // **必须重建据点状态**（2026-10-15，外部复核指出第 9 条）：
                // 另外两个切图入口（`init_map_system` / `reload_current_map`）都建了，
                // **只有这里漏了** ⇒ 进第 2 关后仍在用**第 1 关**的胜负规则与据点位置。
                self.rebuild_obj_state_from_map();
                self.start_run_at((self.level_idx + 1) as u32);
                log::info!(
                    "map: 进入下一关 {}（第 {} 关）",
                    self.map_mgr
                        .as_ref()
                        .map(|m| m.data().name.clone())
                        .unwrap_or_default(),
                    self.level_idx + 1
                );
                true
            }
            Err(e) => {
                log::warn!("map: 下一关加载失败 {}: {}", path, e);
                false
            }
        }
    }
}
