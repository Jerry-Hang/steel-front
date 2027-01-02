//! AI 控制面（引擎化 P5，见 `docs/ENGINE-PLAN.md`）：本机 TCP 上的**行长文本协议**。
//!
//! 存在的理由（用户原话）："保留原生 AI 接口和操作，AI 可以通过接口和插件无缝控制，
//! 并且获得实时数据反馈"。所以这个模块只做三件事，且都做到可被机器解析：
//!
//! 1. **命令**：`CMD <名字> [参数...]` —— 走的就是 `PluginRegistry::run_command`，
//!    **与编辑器按钮是同一张表、同一个函数**（铁律 4：人能做的 AI 也能做，反之亦然）；
//! 2. **上报**：`SUB` 之后每 `TELEMETRY_PERIOD` 秒推**最新一包**上报；一包可有多行
//!    （`TEL tel.frame ...` / `TEL tel.scene ...` / `TEL tel.asset ...` / `TEL tel.pick ...`，每行空格分隔的 `key=value`）。
//!    一个包 = 一份**当前状态快照**（不是增量事件）：`tel.pick` 是最近一次 `pick.at` 的命中结果；
//! 3. **自描述**：连上立刻发 `HELLO`，含协议版本与命令条数 —— AI 不需要预先知道能力清单。
//!
//! ## 为什么用通道而不是共享状态
//!
//! 游戏状态（`Scene` / `Game`）**只在主线程**。网络线程如果直接持有 `&mut` 就得加锁，
//! 而主线程每帧要跑 16ms 的渲染 —— 任何一把锁都会变成帧时间抖动，甚至死锁（渲染里再取锁）。
//! 所以：网络线程只做**字符串进出**，把请求塞进 `mpsc`，主线程每帧 drain 一次并把结果送回。
//! 这同时保证了"命令与编辑器按钮在同一线程、同一时序上执行"，行为不会因为来源不同而变。
//!
//! ## 安全边界（默认关）
//!
//! 只有设了 `RV3D_AIPC=<端口>` 才监听，且**只绑 127.0.0.1**（不对外网开放）。
//! 默认关是有意的：一个能改场景、能存盘的接口不该在某次忘了关的状态下被局域网碰到。

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// 协议版本（改动语义时自增；AI 侧据此判断兼容）。
pub const PROTOCOL_VERSION: u32 = 1;
/// 上报周期（秒）。
pub const TELEMETRY_PERIOD: f32 = 0.25;

/// 一条来自客户端的命令请求（网络线程 → 主线程）。
pub struct AiRequest {
    /// 命令名（与 `PluginRegistry` 里注册的完全一致）。
    pub name: String,
    /// 空格切开的参数。
    pub args: Vec<String>,
    /// 回执通道：主线程执行完把 `OK ...` / `ERR ...` 写回去。
    pub reply: Sender<String>,
    /// 客户端是否已经放弃等待（超时/断开）。
    ///
    /// 为什么需要它：`serve_conn` 等回执只等 500ms，而主线程可能正卡在一次长操作里
    /// （加载关卡、PT 重建、资产热重载）。若只在客户端侧报超时、请求仍留在通道里，
    /// 主线程恢复后会**照常执行**一条已经回了 `ERR` 的命令 —— 客户端重试就执行两次。
    /// 所以超时时置位，`pump` 见到就跳过（`aipc_timed_out_command_is_not_executed_later`）。
    pub abandoned: Arc<AtomicBool>,
}

/// 服务器句柄。`Drop` 时置停止位并叫醒监听（不 join 线程：进程退出时它自己会结束）。
pub struct AiServer {
    pub port: u16,
    stop: Arc<AtomicBool>,
    /// 主线程是否已经开始泵（`pump` 第一次被调用时置位）。
    ///
    /// `app_init` 里监听就起来了，而首帧初始化（管线 / 贴图 / 资产）可能超过 500ms；
    /// 没有这道关，客户端一见到 `HELLO` 就发的第一条 `CMD` 会拿到假的「主线程未回执」。
    /// `serve_conn` 在派发 `CMD` 前等它（有界），`HELLO` / `SUB` 不受影响。
    ready: Arc<AtomicBool>,
    /// 待执行命令的接收端（主线程持有）。
    requests: Receiver<AiRequest>,
    /// 上报槽（主线程每帧 push 最新一行 + 版本号，每个客户端连接各自转发最新值）。
    ///
    /// 🔴 版本化「最新值」而不是 `mem::take` 队列（2026-12-15 复核 F-02）：多个客户端
    /// （编辑器 + AI 同时连）时 `take` 会让谁先醒谁拿走唯一一行，另一个可能永远收不到 TEL。
    /// 现在每个连接记自己的 `last_tel_seq`，只发比上次新的当前值；「只留最新」语义不变。
    telemetry: Arc<Mutex<TelemetrySlot>>,
}

/// 上报槽：只保留最新一包（整段负载，可含 `\n` 分成多行 `TEL`）+ 单调版本号
/// （广播最新值，见 `AiServer::telemetry`）。
#[derive(Default)]
struct TelemetrySlot {
    seq: u64,
    line: Option<String>,
}

impl AiServer {
    /// 绑定并起线程。`port = 0` 表示由系统分配（测试用），实际端口见返回值。
    pub fn start(port: u16) -> Result<AiServer, String> {
        let listener = TcpListener::bind(("127.0.0.1", port))
            .map_err(|e| format!("AIPC 监听失败 127.0.0.1:{port}：{e}"))?;
        let actual = listener
            .local_addr()
            .map_err(|e| format!("取端口失败：{e}"))?
            .port();
        // 非阻塞 + 短超时轮询：不 join、不留 join handle，进程退出即终止（daemon 语义）。
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("设置非阻塞失败：{e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let telemetry: Arc<Mutex<TelemetrySlot>> = Arc::new(Mutex::new(TelemetrySlot::default()));
        let (tx, rx) = mpsc::channel::<AiRequest>();
        {
            let stop = stop.clone();
            let ready = ready.clone();
            let telemetry = telemetry.clone();
            thread::Builder::new()
                .name("aipc".to_string())
                .spawn(move || accept_loop(listener, stop, ready, tx, telemetry))
                .map_err(|e| format!("AIPC 线程启动失败：{e}"))?;
        }
        log::info!("aipc: 监听 127.0.0.1:{actual}（协议 v{PROTOCOL_VERSION}）");
        Ok(AiServer {
            port: actual,
            stop,
            ready,
            requests: rx,
            telemetry,
        })
    }

    /// 主线程每帧调用：把排队请求交给 `exec` 执行，并把回执写回客户端。
    ///
    /// `exec` 的返回值就是回给客户端的正文（`OK <正文>` / `ERR <正文>`）。
    pub fn pump<F>(&mut self, mut exec: F) -> usize
    where
        F: FnMut(&str, &[String]) -> Result<String, String>,
    {
        // 第一次泵 = 主线程已经进入事件循环：网络线程据此放行等待中的 CMD（见 `ready` 注释）。
        self.ready.store(true, Ordering::Release);
        let mut n = 0;
        while let Ok(req) = self.requests.try_recv() {
            n += 1;
            if req.abandoned.load(Ordering::Acquire) {
                // 客户端已超时走开：绝不补执行一条已经回了 ERR 的命令。
                if n >= MAX_REQUESTS_PER_FRAME {
                    break;
                }
                continue;
            }
            let line = match exec(&req.name, &req.args) {
                Ok(msg) => format!("OK {msg}"),
                Err(e) => format!("ERR {e}"),
            };
            // 客户端可能已经断开：回执发不出去不算错误（网络线程会忽略）。
            let _ = req.reply.send(line);
            if n >= MAX_REQUESTS_PER_FRAME {
                break;
            }
        }
        n
    }

    /// 主线程推送一行上报（网络线程会在下个周期发给接收方）。
    ///
    /// 🔴 **只保留最新一行**，不是排队。理由：排队会让客户端收到**过期状态**——
    /// 实测过一次"命令返回 entities=3、上报还报 entities=2"，因为队列里躺着上一帧的行。
    /// 上报的语义是"当前状态"，过期的那几行没有价值，反而会让人以为操作没生效。
    /// （需要历史记录请让客户端自己记，服务端只保证"最近"。）
    pub fn push_telemetry(&self, line: impl Into<String>) {
        // 锁被 poison 也恢复：上报不该因某次 panic 永久失声（F-12 同口径）。
        let mut slot = self.telemetry.lock().unwrap_or_else(|e| e.into_inner());
        // 只保留最新一包：覆盖旧值（不是排队/追加）。负载可含 '\n'（一个包多行）。
        slot.line = Some(line.into());
        slot.seq = slot.seq.wrapping_add(1);
    }
}

/// 把一个上报负载切成要写的各行（每行各写一条 `TEL <行>`）；空行丢弃。
///
/// 多行负载 = 一次状态快照（`tel.frame` / `tel.scene` / 可选 `tel.pick`）。单行负载的行为与
/// 旧协议逐字节相同（判据 `telemetry_multiline_payload_sends_each_line_in_order` 与两条旧上报判据）。
pub fn telemetry_payload_lines(payload: &str) -> Vec<&str> {
    if true { // telemetry_split_lines
        payload
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect()
    } else {
        vec![payload]
    }
}

/// 一帧的上报快照（纯数据）→ 多行 `TEL` 负载。字段顺序固定、每个值都是不含空白的 token。
///
/// 行格式（判据 `telemetry_frame_format_is_machine_readable`）：
/// ```text
/// tel.frame fps=143.2 frame_us=6980 t=12.34 mode=play sim=running scale=1.00
/// tel.scene entities=257 sel=2 primary=#3 undo=5/2 world=(62.00,0.00,-134.00) filter=editable gizmo=translate scroll=0 rows=12 sel_row=#0 matched=20
/// ```
/// `mode=edit|play`；`sim=paused|running`；`primary=#<场景序号>` 或 `-`（无选中）；
/// `undo=<可撤销数>/<可重做数>`；`filter=all|editable`（场景树口径）；`gizmo=translate|rotate|scale`；
/// `scroll=`/`rows=` 是场景树窗口首行与可见行数，`sel_row=` 是主选中在当前过滤树行里的行号
/// （无选中或被过滤掉 ⇒ `-`），`matched=` 是当前过滤口径下的树行总数（第 78 批）。
#[derive(Debug, Clone, Copy)]
pub struct TelemetryFrame {
    pub fps: f32,
    pub frame_us: u64,
    pub sim_time: f32,
    pub edit_mode: bool,
    pub sim_paused: bool,
    pub time_scale: f32,
    pub entities: usize,
    pub selected: usize,
    pub primary: Option<usize>,
    pub undo_past: usize,
    pub undo_future: usize,
    pub player_world: [f32; 3],
    /// 场景树过滤口径（`all` / `editable`；第 67 批，配合 `editor.filter` 无参循环切换）。
    pub filter: &'static str,
    /// gizmo 模式（`translate` / `rotate` / `scale`；第 67 批，配合 `gizmo.mode` 无参切换）。
    pub gizmo: &'static str,
    /// 场景树窗口首行偏移（按可见行数夹取；第 69 批）。
    pub scroll: usize,
    /// 场景树可见行数（0 = 窗口放不下、树隐藏；第 69 批）。
    pub rows: usize,
    /// 主选中在当前过滤树行里的行号（无选中或被过滤掉 ⇒ `None`，上报 `-`；第 69 批）。
    pub sel_row: Option<usize>,
    /// 当前过滤口径下的场景树总行数（`matched`；第 78 批，判断下面还有没有行用）。
    pub matched: usize,
}

impl TelemetryFrame {
    pub fn format(&self) -> String {
        let primary = match self.primary {
            Some(i) => format!("#{i}"),
            None => "-".to_string(),
        };
        let sel_row = match self.sel_row {
            Some(i) => format!("#{i}"),
            None => "-".to_string(),
        };
        format!(
            "tel.frame fps={:.1} frame_us={} t={:.2} mode={} sim={} scale={:.2}\n\
             tel.scene entities={} sel={} primary={} undo={}/{} world=({:.2},{:.2},{:.2}) filter={} gizmo={} scroll={} rows={} sel_row={} matched={}",
            self.fps,
            self.frame_us,
            self.sim_time,
            if self.edit_mode { "edit" } else { "play" },
            if self.sim_paused { "paused" } else { "running" },
            self.time_scale,
            self.entities,
            self.selected,
            primary,
            self.undo_past,
            self.undo_future,
            self.player_world[0],
            self.player_world[1],
            self.player_world[2],
            self.filter,
            self.gizmo,
            self.scroll,
            self.rows,
            sel_row,
            self.matched,
        )
    }
}

/// 第 73 批（E3 AI 控制面）：资产面板状态行 `tel.asset`（面板存在时随上报包追加）。
///
/// 字段：`page=<当前屏，从 0 起>`、`per=<每屏条数>`、`pages=<屏数>`、`total=<当前列表条目数>`、
/// `sel=<全局选中下标>`、`filtered=0|1`（第 83 批补 `per=`：AI 可算当前屏的条目区间
/// `page*per .. min(total, (page+1)*per)`；过滤子串本身可由 `asset.count` 的 `panel_filter=` 读）。
pub fn asset_telemetry_line(
    page: usize,
    per: usize,
    pages: usize,
    total: usize,
    sel: usize,
    filtered: bool,
) -> String {
    format!(
        "tel.asset page={page} per={per} pages={pages} total={total} sel={sel} filtered={}",
        if filtered { 1 } else { 0 }
    )
}

/// `pick.at` 的 OK 回执（`picked #<i> t=<..>` / `picked none`）→ `tel.pick` 行；
/// 不是 pick 回执 ⇒ `None`（不写这一行）。
pub fn pick_telemetry_from_reply(reply: &str) -> Option<String> {
    let rest = reply.trim().strip_prefix("picked ")?;
    if rest == "none" {
        Some("tel.pick hit=none".to_string())
    } else if rest.starts_with('#') {
        Some(format!("tel.pick hit={rest}"))
    } else {
        None
    }
}

impl Drop for AiServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// 每帧最多处理多少条请求：防止某个客户端刷屏把一帧的时间全占了（渲染掉帧比"命令慢一拍"更糟）。
const MAX_REQUESTS_PER_FRAME: usize = 32;
/// 主线程就绪的等待上界：超过它还没开始泵，就明确回「尚未就绪」而不是假装超时。
const READY_WAIT: Duration = Duration::from_secs(10);

fn accept_loop(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    tx: Sender<AiRequest>,
    telemetry: Arc<Mutex<TelemetrySlot>>,
) {
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let tx = tx.clone();
                let stop2 = stop.clone();
                let ready2 = ready.clone();
                let tel = telemetry.clone();
                // 每个连接一个线程：客户端数量是个位数（编辑器 + AI），不需要事件循环。
                thread::Builder::new()
                    .name("aipc-conn".to_string())
                    .spawn(move || serve_conn(stream, stop2, ready2, tx, tel))
                    .ok();
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            // 🔴 瞬时错误不能让 AIPC 永久停摆（2026-12-15 复核 F-06）：旧实现 `Err(_) => break`
            // 遇到 EMFILE/ECONNABORTED 等一次性错误就退出 accept 循环 —— 端口仍在监听却再没人接入。
            // 现在限流记一条告警后继续（`stop` 置位时循环自然结束）。
            Err(e) => {
                static WARNED: std::sync::atomic::AtomicBool =
                    std::sync::atomic::AtomicBool::new(false);
                if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    log::warn!("aipc: accept 失败（继续监听）: {e}");
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// 单行命令长度上限：超过就回 ERR 并断开，防止误连的本地客户端把内存吃光
/// （2026-12-15 复核 F-05：`read_line` 原无长度上限）。
const MAX_LINE_BYTES: usize = 16 * 1024;

/// 按行读取的一次结果。
enum LineRead {
    /// 读到完整一行（内容已写进 `pending`，含换行符）。
    Line,
    /// 本次读超时：半行留在 `pending` 里，下次接着读。
    Timeout,
    /// 对端关闭（EOF）。
    Eof,
}

/// 从 `reader` 读一行到 `pending`（**保留半行**）。
///
/// 🔴 为什么不直接用 `read_line`：它没有"本次是超时还是读到换行"的分别 —— 200ms 读超时
/// 出错后，已读到的半行会留在字符串里，而旧实现每轮开头 `line.clear()` ⇒ 慢客户端/分段写
/// 的命令被静默丢成两截（2026-12-15 复核 F-03，测试 `aipc_slow_fragmented_command_survives_read_timeout`）。
/// 这里逐块 `fill_buf`/`consume`：只有见到 `\n` 才返回 `Line`；超时返回 `Timeout` 且**不动**
/// `pending`；同时把单行长度限制在 `max` 字节（超限返回 Err，调用方回 ERR 并断开）。
fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    pending: &mut Vec<u8>,
    max: usize,
) -> Result<LineRead, String> {
    loop {
        match reader.fill_buf() {
            Ok([]) => return Ok(LineRead::Eof),
            Ok(buf) => {
                if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    if pending.len() + pos + 1 > max {
                        return Err(format!("命令行超过 {max} 字节上限"));
                    }
                    pending.extend_from_slice(&buf[..=pos]);
                    reader.consume(pos + 1);
                    return Ok(LineRead::Line);
                }
                let n = buf.len();
                pending.extend_from_slice(buf);
                reader.consume(n);
                if pending.len() > max {
                    return Err(format!("命令行超过 {max} 字节上限"));
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(LineRead::Timeout);
            }
            Err(_) => return Ok(LineRead::Eof),
        }
    }
}

fn serve_conn(
    stream: TcpStream,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    tx: Sender<AiRequest>,
    telemetry: Arc<Mutex<TelemetrySlot>>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
    let peer = stream.peer_addr().ok();
    let reader_stream = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut writer = stream;
    let mut reader = BufReader::new(reader_stream);
    let mut subscribed = false;
    let mut last_push = Instant::now();
    let mut last_tel_seq: u64 = 0;
    // 半行缓冲：**跨读超时保留**（旧实现在每轮 loop 开头 clear ⇒ 慢客户端/分段写的命令被丢掉半截）。
    let mut pending: Vec<u8> = Vec::new();
    if writer
        .write_all(
            format!(
                "HELLO v{PROTOCOL_VERSION} proto=line cmd=CMD <name> [args...] sub=SUB quit=QUIT\n"
            )
            .as_bytes(),
        )
        .is_err()
    {
        return;
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let cmd: Option<String> = match read_line_bounded(&mut reader, &mut pending, MAX_LINE_BYTES) {
            Ok(LineRead::Line) => {
                let parsed = std::str::from_utf8(&pending).ok().map(|s| s.trim().to_string());
                pending.clear();
                match parsed {
                    Some(c) if !c.is_empty() => Some(c),
                    Some(_) => None, // 空行：忽略
                    None => {
                        let _ = writer.write_all("ERR 命令行不是合法 UTF-8\n".as_bytes());
                        break;
                    }
                }
            }
            Ok(LineRead::Timeout) => {
                // 读超时是正常的：半行保留在 `pending` 里，下次接着读（下面照常做上报投递）。
                None
            }
            Ok(LineRead::Eof) => break,
            Err(e) => {
                let _ = writer.write_all(format!("ERR {e}\n").as_bytes());
                break;
            }
        };
        if let Some(cmd) = cmd {
            let mut it = cmd.split_whitespace();
            let verb = it.next().unwrap_or("");
            match verb.to_ascii_uppercase().as_str() {
                "QUIT" => break,
                "SUB" => {
                    subscribed = true;
                    last_push = Instant::now();
                    let _ = writer.write_all(b"OK subscribed\n");
                }
                "UNSUB" => {
                    subscribed = false;
                    let _ = writer.write_all(b"OK unsubscribed\n");
                }
                "CMD" => {
                    let name = it.next().unwrap_or("").to_string();
                    let args: Vec<String> = it.map(|s| s.to_string()).collect();
                    // 主线程还没开始泵（启动初始化中）⇒ 先等它，别让首条命令拿到假的 500ms 超时。
                    let wait_start = Instant::now();
                    while !ready.load(Ordering::Acquire)
                        && !stop.load(Ordering::Relaxed)
                        && wait_start.elapsed() < READY_WAIT
                    {
                        thread::sleep(Duration::from_millis(5));
                    }
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    if !ready.load(Ordering::Acquire) {
                        let _ = writer
                            .write_all("ERR 服务尚未就绪（主线程未开始处理命令）\n".as_bytes());
                        continue;
                    }
                    let (rtx, rrx) = mpsc::channel::<String>();
                    let abandoned = Arc::new(AtomicBool::new(false));
                    if tx
                        .send(AiRequest {
                            name,
                            args,
                            reply: rtx,
                            abandoned: abandoned.clone(),
                        })
                        .is_err()
                    {
                        let _ = writer.write_all("ERR 主线程已退出\n".as_bytes());
                        break;
                    }
                    // 等主线程回执（有界等待：主线程卡住时不能让连接永远挂着）。
                    match rrx.recv_timeout(Duration::from_millis(500)) {
                        Ok(resp) => {
                            let _ = writer.write_all(resp.as_bytes());
                            let _ = writer.write_all(b"\n");
                        }
                        Err(_) => {
                            // 先标废弃再回 ERR：`pump` 之后看到它就不会补执行（防"报错却执行"）。
                            abandoned.store(true, Ordering::Release);
                            let _ = writer.write_all("ERR 主线程未在 500ms 内回执\n".as_bytes());
                        }
                    }
                }
                other => {
                    let _ = writer
                        .write_all(format!("ERR 未知动词 {other}（可用 CMD/SUB/UNSUB/QUIT）\n").as_bytes());
                }
            }
        }
        if subscribed && last_push.elapsed().as_secs_f32() >= TELEMETRY_PERIOD {
            last_push = Instant::now();
            // 版本化最新值：不消费（`take` 会让多个客户端互相偷行），只发比上次新的一行。
            let next = {
                let slot = telemetry.lock().unwrap_or_else(|e| e.into_inner());
                if slot.seq > last_tel_seq {
                    slot.line.clone().map(|l| (slot.seq, l))
                } else {
                    None
                }
            };
            if let Some((seq, l)) = next {
                last_tel_seq = seq;
                for one in telemetry_payload_lines(&l) {
                    if writer.write_all(format!("TEL {one}\n").as_bytes()).is_err() {
                        return;
                    }
                }
            }
        }
    }
    if let Some(p) = peer {
        log::info!("aipc: 客户端断开 {p}");
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream as Client;


    /// 🔴 上报**只留最新一行**：排队会让客户端读到过期状态。
    /// 实测过一次"命令返回 entities=3、上报报 entities=2"。
    ///
    /// 反向验证：把 `push_telemetry` 里的 `slot.line = Some(line.into());` 改成
    /// `slot.line.get_or_insert_with(|| line.into());`（改回"只留第一行/不覆盖"）⇒ 客户端先收到
    /// 旧的 1，红。
    #[test]
    fn telemetry_keeps_only_the_latest_line() {
        let server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        c.write_all(b"SUB\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("OK"), "开启上报回执：{line:?}");
        // 主线程连推三行，客户端只该看到最后一行
        server.push_telemetry("entities=1");
        server.push_telemetry("entities=2");
        server.push_telemetry("entities=3");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(
            line.trim(),
            "TEL entities=3",
            "只该收到最新一行（排队会先给 entities=1）：{line:?}"
        );
    }

    /// 🔴 **多个客户端都要能收到最新上报**（版本化广播，不是 `mem::take` 单消费者）。
    ///
    /// 存在理由（2026-12-15 复核 F-02）：旧实现每个连接各自 `mem::take` 唯一一行 ⇒ 两个客户端
    /// 同时 `SUB`（编辑器 + AI 是预期场景）时谁先醒谁拿走，另一个可能永远收不到 TEL。
    ///
    /// 反向验证：把 `serve_conn` 里 `slot.line.clone()` 改成 `slot.line.take()`（消费掉）⇒
    /// 只有一个客户端收到、另一个读超时，本判据红。
    #[test]
    fn telemetry_is_broadcast_to_every_subscriber() {
        let server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut clients = Vec::new();
        for _ in 0..2 {
            let c = Client::connect(&addr).expect("应能连上");
            c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
            clients.push(c);
        }
        let mut readers: Vec<BufReader<Client>> = clients
            .iter()
            .map(|c| BufReader::new(c.try_clone().unwrap()))
            .collect();
        let mut line = String::new();
        for (i, (r, c)) in readers.iter_mut().zip(clients.iter_mut()).enumerate() {
            line.clear();
            r.read_line(&mut line).unwrap(); // HELLO
            assert!(line.starts_with("HELLO"), "客户端 {i} 未收到 HELLO: {line:?}");
            c.write_all(b"SUB\n").unwrap();
            line.clear();
            r.read_line(&mut line).unwrap(); // OK subscribed
            assert!(line.starts_with("OK"), "客户端 {i} SUB 回执异常: {line:?}");
        }
        server.push_telemetry("entities=1");
        server.push_telemetry("entities=2");
        server.push_telemetry("entities=3");
        for (i, r) in readers.iter_mut().enumerate() {
            line.clear();
            r.read_line(&mut line)
                .unwrap_or_else(|e| panic!("客户端 {i} 没收到 TEL（多个客户端互相偷行？）: {e}"));
            assert_eq!(line.trim(), "TEL entities=3", "客户端 {i} 应收到最新上报");
        }
    }

    /// 连上 → HELLO → CMD → 主线程回执。**整条链路都测**（含线程、通道、协议）。
    ///
    /// 反向验证：把 `serve_conn` 里 `tx.send` 那行删掉 ⇒ 客户端收不到 `OK`，这条红。
    #[test]
    fn aipc_roundtrip_executes_commands_via_main_thread_channel() {
        let mut server = AiServer::start(0).expect("应能绑定 127.0.0.1:0");
        let addr = format!("127.0.0.1:{}", server.port);
        let c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert!(
            line.starts_with("HELLO v1"),
            "连上必须先收到 HELLO，实际 {line:?}"
        );
        // 客户端发命令；主线程用 pump 处理（这里用"主线程"的角色自己模拟）
        let mut w = c;
        w.write_all(b"CMD scene.count\n").unwrap();
        // 服务线程把请求放进通道，主线程这一刻才执行
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while seen.is_empty() && Instant::now() < deadline {
            server.pump(|name, args| {
                seen.push((name.to_string(), args.len()));
                Ok(format!("{} args={}", name, args.len()))
            });
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen, vec![("scene.count".to_string(), 0)], "主线程应收到命令");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "OK scene.count args=0");
    }

    /// 未知动词必须回 ERR 并保持连接（不能让客户端一写错命令就断线）。
    #[test]
    fn aipc_reports_unknown_verb_without_dropping_connection() {
        let _server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", _server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        c.write_all(b"FROB\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(line.starts_with("ERR 未知动词 FROB"), "实际 {line:?}");
        // 连接仍然活着：再发一个合法动词能收到回复
        c.write_all(b"UNSUB\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "OK unsubscribed");
    }

    /// 主线程还没开始泵时，客户端一见到 `HELLO` 就发的 `CMD` 必须**等**主线程，而不是 500ms 后报超时。
    ///
    /// 存在理由（2026-12-15 复核轮，AIPC 实机探针抓到）：`app_init` 里监听先起来，首帧初始化
    /// （管线 / 贴图 / 资产）超过 500ms 时，第一条命令会拿到假的 `ERR 主线程未在 500ms 内回执`。
    ///
    /// 反向验证：把 `serve_conn` 里等 `ready` 的循环条件改成 `while false` ⇒ 启动期首条命令
    /// 拿到 `ERR 服务尚未就绪` 而不是 `OK`，本判据红。
    #[test]
    fn aipc_commands_before_first_pump_wait_for_main_thread() {
        let mut server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        c.write_all(b"CMD scene.count\n").unwrap();
        // 模拟「主线程还在初始化」：先等过一个 500ms 超时窗口，不泵。
        thread::sleep(Duration::from_millis(700));
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while seen.is_empty() && Instant::now() < deadline {
            server.pump(|name, args| {
                seen.push((name.to_string(), args.len()));
                Ok(format!("{} args={}", name, args.len()))
            });
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            seen,
            vec![("scene.count".to_string(), 0)],
            "主线程开始泵后应收到等待中的命令"
        );
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(
            line.trim(),
            "OK scene.count args=0",
            "首条命令应拿到 OK 而不是启动期超时：{line:?}"
        );
    }

    /// 客户端已收到 500ms 超时 `ERR` 的命令，主线程之后**绝不能**再执行它（「报错却执行」）。
    ///
    /// 存在理由（2026-12-15 复核轮）：主线程若正卡在一次长操作里（加载关卡 / PT 重建 /
    /// 资产热重载），网络线程超时回 `ERR` 后请求仍留在 `mpsc` 里，`pump` 恢复后会照常执行
    /// 一条已经报错的命令 —— 客户端重试就执行两次。超时时标 `abandoned`，`pump` 跳过。
    ///
    /// 反向验证：把 `pump` 里对 `abandoned` 的检查改成 `if false` ⇒ 超时后的请求仍被
    /// `pump` 执行（`calls` 非空），本判据红。
    #[test]
    fn aipc_timed_out_command_is_not_executed_later() {
        let mut server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        // 先泵一次让主线程「就绪」（否则 CMD 会按设计等 ready）。
        server.pump(|_, _| Ok("warm".to_string()));
        c.write_all(b"CMD scene.count\n").unwrap();
        // 不泵：网络线程等 500ms 后回 ERR 并标废弃。
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(
            line.starts_with("ERR 主线程未在 500ms 内回执"),
            "应先收到超时 ERR，实际 {line:?}"
        );
        // 主线程现在才来泵：这条请求已作废，不能再执行。
        let mut calls = Vec::new();
        server.pump(|name, _| {
            calls.push(name.to_string());
            Ok("late".to_string())
        });
        assert!(
            calls.is_empty(),
            "已回 ERR 的命令之后被偷偷执行了：{calls:?}"
        );
        // 连接仍然可用，新命令能正常执行并拿回执。
        c.write_all(b"CMD scene.count\n").unwrap();
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while seen.is_empty() && Instant::now() < deadline {
            server.pump(|name, _| {
                seen.push(name.to_string());
                Ok("fresh".to_string())
            });
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(seen, vec!["scene.count".to_string()]);
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "OK fresh");
    }

    /// 🔴 **读超时不能丢掉已读到的半行**：慢客户端/分段写（中间停顿 >200ms 读超时）的命令必须照常执行。
    ///
    /// 存在理由（2026-12-15 复核 F-03）：旧实现每轮 loop 开头 `line.clear()`，而 `read_line`
    /// 在 200ms 读超时出错时已读到的半行还留在 `line` 里 ⇒ 后半行到达时只读到残片，命令被拆坏。
    ///
    /// 反向验证：把 `serve_conn` 里 `LineRead::Timeout` 分支的"保留半行"注释行换成
    /// `pending.clear();`（即旧行为）⇒ 本判据红（命令永远等不到回执）。
    #[test]
    fn aipc_slow_fragmented_command_survives_read_timeout() {
        let mut server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        server.pump(|_, _| Ok("warm".to_string())); // 让主线程就绪
        // 先写半行（无换行），停 400ms（> 200ms 读超时），再补换行。
        c.write_all(b"CMD scene.count").unwrap();
        thread::sleep(Duration::from_millis(400));
        c.write_all(b"\n").unwrap();
        let mut seen = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(2);
        while seen.is_empty() && Instant::now() < deadline {
            server.pump(|name, _| {
                seen.push(name.to_string());
                Ok("frag".to_string())
            });
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            seen,
            vec!["scene.count".to_string()],
            "分段写（中间 >200ms 超时）的命令必须完整收到，不能丢半行"
        );
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "OK frag");
    }

    /// 单行超过 `MAX_LINE_BYTES` 必须回 ERR 并断开（不给无界内存）。
    ///
    /// 反向验证：把 `MAX_LINE_BYTES` 放大到 `16 * 1024 * 1024` ⇒ 32KB 的垃圾行不再触发上限，
    /// 服务端不回 ERR（客户端读超时），本判据红。
    #[test]
    fn aipc_overlong_line_is_rejected_with_err() {
        let _server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", _server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        // 固定 32KB（> 默认 16KB 上限，但远小于 16MB 放大值）⇒ 判据不随常量自动"适配"。
        let junk = vec![b'x'; 32 * 1024];
        let _ = c.write_all(&junk);
        line.clear();
        r.read_line(&mut line).unwrap();
        assert!(
            line.starts_with("ERR 命令行超过"),
            "超长行应回 ERR 并断开，实际 {line:?}"
        );
    }

    /// 上报包格式（纯函数）：`tel.frame` / `tel.scene` 两行固定字段、每个 token 都是 `key=value`。
    #[test]
    fn telemetry_frame_format_is_machine_readable() {
        let f = TelemetryFrame {
            fps: 143.24,
            frame_us: 6980,
            sim_time: 12.34,
            edit_mode: false,
            sim_paused: true,
            time_scale: 0.5,
            entities: 257,
            selected: 2,
            primary: Some(3),
            undo_past: 5,
            undo_future: 2,
            player_world: [62.0, 0.0, -134.0],
            filter: "editable",
            gizmo: "translate",
            scroll: 0,
            rows: 12,
            sel_row: Some(0),
            matched: 20,
        };
        let text = f.format();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert_eq!(
            lines[0],
            "tel.frame fps=143.2 frame_us=6980 t=12.34 mode=play sim=paused scale=0.50"
        );
        assert_eq!(
            lines[1],
            "tel.scene entities=257 sel=2 primary=#3 undo=5/2 world=(62.00,0.00,-134.00) filter=editable gizmo=translate scroll=0 rows=12 sel_row=#0 matched=20"
        );
        for l in &lines {
            let mut toks = l.split_whitespace();
            assert!(
                toks.next().is_some_and(|t| t.starts_with("tel.") && !t.contains('=')),
                "行首应为 tel.<类型>：{l}"
            );
            for tok in toks {
                assert!(tok.contains('='), "每个 token 必须是 key=value：{tok:?} 于 {l}");
            }
        }
        // 无选中 ⇒ primary=-；编辑态 ⇒ mode=edit / sim=running
        let g = TelemetryFrame {
            edit_mode: true,
            sim_paused: false,
            primary: None,
            ..f
        };
        let t2 = g.format();
        assert!(t2.contains("mode=edit sim=running"), "{t2}");
        assert!(t2.contains("primary=- "), "{t2}");
    }

    /// `pick.at` 回执 → `tel.pick` 行：命中 / 未命中 / 非 pick 回执不产行。
    #[test]
    fn pick_reply_maps_to_telemetry_line() {
        assert_eq!(
            pick_telemetry_from_reply("picked #3 t=0.412").as_deref(),
            Some("tel.pick hit=#3 t=0.412")
        );
        assert_eq!(
            pick_telemetry_from_reply("picked none").as_deref(),
            Some("tel.pick hit=none")
        );
        assert_eq!(pick_telemetry_from_reply("pong"), None);
        assert_eq!(pick_telemetry_from_reply("picked weird"), None);
    }

    /// 🔴 多行上报负载：一次 `push_telemetry` 的每一行各写一条 `TEL`（空行丢弃），顺序不变。
    ///
    /// 反向验证：把 `aipc.rs` 的 `if true { // telemetry_split_lines` 改成 `if false {`
    /// ⇒ 整包挤成一条 `TEL tel.frame ...\ntel.scene ...`，客户端读到的第二行是空行/缺行，本判据红。
    #[test]
    fn telemetry_multiline_payload_sends_each_line_in_order() {
        let server = AiServer::start(0).expect("应能绑定");
        let addr = format!("127.0.0.1:{}", server.port);
        let mut c = Client::connect(&addr).expect("应能连上");
        c.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut r = BufReader::new(c.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap(); // HELLO
        c.write_all(b"SUB\n").unwrap();
        line.clear();
        r.read_line(&mut line).unwrap(); // OK subscribed
        assert!(line.starts_with("OK"), "{line:?}");
        server.push_telemetry("tel.frame fps=60.0\n\ntel.scene entities=1\n");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "TEL tel.frame fps=60.0", "{line:?}");
        line.clear();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "TEL tel.scene entities=1", "{line:?}");
    }

    /// 第 67 批（E3 AI 控制面）：上报 `tel.scene` 带 `filter=` / `gizmo=`，AI 调完第 66 批的无参
    /// 循环切换后能从上报里读到当前口径与模式。
    ///
    /// 反向验证：把 `aipc.rs` 里 format 参数的 `self.gizmo,` 改成 `"bogus",`
    /// ⇒ 断言红。
    #[test]
    fn telemetry_reports_tree_filter_and_gizmo_mode() {
        let f = TelemetryFrame {
            fps: 60.0,
            frame_us: 16666,
            sim_time: 1.0,
            edit_mode: true,
            sim_paused: false,
            time_scale: 1.0,
            entities: 3,
            selected: 1,
            primary: Some(1),
            undo_past: 0,
            undo_future: 0,
            player_world: [0.0, 0.0, 0.0],
            filter: "all",
            gizmo: "rotate",
            scroll: 0,
            rows: 8,
            sel_row: Some(1),
            matched: 3,
        };
        let text = f.format();
        assert!(text.contains("filter=all"), "缺少 filter 字段：{text}");
        assert!(text.contains("gizmo=rotate"), "缺少 gizmo 字段：{text}");
    }

    /// 第 69 批（E3 AI 控制面）：上报 `tel.scene` 带场景树窗口 `scroll=` / `rows=` / `sel_row=`，
    /// AI 据此判断主选中是否在当前可见行区间（`scroll <= sel_row < scroll + rows`）。
    ///
    /// 反向验证：把 `aipc.rs` 里 format 参数的 `self.rows,` 改成 `0usize,`
    /// ⇒ 断言红。
    #[test]
    fn telemetry_reports_editor_tree_window() {
        let f = TelemetryFrame {
            fps: 60.0,
            frame_us: 16666,
            sim_time: 1.0,
            edit_mode: true,
            sim_paused: false,
            time_scale: 1.0,
            entities: 3,
            selected: 1,
            primary: Some(1),
            undo_past: 0,
            undo_future: 0,
            player_world: [0.0, 0.0, 0.0],
            filter: "all",
            gizmo: "rotate",
            scroll: 2,
            rows: 10,
            sel_row: Some(4),
            matched: 30,
        };
        let text = f.format();
        assert!(
            text.contains("scroll=2 rows=10 sel_row=#4"),
            "缺少树窗口字段：{text}"
        );
        // 无选中 / 被过滤掉 ⇒ sel_row=-
        let g = TelemetryFrame { sel_row: None, ..f };
        assert!(g.format().contains("sel_row=-"), "sel_row 应为 -：{}", g.format());
    }


    /// 第 73 批（E3 AI 控制面）：资产面板状态行 `tel.asset`（面板存在时随上报包追加）：
    /// page/pages/total/sel/filtered 五项，AI 不必用会清过滤的写入口去探面板状态。
    ///
    /// 反向验证：把 `aipc.rs` 里 `asset_telemetry_line` 的
    /// `if filtered { 1 } else { 0 }` 改成 `0` ⇒ filtered=1 断言红。
    #[test]
    fn telemetry_reports_asset_panel_state() {
        assert_eq!(
            asset_telemetry_line(1, 8, 3, 12, 5, true),
            "tel.asset page=1 per=8 pages=3 total=12 sel=5 filtered=1"
        );
        assert_eq!(
            asset_telemetry_line(0, 8, 1, 0, 0, false),
            "tel.asset page=0 per=8 pages=1 total=0 sel=0 filtered=0"
        );
        // 每一段仍是 key=value，行首 tel.asset
        let line = asset_telemetry_line(2, 4, 4, 30, 9, false);
        assert!(line.starts_with("tel.asset "), "行首应为 tel.asset：{line}");
        for tok in line.split_whitespace().skip(1) {
            assert!(tok.contains('='), "不是 key=value：{tok:?} 于 {line}");
        }
        // app_update 的 AIPC 上报块真的接了这行（面板存在才追加）
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.contains("asset_telemetry_line(")
                && upd.contains("if let Some(b) = self.asset_browser.as_ref()"),
            "上报块没接 tel.asset"
        );
    }


    /// 第 78 批（E3 AI 控制面）：上报 `tel.scene` 追加 `matched=`（当前过滤口径下的树行总数），
    /// 配合 `scroll=`/`rows=` 可判断下面还压着多少行（`scroll + rows < matched`）。
    ///
    /// 反向验证：把 `aipc.rs` 里 format 参数的 `self.matched,` 改成 `0usize,`
    /// ⇒ matched 断言红。
    #[test]
    fn telemetry_reports_matched_tree_rows() {
        let f = TelemetryFrame {
            fps: 60.0,
            frame_us: 16666,
            sim_time: 1.0,
            edit_mode: true,
            sim_paused: false,
            time_scale: 1.0,
            entities: 9,
            selected: 1,
            primary: Some(1),
            undo_past: 0,
            undo_future: 0,
            player_world: [0.0, 0.0, 0.0],
            filter: "editable",
            gizmo: "translate",
            scroll: 4,
            rows: 10,
            sel_row: Some(5),
            matched: 17,
        };
        let text = f.format();
        assert!(
            text.contains(" scroll=4 rows=10 sel_row=#5 matched=17"),
            "树窗口字段不完整：{text}"
        );
        assert!(text.contains("filter=editable"), "{text}");
        // 上报构造要填真实总行数（不是常量）
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.contains("matched: rows_now.len(),"),
            "上报块没把过滤后的树总行数填进 matched"
        );
    }


    /// 第 83 批（E3 AI 控制面）：`tel.asset` 补 `per=` 每屏条数——配合 page/pages/total 能算
    /// 当前屏的条目区间 `page*per .. min(total, (page+1)*per)`。
    ///
    /// 反向验证：把 `aipc.rs` 里 `asset_telemetry_line` 的格式串 `per={per}` 改成 `per=0`
    /// ⇒ per 断言红。
    #[test]
    fn telemetry_reports_asset_page_size() {
        let line = asset_telemetry_line(2, 25, 5, 108, 51, false);
        assert_eq!(
            line,
            "tel.asset page=2 per=25 pages=5 total=108 sel=51 filtered=0"
        );
        // 每屏数就是面板自己的 per_page（不是固定 8）
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.contains("b.per_page(),"),
            "tel.asset 没把面板每屏数填进 per="
        );
    }


}
