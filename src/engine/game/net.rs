// 由 src/engine/game.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `game` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

/// 🔴 **远端玩家 `NetPlayer::pos[1]` 的语义 = 脚底地面高**（与 `Npc::position[1]`
/// 以及客户端渲染的 `NpcVisual::pos` 一致）。
///
/// 存在理由（2026-10-15，外部复核指出第 8 条，已对着代码确认）：
/// 同一个字段原来有**三种互相矛盾的用法**：
/// ```text
/// 164:  p.pos[1] = terrain_height_at(..) + 1.6      // 当成【眼高】
/// 332:  eye = [.., p.pos[1] + 1.2, ..]              // 眼高又 +1.2（而 pos[1] 刚被清成 0
///                                                  //   ⇒ 开火原点恒为 y=1.2，丘陵上在地里）
/// 414:  dy = ph - (q.pos[1] - 1.6)                   // 命中判定当【眼高】再减 1.6 得脚底
/// 广播: pos: p.pos                                  // 客户端当【脚底】用（同普通 NPC）
///                                                   //   ⇒ 远端玩家悬浮 1.6m
/// ```
/// ⇒ 现在统一成**脚底**这一个约定，眼高由 [`NET_EYE_HEIGHT`] 显式相加。
const NET_EYE_HEIGHT: f32 = 1.6;
/// 远端玩家/预测回滚的地面步速（米/秒）。**服务端与客户端必须是同一个数** ——
/// 不一致的话重放出来的位置永远差一点（表现为"校正收不干净"）。
const PLAYER_GROUND_SPEED: f32 = 4.6;
/// 玩家水平碰撞半径（米）：与服务端 `resolve_circle_static` 的调用点一致。
const NET_PLAYER_RADIUS: f32 = 0.45;
/// 可直接迈上去的台阶高度（米）：与 `game::PLAYER_STEP_UP` **必须相等**，
/// 否则重放算出的站立面会与本地物理差一档（矮墙能上不能上的差别）。
/// 判据 `replay_step_up_matches_the_player`。
const PLAYER_STEP_UP: f32 = 0.45;

/// **远端玩家输入 → 水平位移方向**（纯函数：实现与判据**共用同一个函数**）。
///
/// 为什么要把方向解算单独抽出来：判据如果自己复刻一遍这段算式，
/// 那它测的就是**复刻**而不是**实现** —— 改实现判据照样绿（本判据第一版就栽在这）。
/// 抽出来之后，"实现改了"与"判据红了"是同一件事。
///
/// 约定（与 `Camera` 一致，**唯一真源**）：
/// * `Camera::direction()` = `(cos p·sin yaw, sin p, cos p·cos yaw)`
/// * `Camera::forward()` = **`-direction()`** ⇒ 水平前向 = `(-sin yaw, -cos yaw)`
/// * `right = forward × Y` = `(cos yaw, -sin yaw)`，`left = -right`
/// S1 修复（2026-10-24）：输入积分步长的下限/上限（秒）。
pub(crate) const MIN_INPUT_DT: f32 = 0.001;
pub(crate) const MAX_INPUT_DT: f32 = 0.05;

/// 真实到达间隔（秒），夹在 [MIN_INPUT_DT, MAX_INPUT_DT]。
pub(crate) fn input_dt_clamped(last: f32, now: f32) -> f32 {
    (now - last).clamp(MIN_INPUT_DT, MAX_INPUT_DT)
}

/// 每客户端每帧只保留 seq 更新的一条 Input（乱序/重放丢弃）。
pub(crate) fn collapse_input(
    map: &mut std::collections::HashMap<std::net::SocketAddr, (u32, NetInput)>,
    from: std::net::SocketAddr,
    seq: u32,
    input: NetInput,
) {
    let newer = map
        .get(&from)
        .map_or(true, |(prev, _)| crate::net::seq_is_newer(seq, *prev));
    if newer {
        map.insert(from, (seq, input));
    }
}

/// 远端玩家/预测回滚共用的**纯步进**（2026-11-19）：给定位置与一帧输入，算出新位置。
///
/// 🔴 抽出来的理由：客户端要做**回滚重放**（收到 `InputAck` 后把未确认的输入
/// 在权威位置上重跑一遍），客户端必须与服务端**用同一段算式** —— 两处各写一份，
/// 重放出来的位置就永远差一点，表现为"校正永远收不干净"。
///
/// 约定（都沿用既有代码，别在这里改）：
/// - 前向 = `(-sin yaw, -cos yaw)`（`Camera::forward()` 那一套，见 `net_input_delta`）；
/// - `y` **不在这里改**（脚底高由调用方每 tick 写 `terrain_height_at`）；
/// - 障碍按半径 [`NET_PLAYER_RADIUS`](0.45m) 推开。
pub(crate) fn step_player_position(
    pos: [f32; 3],
    input: &NetInput,
    dt: f32,
    bodies: &[physics::Body],
) -> [f32; 3] {
    let (ux, uz) = net_input_delta(
        input.yaw,
        input.forward,
        input.backward,
        input.left,
        input.right,
    );
    let speed = PLAYER_GROUND_SPEED * dt.max(0.0);
    let nx = pos[0] + ux * speed;
    let nz = pos[2] + uz * speed;
    let (rx, rz) = resolve_circle_static(bodies, nx, pos[1], nz, NET_PLAYER_RADIUS, NET_EYE_HEIGHT);
    [rx, pos[1], rz]
}

/// 站立面的**垂直收口**：`max(地形高度, 障碍顶面支撑)`（2026-11-20）。
///
/// 与 `game::player::step_player` 里那条公式**同源**（都取 `terrain_height_at` 与
/// `physics::support_height_among` 的较大者）—— 支撑面判定已经抽成公共自由函数，
/// 这里不再自己写第二份循环。
///
/// 为什么重放需要它：`step_player_position` 只做**水平**步进（历史原因：服务端只关心
/// xz）。而重放要有意义，算出来的位置就必须是"人真正站的地方"—— 站在集装箱顶和站在
/// 地面上，水平位移相同但 y 差 2.6 m。补上这一步，`replay_pending` 的产物才是完整位置。
///
/// ⚠️ 目前**只影响重放的参照**，不会写回本地玩家位置（本地仍走 `player_body` 物理，
/// 见 `replay_pending` 的注释）。可玩区地形恒为 y=0（判据
/// `play_area_terrain_is_flat_so_replay_needs_no_slope_term`），所以这一项在平地上
/// 只会因为**站在障碍上**才与 0 不同。
pub(crate) fn standing_y(pos: [f32; 3], bodies: &[physics::Body], step_up: f32) -> f32 {
    let terrain = crate::engine::renderer::terrain_height_at(pos[0], pos[2]);
    let support = physics::support_height_among(
        bodies,
        physics::Vec3::new(pos[0], pos[1], pos[2]),
        NET_PLAYER_RADIUS,
        step_up,
    );
    terrain.max(support)
}

/// **回滚重放**（2026-11-19）：从权威位置出发，把"服务端还没确认的输入"依次重跑。
///
/// 这是输入预测的收尾一步 —— 没有它，客户端只能在收到权威状态时**直接接受**
/// （位置被拉回），或者**忽略**权威状态（漂移越积越大）。有了它，客户端可以说：
/// "好，你（服务端）在第 k 个输入时我在 P_k；那我从 P_k 把 k+1..N 重跑一遍，
/// 就得到了**我此刻应该在哪**" —— 既接受权威、又不丢本地已做的移动。
///
/// `dt` 必须**逐输入**给（服务端用的是 `input_dt_clamped` 得到的真实间隔），
/// 传成整帧 dt 会让重放位置偏掉 —— 判据 `replay_matches_server_application` 钉住这一点。
/// 🔴 **接线方式**（2026-11-19 晚）：不把重放结果**写回**本地位置 ——
/// 本地移动走 `player_body` 那套物理（跳跃/坡度/台阶），与服务端的水平步进模型不同，
/// 直接写回只会引入新偏差。而是把重放结果当作**"我此刻本该在哪"的参照**，
/// 用它算出真正的误差，再交给 [`reconcile_plan`] 决定怎么修。
/// ⇒ 既用上了重放的全部精度，又不改变本地手感模型。
pub(crate) fn replay_pending(
    acked: [f32; 3],
    pending: &[(NetInput, f32)],
    bodies: &[physics::Body],
) -> [f32; 3] {
    let mut pos = acked;
    for (input, dt) in pending {
        pos = step_player_position(pos, input, *dt, bodies);
        // 每步都收口一次站立面：先水平走、再落到"脚下最高的可站面"上。
        // 顺序不能反 —— 否则会拿**旧位置**的支撑面去判新位置该站多高。
        pos[1] = standing_y(pos, bodies, PLAYER_STEP_UP);
    }
    pos
}

fn net_input_delta(yaw: f32, forward: bool, backward: bool, left: bool, right: bool) -> (f32, f32) {
    let (sy, cy) = (yaw.sin(), yaw.cos());
    let mut dx = 0.0f32;
    let mut dz = 0.0f32;
    if forward {
        dx -= sy;
        dz -= cy;
    }
    if backward {
        dx += sy;
        dz += cy;
    }
    if left {
        dx -= cy;
        dz += sy;
    }
    if right {
        dx += cy;
        dz -= sy;
    }
    (dx, dz)
}

impl Game {
    /// 初始化网络环回演示：绑定环回 Server + 连入 Client，发起 Join
    pub(crate) fn init_network_demo() -> Result<NetworkDemo, String> {
        let server = Server::bind("127.0.0.1:0").map_err(|e| format!("bind 失败: {}", e))?;
        let addr = server.local_addr().map_err(|e| format!("local_addr 失败: {}", e))?;
        let client = Client::connect(addr).map_err(|e| format!("connect 失败: {}", e))?;
        client
            .send(&NetworkMessage::Join {
                player_id: 0,
                name: "local".into(),
                version: crate::net::SESSION_VERSION,
            })
            .map_err(|e| format!("发送 Join 失败: {}", e))?;
        Ok(NetworkDemo {
            server,
            client,
            seq: 0,
            last_log: 0.0,
        })
    }
    /// 服务器模式（RV3D_NET=server）：绑定好的 Server 交给 Game 托管，开始权威模拟 + 快照广播
    pub(crate) fn set_net_server(&mut self, server: Server) {
        log::info!("net: server mode active");
        self.net_server = Some(server);
    }
    /// 客户端模式（RV3D_NET=client）：连上的 Client 交给 Game 托管，开始输入上报 + 快照缓冲
    pub(crate) fn set_net_client(&mut self, client: Client) {
        log::info!("net: client mode active");
        self.net_client = Some(client);
    }
    /// main.rs 转发本帧开火意图（客户端模式随 Input 上报服务端）
    pub(crate) fn set_net_fire(&mut self, fire: bool) {
        self.net_fire_pending = fire;
    }
    /// 服务器模式最近一次客户端输入视角（main.rs 应用到相机，快照权威视角）
    // S9：net_look getter 已删（无写入点）。
    /// 网络对战模式步进（RV3D_NET=server|client；默认关闭，不破坏单机模式）。
    /// 与旧环回演示（update_net）互斥：演示用 RV3D_NET=1|demo，对战用 server|client。
    pub(crate) fn step_net(&mut self, camera: &Camera) {
        self.step_net_server(camera);
        self.step_net_client(camera);
        // 1 秒一条状态日志（联调/冒烟断言依据）
        if self.time - self.last_net_log >= 1.0 {
            self.last_net_log = self.time;
            match (&self.net_server, &self.net_client) {
                (Some(server), _) => {
                    log::info!(
                        "net: server clients={} seq={} npcs={}",
                        server.client_count(),
                        self.net_snap_seq,
                        self.npcs.len()
                    );
                }
                (None, Some(client)) => {
                    log::info!(
                        "net: client id={:?} seq={} entities={} own={:?} connected={} obj={} rule={}",
                        client.player_id(),
                        client.snapshot_seq(),
                        client.entities().len(),
                        client.own_state(),
                        client.is_connected(),
                        client.objective_state().len(),
                        client.objective_rule()
                    );
                }
                _ => {}
            }
        }
    }
    /// 服务器模式：收客户端输入应用（远端玩家）+ 超时清理 + 每 tick 广播快照
    pub(crate) fn step_net_server(&mut self, camera: &Camera) {
        // 🔴 S1（2026-10-24）：每客户端每帧只保留"最新且 seq 更新"的一条 Input。
        // 旧写法把所有包塞进 Vec 再逐条 apply ⇒ 包速率直接变成速度/射速乘数。
        let mut inputs: std::collections::HashMap<std::net::SocketAddr, (u32, NetInput)> =
            std::collections::HashMap::new();
        let mut joined: Vec<u32> = Vec::new();
        let mut left: Vec<u32> = Vec::new();
        {
            let Some(server) = self.net_server.as_mut() else {
                return;
            };
            // 复核 S5：单帧收包上限（旧版一帧处理完所有排队包 ⇒ 一个客户端就能打满帧时间）。
            const MAX_PACKETS_PER_FRAME: usize = 256;
            let mut packet_budget = MAX_PACKETS_PER_FRAME;
            while packet_budget > 0 {
                packet_budget -= 1;
                let Ok(Some((msg, from))) = server.recv() else {
                    break;
                };
                // 增量快照的确认（2026-11-18）：先摘出来，避免和下面的所有权转移打架。
                if let NetworkMessage::SnapAck { seq } = msg {
                    self.net_bcast.note_ack(from, seq);
                    continue;
                }
                // 会话恢复（2026-11-18）：认得 token ⇒ 回 Welcome 并拿回**原 id**；
                // 不认得 ⇒ 内部回 Challenge，走正常握手。两种情况都不算"新加入"。
                if let NetworkMessage::Resume { token } = msg {
                    match server.handle_resume(from, token) {
                        Ok(NetworkMessage::Welcome { player_id, .. }) => joined.push(player_id),
                        Ok(_) => {}
                        Err(e) => log::warn!("net: 会话恢复失败（{e}）"),
                    }
                    continue;
                }
                match msg {
                    NetworkMessage::Join { name, version, .. } => {
                        let _ = server.handle_join(from, name, version);
                        if let Some(id) = server.player_id_of(from) {
                            joined.push(id);
                        }
                    }
                    NetworkMessage::JoinProof { nonce } => {
                        let _ = server.handle_join_proof(from, nonce, crate::net::SESSION_VERSION);
                        if let Some(id) = server.player_id_of(from) {
                            joined.push(id);
                        }
                    }
                    NetworkMessage::Input { seq, input, .. } => {
                        collapse_input(&mut inputs, from, seq, input)
                    }
                    // 🔴 2026-09-26：显式离场通知（客户端正常退出会发 Leave）。以前这条落在
                    // `_ => {}`：既不注销注册表、也不清 `net_players` ⇒ 快照里继续带着他。
                    NetworkMessage::Leave { .. } => {
                        if let Some(id) = server.unregister(from) {
                            left.push(id);
                        }
                    }
                    _ => {}
                }
            }
            // 断线基本处理：超过 SERVER_TIMEOUT 无包的客户端移除注册（客户端可用会话 token 走 Resume 重连）
            let removed = server.timeout_clients(SERVER_TIMEOUT);
            if !removed.is_empty() {
                log::warn!("net: server 移除超时客户端: {:?}", removed);
                left.extend(removed);
            }
        }
        // 🔴 停止广播"注册表里已经没有的人"：以前 `timeout_clients` 的返回值**只用来打一行
        // 日志**，`self.net_players` 一条都不删 ⇒ 离场者永远以最后一帧的姿态留在每帧广播的
        // 快照里，而客户端对远端玩家实体是**无条件进画面**的 ⇒ 所有人看到一个站着不动的幽灵。
        // 判据取**服务器注册表**（唯一真源）：Leave / 超时 / 将来任何移除路径都自动覆盖。
        if let Some(server) = self.net_server.as_ref() {
            let alive = server.player_ids();
            if self.net_players.iter().any(|p| !alive.contains(&p.id)) {
                let before = self.net_players.len();
                self.net_players.retain(|p| alive.contains(&p.id));
                log::info!(
                    "net: 停止广播 {} 个已离场远端玩家（注册表剩 {} 个，离场 {:?}）",
                    before - self.net_players.len(),
                    alive.len(),
                    left
                );
            }
        }
        // Join 注册（借用解耦后执行）：服务器权威远端玩家实体（主机=红营视角，远端=蓝营）
        for id in joined {
            if !self.net_players.iter().any(|p| p.id == id) {
                let spawn = Self::net_spawn_point_for(id);
                self.net_players.push(NetPlayer {
                    id,
                    pos: [spawn[0], 0.0, spawn[1]],
                    yaw: 0.0,
                    pitch: 0.0,
                    hp: 100.0,
                    alive: true,
                    last_rx: self.time,
                    fire_accum: 0.0,
                    last_fire: 0.0,
                    last_input_seq: 0,
                    last_input_time: self.time,
                });
                log::info!("net: server 远端玩家 #{id} 加入 @({:.0},{:.0})", spawn[0], spawn[1]);
            }
        }
        // 各远端玩家应用最新输入（移动 + 开火，服务器权威）
        for (from, (seq, input)) in inputs {
            if let Some(id) = self.net_server.as_ref().and_then(|s| s.player_id_of(from)) {
                self.apply_net_player_input(id, input, seq);
            }
        }
        // 远端玩家：死亡复活 + 位置贴地
        for p in &mut self.net_players {
            if !p.alive && self.time - p.last_rx >= 4.0 {
                let spawn = Self::net_spawn_point_for(p.id);
                p.pos = [spawn[0], 0.0, spawn[1]];
                p.hp = 100.0;
                p.alive = true;
                p.last_rx = self.time;
                log::info!("net: server 远端玩家 #{} 复活 @({:.0},{:.0})", p.id, spawn[0], spawn[1]);
            }
            if p.alive {
                // 脚底高（**不再加眼高** —— 加了会让广播出去的 pos 比普通 NPC 高 1.6m）
                p.pos[1] = terrain_height_at(p.pos[0], p.pos[2]);
            }
        }
        // 每 tick 广播快照：本机玩家 + 全部 NPC + 远端玩家（同一 id 空间，远端用保留基址）
        self.net_snap_seq = self.net_snap_seq.wrapping_add(1);
        let cam_pos = camera.position();
        let player = PlayerState::new([cam_pos.x, cam_pos.y, cam_pos.z], camera.yaw);
        // 🔴 S12：玩家必须排在最前 —— 编码侧只 `take(MAX_SNAPSHOT_NPCS)`，
        // 玩家排在末尾时会被 NPC 整体截掉（客户端"所有远端玩家消失"）。
        let mut npcs: Vec<NpcSnapshot> = self
            .net_players
            .iter()
            .map(|p| NpcSnapshot {
                id: NET_PLAYER_BASE.wrapping_add(p.id),
                pos: p.pos,
                facing: p.yaw,
                hp: p.hp,
                team: 1, // 远端玩家统一蓝营
                firing: if self.time - p.last_fire < 0.2 { 1 } else { 0 },
            })
            .collect();
        npcs.extend(self.npcs.iter().map(|n| NpcSnapshot {
            id: n.id as u32,
            pos: n.position,
            facing: n.facing,
            hp: n.hp,
            team: match n.team {
                Team::Red => 0,
                Team::Blue => 1,
            },
            firing: if n.state_machine.state() == NpcState::Attack { 1 } else { 0 },
        }));
        // 逐客户端组包：`SnapshotBroadcaster` 按各自 ACK 选基准 ——
        // 启用增量时静止 NPC 只花 5 B，关闭时它永远发全量（与旧行为一致）。
        if let Some(server) = self.net_server.as_ref() {
            let clients = server.clients_with_tokens();
            let live: std::collections::HashSet<std::net::SocketAddr> =
                clients.iter().map(|(a, _)| *a).collect();
            self.net_bcast.retain_clients(&live);
            for (addr, token) in clients {
                let (msg, _sent_full) = self.net_bcast.next_message(
                    addr,
                    self.net_snap_seq,
                    self.time,
                    0,
                    player,
                    &npcs,
                );
                // S2：逐客户端用各自 token 封装（旧版一次广播，无法带 token）。
                let sealed = NetworkMessage::Sealed {
                    token,
                    body: msg.encode(),
                };
                let _ = server.send_raw(&sealed.encode(), addr);
                // 输入确认（2026-11-19）：告诉这个客户端"我应用到了你第几个 input、
                // 那个时刻你的权威位置在哪"。客户端据此算 `pending`（领先几帧），
                // 从而只修正超出合理领先量的误差 —— 这是输入预测的另一半。
                // 只在该客户端的 input seq **有推进**时才发，避免每 tick 白占带宽。
                if let Some(pid) = server.player_id_of(addr) {
                    if let Some(np) = self.net_players.iter().find(|p| p.id == pid) {
                        // 只在 seq **确有推进**时才发：否则每 tick 重发同一份确认
                        // （65 个客户端时是纯浪费，也让"这条 ack 是否新"无法判定）。
                        if self.net_bcast.should_send_input_ack(addr, np.last_input_seq) {
                            let ack = NetworkMessage::InputAck {
                                seq: np.last_input_seq,
                                pos: np.pos,
                                rot: np.yaw,
                            };
                            let acked = NetworkMessage::Sealed {
                                token,
                                body: ack.encode(),
                            };
                            let _ = server.send_raw(&acked.encode(), addr);
                        }
                    }
                }
            }
            // 目标状态（据点归属/进度）广播：关卡系统启用时组包（归属码 0=中立/1=Red/2=Blue）。
            // 未启用关卡系统（obj_state=None）→ 空据点列表广播（客户端据此可知无目标）。
            if let Some(obj) = self.obj_state.as_ref() {
                let points = obj
                    .points
                    .iter()
                    .map(|p| {
                        let owner = match p.owner {
                            None => 0u8,
                            Some(crate::engine::ai::Team::Red) => 1,
                            Some(crate::engine::ai::Team::Blue) => 2,
                        };
                        (p.id.clone(), owner, p.progress)
                    })
                    .collect();
                let obj_msg = NetworkMessage::ObjectiveState {
                    seq: self.net_snap_seq,
                    time: self.time,
                    rule_kind: obj.rule.rule_kind().to_string(),
                    points,
                };
                let obj_body = obj_msg.encode();
                for (addr, token) in server.clients_with_tokens() {
                    let sealed = NetworkMessage::Sealed {
                        token,
                        body: obj_body.clone(),
                    };
                    let _ = server.send_raw(&sealed.encode(), addr);
                }
            }
        }
    }
    /// 客户端模式：握手重试 + 每 tick 上报输入/姿态 + 收快照进插值缓冲
    pub(crate) fn step_net_client(&mut self, camera: &Camera) {
        let Some(client) = self.net_client.as_mut() else {
            return;
        };
        // 握手：未确认时按 0.5s 重发 Join（UDP 尽力而为下唯一带重试的报文）
        client.retry_join("steel", std::time::Duration::from_millis(500));
        // 每 tick 上报本地输入/姿态
        self.net_input_seq = self.net_input_seq.wrapping_add(1);
        let input = NetInput {
            forward: self.move_forward,
            backward: self.move_backward,
            left: self.move_left,
            right: self.move_right,
            fire: self.net_fire_pending,
            yaw: camera.yaw,
            pitch: camera.pitch,
        };
        let _ = client.send(&NetworkMessage::Input {
            seq: self.net_input_seq,
            time: client.now() as f32,
            input,
        });
        // 记进未确认历史：回滚重放要用（`dt` 必须是**发出那一刻的帧时长**）。
        client.record_input(self.net_input_seq, input, self.last_dt);
        // 收快照：进入实体插值表（位置平滑）
        while let Ok(Some((msg, _))) = client.recv() {
            if let Some(left_id) = client.handle_message(msg) {
                log::info!("net: 远端玩家 #{left_id} 离场（Leave），已从实体表移除");
            }
        }
        // 🔴 兜底清理：快照里连续 ENTITY_STALE_AFTER 秒没出现的实体一律删掉 —— `Leave` 可能
        // 丢包、服务端超时路径也可能不通知，而客户端对远端玩家实体是**无条件进画面**的
        // ⇒ 不清理就会留下"永久站在场上"的幽灵（2026-09-26 修）。
        let stale = client.prune_stale_entities(client.now(), crate::net::ENTITY_STALE_AFTER);
        if stale > 0 {
            log::info!("net: 清理 {} 个已离场远端实体（{}s 未出现在快照里）", stale, crate::net::ENTITY_STALE_AFTER);
        }
        // 自身上行权威校正：**三档**（死区忽略 / 按比例收敛 / 超阈值硬对齐）。
        // 判定本身是纯函数 `net::reconcile_plan`（可单测），这里只做"照它执行"。
        // 旧实现只有"误差 >3m 就整帧跳过去"一条 ⇒ 小于 3m 的漂移永远不修、
        // 而一旦跨过 3m 观感就是"被拽一把"（2026-11-19 拆开）。
        if let Some(own) = client.player_id() {
            if let Some(st) = client.entity_state_at(NET_PLAYER_BASE.wrapping_add(own), client.now()) {
                let dx = st.pos[0] - self.player_body.pos.x;
                let dz = st.pos[2] - self.player_body.pos.z;
                // 校正决策分**三档精度**（由准到粗）：
                // ① 有确认 + 有未确认输入历史 ⇒ **回滚重放**算出"我此刻本该在哪"，
                //    再拿本地位置与它比 —— 这是最准的误差估计；
                // ② 有确认但历史被裁剪（或刚连上）⇒ 退回 `predict_plan` 的"允许量"估算；
                // ③ 连确认都没有 ⇒ 直接拿权威位置比（旧的二档校正）。
                let acked_seq = client.last_acked_input_seq();
                let pending = client.pending_inputs_after(acked_seq);
                let local = [
                    self.player_body.pos.x,
                    self.player_body.pos.y,
                    self.player_body.pos.z,
                ];
                let plan = match client.acked_state() {
                    Some(ack) if !pending.is_empty() => {
                        let expected = replay_pending(ack.pos, &pending, &self.world.bodies);
                        crate::net::reconcile_plan(
                            local[0] - expected[0],
                            local[2] - expected[2],
                        )
                    }
                    Some(ack) => {
                        crate::net::predict_plan(local, ack.pos, client.pending_inputs(), 1.0 / 60.0)
                    }
                    None => crate::net::reconcile_plan(dx, dz),
                };
                match plan {
                    crate::net::Reconcile::None => {}
                    crate::net::Reconcile::Blend(k) => {
                        self.player_body.pos.x += dx * k;
                        self.player_body.pos.z += dz * k;
                        log::trace!("net: 位置平滑校正 k={k:.2}（{dx:.2},{dz:.2}）");
                    }
                    crate::net::Reconcile::Snap => {
                        self.player_body.pos.x = st.pos[0];
                        self.player_body.pos.z = st.pos[2];
                        log::debug!("net: client 行正（硬对齐 {:.1},{:.1}）", st.pos[0], st.pos[2]);
                    }
                }
            }
        }
        // 断线自动重连（2026-08-25）：超过 CLIENT_TIMEOUT 无数据 → 重置握手态，retry_join 续发
        if client.player_id().is_some() && client.snapshot_timeout() {
            log::warn!(
                "net: client 断线（{}s 无数据），自动重连中...",
                CLIENT_TIMEOUT.as_secs()
            );
            // 🔴 **先试会话恢复**（2026-11-18）：带着旧 token 请求拿回**原 player_id**。
            // 服务端认得 ⇒ 直接回 `Welcome`（比分/身份都不丢）；
            // 不认得 ⇒ 回 `Challenge`，而 `handle_message` 的 Challenge 分支会自动回
            // `JoinProof` ⇒ 退化为正常新 id 加入。**两条路都不需要在这里写分支。**
            // ⚠️ 顺序：必须**先发 Resume 再 reset**（reset 会清 `self.token`，而本帧还要用它
            // 之外的 `resume_token`；虽然 `resume_token` 会保留，先发更符合直觉且少一类时序疑问）。
            client.try_resume();
            client.reset_connection();
        }
    }
    /// 服务端应用客户端输入：移动标志 + 开火（方向 = 输入视角）+ 记录视角供 main.rs 应用
    /// 远端玩家输入应用（服务器权威：移动该玩家 + 从该玩家眼睛开火）
    pub(crate) fn apply_net_player_input(&mut self, id: u32, input: NetInput, seq: u32) {
        let Some(idx) = self.net_players.iter().position(|p| p.id == id) else {
            return;
        };
        // 🔴 S1：乱序 / 重复 seq 一律丢弃（同一帧内已折叠成最新一条）。
        if !crate::net::seq_is_newer(seq, self.net_players[idx].last_input_seq) {
            return;
        }
        // 🔴 S1：dt 用"距上次接受输入的真实间隔"，而不是整帧 dt —— 否则每包都推进一整帧。
        let dt = input_dt_clamped(self.net_players[idx].last_input_time, self.time);
        self.net_players[idx].last_input_seq = seq;
        self.net_players[idx].last_input_time = self.time;
        let (pi, alive) = (idx, self.net_players[idx].alive);
        if !alive {
            return;
        }
        // 移动：**统一走纯函数 `step_player_position`**（客户端回滚重放用的是同一段算式）
        let p = &mut self.net_players[pi];
        // 🔴 **必须用相机那一套约定**（2026-10-15，外部复核指出第 8 条，已对着代码确认）。
        //
        // `Camera::direction()` = `(cos p·sin yaw, sin p, cos p·cos yaw)`，
        // 而 `Camera::forward()` = **`-direction()`** ⇒ 水平前向 = `(-sin yaw, -cos yaw)`；
        // `right = forward × Y` = `(cos yaw, -sin yaw)`。
        // `player.rs::move_first_person` 正是这么算的（`dx += fwd.x`）。
        //
        // 原来这里写的是 `(+sin, +cos)`（前）、`(+cos, -sin)`（左）—— **四个方向全部反 180°**
        // ⇒ 客户端按 `W` 前进、服务端把他的权威实体**往后推**，
        // 不到 0.4 秒位置差就超过 3m 触发 `dx*dx + dz*dz > 9.0` 的行正
        // ⇒ 客户端被强行拉回，观感是"走两步被拽回去"。
        // 🔴 位置更新走**纯函数**，与客户端回滚重放共用同一段算式（见 `step_player_position`）。
        let stepped = step_player_position(p.pos, &input, dt, &self.world.bodies);
        let (rx, rz) = (stepped[0], stepped[2]);
        // ⚠️ **y 只改水平落点、不在这里清零**：脚底高由每 tick 那句
        // `p.pos[1] = terrain_height_at(..)` 统一写（原来这里清 0，
        // 于是紧跟其后的开火原点 `p.pos[1] + 1.2` 在丘陵上算到地里去了）。
        p.pos = [rx, p.pos[1], rz];
        p.yaw = input.yaw;
        p.pitch = input.pitch;
        p.last_rx = self.time;
        // 开火（服务器权威弹道：命中 NPC/友方实体走 self.fire 链路）
        p.fire_accum += dt;
        if input.fire && p.fire_accum >= 0.12 {
            p.fire_accum = 0.0;
            // 眼位 = 脚底 + 眼高（`pos[1]` 现在是脚底，见 `NET_EYE_HEIGHT`）
            let eye = [p.pos[0], p.pos[1] + NET_EYE_HEIGHT, p.pos[2]];
            let owner = p.id;
            // 朝向 = `Camera::forward()` = `-direction()` ⇒ 水平分量取负号
            // （原来直接用 `direction()` ⇒ **朝自己背后开枪**）
            let dir = glam::Vec3::new(
                -input.pitch.cos() * input.yaw.sin(),
                input.pitch.sin(),
                -input.pitch.cos() * input.yaw.cos(),
            );
            // 🔴 远端开火绝不能调本机的 `self.fire()`（会扣房主弹匣/震房主相机）——
            // 走无状态的 `fire_remote`（2026-10-20 第 15 批复核第 7 条）。
            self.fire_remote([eye[0], eye[1], eye[2]], [dir.x, dir.y, dir.z], owner);
            self.net_players[pi].last_fire = self.time;
        }
    }
    /// 远端玩家出生点（S13）：基址 + 按 id 的黄金角环形偏移。
    ///
    /// 旧版所有远端玩家都出生在 `(-110, 60)` ⇒ 多人同点完全重叠（互相挡枪线、观感像一个人）。
    /// 半径 3.0..6.5 m、角度按黄金角散开；y 由每 tick 的 `terrain_height_at` 重算，不会掉出地面。
    pub(crate) fn net_spawn_point_for(id: u32) -> [f32; 2] {
        const BASE: [f32; 2] = [-110.0, 60.0];
        const GOLDEN: f32 = 2.399_963_2;
        let a = id as f32 * GOLDEN;
        let r = 3.0 + (id % 12) as f32 * 0.32;
        [BASE[0] + a.cos() * r, BASE[1] + a.sin() * r]
}

/// 远端玩家出生点（蓝营侧固定点：主机=红营出生区对面）
    /// 网络环回演示：server 收包回环广播，client 发包/收包做远端插值；不参与帧率逻辑
    pub(crate) fn update_net(&mut self, camera: &Camera) {
        let Some(demo) = &mut self.net_demo else {
            return;
        };
        // 服务器收包：Join 分配 id 回 ack；其余消息回环广播给所有客户端（含发送者）
        while let Ok(Some((msg, from))) = demo.server.recv() {
            match &msg {
                NetworkMessage::Join { name, .. } => {
                    let _ = demo.server.handle_join(from, name.clone(), crate::net::SESSION_VERSION);
                }
                _ => {
                    let _ = demo.server.broadcast(&msg, None);
                }
            }
        }
        // 客户端：每帧发送自身位置
        demo.seq = demo.seq.wrapping_add(1);
        let pos = camera.position();
        let player_id = demo.client.player_id().unwrap_or(0);
        let _ = demo.client.send(&NetworkMessage::Position {
            player_id,
            seq: demo.seq,
            state: PlayerState::new([pos.x, pos.y, pos.z], 0.0),
        });
        // 客户端收包：Join 确认 + 回环 Position（进入远端插值缓冲）
        while let Ok(Some((msg, _))) = demo.client.recv() {
            demo.client.handle_message(msg);
        }
        // 每秒一条日志：远端玩家数与插值采样
        if self.time - demo.last_log >= 1.0 {
            demo.last_log = self.time;
            let t = demo.client.now();
            let n = demo.client.remote_players().len();
            let sample = demo
                .client
                .remote_players()
                .values()
                .next()
                .map(|r| r.state_at(t));
            log::info!("net: remote_players={} sample={:?}", n, sample);
        }
    }
    /// 正常退出时通知服务端"我走了"（best-effort，UDP 同步发送，退出前能发出去）。
    ///
    /// 🔴 2026-09-26 加：不发的话服务端要等 `SERVER_TIMEOUT`(5s) 才摘掉我们，而这 5 秒里
    /// **每个客户端都还看得见我们站在原地**（远端玩家实体是**无条件进画面**的）。
    /// 非客户端模式（单机/服务端）下这是个空操作。
    pub(crate) fn send_leave(&mut self) {
        let Some(client) = self.net_client.as_ref() else {
            return;
        };
        let Some(id) = client.player_id() else {
            return;
        };
        if let Err(e) = client.send(&NetworkMessage::Leave { player_id: id, reason: 0 }) {
            log::warn!("net: 离场通知发送失败（服务端会在 {SERVER_TIMEOUT:?} 后按超时清理）：{e}");
        }
    }
    /// 玩家弹 vs 网络远端玩家命中（胶囊近似：水平 0.5m + 高度 1.8m）
    /// 结算一发子弹对**指定**远端玩家的伤害（命中判定在 `nearest_segment_hit` 里
    /// 与障碍/NPC 一起按参数 `t` 排序，2026-10-20 第 15 批复核第 8 条）。
    pub(crate) fn damage_net_player(&mut self, idx: usize, dmg: f32) {
        let Some(q) = self.net_players.get_mut(idx) else { return };
        if !q.alive {
            return;
        }
        q.hp -= dmg;
        if q.hp <= 0.0 {
            q.alive = false;
            q.last_rx = self.time;
            let id = q.id;
            self.hud.push_kill(format!("击杀联机玩家 #{id}"));
            log::info!("net: server 远端玩家 #{id} 被击杀\n");
        }
    }
}

#[cfg(test)]
mod net_dir_tests {
    use super::*;

    /// 🔴 **远端玩家的移动方向必须与相机约定一致**（前向 = `-direction()`）。
    ///
    /// 存在理由（2026-10-15，外部复核指出第 8 条，已对着代码确认）：
    /// `Camera::direction()` = `(cos p·sin yaw, sin p, cos p·cos yaw)`，
    /// 而 **`Camera::forward()` = `-direction()`** ⇒ 水平前向 = `(-sin yaw, -cos yaw)`；
    /// `right = forward × Y` = `(cos yaw, -sin yaw)`。
    /// `player.rs::move_first_person` 正是这么算的。
    ///
    /// 服务端原来写的是 `(+sin, +cos)`（前）、`(+cos, -sin)`（左）
    /// ⇒ **四个方向全部反 180°** ⇒ 客户端按 W 前进、服务端把权威实体往后推
    /// ⇒ 不到 0.4 秒位置差超过 3m 触发行正 ⇒ 观感"走两步被拽回去"，
    /// 且**朝自己背后开枪**。
    ///
    /// 判据：把服务端的解算复刻成一个纯函数，与 `Camera` 的真值逐方向比对。
    #[test]
    fn net_input_direction_matches_the_camera_convention() {
        // ⚠️ **直接调实现里的那个函数**，不在这里复刻一遍 ——
        // 复刻的话判据测的是复刻、不是实现（第一版就栽在这）。
        for yaw in [0.0f32, 0.7, 1.5708, 2.4, 3.1416, -1.1] {
            let cam = crate::engine::camera::Camera::new();
            let mut cam = cam;
            cam.yaw = yaw;
            let f = cam.forward();
            let r = cam.right();

            // 前向：服务端解算必须与 camera.forward() 的水平分量同向
            let (dx, dz) = net_input_delta(yaw, true, false, false, false);
            let dot_f = dx * f.x + dz * f.z;
            assert!(
                dot_f > 0.0,
                "yaw={yaw:.3}：服务端把 forward 解算成了 ({dx:.3},{dz:.3})，\
                 而 camera.forward() 的水平分量是 ({:.3},{:.3}) ⇒ **方向反了**（在往后推）",
                f.x,
                f.z
            );

            // 左向：必须与 -right 同向
            let (lx, lz) = net_input_delta(yaw, false, false, true, false);
            let dot_l = lx * (-r.x) + lz * (-r.z);
            assert!(dot_l > 0.0, "yaw={yaw:.3}：left 解算方向与 -camera.right() 相反");

            // 右向：必须与 +right 同向
            let (rx2, rz2) = net_input_delta(yaw, false, false, false, true);
            let dot_r = rx2 * r.x + rz2 * r.z;
            assert!(dot_r > 0.0, "yaw={yaw:.3}：right 解算方向与 camera.right() 相反");

            // 前后必须严格相反（防"两处都反"这种对称错误掩盖单侧问题）
            let (bx, bz) = net_input_delta(yaw, false, true, false, false);
            assert!(
                (dx + bx).abs() < 1e-5 && (dz + bz).abs() < 1e-5,
                "yaw={yaw:.3}：forward 与 backward 不是严格相反"
            );
        }
    }

    /// S1 判据：一帧内 10 个 Input 必须折叠成 1 条（最新 seq），位移不得 ×10。
    /// 覆盖范围（2026-11-26 说明）：本判据压的是"一帧只取一个输入"的**速率基线**本身。
    /// 把 `collapse_input` 改成无条件 insert 时，本判据**仍绿**（每条包都会覆盖同一个槽位，
    /// 速率不变），由 `duplicate_or_stale_input_seq_is_dropped` 负责红 —— 这是**刻意分工**，
    /// 不是漏测：乱序语义在那边钉住。
    #[test]
    fn one_input_packet_per_frame_is_the_speed_baseline() {
        let addr: std::net::SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let mut map = std::collections::HashMap::new();
        for seq in 1..=10u32 {
            collapse_input(
                &mut map,
                addr,
                seq,
                NetInput { forward: true, backward: false, left: false, right: false, fire: true, yaw: 0.0, pitch: 0.0 },
            );
        }
        assert_eq!(map.len(), 1, "同一客户端一帧只允许留一条输入");
        assert_eq!(map[&addr].0, 10, "必须保留最新 seq");
        let dt = input_dt_clamped(10.0, 10.004);
        let single = 4.6 * dt;
        let moved: f32 = map.values().map(|_| 4.6 * input_dt_clamped(10.0, 10.004)).sum();
        assert!(
            (moved - single).abs() < 1e-3,
            "10 包/帧把位移放大成 {moved:.3}（单包 {single:.3}）"
        );
    }

    /// S1 判据（乱序/重放）：旧 seq 不得覆盖新 seq。
    /// 反向验证：`collapse_input` 改成无条件 insert ⇒ 这里 7 会被 5 覆盖 ⇒ 红。
    #[test]
    fn duplicate_or_stale_input_seq_is_dropped() {
        let addr: std::net::SocketAddr = "127.0.0.1:40001".parse().unwrap();
        let mut map = std::collections::HashMap::new();
        // 注意：末尾不要再发一次 7 —— 否则"无条件覆盖"也会留下 7，判据就测不出乱序（实测踩过）。
        for seq in [7u32, 5] {
            collapse_input(
                &mut map,
                addr,
                seq,
                NetInput { forward: true, backward: false, left: false, right: false, fire: false, yaw: 0.0, pitch: 0.0 },
            );
        }
        assert_eq!(map[&addr].0, 7, "乱序/重放把 seq 退回去了");
    }

    /// S1 判据：dt 取真实间隔并夹紧（防"每包一帧"的超速与长断流瞬移）。
    #[test]
    fn input_dt_uses_real_interval_and_is_clamped() {
        assert!((input_dt_clamped(10.0, 10.004) - 0.004).abs() < 1e-6);
        assert_eq!(input_dt_clamped(10.0, 20.0), MAX_INPUT_DT, "间隔过大必须夹到上限");
        assert_eq!(input_dt_clamped(10.0, 9.0), MIN_INPUT_DT, "时间倒退必须夹到下限");
    }
}


#[cfg(test)]
mod rollback_tests {
    use super::*;

    fn inp(yaw: f32, forward: bool) -> NetInput {
        NetInput {
            forward,
            backward: false,
            left: false,
            right: false,
            fire: false,
            yaw,
            pitch: 0.0,
        }
    }

    /// 🔴 **重放必须用逐输入的真实 dt**（2026-11-19）。
    ///
    /// ⚠️ **这条判据的第一版是错的，记在这里**：它原本写"重放结果 == 服务端一次跑完"，
    /// 而两边**都调用 `replay_pending`** ⇒ 对称恒真：把 dt 换成整帧常量时两边一起错、
    /// 判据照样绿（反向验证当场证明）。现在改成与**独立算出的期望值**比：
    /// 两个各 1/30 秒的输入 ⇒ 位移必须正好是 `2 × 步速 / 30`，
    /// 用 1/60 代入只能得到一半 ⇒ 立刻红。
    ///
    /// 这条守的是"客户端重放与服务端用同一段算式、同一个时间基准"：
    /// 它不成立的话，每次校正都会留一点残差，表现为"校正永远收不干净 / 位置微微抖动"。
    #[test]
    fn replay_matches_server_application() {
        let bodies: Vec<physics::Body> = Vec::new();
        let dts = [1.0 / 60.0, 1.0 / 45.0, 1.0 / 90.0, 1.0 / 60.0, 1.0 / 30.0];
        let inputs: Vec<NetInput> = vec![
            inp(0.0, true),
            inp(0.3, true),
            inp(0.6, true),
            inp(0.9, false),
            inp(1.2, true),
        ];
        let pairs: Vec<(NetInput, f32)> = inputs.iter().copied().zip(dts.iter().copied()).collect();

        // 拆成两段重放 == 一次跑完（**折叠性质**：能抓住"每轮都从 acked 重算"这类写错）
        let start = [10.0f32, 0.5, -4.0];
        let all_at_once = replay_pending(start, &pairs, &bodies);
        let acked = replay_pending(start, &pairs[..3], &bodies);
        let replayed = replay_pending(acked, &pairs[3..], &bodies);
        assert_eq!(
            replayed, all_at_once,
            "分段重放必须与一次跑完相同（{replayed:?} vs {all_at_once:?}）"
        );
        assert!(
            (all_at_once[0] - start[0]).abs() + (all_at_once[2] - start[2]).abs() > 0.01,
            "起点到终点必须有位移，否则判据无效"
        );

        // 🔑 **与独立期望值比**（这一半才能抓住 dt 被写死）
        let one_30th = [(inp(0.0, true), 1.0 / 30.0)];
        let two_30ths = [(inp(0.0, true), 1.0 / 30.0), (inp(0.0, true), 1.0 / 30.0)];
        let one = replay_pending([0.0; 3], &one_30th, &bodies);
        let two = replay_pending([0.0; 3], &two_30ths, &bodies);
        let expect_one = -(PLAYER_GROUND_SPEED * (1.0 / 30.0));
        assert!(
            (one[2] - expect_one).abs() < 1e-5,
            "1/30 秒应前进 {expect_one}，实际 {}（用整帧 1/60 会得到一半）",
            one[2]
        );
        assert!(
            (two[2] - 2.0 * expect_one).abs() < 1e-5,
            "两个 1/30 秒应前进 {}，实际 {}",
            2.0 * expect_one,
            two[2]
        );
        // 同一个输入、不同 dt ⇒ 结果必须**不同**（直接钉住"dt 真的被用上了"）
        let slow = replay_pending([0.0; 3], &[(inp(0.0, true), 1.0 / 60.0)], &bodies);
        assert_ne!(one, slow, "1/30 与 1/60 的位移必须不同，否则 dt 被忽略了");
    }

    /// 🔴 **重放要把 y 落到站立面上**（2026-11-20）。
    ///
    /// 这是"重放从参照升级为真值"缺的那一半：`step_player_position` 只做水平步进，
    /// 站在集装箱顶和站在地面上的水平位移完全一样、y 差 2.6 m。不补这一步，
    /// 重放出来的位置只是"投影"，不是"人真正站的地方"。
    ///
    /// 反向验证：把 `replay_pending` 里那句 `pos[1] = standing_y(...)` 删掉 ⇒ 立刻红。
    #[test]
    fn replay_lands_on_the_supporting_box_top() {
        // 一只顶面在 y = 1.2 的箱子（中心 0.6、半高 0.6），水平覆盖 ±2 m
        let bodies = vec![physics::Body::new(
            physics::Vec3::new(0.0, 0.6, 0.0),
            physics::Vec3::new(2.0, 0.6, 2.0),
        )];
        // 站在箱顶、原地不动（没有移动输入）
        let still = inp(0.0, false);
        let start = [0.0f32, 1.2, 0.0];
        let out = replay_pending(start, &[(still, 1.0 / 60.0)], &bodies);
        assert!(
            (out[1] - 1.2).abs() < 1e-4,
            "站在箱顶时重放的 y 必须仍是 1.2（实际 {}）—— 说明 y 没有落到站立面上",
            out[1]
        );
        // 从地面上开始、且脚下没有箱子 ⇒ y 应为地形 0
        let out_ground = replay_pending([50.0f32, 0.0, 50.0], &[(still, 1.0 / 60.0)], &bodies);
        assert!(out_ground[1].abs() < 1e-4, "平地上重放的 y 应为 0，实际 {}", out_ground[1]);
        // 站在箱顶边缘外侧一点点（半径 0.45 + 半宽 2.0 之外）⇒ 不再被支撑，应落到地形 0
        let out_off = replay_pending([3.0f32, 1.2, 0.0], &[(still, 1.0 / 60.0)], &bodies);
        assert!(
            out_off[1].abs() < 1e-4,
            "走出箱顶范围后应落回地形 0（实际 {}）—— 否则玩家会站在空气上",
            out_off[1]
        );
    }

    /// 台阶高必须与本地玩家**同一个数**，否则"能不能迈上矮墙"两边判断不一致。
    /// 反向验证：把 `net::PLAYER_STEP_UP` 改成 0.3 ⇒ 立刻红。
    #[test]
    fn replay_step_up_matches_the_player() {
        let player_src = include_str!("player.rs");
        assert!(
            player_src.contains("PLAYER_STEP_UP"),
            "本地玩家没有用 PLAYER_STEP_UP"
        );
        let game_src = include_str!("../game.rs");
        assert!(
            game_src.contains("const PLAYER_STEP_UP: f32 = 0.45;"),
            "game.rs 的 PLAYER_STEP_UP 不再是 0.45 —— 重放侧（net.rs 的同名常量）必须同步"
        );
        assert!(
            (PLAYER_STEP_UP - 0.45).abs() < 1e-6,
            "重放侧的 PLAYER_STEP_UP = {PLAYER_STEP_UP}，与本地玩家的 0.45 不一致"
        );
    }

    /// 没有未确认输入 ⇒ 重放结果就是权威位置本身（幂等）。
    #[test]
    fn replay_with_no_pending_is_identity() {
        let bodies: Vec<physics::Body> = Vec::new();
        let acked = [1.5f32, 0.0, 2.5];
        assert_eq!(replay_pending(acked, &[], &bodies), acked);
    }

    /// 逐输入 dt 与"同样总时长的单步"在无障碍时应当一致（步长可加性的一致性检查）。
    #[test]
    fn replay_accumulates_distance_linearly() {
        let bodies: Vec<physics::Body> = Vec::new();
        let dt = 1.0 / 60.0;
        let one = [(inp(0.0, true), dt)];
        let three = [(inp(0.0, true), dt), (inp(0.0, true), dt), (inp(0.0, true), dt)];
        let p1 = replay_pending([0.0; 3], &one, &bodies);
        let p3 = replay_pending([0.0; 3], &three, &bodies);
        let single_step = PLAYER_GROUND_SPEED * dt;
        assert!((p1[2] - (-single_step)).abs() < 1e-5, "一帧应前进 {single_step}");
        assert!(
            (p3[2] - (-3.0 * single_step)).abs() < 1e-5,
            "三帧应前进 3 倍：{} vs {}",
            p3[2],
            -3.0 * single_step
        );
    }
}
