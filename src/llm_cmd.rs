//! LLM 战时指挥官（la llama.cpp llama-server，零第三方依赖）。
//!
//! v3（2026-08-23）：红蓝各一个**独立上下文窗口**（各自保留最近 4 轮"态势→决策"记忆，
//! 互不共享）——AI 自己跟自己博弈；每次决策追加写入 data/llm_decisions.jsonl
//! （数据集采集：微调训练对的原始语料）。玩家无敌观战，兵力先耗尽方判负，
//! 10 秒自动重置（游戏侧逻辑）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LlmOrder {
    Assault,
    Hold,
    FlankL,
    FlankR,
    Regroup,
}

impl LlmOrder {
    pub fn label(&self) -> &'static str {
        match self {
            LlmOrder::Assault => "Assault",
            LlmOrder::Hold => "Hold",
            LlmOrder::FlankL => "FlankL",
            LlmOrder::FlankR => "FlankR",
            LlmOrder::Regroup => "Regroup",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CompanyCmd {
    pub order: LlmOrder,
    pub x: f32,
    pub z: f32,
}

/// 一侧的独立上下文状态（**整块**放在一把锁里）：态势 + 最新决策 + 轮回记忆 + 回合代号。
///
/// 🔴 存在理由（2026-12-15 复核 F-04）：此前拆成 `epoch`（原子）+ `situation` / `n_companies` /
/// `latest` / `history` 四把锁，于是 `decide_side` 的「校验 epoch → 写 latest/history」与
/// `clear_orders` 的「清 latest/history → epoch+1」不在同一临界区：旧回合在途响应可在重置后
/// 写回新局；`push_*` 的态势与编制数也可能被读到一旧一新。收拢成一把锁后，读快照、
/// 校验+提交、回合重置各自都是原子的。
struct SideState {
    /// 回合代号：`clear_orders` 每增一次，**在途请求的返回值据此作废**
    /// （2026-10-19 外部复核第 6 条：回合重置后，上一轮还在飞的 HTTP 响应会把旧命令写回新局）。
    epoch: u64,
    situation: String,
    n_companies: usize,
    latest: Option<Vec<CompanyCmd>>,
    history: Vec<(String, String)>, // (态势, 决策) 最近 4 轮
}

struct SideCtx {
    state: Mutex<SideState>,
}

impl SideCtx {
    fn new() -> Self {
        Self {
            state: Mutex::new(SideState {
                epoch: 0,
                situation: String::new(),
                n_companies: 3,
                latest: None,
                history: Vec::new(),
            }),
        }
    }

    /// 取锁；锁被 poison 后也恢复（`into_inner`）—— 全模块统一的策略（此前各处 `if let Ok`
    /// 静默丢状态，语义不一致，见 2026-12-15 复核 F-12）。
    fn lock(&self) -> std::sync::MutexGuard<'_, SideState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 取一个**原子快照**（回合代号, 态势, 编制数, 历史）。`decide_side` 请求前读它。
    fn snapshot(&self) -> (u64, String, usize, Vec<(String, String)>) {
        let s = self.lock();
        (
            s.epoch,
            s.situation.clone(),
            s.n_companies,
            s.history.clone(),
        )
    }

    /// 提交一份决策（`decide_side` 收到响应后调用）：`epoch` 与当前回合不一致 ⇒ 返回 `false`
    /// 且**不写任何东西**（丢弃在途旧决策）。校验与写入在同一把锁内，与 `clear_orders` 互斥。
    fn commit_decision(
        &self,
        epoch: u64,
        cmds: &[CompanyCmd],
        situation: &str,
        content: &str,
    ) -> bool {
        let mut s = self.lock();
        if s.epoch != epoch {
            return false;
        }
        s.latest = Some(cmds.to_vec());
        s.history.push((situation.to_string(), content.to_string()));
        while s.history.len() > 4 {
            s.history.remove(0);
        }
        true
    }
}

struct Shared {
    red: SideCtx,
    blue: SideCtx,
    stopped: AtomicBool,
}

pub struct LlmCommander {
    shared: Arc<Shared>,
    /// HTTP 指挥线程的句柄（`spawn` 时存下）。
    /// 🔴 2026-09-23 复查（编译器判定）：**没有任何地方 join 它** —— 线程靠 `Shared::stopped`
    /// 标志自行退出，进程结束时由 OS 回收；句柄保留是为了将来在 `Drop` 里做优雅 join
    /// （当前没有这个 Drop）。⚠️ 因此进程退出时该线程可能正在写 `data/llm_*.jsonl`。
    #[allow(dead_code)]
    handle: Option<std::thread::JoinHandle<()>>,
}

// ============================================================
// 迷你 JSON 解析（保留 v2 实现）
// ============================================================
// 解析器完整实现保留（2026-09-26 编译器复查：Bool 分支已被 `Json::as_bool` 读到 ⇒ 压制已删）
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_arr(&self) -> Option<&Vec<Json>> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    /// 嵌套深度（进 `obj`/`arr` 时 +1，出来 -1）。
    ///
    /// 🔴 **必须有上界**（2026-10-15，外部复核指出，已对着代码确认）：
    /// `value → obj/arr → value` 是**无限递归**，畸形输入（一万个 `[`）直接**栈溢出 abort**
    /// —— 而这是一个会被喂**不可信输入**的解析器：LLM 的响应、以及
    /// `assets.rs::parse_glb` 里 GLB 的 JSON chunk。
    depth: usize,
}

/// JSON 嵌套深度上限。glTF 的节点树通常 ≤10 层，LLM 的战术 JSON 只有 2~3 层
/// ⇒ 64 是"远超正常、又远低于爆栈"的位置。
const MAX_JSON_DEPTH: usize = 64;

pub fn parse_json_fn(s: &str) -> Result<Json, String> {
    let mut p = P { s: s.as_bytes(), i: 0, depth: 0 };
    let v = p.value()?;
    p.ws();
    if p.i != p.s.len() {
        return Err(format!("JSON 尾部多余字符 @{}", p.i));
    }
    Ok(v)
}

impl<'a> P<'a> {
    fn ws(&mut self) {
        while self.i < self.s.len()
            && (self.s[self.i] == b' ' || self.s[self.i] == b'\t' || self.s[self.i] == b'\n' || self.s[self.i] == b'\r')
        {
            self.i += 1;
        }
    }
    fn value(&mut self) -> Result<Json, String> {
        self.ws();
        let c = *self.s.get(self.i).ok_or("JSON 意外结束")?;
        match c {
            b'{' => self.obj(),
            b'[' => self.arr(),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.lit("true", Json::Bool(true)),
            b'f' => self.lit("false", Json::Bool(false)),
            b'n' => self.lit("null", Json::Null),
            b'-' | b'0'..=b'9' => self.num(),
            _ => Err(format!("JSON 意外字符 '{}'", c as char)),
        }
    }
    fn lit(&mut self, lit: &str, v: Json) -> Result<Json, String> {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            Ok(v)
        } else {
            Err("JSON 字面量错误".into())
        }
    }
    fn num(&mut self) -> Result<Json, String> {
        let st = self.i;
        while self.i < self.s.len()
            && (self.s[self.i].is_ascii_digit()
                || self.s[self.i] == b'-'
                || self.s[self.i] == b'+'
                || self.s[self.i] == b'.'
                || self.s[self.i] == b'e'
                || self.s[self.i] == b'E')
        {
            self.i += 1;
        }
        let txt = String::from_utf8_lossy(&self.s[st..self.i]).to_string();
        // 🔴 标准库 `f64::from_str` 对 `"1e500"` 返回 **Ok(inf)** 而不是 Err
        // （2026-10-19 外部复核第 6 条，已确认）：非有限值一旦进 `Json::Num`，
        // 下游（含共用本解析器的 `assets.rs`）就会拿到 inf/NaN ⇒ 必须在这里拒绝。
        txt.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(Json::Num)
            .ok_or_else(|| "JSON 数字解析失败或溢出（必须是有限值）".to_string())
    }
    /// 读 4 位十六进制转义数字（`\uXXXX` 的那 4 位）。
    fn hex4(&mut self) -> Result<u32, String> {
        let rem = self.s.get(self.i..self.i + 4).ok_or("unicode 转义截断")?;
        let h = String::from_utf8_lossy(rem).to_string();
        self.i += 4;
        u32::from_str_radix(&h, 16).map_err(|_| "unicode 转义非法".to_string())
    }

    fn string(&mut self) -> Result<String, String> {
        self.i += 1;
        // 🔴 **按字节收集，最后统一按 UTF-8 解码**（2026-10-15，外部复核指出，已确认）。
        //
        // 原写法是 `out.push(c as char)`（`out` 是 `String`）—— 而 `c` 是 **`u8`**。
        // `u8 as char` 把每个字节当成**独立的 Unicode 码点** `U+0080..U+00FF`（Latin-1），
        // **不是** UTF-8 解码。于是一个汉字（3 字节，如 `硫` = E7 A1 AB）
        // 会被拆成 `ç¡«` 三个字符 ⇒ **凡是 JSON 里的非 ASCII 文本全部乱码**。
        //
        // 影响面**不止 LLM**：`assets.rs::parse_glb` 也用这个解析器读 GLB 的 JSON chunk
        // ⇒ **GLB 里的中文节点名/材质名同样会变成乱码**。
        //
        // 为什么此前没被发现：唯一带非 ASCII 的用例是模糊测试
        // `json_parser_never_panics_on_mutated_input`，它**只断言"不 panic"**、
        // 从不校验解析出来的值 ⇒ 乱码照样通过（教训 14「恒真的断言等于没写」的形态）。
        //
        // 改成收 `Vec<u8>` 还顺带修好一件事：**非法 UTF-8 现在会报错**，
        // 而不是像以前那样"总能解析成功、只是内容是错的"。
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.s.get(self.i).ok_or("字符串未闭合")?;
            self.i += 1;
            if c == b'"' {
                break;
            }
            if c == b'\\' {
                let e = *self.s.get(self.i).ok_or("转义未闭合")?;
                self.i += 1;
                let ch = match e {
                    b'n' => '\n',
                    b't' => '\t',
                    b'r' => '\r',
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'u' => {
                        // 🔴 **必须支持代理对**（2026-10-15 补）：JSON 用 `\uD800..\uDBFF`
                        // 紧跟 `\uDC00..\uDFFF` 表示 BMP 之外的码点（emoji、部分汉字）。
                        // 原实现只读 4 位就 `char::from_u32` —— 对高代理项直接返回 None
                        // ⇒ 凡是带 emoji 的 LLM 响应、带 emoji 的 GLB 名字**整条解析失败**。
                        let hi = self.hex4()?;
                        if (0xD800..0xDC00).contains(&hi) {
                            // 高代理项：**必须**紧跟 `\uDC00..\uDFFF`
                            if self.s.get(self.i) != Some(&b'\\') || self.s.get(self.i + 1) != Some(&b'u') {
                                return Err("高代理项后面没有跟低代理项".into());
                            }
                            self.i += 2;
                            let lo = self.hex4()?;
                            if !(0xDC00..0xE000).contains(&lo) {
                                return Err("低代理项不在 DC00..DFFF 区间".into());
                            }
                            let cp = 0x1_0000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                            char::from_u32(cp).ok_or("代理对还原出的码点非法")?
                        } else if (0xDC00..0xE000).contains(&hi) {
                            // 孤立的低代理项：JSON 里非法
                            return Err("孤立的低代理项".into());
                        } else {
                            char::from_u32(hi).ok_or("unicode 码点非法")?
                        }
                    }
                    _ => return Err("未知转义".into()),
                };
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            } else if c < 0x20 {
                return Err("控制字符非法".into());
            } else {
                // 原样收字节（多字节字符的后续字节也走这里）—— 解码留到最后统一做
                out.push(c);
            }
        }
        String::from_utf8(out).map_err(|_| "JSON 字符串不是合法 UTF-8".into())
    }
    /// 进/出 `obj_inner` 的深度守卫（见 `P::depth` 与 `MAX_JSON_DEPTH`）。
    fn obj(&mut self) -> Result<Json, String> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            self.depth -= 1;
            return Err(format!("JSON 嵌套超过 {MAX_JSON_DEPTH} 层"));
        }
        let r = self.obj_inner();
        self.depth -= 1;
        r
    }
    fn obj_inner(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut kv = Vec::new();
        loop {
            self.ws();
            if *self.s.get(self.i).ok_or("对象未闭合")? == b'}' {
                self.i += 1;
                break;
            }
            let k = self.string()?;
            self.ws();
            if *self.s.get(self.i).ok_or("缺少冒号")? != b':' {
                return Err("缺少冒号".into());
            }
            self.i += 1;
            let v = self.value()?;
            kv.push((k, v));
            self.ws();
            match *self.s.get(self.i).ok_or("对象未闭合")? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    break;
                }
                _ => return Err("对象分隔符错误".into()),
            }
        }
        Ok(Json::Obj(kv))
    }
    /// 同 `obj`：深度守卫 + 真正的实现。
    fn arr(&mut self) -> Result<Json, String> {
        self.depth += 1;
        if self.depth > MAX_JSON_DEPTH {
            self.depth -= 1;
            return Err(format!("JSON 嵌套超过 {MAX_JSON_DEPTH} 层"));
        }
        let r = self.arr_inner();
        self.depth -= 1;
        r
    }
    fn arr_inner(&mut self) -> Result<Json, String> {
        self.i += 1;
        let mut items = Vec::new();
        loop {
            self.ws();
            if *self.s.get(self.i).ok_or("数组未闭合")? == b']' {
                self.i += 1;
                break;
            }
            let v = self.value()?;
            items.push(v);
            self.ws();
            match *self.s.get(self.i).ok_or("数组未闭合")? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    break;
                }
                _ => return Err("数组分隔符错误".into()),
            }
        }
        Ok(Json::Arr(items))
    }
}

// ============================================================
// 最小 HTTP/1.1 客户端（POST，超时可控）
// ============================================================
fn http_post_json(url: &str, body: &str, timeout: Duration) -> Result<String, String> {
    let (host, port, path) = parse_url(url)?;
    let addr = format!("{host}:{port}");
    let tcp = std::net::TcpStream::connect_timeout(
        &addr.parse().map_err(|e| format!("地址解析失败 {addr}: {e}"))?,
        timeout,
    )
    .map_err(|e| format!("连接 {addr} 失败: {e}"))?;
    let _ = tcp.set_read_timeout(Some(timeout));
    // 写超时原来没设（请求体小、TCP 缓冲装得下就不会阻塞，但两边不对称没道理）
    let _ = tcp.set_write_timeout(Some(timeout));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let mut stream = tcp;
    {
        use std::io::Write;
        // 🔴 2026-09-23 复查：这里原来 `let _ = stream.write_all(..)` —— **写失败被丢掉**，
        // 紧接着 read 拿到空 body，最终报出来的是"JSON 解析失败"，指不到真凶（连接被重置/对端拒收）。
        stream
            .write_all(req.as_bytes())
            .and_then(|()| stream.flush())
            .map_err(|e| format!("写请求到 {addr} 失败: {e}"))?;
    }
    let mut buf = Vec::new();
    {
        use std::io::Read;
        // 读失败（含读超时）同样不能再吞：半截 body 送进 JSON 解析只会得到误导性的错误
        // 有界读取：多读 1 字节用来判定"是否超限"
        (&stream)
            .take(MAX_RESPONSE_BYTES as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读 {addr} 响应失败: {e}"))?;
    }
    if buf.len() > MAX_RESPONSE_BYTES {
        return Err(format!(
            "响应体超过上限 {MAX_RESPONSE_BYTES} 字节（拒绝继续读取，防内存耗尽）"
        ));
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    // 🔴 **必须校验状态行与头终止符**（2026-10-19 外部复核第 6 条，已确认）：
    // 旧实现找不到 `\r\n\r\n` 时把 `body_start` 回退成 0 ⇒ **把 HTTP 状态行当正文**喂给 JSON
    // 解析（报出来的是"JSON 解析失败"，指不到真凶）；也从不检查状态码（500 的错误响应会被当正文）。
    let Some(hdr_end) = text.find("\r\n\r\n") else {
        return Err("HTTP 响应缺少头终止符（\\r\\n\\r\\n），无法解析".to_string());
    };
    let head = &text[..hdr_end];
    let status_line = head.lines().next().unwrap_or("");
    let status = status_line.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("HTTP 状态非 200（{status_line}）"));
    }
    let body = &text[hdr_end + 4..];
    // 分块传输（Transfer-Encoding: chunked）：本地中继/部分服务端会用，必须解码
    let chunked = head.to_ascii_lowercase().contains("transfer-encoding: chunked");
    if chunked {
        return decode_chunked(body).map_err(|e| format!("chunked 解码失败: {e}"));
    }
    Ok(body.to_string())
}

/// 极简 chunked 解码（`<hex-size>[;ext]\r\n<data>\r\n` … `0\r\n\r\n`）。
fn decode_chunked(mut body: &str) -> Result<String, String> {
    let mut out = String::new();
    loop {
        let Some(nl) = body.find("\r\n") else {
            return Err("块大小行缺少 CRLF".to_string());
        };
        let size_txt = body[..nl].split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_txt, 16).map_err(|e| format!("块大小非法 {size_txt}: {e}"))?;
        body = &body[nl + 2..];
        if size == 0 {
            return Ok(out);
        }
        if body.len() < size {
            return Err("块数据截断".to_string());
        }
        out.push_str(&body[..size]);
        body = &body[size..];
        // 每块数据后必须跟 CRLF
        if let Some(rest) = body.strip_prefix("\r\n") {
            body = rest;
        } else {
            return Err("块数据后缺少 CRLF".to_string());
        }
    }
}

const DEFAULT_PATH: &str = "/v1/chat/completions";

/// 🔴 **响应体上限**（2026-10-19 自查发现，随手修）：`read_to_end` 原来没有上限 ——
/// 端点异常或被中间人利用时可以无限推流 ⇒ 进程内存被吃穿（本机 12GB，游戏还要跑 GPU 资源）。
/// 8MB 足够容纳任何合理的指挥 JSON（实测响应 < 8KB）。
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

fn parse_url(url: &str) -> Result<(String, u16, String), String> {
    let url = url.trim();
    // 🔴 2026-09-23 复查：`https://` 原来被 `trim_start_matches` **静默去掉** ⇒ 对 TLS 端点
    // 按明文 HTTP 发到 **80 端口**（本仓是零依赖客户端，没有 TLS 实现）。
    // 用户把 DeepSeek 的 https 端点填进 `RV3D_LLM` 只会得到一串看不出原因的失败 —— 现在直接拒绝，
    // 并在错误信息里说清"该填什么"（本地/内网明文端点，例如 `RV3D_LLM=1` 的 127.0.0.1:8080）。
    if url.starts_with("https://") {
        return Err(
            "不支持 https://（本仓 HTTP 客户端零依赖、无 TLS）。请填明文端点，\
             例如本地中继 http://127.0.0.1:8080（RV3D_LLM=1 即用这个）"
                .to_string(),
        );
    }
    let rest = url.trim_start_matches("http://");
    let (hp, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, DEFAULT_PATH.to_string()),
    };
    let (host, port) = match hp.rsplit_once(':') {
        Some((h, p)) => (h.to_string(), p.parse::<u16>().map_err(|e| format!("端口非法: {e}"))?),
        None => (hp.to_string(), 80),
    };
    let path = if path.is_empty() { DEFAULT_PATH.to_string() } else { path };
    // 🔴 请求行注入防线（2026-10-19 自查）：`path` 直接拼进 `POST {path} HTTP/1.1`，
    // 若含 CR/LF 就能**插出额外请求头/请求体**（虽然 URL 来自用户自己的环境变量，
    // 但"来自环境变量"不等于"一定合法"——本仓在解析类缺陷上已经栽过多次）。
    if path.contains(['\r', '\n']) {
        return Err("URL 路径里含换行（CR/LF），拒绝构造请求".to_string());
    }
    Ok((host, port, path))
}

// ============================================================
// 提示词与校验
// ============================================================
fn system_prompt() -> &'static str {
    "You are a modern infantry battalion commander. You receive a battle situation JSON and must issue one order per company.\nRules:\n- Output STRICT JSON only. No explanation, no thinking, no code fences.\n- order is one of: Assault Hold FlankL FlankR Regroup.\n- x z are world coordinates in [-270, 270].\n- One command per company, count must match the situation.\nExample input: {\"companies\":[{\"id\":0,\"strength\":30,\"x\":100,\"z\":-50}]}\nExample output: {\"companies\":[{\"order\":\"Assault\",\"x\":120,\"z\":-30}]}"
}

pub fn parse_company_cmds(content: &str, n_companies: usize) -> Result<Vec<CompanyCmd>, String> {
    let json = parse_json_fn(content).map_err(|e| format!("JSON 解析失败: {e}"))?;
    let arr = json.get("companies").and_then(|j| j.as_arr()).ok_or("缺少 companies 数组")?;
    if arr.is_empty() {
        return Err("companies 为空".into());
    }
    if arr.len() != n_companies {
        return Err(format!("companies 数量 {} != {}", arr.len(), n_companies));
    }
    let mut out = Vec::with_capacity(n_companies);
    for (i, item) in arr.iter().enumerate() {
        let order_s = item.get("order").and_then(|j| j.as_str()).ok_or(format!("连 {i} 缺 order"))?;
        let order = match order_s {
            "Assault" => LlmOrder::Assault,
            "Hold" => LlmOrder::Hold,
            "FlankL" => LlmOrder::FlankL,
            "FlankR" => LlmOrder::FlankR,
            "Regroup" => LlmOrder::Regroup,
            _ => return Err(format!("连 {i} order 非法: {order_s}")),
        };
        let x = item.get("x").and_then(|j| j.as_f64()).ok_or(format!("连 {i} 缺 x"))?;
        let z = item.get("z").and_then(|j| j.as_f64()).ok_or(format!("连 {i} 缺 z"))?;
        if !(x.is_finite() && z.is_finite()) || x.abs() > 270.0 || z.abs() > 270.0 {
            return Err(format!("连 {i} 目标点越界: ({x:.1},{z:.1})"));
        }
        out.push(CompanyCmd { order, x: x as f32, z: z as f32 });
    }
    Ok(out)
}

/// JSON 字符串转义（嵌入 HTTP body 用）
fn json_escape(s: &str) -> String {
    // 🔴 **`< 0x20` 的全部控制字符都要转义**（2026-10-19 外部复核第 6 条，已确认）：
    // 旧实现只处理 `\n`/`\r`/`\t`，其余控制字符（`\x08`/`\x0c`/`\x1b`…）原样输出，
    // 而本文件的 `P::string` 严格拒绝 `c < 0x20` ⇒ **转义结果喂不回自己的解析器**。
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}



/// 数据集落盘：data/llm_decisions.jsonl（每轮决策一条；accepted=false 亦记录，供负样本筛选）
fn log_decision(side: &str, situation: &str, decision: &str, accepted: bool, note: &str) {
    let line = format!(
        "{{\"side\":\"{side}\",\"accepted\":{accepted},\"note\":\"{}\",\"situation\":\"{}\",\"decision\":\"{}\"}}",
        json_escape(note),
        json_escape(situation),
        json_escape(decision)
    );
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("data/llm_decisions.jsonl")
    {
        use std::io::Write;
        if let Err(e) = writeln!(f, "{line}") {
            log::warn!("llmcmd: 数据集写入失败: {e}");
        }
    }
}

// ============================================================
// 指挥官线程（红蓝双侧独立上下文）
// ============================================================
/// **从 llama-server 的响应体里取出「要当作决策解析」的那段文本**（纯函数，可单测）。
///
/// 🔴 存在理由（2026-10-15，外部复核指出 B9，已确认）：原实现在 `decide_side` 里内联，
/// 把 `content`（决策）与 `reasoning_content`（推理过程）**拼成一个串**再跨段截取：
/// ```text
/// Some(format!("{c}\n{r}"))      // c 在前、r 在后
/// let b = content.find('{');      // ← c 的第一个 {
/// let e = content.rfind('}');     // ← 【r 的最后一个 }】只要 r 里有 }
/// content[b..=e]                  // ⇒ 截出的串 = c + "\n" + r 的尾巴
/// ```
/// 推理模型在 `reasoning_content` 里写**任何**带 `}` 的临时片段（JSON 片段、代码块）都会中招
/// ⇒ 拼出来的串带着多余尾巴 ⇒ `parse_company_cmds` 失败 ⇒ **决策被拒**。
///
/// 修法：**不拼接**。优先用 `content`；只有它为空白时才回退到 `reasoning_content`。
/// 截取 `{}` 那段仍然保留 —— 它现在只面对**单一来源**（例如模型用 markdown 围栏
/// 把 JSON 包起来），跨段错位的前提已经不存在。
pub(crate) fn pick_decision_text(resp: &str) -> String {
    let content = parse_json_fn(resp)
        .ok()
        .and_then(|j| {
            let msg = j.get("choices")?.as_arr()?.first()?.get("message")?;
            let c = msg
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .trim();
            let r = msg
                .get("reasoning_content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .trim();
            // 优先 content；只有在它为空时才回退 —— **绝不把两者拼起来**
            Some(if c.is_empty() { r.to_string() } else { c.to_string() })
        })
        .unwrap_or_default();
    let content = content.replace("\r\n", "\n");
    let (b, e) = (content.find('{'), content.rfind('}'));
    match (b, e) {
        (Some(b), Some(e)) if e > b => content[b..=e].to_string(),
        _ => content.trim().to_string(),
    }
}

fn decide_side(side: &SideCtx, name: &str, url: &str) {
    // 请求发出前记下回合代号：返回时若已变（回合重置过）⇒ 本份决策属于上一轮，必须丢弃
    // （一次锁内取完整快照：态势 / 编制数 / 历史与 epoch 必须是同一回合的）。
    let (epoch, situation, n, history) = side.snapshot();
    if situation.trim().is_empty() {
        return;
    }
    // messages：system + 历史轮回（自身上下文窗口）+ 最新态势
    let mut msgs = format!("{{\"role\":\"system\",\"content\":\"{}\"}},", json_escape(system_prompt()));
    for (h_s, h_d) in &history {
        msgs.push_str(&format!(
            "{{\"role\":\"user\",\"content\":\"{}\"}},{{\"role\":\"assistant\",\"content\":\"{}\"}},",
            json_escape(h_s),
            json_escape(h_d)
        ));
    }
    msgs.push_str(&format!(
        "{{\"role\":\"user\",\"content\":\"{}\"}}",
        json_escape(&situation)
    ));
    let body = format!(
        "{{\"model\":\"local\",\"temperature\":0.4,\"max_tokens\":600,\"no_think\":true,\"messages\":[{msgs}]}}"
    );
    // 原来写成 `let note_or_decision = match {...}` 再在函数末尾 `let _ = note_or_decision;`
    // 丢弃——这个 match 两个分支都返回 ()，绑定纯属多余（clippy::let_unit_value），
    // 名字还暗示有个没用完的"笔记/决策"返回值，读起来像漏了逻辑。直接当语句执行。
    match http_post_json(url, &body, Duration::from_secs(150)) {
        Ok(resp) => {
            // 见 `pick_decision_text` 的文档：这里原本把 content 与 reasoning_content
            // **拼起来再跨段截取**，推理模型在 reasoning 里写任何带 `}` 的临时片段都会让
            // 决策被拒。现在不拼接，且截取逻辑收在一个可单测的纯函数里。
            let content = pick_decision_text(&resp);
            if !content.starts_with('{') {
                log::warn!("llmcmd[{name}]: 输出非 JSON（{} 字符）", content.len());
                log_decision(name, &situation, &content, false, "non_json");
                return;
            }
            match parse_company_cmds(&content, n) {
                Ok(cmds) => {
                    // 🔴 跨回合作废：重置之后才返回的旧决策不许写回新局。
                    // 校验与写入在 `commit_decision` 的**同一临界区**内完成（2026-12-15 复核 F-04）。
                    if !side.commit_decision(epoch, &cmds, &situation, &content) {
                        log::info!("llmcmd[{name}]: 决策属上一回合（已重置），丢弃");
                        log_decision(name, &situation, &content, false, "stale_epoch");
                        return;
                    }
                    log::info!(
                        "llmcmd[{name}]: 命令已采纳 {:?}",
                        cmds.iter().map(|c| (c.order.label(), c.x as i32, c.z as i32)).collect::<Vec<_>>()
                    );
                    log_decision(name, &situation, &content, true, "adopted");
                }
                Err(e) => {
                    log::warn!("llmcmd[{name}]: 命令校验失败: {e}");
                    log_decision(name, &situation, &content, false, &format!("reject:{e}"));
                }
            }
        }
        Err(e) => {
            log::warn!("llmcmd[{name}]: HTTP 失败: {e}");
            log_decision(name, &situation, "", false, &format!("http:{e}"));
        }
    }
}

impl Drop for LlmCommander {
    /// 🔴 **析构必须通知后台线程退出**（2026-10-19 外部复核第 6 条，已确认）：
    /// `Shared::stopped` 此前**全文件没有任何地方置 true**，`LlmCommander` 也没有 Drop
    /// ⇒ 实例销毁后线程继续按 interval 调 HTTP、写 `data/*.jsonl`。
    /// 这里只置标志、不 join：线程可能正阻塞在最长 150s 的 HTTP 读上，join 会卡住游戏退出；
    /// 标志 + `Arc` 保证它下一轮循环自行退出，且不会访问已释放内存（`Shared` 由 Arc 持有）。
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::Release);
    }
}

impl LlmCommander {
    pub fn from_env() -> Option<LlmCommander> {
        let url = match crate::syscfg::cfg("RV3D_LLM") {
            Some(v) if v == "0" || v == "off" || v.is_empty() => return None,
            Some(v) if v == "1" => "http://127.0.0.1:8080".to_string(),
            Some(v) => v.trim().to_string(),
            None => return None,
        };
        let interval = crate::syscfg::cfg("RV3D_LLM_INTERVAL")
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|v| *v >= 1.0)
            .unwrap_or(90.0);
        Some(LlmCommander::start(url, interval))
    }

    pub fn start(url: String, interval: f32) -> LlmCommander {
        log::info!("llmcmd: LLM 指挥官启动 url={url} interval={interval}s（红蓝独立上下文）");
        let _ = std::fs::create_dir_all("data");
        let sh = Arc::new(Shared {
            red: SideCtx::new(),
            blue: SideCtx::new(),
            stopped: AtomicBool::new(false),
        });
        let sh2 = Arc::clone(&sh);
        let handle = std::thread::Builder::new()
            .name("llm-commander".into())
            .spawn(move || {
                let mut next_run = Instant::now() + Duration::from_millis((interval * 1000.0) as u64);
                let mut cycle = 0u32;
                while !sh2.stopped.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(250));
                    if Instant::now() < next_run {
                        continue;
                    }
                    next_run = Instant::now() + Duration::from_millis((interval * 1000.0) as u64);
                    // 交替顺序：消除服务器缓存/预热对先手侧的系统性偏好（红/蓝对称服务）
                    if cycle % 2 == 0 {
                        decide_side(&sh2.red, "red", &url);
                        decide_side(&sh2.blue, "blue", &url);
                    } else {
                        decide_side(&sh2.blue, "blue", &url);
                        decide_side(&sh2.red, "red", &url);
                    }
                    cycle = cycle.wrapping_add(1);
                }
            })
            .ok();
        LlmCommander { shared: sh, handle }
    }

    pub fn push_red(&self, situation: &str, n: usize) {
        // 态势与编制数写在同一把锁里：后台 `snapshot()` 不会读到一旧一新。
        let mut s = self.shared.red.lock();
        s.situation = situation.to_string();
        s.n_companies = n;
    }

    pub fn push_blue(&self, situation: &str, n: usize) {
        let mut s = self.shared.blue.lock();
        s.situation = situation.to_string();
        s.n_companies = n;
    }

    /// 红方**当前生效**的连长命令（最近一次推理的结果）。
    ///
    /// 🔴 **2026-10-15 改名**（原 `take_red`）—— 名字必须说出它真的做什么。
    /// 原名说 `take`（取走/消费），实现却是 `clone`（**每次调用都返回同一份**）。
    /// 外部复核据此判定"旧命令每 0.5 秒重复覆盖营司令决策 180 次，是个 bug"。
    ///
    /// **核对后确认：`clone` 是刻意的，错的是名字。** 理由是本模块自己的用途 ——
    /// `data/llm_decisions.jsonl` 采集「态势 → 决策」训练对。**决策必须真的产生后果**
    /// 才有采集价值**：若只在一个 0.5 秒节拍上生效（180 拍里的 1 拍），
    /// 采到的样本就是"决策与结果无关"的噪声。所以语义是**持续生效到下一份命令到来**。
    /// ⇒ 改成 `clone` 会改变玩法行为，**不能改**；改名字即可。
    ///
    /// ⚠️ 但复核顺带提到的另一点**是真的**：「上一轮刚团灭重开前」的旧命令会被继承 ——
    /// `latest` 此前**从不在回合重置时清空**（写点只有"初始化"与"写入新决策"两处）。
    /// 见 `clear_orders()`。
    pub fn red_orders(&self) -> Option<Vec<CompanyCmd>> {
        self.shared.red.lock().latest.clone()
    }

    /// 蓝方当前生效的连长命令（语义同 `red_orders`）。
    pub fn blue_orders(&self) -> Option<Vec<CompanyCmd>> {
        self.shared.blue.lock().latest.clone()
    }

    /// **回合重开时清空两侧的命令。**
    ///
    /// 存在理由（2026-10-15，外部复核指出"上一轮团灭重开前的旧命令"，已确认）：
    /// 压力/会战模式每轮兵力耗尽后 `spawn_stress_battle` 清场重开（`waves.rs`），
    /// 而 `latest` 此前**不在任何地方被清空** ⇒ **新一轮的部队立刻继承上一轮的指令**
    /// （上一轮是 Assault、新一轮开局就被推着冲锋，而 LLM 要 90 秒后才给出第一份新命令）。
    ///
    /// 清空后新一轮会先按营司令自己的态势评估行动，直到 LLM 给出第一份命令为止 ——
    /// 这正是"每轮从头开始"应有的样子。
    pub fn clear_orders(&self) {
        for side in [&self.shared.red, &self.shared.blue] {
            // 一把锁内完成：清命令 / 清历史 / 清态势 / 代号自增 —— 与 `commit_decision`
            // 的「校验+写入」互斥（2026-12-15 复核 F-04）。
            let mut s = side.lock();
            s.latest = None;
            // 🔴 历史也必须清：上一轮的"态势→决策"对会被拼进新一轮的 prompt，
            // 让模型按上一轮的局面继续下令（2026-10-19 外部复核第 6 条）。
            s.history.clear();
            // 🔴 态势也清：重置后到下一次 `push_*` 之前（`sim` 暂停/编辑态时可无限长），
            // 后台线程若醒来，不能拿上一回合的态势再发一次请求（`decide_side` 见空态势即返回）。
            s.situation.clear();
            // 代号自增 ⇒ 正在飞的旧请求返回后会被 `decide_side` / `commit_decision` 丢弃
            s.epoch += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        http_post_json, json_escape, parse_company_cmds, parse_json_fn, parse_url,
        pick_decision_text, CompanyCmd, LlmCommander, LlmOrder, Shared, SideCtx, DEFAULT_PATH,
        MAX_JSON_DEPTH, MAX_RESPONSE_BYTES,
    };
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    /// 🔴 **响应体必须有上限**（2026-10-19 自查）：`read_to_end` 原来无界，
    /// 异常端点可无限推流 ⇒ 进程内存耗尽。
    /// 覆盖范围（2026-11-26 说明）：去掉 `.take(MAX+1)` **不会**让本判据红 ——
    /// 因为紧随其后的 `if buf.len() > MAX_RESPONSE_BYTES { return Err }` 仍然会拦住超限
    /// （实测把 take 改成 `u64::MAX` 后仍通过）。`take` 的作用是**不发内存**（读到上限就停），
    /// 属于资源保护而非语义判定；语义判定由长度检查负责。
    #[test]
    fn http_response_is_bounded() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定回环失败");
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = sock.read(&mut req);
                // 假装是一个无限推流的异常端点：先头发，再灌超量数据
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
                let chunk = vec![b'x'; 64 * 1024];
                for _ in 0..(MAX_RESPONSE_BYTES / chunk.len() + 8) {
                    if sock.write_all(&chunk).is_err() {
                        break; // 客户端已断开（正是我们要的）
                    }
                }
            }
        });
        let err = http_post_json(
            &format!("http://127.0.0.1:{port}"),
            "{}",
            std::time::Duration::from_secs(3),
        )
        .expect_err("超限响应必须报错，不能把 8MB+ 全读进内存");
        assert!(
            err.contains("超过上限"),
            "错误信息应点明响应超限，实际: {err}"
        );
        let _ = server.join();
    }

    /// 🔴 **URL 路径不许带 CR/LF**（2026-10-19 自查）：`path` 直接拼进请求行，
    /// 含换行就能插出额外请求头/请求体。
    #[test]
    fn url_path_rejects_crlf_injection() {
        for bad in ["http://127.0.0.1:8080/a\r\nX: y", "http://h/path\nmore"] {
            let err = parse_url(bad).expect_err("含 CR/LF 的路径必须拒绝");
            assert!(err.contains("换行"), "错误信息应点明换行，实际: {err}");
        }
        // 正对照：正常 URL 必须照旧可用
        let (host, port, path) = parse_url("http://127.0.0.1:8080/v1/x").unwrap();
        assert_eq!((host.as_str(), port, path.as_str()), ("127.0.0.1", 8080, "/v1/x"));
    }

    /// 🔴 判据：**手写 JSON 解析器不许被畸形输入打崩**。
    ///
    /// 这条解析器有两个不可信来源：**LLM 的响应**（`parse_company_cmds`）与
    /// **GLB 的 JSON 块**（`assets.rs::parse_glb` 直接调它）⇒ 它 panic 等于"资产加载崩溃"。
    /// 畸形输入的正确行为只有一条：**要么 Ok、要么带信息的 Err**。
    ///
    /// 变异从一份"结构齐全"的 JSON 出发（对象/数组/字符串/转义/数字/真假/null 都有），
    /// 按结构分层：改一个字符（多数仍合法）、截断、追加、插入嵌套片段。
    /// 自检（教训 27）：必须有一部分仍解析成功，否则这条测试没走到解析层。
/// 🔴 **推理过程（`reasoning_content`）里的 `}` 不能把决策 JSON 截坏。**
    ///
    /// 存在理由（2026-10-15，外部复核指出 B9，已确认）：原实现把 `content`（决策）与
    /// `reasoning_content`（推理过程）**拼成一个串**再跨段截取 ——
    /// `find('{')` 落在 `content` 的开头，而 `rfind('}')` 会落到 **`reasoning_content`
    /// 的末尾**（只要推理里出现过 `}`）⇒ 截出的串带着多余尾巴 ⇒ 决策被拒。
    /// 推理模型在推理里写**任何**带 `}` 的临时片段（JSON 片段、代码块）都会中招。
    ///
    /// ⚠️ 判据断言的是**整段相等**，不是"能解析"—— 旧写法在推理内容不含 `}` 时也能解析，
    /// 只断言"能解析"就抓不到这个 bug（教训 42 的形态：测试输入没跨过出问题的那一档）。
    #[test]
    fn reasoning_content_with_braces_does_not_corrupt_the_decision() {
        let decision = r#"{"companies":[{"order":"Assault","x":10.0,"z":20.0}]}"#;
        // 推理里**故意**放 `}` 与一个完整的小 JSON —— 这正是旧写法会中招的形态
        let reasoning = "先想想…试一下 {\"order\":\"Hold\"} 好像不行，那就冲锋 }";

        let resp = format!(
            "{{\"choices\":[{{\"message\":{{\"content\":\"{}\",\"reasoning_content\":\"{}\"}}}}]}}",
            json_escape(decision),
            json_escape(reasoning)
        );
        let got = pick_decision_text(&resp);
        assert_eq!(
            got, decision,
            "必须原样取到决策 JSON —— 旧写法会把 reasoning 的尾巴拼进来"
        );
        // 端到端那一步也要真的过（不然"取对了"但没有意义）
        assert!(
            parse_company_cmds(&got, 1).is_ok(),
            "取到的文本必须能解析成命令，实得 {got}"
        );

        // 前置对照（教训 27）：推理内容**不含** `}` 时，旧写法也能过 ——
        // 所以上面那条的区分度全部来自"reasoning 里有 }"，这里把这个前提钉住
        assert!(reasoning.contains('}'), "本判据的前提是推理内容里真的有 }}");

        // content 为空白 ⇒ 回退到 reasoning_content（别把这条回退路径改没了）
        let resp2 = format!(
            "{{\"choices\":[{{\"message\":{{\"content\":\"  \",\"reasoning_content\":\"{}\"}}}}]}}",
            json_escape(decision)
        );
        assert_eq!(
            pick_decision_text(&resp2),
            decision,
            "content 为空时必须回退到 reasoning_content"
        );

        // 两个都空 ⇒ 空串（不许 panic、不许造出 "{}"）
        let resp3 = "{\"choices\":[{\"message\":{\"content\":\"\",\"reasoning_content\":\"\"}}]}";
        assert_eq!(pick_decision_text(resp3), "");

        // 模型用 markdown 围栏包 JSON ⇒ `{}` 那段截取仍然要生效
        let resp4 = format!(
            "{{\"choices\":[{{\"message\":{{\"content\":\"```json\\n{}\\n```\"}}}}]}}",
            json_escape(decision)
        );
        assert_eq!(
            pick_decision_text(&resp4),
            decision,
            "围栏包裹时仍应截出 {{...}} 那一段"
        );

        // 响应体整个不是 JSON ⇒ 空串，不 panic
        assert_eq!(pick_decision_text("not json at all"), "");
    }

    /// 🔴 **回合重开必须清空两侧的 LLM 命令。**
    ///
    /// 存在理由（2026-10-15，外部复核指出"上一轮团灭重开前的旧命令"，已对着代码确认）：
    /// 压力/会战模式每轮兵力耗尽后 `spawn_stress_battle` 清场重开（`waves.rs`），
    /// 而 `latest` 此前**不在任何地方被清空**（写点只有"初始化"与"写入新决策"两处）
    /// ⇒ **新一轮的部队立刻继承上一轮的指令**（上一轮在 Assault、新一轮开局就被推着冲锋），
    /// 而 LLM 要 90 秒后才给出第一份新命令。
    ///
    /// ⚠️ 判据要**先塞再清**：只断言"清完是 None"对一个**永远返回 None 的实现**也成立
    /// （教训 1）。所以先确认塞进去能读到，再清、再确认读到的是 None。
    #[test]
    fn clear_orders_empties_both_sides() {
        let shared = Arc::new(Shared {
            red: SideCtx::new(),
            blue: SideCtx::new(),
            stopped: AtomicBool::new(false),
        });
        let l = LlmCommander { shared: shared.clone(), handle: None };
        let mk = |o: LlmOrder| CompanyCmd { order: o, x: 1.0, z: 2.0 };

        // 前置：两侧各塞一份 —— 没有这一步，判据对"永远返回 None"的实现也成立
        shared.red.lock().latest = Some(vec![mk(LlmOrder::Assault)]);
        shared.blue.lock().latest = Some(vec![mk(LlmOrder::Hold)]);
        assert!(l.red_orders().is_some(), "前置失败：红方命令没塞进去");
        assert!(l.blue_orders().is_some(), "前置失败：蓝方命令没塞进去");
        // 顺带钉住"持续生效"的语义：**连读两次都拿得到同一份**（这是刻意的，不是 take）
        assert_eq!(l.red_orders(), l.red_orders(), "命令语义是**持续生效到下一份**，不是一次性取走");

        l.clear_orders();
        assert!(l.red_orders().is_none(), "清空后红方应无命令 —— 否则新一轮继承上一轮的指令");
        assert!(l.blue_orders().is_none(), "清空后蓝方应无命令（别只清了红方那半边）");
    }

    /// 🔴 **JSON 里的非 ASCII 文本必须原样往返。**
    ///
    /// 存在理由（2026-10-15，外部复核指出，已对着代码确认）：`P::string` 原本用
    /// `out.push(c as char)`，而 `c` 是 **`u8`** —— `u8 as char` 把每个字节当成独立的
    /// Unicode 码点（Latin-1），**不是** UTF-8 解码 ⇒ 一个汉字（3 字节）会被拆成
    /// `ç¡«` 三个字符。**凡是 JSON 里的非 ASCII 文本全部乱码**，而 `assets.rs::parse_glb`
    /// 也用这个解析器读 GLB 的 JSON chunk ⇒ **GLB 里的中文节点名/材质名同样会变成乱码**。
    ///
    /// 为什么此前没被发现：唯一带非 ASCII 的用例是 `json_parser_never_panics_on_mutated_input`，
    /// 它**只断言「不 panic」**、从不校验解析出来的值 ⇒ 乱码照样通过
    /// （教训 14「恒真的断言等于没写」的形态）。
    ///
    /// 本判据断言的是**值本身**，所以旧写法必然红。
    #[test]
    fn json_strings_roundtrip_non_ascii_exactly() {
        for want in [
            "硫",
            "中文测试",
            "AK-12 风暴 7.62×39mm",
            "混合 abc 中文 123",
            "émoji ünïcode",
        ] {
            let src = format!("{{\"k\":\"{want}\"}}");
            let j = parse_json_fn(&src).unwrap_or_else(|e| panic!("{src} 应能解析，实得 {e}"));
            let got = j
                .get("k")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("{src} 应有字符串字段 k"));
            assert_eq!(
                got, want,
                "非 ASCII 必须原样往返 —— 旧写法 `c as char` 会拆成 Latin-1 乱码"
            );
        }
        // 转义出来的非 ASCII 同样要走同一条解码路径（防「只修了裸字节那半边」）
        let j = parse_json_fn("{\"k\":\"\\u786b\"}").expect("转义应能解析");
        assert_eq!(
            j.get("k").and_then(|v| v.as_str()),
            Some("硫"),
            "\\u 转义与裸字节必须解出同一个字符"
        );
        // ⚠️ 这里原本还想断言「非法 UTF-8 必须报错」，**但那条判据是错的**：
        // `parse_json_fn(s: &str)` 的参数是 `&str`，**永远不可能**收到非法 UTF-8
        // （`"\u{e7}\u{a1}"` 是**字符** U+00E7/U+00A1，编码成 UTF-8 是 C3 A7 C2 A1，合法）
        // ⇒ 我加的那条 `String::from_utf8` 检查**通过公开 API 不可达**。判据删掉，
        // 解码本身仍保留（它是"按字节收、最后统一解码"这个写法的自然结果）。
        //
        // 顺着它发现的**真**缺口在下面：`\u` 只读 4 位 ⇒ **非 BMP 字符（代理对）解不了**。
        let j = parse_json_fn("{\"k\":\"\\uD83C\\uDFAF\"}").expect("代理对应能解析");
        assert_eq!(
            j.get("k").and_then(|v| v.as_str()),
            Some("\u{1F3AF}"),
            "非 BMP 字符（emoji）用代理对表示，必须能解出来"
        );
        assert_eq!(
            parse_json_fn("{\"k\":\"\\uD83C\"}").is_err(),
            true,
            "孤立的高代理项必须报错"
        );
        assert_eq!(
            parse_json_fn("{\"k\":\"\\uDFAF\"}").is_err(),
            true,
            "孤立的低代理项必须报错"
        );
    }

    /// 🔴 **深嵌套必须报错，不能爆栈。**
    ///
    /// `value → obj/arr → value` 是无限递归，而本解析器会被喂**不可信输入**
    /// （LLM 响应 + GLB 的 JSON chunk）⇒ 一万个 `[` 就能把线程栈打穿（abort，不是 Err）。
    ///
    /// ⚠️ 判据要**双向**：既要断言超限被拒，**也要断言上限之内仍能解析** ——
    /// 否则一个"永远返回 Err"的实现也能通过（教训 1：不能失败的门槛 / 恒真的断言）。
    #[test]
    fn json_deep_nesting_is_rejected_but_normal_depth_parses() {
        // 上限之内：应能解析
        let ok = "[".repeat(MAX_JSON_DEPTH) + &"]".repeat(MAX_JSON_DEPTH);
        assert!(
            parse_json_fn(&ok).is_ok(),
            "{MAX_JSON_DEPTH} 层（正好在上限上）应能解析 —— 否则这条判据对任何实现都成立"
        );
        // 超限：必须是 Err，不能 abort
        let deep = "[".repeat(MAX_JSON_DEPTH * 100);
        // 用 match 而不是 `expect_err` —— `Json` 没实现 `Debug`，
        // 而 `expect_err` 要求 `T: Debug`（Err 那一侧才需要，这里正好是反的）
        let e = match parse_json_fn(&deep) {
            Ok(_) => panic!("超深嵌套必须被拒 —— 接受了就意味着已经爆栈或即将爆栈"),
            Err(e) => e,
        };
        assert!(e.contains("嵌套"), "错误信息应说明是嵌套超限，实得 {e}");
        // 对象嵌套同样要挡（别只挡数组那半边）
        let deep_obj = "{\"a\":".repeat(MAX_JSON_DEPTH * 100);
        assert!(parse_json_fn(&deep_obj).is_err(), "对象嵌套也要挡");
    }

    #[test]
    fn json_parser_never_panics_on_mutated_input() {
        const BASE: &str = r#"{"a":[1,2.5,-3e2,true,false,null,"s\u0041"],"b":{"c":"d"},"e":[]}"#;
        const CHARS: &[char] = &[
            '{', '}', '[', ']', ',', ':', '"', '\\', '/', '0', '1', '9', '.', 'e', '-', '+',
            't', 'f', 'n', 'u', ' ', '\n', '\t', '硫',
        ];
        let mut seed: u32 = 0xC0FF_EE01;
        let mut next = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed
        };
        let mut ok_count = 0usize;
        for i in 0..3000 {
            let mut s = BASE.to_string();
            match next() % 10 {
                0..=3 => {
                    let idx = (next() as usize) % s.chars().count().max(1);
                    let c = CHARS[(next() as usize) % CHARS.len()];
                    s = s
                        .chars()
                        .enumerate()
                        .map(|(k, ch)| if k == idx { c } else { ch })
                        .collect();
                }
                4..=5 => {
                    // 改**字符串内部**的一个字符（结构不动 ⇒ 应当照常解析）
                    let inside: Vec<usize> = {
                        let mut v = Vec::new();
                        let mut q = false;
                        for (k, ch) in s.chars().enumerate() {
                            if ch == '"' {
                                q = !q;
                            } else if q {
                                v.push(k);
                            }
                        }
                        v
                    };
                    if let Some(&idx) = inside.get((next() as usize) % inside.len().max(1)) {
                        let c = ['a', 'z', '0', '9', '硫'][(next() as usize) % 5];
                        s = s
                            .chars()
                            .enumerate()
                            .map(|(k, ch)| if k == idx { c } else { ch })
                            .collect();
                    }
                }
                6..=7 => {
                    let n = (next() as usize) % (s.chars().count() + 1);
                    s = s.chars().take(n).collect();
                }
                8 => {
                    let frag = ["[[[{", "\"", "\\", "0e", "-", "{\"x\":"];
                    s.push_str(frag[(next() as usize) % frag.len()]);
                }
                _ => {
                    let n = (next() % 120) as usize;
                    s = (0..n).map(|_| CHARS[(next() as usize) % CHARS.len()]).collect();
                }
            }
            match parse_json_fn(&s) {
                Ok(_) => ok_count += 1,
                Err(e) => assert!(!e.is_empty(), "第 {i} 条的错误信息不能为空"),
            }
        }
        println!("json fuzz: {ok_count}/3000 条变异 JSON 仍可解析（其余带信息拒绝，全程无 panic）");
        assert!(
            ok_count >= 50,
            "3000 条里只解出 {ok_count} 条 ⇒ 测试没走到解析层"
        );
    }

    fn expect_ok(url: &str) -> (String, u16, String) {
        parse_url(url).unwrap_or_else(|e| panic!("{url} 应当解析成功: {e}"))
    }

    #[test]
    fn parse_url_accepts_plain_http_forms() {
        assert_eq!(
            expect_ok("http://127.0.0.1:8080"),
            ("127.0.0.1".to_string(), 8080, DEFAULT_PATH.to_string())
        );
        assert_eq!(
            expect_ok("127.0.0.1:9000/v1/chat/completions"),
            (
                "127.0.0.1".to_string(),
                9000,
                "/v1/chat/completions".to_string()
            )
        );
        // 无端口 → 80；无路径 → 默认路径
        assert_eq!(
            expect_ok("http://relay.local"),
            ("relay.local".to_string(), 80, DEFAULT_PATH.to_string())
        );
        // 前后空白要吃掉（env var 里常有）
        assert_eq!(expect_ok("  http://h:80/p  ").2, "/p".to_string());
    }

    /// 红证（修之前会红）：`https://` 原来被静默降级成"明文 + 80 端口"，
    /// 于是对 TLS 端点明发文请求，失败信息完全指不到根因。
    #[test]
    fn parse_url_rejects_https_instead_of_silently_downgrading() {
        let e = parse_url("https://api.deepseek.com/v1/chat/completions")
            .expect_err("https 必须被拒绝，而不是被静默降级");
        assert!(
            e.contains("https") && e.contains("TLS"),
            "错误信息要说明「不支持 https/TLS」并给出该填什么: {e}"
        );
    }

    #[test]
    fn parse_url_reports_bad_port() {
        assert!(
            parse_url("http://h:notaport/").is_err(),
            "非法端口应报错而不是 panic"
        );
        assert!(parse_url("http://h:70000/").is_err(), "端口越界（>65535）应报错");
        // IPv6 字面量不在支持范围：**要么成功要么报错，但不能 panic**
        // （残片 "[::1" 会被 `rsplit_once(':')` 拆成 host="[:" port=1 ⇒ 到连接阶段才失败，可接受）
        let _ = parse_url("http://[::1");
    }
    /// 🔴 **JSON 数字溢出必须拒绝**（2026-10-19 外部复核第 6 条）。
    /// `f64::from_str("1e500")` 返回 `Ok(inf)` 而不是 Err ⇒ 旧实现产出 `Json::Num(inf)`。
    /// 反向验证：删掉 `.filter(|n| n.is_finite())` ⇒ 本判据红。
    #[test]
    fn json_number_rejects_non_finite() {
        assert!(parse_json_fn("1e500").is_err(), "1e500 必须被拒（标准库会返回 inf）");
        assert!(parse_json_fn("-1e500").is_err());
        assert!(parse_json_fn("1e308").is_ok(), "有限大数必须照旧可用（不要反过来拒掉合法大数）");
        assert!(parse_json_fn("1.5e-300").is_ok());
    }

    /// 🔴 **`json_escape` 的输出必须能被自己的解析器读回**（控制字符也要转义）。
    /// 反向验证：删掉控制字符分支 ⇒ `parse_json_fn` 报"控制字符非法"，本判据红。
    #[test]
    fn json_escape_round_trips_control_chars() {
        let raw = "bad\x08mid\x1bend\ttab";
        let doc = format!("{{\"k\":\"{}\"}}", json_escape(raw));
        let v = parse_json_fn(&doc).expect("转义后的 JSON 必须能被自己读回");
        assert_eq!(v.get("k").and_then(|x| x.as_str()), Some(raw));
    }

    /// 🔴 **HTTP 非 200 必须报错**，不能把状态行当正文（旧实现找不到头终止符时 body_start 回退 0）。
    /// 反向验证：删掉状态码检查 ⇒ 本判据红（会把 "HTTP/1.1 500…" 当 JSON 交给调用方）。
    #[test]
    fn http_status_non_200_is_an_error() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = sock.read(&mut req);
                let _ = sock.write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 2\r\n\r\n{}");
            }
        });
        let err = http_post_json(
            &format!("http://127.0.0.1:{port}"),
            "{}",
            std::time::Duration::from_secs(3),
        )
        .expect_err("500 必须报错");
        assert!(err.contains("状态非 200"), "错误信息应点明状态码，实际: {err}");
        let _ = server.join();
        // 正对照：200 必须照旧可用
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = listener.accept() {
                let mut req = [0u8; 1024];
                let _ = sock.read(&mut req);
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            }
        });
        let ok = http_post_json(
            &format!("http://127.0.0.1:{port}"),
            "{}",
            std::time::Duration::from_secs(3),
        )
        .expect("200 必须可用（正对照）");
        assert_eq!(ok, "{}");
        let _ = server.join();
    }

    /// 🔴 **回合重置必须：清 latest、清 history、代号自增**（防在途旧决策写回新局）。
    #[test]
    fn clear_orders_resets_history_and_bumps_epoch() {
        let shared = Arc::new(Shared {
            red: SideCtx::new(),
            blue: SideCtx::new(),
            stopped: AtomicBool::new(false),
        });
        let cmd = LlmCommander { shared: Arc::clone(&shared), handle: None };
        {
            let mut s = shared.red.lock();
            s.latest = Some(Vec::new());
            s.history.push(("s".into(), "d".into()));
            s.situation = "old round".into();
        }
        let before = shared.red.lock().epoch;
        cmd.clear_orders();
        {
            let r = shared.red.lock();
            assert!(r.latest.is_none(), "latest 必须清空");
            assert!(r.history.is_empty(), "history 必须清空");
            assert!(r.situation.is_empty(), "situation 必须清空（否则重置后后台会拿旧态势发请求）");
            assert_eq!(r.epoch, before + 1, "代号必须自增");
        }
        assert_eq!(shared.blue.lock().epoch, 1);
    }

    /// 🔴 **回合重置后，在途旧决策必须被拒绝且不写回**（epoch 校验 + 写入同一临界区）。
    ///
    /// 存在理由（2026-12-15 复核 F-04）：旧实现 `decide_side` 先查 `epoch` 再写 `latest`/`history`
    /// （两次独立加锁），与 `clear_orders` 之间是 TOCTOU；且 `clear_orders` 先清后自增。
    /// 现由 `SideCtx::commit_decision` 在一把锁里完成「校验 epoch → 写 latest/history」。
    ///
    /// 反向验证：把 `commit_decision` 里的 `if s.epoch != epoch {` 改成 `if false {`
    /// ⇒ 旧回合决策会被写回新局，本判据红。
    #[test]
    fn stale_epoch_decision_is_not_committed() {
        let side = SideCtx::new();
        let mk = |o: LlmOrder| CompanyCmd { order: o, x: 1.0, z: 2.0 };
        // 1) 同一回合内提交成功：latest 与 history 都写入
        let (epoch, _, _, _) = side.snapshot();
        assert!(
            side.commit_decision(epoch, &[mk(LlmOrder::Assault)], "第 1 回合态势", "{\"a\":1}"),
            "同回合的决策应被采纳"
        );
        {
            let s = side.lock();
            assert_eq!(s.latest.as_ref().map(|v| v.len()), Some(1), "latest 应写入");
            assert_eq!(s.history.len(), 1, "history 应写入");
        }
        // 2) 主线程重置（等价 clear_orders 对单侧做的事）：清 latest/history/situation，epoch+1
        {
            let mut s = side.lock();
            s.latest = None;
            s.history.clear();
            s.situation.clear();
            s.epoch += 1;
        }
        // 3) 后台线程拿着旧 epoch 的响应回来提交 ⇒ 必须拒绝且不写任何状态
        assert!(
            !side.commit_decision(epoch, &[mk(LlmOrder::Hold)], "旧回合态势", "{\"a\":2}"),
            "回合已重置，旧 epoch 的决策必须被拒绝"
        );
        {
            let s = side.lock();
            assert!(s.latest.is_none(), "旧回合决策不许写回新局");
            assert!(s.history.is_empty(), "旧回合历史不许写回新局");
        }
    }

    /// 🔴 **Drop 必须通知后台线程退出**（旧实现 stopped 全文件没人置 true，也无 Drop）。
    #[test]
    fn drop_sets_stopped_flag() {
        use std::sync::atomic::Ordering as O;
        let shared = Arc::new(Shared {
            red: SideCtx::new(),
            blue: SideCtx::new(),
            stopped: AtomicBool::new(false),
        });
        let cmd = LlmCommander { shared: Arc::clone(&shared), handle: None };
        drop(cmd);
        assert!(shared.stopped.load(O::Acquire), "Drop 之后 stopped 必须为 true");
    }

}
