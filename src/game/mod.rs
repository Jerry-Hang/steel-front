//! 玩法层（E4 分层收尾，2026-12-29 起自 `engine::` 迁出）。
//!
//! 依赖方向：`core ← engine ← {editor, game} ← app`。本模块可以依赖 engine，
//! **engine 核心不许反过来依赖 `crate::game`**（判据 `engine_core_does_not_reference_game_layer`）。
//!
//! 迁出顺序（每批一个模块；尚未迁出的仍留在 `src/engine/`，扫描判据把它们列为「允许」）：
//! - ✅ `objective`（第 39 批）：据点 / 胜负规则；
//! - ✅ `city`（第 42 批）：程序化城市布局 / 建筑 / 道具摆放（街道常量与 `ground_zone` 在 `engine::world`）；
//! - ✅ `ai` + `ai_command`（第 43 批）：寻路 / 状态机 / 战术 / 连排班指挥（`NpcState` 在 `engine::world`）；
//! - ✅ `weapons` + `weapon_data`（第 44 批）：武器状态机 / 投射物 / 手榴弹 / 枪械规格表；
//! - ✅ `map`（第 45 批）：手写 TOML 关卡解析 / `MapManager` 加载（`assets/maps/*.toml`）；
//! - ✅ `game`（第 46 批）：运行时中枢（`crate::game::game`，原 `engine/game.rs` + `engine/game/**`）。
//!
//! E4 迁出完毕：engine 目录不再有任何玩法模块；守门 `engine_core_does_not_reference_game_layer`
//! 已改为**全 engine 生产代码硬零**（不再有排除表）。
//!
//! ⚠️ 迁出前先解掉 engine 核心对它们的引用（当前已知：`procedural` → `city` 的街道常量 /
//! 地面分区，`anim` / `plugin` → `ai::NpcState`）—— 那些共享类型要先提到 engine 的中性模块
//! （例如 `engine::world`），否则迁完就变成 engine → game 的反向依赖。

pub mod ai;
pub mod ai_command;
pub mod city;
pub mod game;
pub mod map;
pub mod objective;
pub mod weapon_data;
pub mod weapons;

#[cfg(test)]
mod layering_tests {
    /// E4 分层守门：engine 的**生产代码**不许引用 `crate::game::`（E4 迁出完毕后**无排除表**，硬零）。
    ///
    /// 单测模块允许依赖玩法层（例如 plugin 的 AIPC 测试构造 Game 夹具），故只扫生产代码。
    ///
    /// 反向验证：把 `src/engine/scene.rs` 里 `use glam::{Mat4, Quat, Vec3};` 改成
    /// `use crate::game::objective;` ⇒ 本判据红。
    #[test]
    fn engine_core_does_not_reference_game_layer() {
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, root, out);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        if let Ok(rel) = p.strip_prefix(root) {
                            out.push(rel.to_string_lossy().replace('\\', "/"));
                        }
                    }
                }
            }
        }
        let root = std::path::Path::new("src/engine");
        let mut files = Vec::new();
        walk(root, root, &mut files);
        files.sort();
        let mut scanned = 0usize;
        let mut hits = Vec::new();
        for rel in &files {
            let Ok(text) = std::fs::read_to_string(root.join(rel)) else {
                continue;
            };
            // 行尾归一（Windows 检出是 CRLF）：下面的 `#[cfg(test)]\nmod ` 分隔符含 `\n`，
            // 不归一会在 Windows 上切不开 ⇒ 把测试段的 `crate::game::` 误判成生产依赖
            // （2026-12-29 同步 Linux 回归）。按行归一不改变行数，行号仍然准确。
            let text = text.replace("\r\n", "\n");
            // 单测模块可以依赖玩法层（例如 plugin 的 AIPC 测试构造 Game 夹具），只扫生产代码：
            // 截到第一个 `#[cfg(test)]\nmod ` 之前（字段级的 `#[cfg(test)]` 不受影响）。
            let prod = text.split("#[cfg(test)]\nmod ").next().unwrap_or(&text);
            scanned += 1;
            for (i, line) in prod.lines().enumerate() {
                if line.contains("crate::game::") {
                    hits.push(format!("engine/{rel}:{}", i + 1));
                }
            }
        }
        // 前置自检：扫描面必须非空（别让空目录/路径写错变成恒真）
        assert!(scanned > 10, "扫描面只有 {scanned} 个 engine 核心文件，路径写错了？");
        assert!(
            hits.is_empty(),
            "engine 核心引用了玩法层 crate::game::：{hits:?} —— 新代码请走 engine::scene / engine::world，\
             或在 engine 侧定义中性类型（方向只能是 game → engine）"
        );

        // 迁移事实：玩法模块都已不在 engine 声明
        let em = include_str!("../engine/mod.rs");
        for decl in [
            "pub mod objective;",
            "pub mod city;",
            "pub mod ai;",
            "pub mod ai_command;",
            "pub mod weapons;",
            "pub mod weapon_data;",
            "pub mod map;",
            "pub mod game;",
        ] {
            assert!(
                !em.contains(decl),
                "{decl} 又回到 engine 模块树了（应只在 src/game/mod.rs 声明）"
            );
        }
    }

    /// 第 40 批（E4）：`NpcState` 唯一声明在 `engine::world`，`ai` 只是再导出；engine 核心的
    /// `anim.rs` / `plugin.rs` 生产部分不许再引用 `crate::game::ai`（它们是引擎/工具层，不是玩法层）。
    ///
    /// 反向验证：把 `src/engine/anim.rs` 里 `log_npc_clip_fallback_once` 的参数类型从
    /// `crate::engine::world::NpcState` 改回 `crate::game::ai::NpcState` ⇒ 本判据红。
    #[test]
    fn npc_state_lives_in_world_and_engine_core_imports_it_from_there() {
        let world = include_str!("../engine/world.rs");
        assert!(
            world.contains("pub enum NpcState"),
            "engine/world.rs 里没有 NpcState 声明"
        );
        let ai = include_str!("ai.rs");
        assert!(
            ai.contains("pub use crate::engine::world::NpcState;"),
            "game/ai.rs 没有从 world 再导出 NpcState（旧路径靠它保持可用）"
        );
        for (name, path) in [
            ("anim.rs", "src/engine/anim.rs"),
            ("plugin.rs", "src/engine/plugin.rs"),
        ] {
            let Ok(src) = std::fs::read_to_string(path) else {
                panic!("读不到 {path}");
            };
            // 行尾归一（Windows 检出是 CRLF），否则 `#[cfg(test)]\nmod ` 切不开、测试段被当生产段
            let src = src.replace("\r\n", "\n");
            let prod = src.split("#[cfg(test)]\nmod ").next().unwrap_or(&src);
            assert!(
                !prod.contains("crate::game::ai"),
                "{name} 生产部分仍引用 crate::game::ai —— engine 核心不许依赖玩法 ai"
            );
            // 前置自检：生产段必须覆盖到业务代码，别被早先的 cfg(test) 截断成恒真
            assert!(
                prod.len() > 2000,
                "{name} 生产段只有 {} 字节，扫描面被截断了？",
                prod.len()
            );
        }
    }

    /// 第 41 批（E4）：街道网格常量（`STREET_EVERY` / `ROAD_HALF` / `SIDEWALK`）与 `ground_zone`
    /// 的唯一声明在 `engine::world`；`procedural.rs` 生产段不许再引用 `crate::engine::city`
    /// （engine 核心不许依赖玩法 city）。city 侧保留 `pub use` 旧路径以兼容，但新代码直连 world。
    ///
    /// 反向验证：把 `src/engine/procedural.rs` 里
    /// `let fx = (x / crate::engine::world::STREET_EVERY).round();` 这一处的世界路径改回
    /// `crate::game::city::STREET_EVERY`（city 仍有再导出，能编译）⇒ 本判据红。
    #[test]
    fn procedural_reads_city_layout_from_world_not_city() {
        let w = include_str!("../engine/world.rs");
        for needle in [
            "pub const STREET_EVERY: f32 = 55.0;",
            "pub fn ground_zone(x: f32, z: f32) -> u8",
            "pub(crate) fn block_role(i: usize, j: usize) -> char",
        ] {
            assert!(w.contains(needle), "engine/world.rs 缺少 `{needle}`");
        }
        let Ok(src) = std::fs::read_to_string("src/engine/procedural.rs") else {
            panic!("读不到 src/engine/procedural.rs");
        };
        // 行尾归一（Windows 检出是 CRLF），否则 `#[cfg(test)]\nmod ` 切不开、测试段被当生产段
        let src = src.replace("\r\n", "\n");
        let prod = src.split("#[cfg(test)]\nmod ").next().unwrap_or(&src);
        assert!(
            prod.len() > 4000,
            "procedural.rs 生产段只有 {} 字节，扫描面被截断？",
            prod.len()
        );
        assert!(
            !prod.contains("crate::engine::city"),
            "procedural.rs 生产段仍引用 crate::engine::city —— 街道常量 / ground_zone 要从 engine::world 取"
        );
        let city = include_str!("city.rs");
        assert!(
            city.contains("pub use crate::engine::world::{ROAD_HALF, SIDEWALK, STREET_EVERY};"),
            "city.rs 没有从 world 取街道常量（旧路径再导出也丢了）"
        );
    }

    /// 第 42 批（E4）：`city` 已迁到 `crate::game::city`（不在 engine 模块树里）；关卡加载
    /// `session.rs` 走新路径；生成结果仍受 `MAX_MARKER_SLOTS` 预算约束、中心仍是广场铺装。
    ///
    /// 反向验证：把 `src/engine/game/session.rs` 里
    /// `self.map = crate::game::city::generate_city();` 改成等价的
    /// `generate_city_with_set(crate::engine::props::PropSet::default())`（能编译）⇒ 本判据红。
    #[test]
    fn city_lives_in_game_layer_and_session_loads_it_by_new_path() {
        assert!(
            std::path::Path::new("src/game/city.rs").is_file(),
            "src/game/city.rs 不存在"
        );
        assert!(
            !std::path::Path::new("src/engine/city.rs").exists(),
            "src/engine/city.rs 还在 —— city 应只在新位置"
        );
        let em = include_str!("../engine/mod.rs");
        assert!(!em.contains("pub mod city;"), "engine 模块树又声明了 city");
        let gm = std::fs::read_to_string("src/game/mod.rs").expect("读不到 src/game/mod.rs");
        assert!(gm.contains("pub mod city;"), "game/mod.rs 没有声明 city");
        let sess = include_str!("game/session.rs");
        assert!(
            sess.contains("self.map = crate::game::city::generate_city();"),
            "session.rs 加载关卡时没有走 crate::game::city::generate_city()"
        );
        // 行为：生成一局城市，障碍非空、总量在 marker 预算内、中心是广场铺装（world 常量同源）
        let map = crate::game::city::generate_city();
        assert!(
            map.obstacles.len() > 300,
            "城市障碍只有 {} 件，城市又是空心的？",
            map.obstacles.len()
        );
        assert!(
            map.obstacles.len() + map.decor.len()
                <= crate::engine::renderer::MAX_MARKER_SLOTS as usize,
            "城市几何总量超过 MAX_MARKER_SLOTS={}",
            crate::engine::renderer::MAX_MARKER_SLOTS
        );
        // 广场街区中心 = (bc(2), bc(2)) = (-27.5, -27.5)（(0,0) 本身在街心，zone=2 沥青）
        assert_eq!(
            crate::engine::world::ground_zone(-27.5, -27.5),
            4,
            "广场街区中心应是铺装（ground_zone 与布局同源）"
        );
    }

    /// 第 43 批（E4）：`ai` + `ai_command` 已迁到 `crate::game`（engine 模块树不再声明）；
    /// 新路径下的 `Team::opposite` / `NpcState::from_name` / 状态机初始态照常工作。
    ///
    /// 反向验证：把 `src/game/ai.rs` 里 `Team::Red => Team::Blue,` 改成 `Team::Red => Team::Red,`
    /// ⇒ 本判据红。
    #[test]
    fn ai_lives_in_game_layer_and_team_state_work_from_new_path() {
        use crate::game::ai::{NpcState, NpcStateMachine, Team};
        assert!(
            std::path::Path::new("src/game/ai.rs").is_file(),
            "src/game/ai.rs 不存在"
        );
        assert!(
            std::path::Path::new("src/game/ai_command.rs").is_file(),
            "src/game/ai_command.rs 不存在"
        );
        for old in ["src/engine/ai.rs", "src/engine/ai_command.rs"] {
            assert!(
                !std::path::Path::new(old).exists(),
                "{old} 还在 —— ai / ai_command 应只在 src/game 下"
            );
        }
        let em = include_str!("../engine/mod.rs");
        assert!(!em.contains("pub mod ai;"), "engine 模块树又声明了 ai");
        assert!(
            !em.contains("pub mod ai_command;"),
            "engine 模块树又声明了 ai_command"
        );
        let gm = std::fs::read_to_string("src/game/mod.rs").expect("读不到 src/game/mod.rs");
        assert!(
            gm.contains("pub mod ai;") && gm.contains("pub mod ai_command;"),
            "game/mod.rs 缺 ai / ai_command 的模块声明"
        );
        assert_eq!(Team::Red.opposite(), Team::Blue);
        assert_eq!(Team::Blue.opposite(), Team::Red);
        assert_eq!(NpcState::from_name("patrol"), Some(NpcState::Patrol));
        assert!(NpcState::from_name("nope").is_none());
        assert_eq!(NpcStateMachine::new().state(), NpcState::Idle);
    }

    /// 第 44 批（E4）：`weapons` + `weapon_data` 已迁到 `crate::game`（engine 模块树不再声明）；
    /// 新路径下的手榴弹引信常量与枪械规格表查询照常工作。
    ///
    /// 反向验证：把 `src/game/weapons.rs` 里 `pub const GRENADE_FUSE_MIN: f32 = 1.5;` 改成
    /// `= 1.4;` ⇒ 本判据红。
    #[test]
    fn weapons_and_weapon_data_live_in_game_and_fields_work_from_new_path() {
        use crate::game::weapon_data::spec_by_number;
        use crate::game::weapons::{GRENADE_FUSE_MAX, GRENADE_FUSE_MIN};
        assert!(
            std::path::Path::new("src/game/weapons.rs").is_file(),
            "src/game/weapons.rs 不存在"
        );
        assert!(
            std::path::Path::new("src/game/weapon_data.rs").is_file(),
            "src/game/weapon_data.rs 不存在"
        );
        for old in ["src/engine/weapons.rs", "src/engine/weapon_data.rs"] {
            assert!(
                !std::path::Path::new(old).exists(),
                "{old} 还在 —— weapons / weapon_data 应只在 src/game 下"
            );
        }
        let em = include_str!("../engine/mod.rs");
        assert!(!em.contains("pub mod weapons;"), "engine 模块树又声明了 weapons");
        assert!(
            !em.contains("pub mod weapon_data;"),
            "engine 模块树又声明了 weapon_data"
        );
        let gm = std::fs::read_to_string("src/game/mod.rs").expect("读不到 src/game/mod.rs");
        assert!(
            gm.contains("pub mod weapons;") && gm.contains("pub mod weapon_data;"),
            "game/mod.rs 缺 weapons / weapon_data 的模块声明"
        );
        assert_eq!(GRENADE_FUSE_MIN, 1.5);
        assert_eq!(GRENADE_FUSE_MAX, 2.5);
        assert!(GRENADE_FUSE_MIN < GRENADE_FUSE_MAX);
        assert!(spec_by_number(1).is_some(), "1 号武器规格应存在");
        assert!(spec_by_number(0).is_none(), "0 号应回绕到越界 → None");
    }

    /// 第 45 批（E4）：`map` 已迁到 `crate::game::map`（engine 模块树不再声明）；
    /// 新路径下 TOML 关卡加载与关卡列表解析照常工作。
    ///
    /// 反向验证：把 `src/game/map.rs` 里 `MapManager::sun` 的 `self.current.sun` 改成 `None`
    /// ⇒ 时段断言红。
    #[test]
    fn map_lives_in_game_layer_and_parses_toml_from_new_path() {
        use crate::game::map::{load_map_list, MapManager};
        assert!(
            std::path::Path::new("src/game/map.rs").is_file(),
            "src/game/map.rs 不存在"
        );
        assert!(
            !std::path::Path::new("src/engine/map.rs").exists(),
            "src/engine/map.rs 还在 —— map 应只在 src/game 下"
        );
        let em = include_str!("../engine/mod.rs");
        assert!(!em.contains("pub mod map;"), "engine 模块树又声明了 map");
        let gm = std::fs::read_to_string("src/game/mod.rs").expect("读不到 src/game/mod.rs");
        assert!(gm.contains("pub mod map;"), "game/mod.rs 没有声明 map");
        let mgr = MapManager::load("assets/maps/defense_line.toml")
            .expect("defense_line.toml 应能加载");
        assert_eq!(mgr.sun(), Some((14.0, 200.0)), "defense_line 的时段键没读到");
        let list = load_map_list("assets/maps/index.toml").expect("index.toml 应能读取");
        assert!(list.len() >= 1, "关卡列表不应为空");
        assert!(
            list.iter().any(|p| p.ends_with("street_fight.toml")),
            "关卡列表里没有 street_fight.toml：{list:?}"
        );
    }

    /// 第 46 批（E4 收尾）：`game` 运行时已迁到 `crate::game::game`（engine 不再声明任何玩法模块）；
    /// 新路径下的 `world_to_grid` / `grid_to_world` 网格换算照常工作。
    ///
    /// 反向验证：把 `src/game/game/map_util.rs` 里 grid_to_world 的
    /// `let x = (g.x as f32 + 0.5) * GRID_CELL - GRID_HALF;` 改成 `let x = 0.0;` ⇒ 换算断言红。
    #[test]
    fn game_runtime_lives_in_game_layer_and_grid_roundtrip_works() {
        use crate::game::game::{grid_to_world, world_to_grid, GameState};
        assert!(
            std::path::Path::new("src/game/game.rs").is_file(),
            "src/game/game.rs 不存在"
        );
        assert!(
            std::path::Path::new("src/game/game/session.rs").is_file(),
            "src/game/game/session.rs 不存在"
        );
        assert!(
            !std::path::Path::new("src/engine/game.rs").exists(),
            "src/engine/game.rs 还在"
        );
        assert!(
            !std::path::Path::new("src/engine/game").exists(),
            "src/engine/game/ 目录还在"
        );
        let em = include_str!("../engine/mod.rs");
        assert!(!em.contains("pub mod game;"), "engine 模块树又声明了 game");
        let gm = std::fs::read_to_string("src/game/mod.rs").expect("读不到 src/game/mod.rs");
        assert!(gm.contains("pub mod game;"), "game/mod.rs 没有声明 game 子模块");
        let g = world_to_grid(0.0, 0.0);
        assert_eq!((g.x, g.y), (64, 64), "原点应落网格 (64,64)");
        let far = world_to_grid(-1000.0, 1000.0);
        assert_eq!((far.x, far.y), (0, 127), "越界坐标应夹到网格边缘");
        let (x, z) = grid_to_world(g);
        assert!(
            (x - 2.0).abs() < 1e-3 && (z - 2.0).abs() < 1e-3,
            "格 (64,64) 中心应为 (2,2)，实际 ({x},{z})"
        );
        let _ = GameState::Playing;
    }
}
