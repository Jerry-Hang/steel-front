# Steel Front — 竞争态 / 并发专项审查（task-3）

- **审查基线**：HEAD `8fee8a4`（lead 提供）；基线 `cargo build --release` 0 警告、`cargo test --release` 1148 passed + 4 ignored（lead 提供，本人未复跑）。
- **审查范围**：`src/**`、`launcher/src/**`；重点 `src/llm_cmd.rs`、`src/engine/aipc.rs`、`src/engine/cpu.rs`、`src/audio_out.rs`、`src/net.rs`、`src/engine/game/net.rs`、`src/app_update.rs`，以及全仓 `static` / `OnceLock` / `Mutex` / `Atomic*` / `mpsc` / `thread::spawn` / `thread::Builder` / `Cell` / `RefCell` / `Rc` / `unsafe` / 环境变量与文件写入。
- **方法**：只读 `grep` / `read` + 读取安装的 rust-src 源码核对；**本轮没有运行 cargo / git / 任何构建、测试或改动仓库状态的命令**；**没有修改 `src/`、`launcher/src/`**；唯一写入 = 本文件。
- **纪律对齐**：已读 `AGENTS.md` 的铁律 E（线程红线：攻击态 NPC 每帧步进、渲染不拆线程、不写死 SMT 奇偶）、铁律 F（分身禁止 cargo/git、>万行模块只精确 edit）及引擎化/AIPC/音频/网络模型。据此把「渲染不拆线程」「AIPC daemon 线程不 join」「CPU 亲和只读」「启动器单线程 Win32 GUI」「仅 `#[cfg(test)]` 的测试线程」当作**有意设计**，只在与约束矛盾或存在真实竞态时报。

---

## 0. 结论摘要

**没有发现 Critical / 内存安全级（UB）的现行生产路径缺陷。** 最值得处理的是 AIPC（默认关的 AI 控制面）与 LLM 指挥官（`RV3D_LLM` 开）两条可选路径上的时序问题：

| 编号 | 严重度 | 位置 | 一句话 |
|---|---|---|---|
| F-01 | **High**（仅 AIPC 路径） | `src/engine/aipc.rs:231` / `:92` | CMD 500ms 超时只回 ERR，**不撤销排队请求**；主线程稍后仍会执行命令并产生副作用（启动/RDV/停帧/长命令下可触发） |
| F-02 | Medium | `src/engine/aipc.rs:255` / `src/app_update.rs:177,207` | telemetry 用 `mem::take` 是**单消费者**；多 SUB 客户端互相偷行；且回执与同帧上报之间有时序缝，OK 后可能先收到上一帧的 TEL |
| F-03 | Medium | `src/engine/aipc.rs:194,247` | 读超时后 `line.clear()` 会**丢掉已读到的半行**；慢速/分段写客户端会把一条命令拆坏；且单行无长度上限 |
| F-04 | Medium | `src/llm_cmd.rs:619-677,809-821` | 回合重置 epoch 检查与 `latest/history` 写入不在同一临界区（TOCTOU）；`clear_orders` 不清 `situation`；`push_red/blue` 双锁快照不一致 |
| F-05 | Low/Medium | `src/engine/aipc.rs:141-158,195,233,262` | 连接线程无上限、无空闲超时、无写超时、行长度无上限；停止只能等 read timeout，阻塞写不观察 stop |
| F-06 | Low | `src/engine/aipc.rs:156` | accept 遇到任何非 WouldBlock 错误就 `break`，一次瞬时 `ECONNABORTED`/FD 耗尽会让服务永久不再 accept |
| F-07 | Low | `src/llm_cmd.rs:697-706,737-752` | stop 只在每轮循环头检查：drop 后仍可能再发红/蓝两条 HTTP（最长 300s）；无 join、handle 未用；`log_decision` 可能在 drop 后写盘 |
| F-08 | Low（潜在） | `src/engine/cpu.rs:1329-1437,1468-1533` | `ThreadPool` 无重入保护：当前调用点都在主线程；将来若在池任务内调用同池 `run_sync`/`par_for_each_mut` 会自锁 |
| F-09 | Low / **NEEDS-RUNTIME** | `src/audio_out.rs:976-1015,148-165,835-837` | Windows Drop 成功路径依赖「`waveOutClose` 成功后无在飞回调」；`ctx` 字段在 `buffers` 之前析构；若 winmm 允许回调漏过 close 则 UAF。失败路径已刻意泄漏（正确） |
| F-10 | Low | `src/syscfg.rs:101-120`；`src/lib.rs:809,823`；`launcher/src/main.rs:240-287` | 环境变量 `set_var`：rustc 1.96 中已是 `unsafe fn`（edition 2024 必须 unsafe）；Windows 永远安全，Unix 多线程不安全。Linux/Android 测试/启动路径需按契约审计 |
| F-11 | Low | `src/app_assets.rs:250-262` | `OnceLock` 缓存未把 `base_dir` 纳入 key；先读后 set（并发下重复加载/返回不同值）；工程切换后士兵 GLB 缓存陈旧 |
| F-12 | Low | `src/llm_cmd.rs:620,668-677,759-773`；`src/engine/aipc.rs:119,257-260`；`src/engine/scene.rs:1068-1080`；`src/engine/game/collisions.rs:37` | 锁中毒策略不统一：大量 `if let Ok` 静默吞掉毒锁；一旦 panic 发生在持锁期间，命令/上报/碰撞缓冲会永久静默失效（不会 panic，但会「看起来正常却啥也不干」） |
| F-13 | Low | `launcher/src/main.rs:203-207,209-233,396-405,646-653`；`launcher/src/wallpaper.rs:26-39` | `static mut APP` + `&'static mut`：单线程 UI 下没有数据竞争，但重入式消息泵（如 `MessageBoxW`）与「借出 `&mut` 期间再取 `APP.as_mut()`」会形成 Rust 别名 UB；当前未发现实际重叠 |
| F-14 | Low | `src/config.rs:207-226`；`launcher/src/config.rs:36-44`；`launcher/src/update.rs:9,80-81` | 固定临时文件路径（`*.cfg.tmp`、`sf_update.zip` 等）在多实例/跨进程下会互踩；同进程单线程写不受影响（`scene_io` 已有 `unique_sibling_path` 正例） |
| F-15 | Low / **NEEDS-RUNTIME** | `src/llm_cmd.rs:716-719,735-742`；`src/engine/cpu.rs:1458-1463,1260-1279` | 环境变量缺上限：`RV3D_LLM_INTERVAL=inf` 会令 `Instant + Duration` 溢出（线程内 panic）；`RV3D_SCENE_WORKERS`/`RV3D_AI_WORKERS` 无上限可创建巨量线程 |

> 判定口径：High = 可确定性触发的错误副作用/协议破坏；Medium = 需特定时序或仅可选路径，后果可观测；Low = 健壮性/契约/潜在风险；**NEEDS-RUNTIME** = 结论依赖真实设备/运行时，静态无法闭合。

---

## 1. 环境变量与 rustc 1.96 核对（直接回答 lead 的问题）

**实际环境（只读命令）**：

- `rustc --version` → `rustc 1.96.1 (31fca3adb 2026-06-26)`；`cargo --version` → `cargo 1.96.1 (356927216 2026-06-26)`。
- 根 `Cargo.toml`：`edition = "2021"`；`launcher/Cargo.toml`：`edition = "2021"`。
- 安装的 rust-src（`rustc --print sysroot` = `C:\Users\Jerry-Huang\.rustup\toolchains\stable-x86_64-pc-windows-msvc`）中：

```text
.../library/std/src/env.rs:354  #[rustc_deprecated_safe_2024(
.../library/std/src/env.rs:358  pub unsafe fn set_var<K: AsRef<OsStr>, V: AsRef<OsStr>>(key: K, value: V) {
.../library/std/src/env.rs:425  #[rustc_deprecated_safe_2024(
.../library/std/src/env.rs:429  pub unsafe fn remove_var<K: AsRef<OsStr>>(key: K) {
```

`env.rs` 的 `# Safety` 原文（1.96.1）：

> This function is safe to call in a single-threaded program.
> This function is also always safe to call on Windows, in single-threaded and multi-threaded programs.
> In multi-threaded programs on other operating systems, the only safe option is to not use `set_var` or `remove_var` at all.

**结论（不是凭记忆）**：

1. **rustc 1.96.1 没有把 `set_var`/`remove_var` 在所有 edition 下改成必须 unsafe**。源码里它们确实是 `pub unsafe fn`，但带 `#[rustc_deprecated_safe_2024]`：在 2024 之前 edition 仍可按「safe 调用」处理；`rustc -W help` 里 `deprecated-safe-2024` 默认是 `allow`。本仓 `edition = "2021"`，所以 `src/lib.rs:809`、`src/lib.rs:823`、`src/syscfg.rs:103-120`、`launcher/src/main.rs:242,261-286` 这些**没有 `unsafe` 的调用**现在能通过且不产生警告（与 lead 的 0 警告基线一致）。
2. **仓库没有做 unsafe 化或通告**：全仓没有针对 `std::env::set_var` 的 `unsafe { ... }` 或迁移注释；调用点仍按 2021 的 safe 语义写。**若升级到 edition 2024，这些点会变成编译错误，必须补 `unsafe` + 审计证明「调用时单线程」。**
3. **并发安全性按平台分**：
   - Windows：std 文档明确「单线程/多线程都永远安全」（`sys/env/windows.rs:84,93` 走 `GetEnvironmentVariableW`/`SetEnvironmentVariableW`，Rust 不碰 CRT `environ`）。本仓 `launcher/src/main.rs` 与 Windows 上的 `lib.rs`/`syscfg.rs` 测试因此不构成数据竞争。
   - Unix（Linux/Android）：std 内部在 `sys/env/unix.rs:67` 有 `ENV_LOCK: RwLock<()>`，`getenv` 持读锁（`:109`）、`setenv/unsetenv` 持写锁（`:129,138`）；**Rust 自己读写之间不会互相踩**。但文档要求的是**进程内不存在任何其他线程通过非本模块函数读环境**——libc/C 库、驱动、`ToSocketAddrs` 等都可能读 `environ`，所以多线程程序里调用它仍按文档属于不健全。
   - 本仓具体点：`src/lib.rs:808-810,813-826` 的写入发生在 `env_logger::init` 之后、winit 事件循环创建（`:896`）与 `GameApp::new`（`:932`）之前；Linux 桌面此时尚未创建业务线程，**桌面基本可按单线程论**；但 **Android 进程从启动起就有 ART/native 线程**，属于 Unix + 多线程；`src/syscfg.rs` 的三个测试在 `cargo test` 默认并行线程里 `set_var`/`remove_var`，在 Linux 测试机上同样属于「多线程 Unix 环境变量写」。Windows 测试无此问题。

**建议**：把「启动期默认值 + `resource_paths.ini`」改为进程内 `OnceLock`/覆盖表（`syscfg::cfg` 先查覆盖表再查 env），既避开 edition 2024 的 `unsafe` 迁移，也避开 Android/Linux 契约风险；若保留 env，则 Linux/Android 侧写成单线程启动阶段 + 注释「不得在创建任何线程后调用」，测试侧用独立进程/`--test-threads=1` 或改注入。

---

## 2. Findings

### F-01【High｜AIPC：超时后仍执行（check-then-act / 过期请求）】

- **位置**：`src/engine/aipc.rs:231-239`（等待 500ms 回执，超时只写 ERR）、`:92-110`（`pump` 每帧把队列里最多 32 条全部执行）、`:132-133`（`MAX_REQUESTS_PER_FRAME`）、`:218-229`（入队）；`src/app_update.rs:177-180`（pump）、`src/app_init.rs:86-98`（AIPC 在 `GameApp::new` 内启动）、`src/lib.rs:932-1004`（`GameApp::new` 之后才做 RDV/网络绑定，再 `run_app`）、`src/lib.rs:678-680`（`about_to_wait` 早退时 `update()` 不跑）。
- **类别**：竞态 / TOCTOU（请求生命周期 vs 主线程消费）；默认关（`RV3D_AIPC` 未设不监听）。
- **证据摘录**：

```rust
// src/engine/aipc.rs:218-239（连接线程）
let (rtx, rrx) = mpsc::channel::<String>();
tx.send(AiRequest { name, args, reply: rtx }) ...
match rrx.recv_timeout(Duration::from_millis(500)) {
    Ok(resp) => { ... }
    Err(_) => { writer.write_all("ERR 主线程未在 500ms 内回执\n".as_bytes()); }
}
// src/engine/aipc.rs:97-107（主线程）
while let Ok(req) = self.requests.try_recv() {
    let line = match exec(&req.name, &req.args) { ... };
    let _ = req.reply.send(line);
    ...
}
```

- **触发路径 / 为什么是竞态**：
  1. `rrx.recv_timeout` 超时后，`AiRequest` **仍在 `mpsc` 队列里**；`pump` 之后取到它照样执行 `exec`，`reply.send` 失败（接收端已丢）被 `let _ =` 吞掉。客户端看到 `ERR 主线程未在 500ms 内回执`，但命令的副作用（`scene.spawn`/`scene.save`/`project.load`/`gizmo.drag` 等）会在稍后发生。
  2. 可稳定触发的窗口：`GameApp::new` 里 AIPC 已监听（`app_init.rs:86`），但主线程还要完成后续构造、`lib.rs:942-1004` 的 RDV 解析/网络绑定（`rdv_resolve` 读超时 5s）、窗口/渲染器初始化，才进入 `update()`；`about_to_wait` 在窗口未建立/Android `suspended` 时直接 return（`lib.rs:678-680`）。启动期客户端发 CMD 很容易 >500ms 拿不到 pump。
  3. 运行期单帧 >500ms（`project.load`/`scene.load`/地图生成 `run_sync`/首帧着色器编译/慢磁盘保存）同样触发；`MAX_REQUESTS_PER_FRAME=32` 使一批命令里排在后面的更容易超时，但**已经超时的请求仍会占后续帧的 32 条额度并被执行**。
  4. 客户端（AI/脚本）收到 ERR 后通常重试 ⇒ 同一条 `scene.spawn`/`scene.save` 可能执行两次；或者 AI 认为没生效但场景已变，后续 `entities=` 对不上。
- **建议修法**：
  - `AiRequest` 增加 `deadline: Instant`（或 `cancelled: Arc<AtomicBool>`）；`serve_conn` 超时时置 `cancelled=true`；`pump` 在 `exec` **之前**检查 `deadline < now || cancelled`，过期则直接丢弃并计数，不执行。
  - 更彻底：给每条请求分配 `request_id`，pump 只执行「仍在等待的」请求；超时回执与副作用具有同一取消语义。
  - 不要把 500ms 当作唯一闸门：若主线程可预期 >500ms（加载/保存），对长命令显式返回「queued」或提高超时，并在回执里注明 `executed_at`。
- **回归测试**：单测里让 `pump` 暂停（例如用 `Condvar`/`Barrier` 或一个 sleep 的 `exec`）超过 500ms：客户端发 `CMD` 收到 ERR 后，恢复 pump，断言 `exec` **没有被调用**（当前实现会红）；再加正对照（未超时的请求仍执行一次）。用 `AiServer::start(0)` + 本地 TCP 客户端即可，无需 Vulkan。

---

### F-02【Medium｜AIPC：telemetry 单消费者 + 回执/上报顺序缝】

- **位置**：`src/engine/aipc.rs:118-123`（`clear` + `push` 只留最新）、`:255-266`（连接线程 `std::mem::take`）、`:147-151`（每连接一线程，注释明确「编辑器 + AI」）、`src/app_update.rs:177-180`（pump 先执行命令并回执）、`:199-214`（随后才 `push_telemetry`）。
- **类别**：多客户端并发 / 单消费者竞争 / 顺序竞态。
- **证据摘录**：

```rust
// aipc.rs:118-122
if let Ok(mut q) = self.telemetry.lock() { q.clear(); q.push(line.into()); }
// aipc.rs:255-260（每个订阅连接各自执行）
let lines: Vec<String> = telemetry.lock()
    .map(|mut q| std::mem::take(&mut *q))
    .unwrap_or_default();
```

- **触发路径 / 为什么是竞态**：
  1. **多订阅者互相偷行**：`take` 把唯一一行取走并清空；两个客户端都 `SUB` 时，谁先醒来谁拿到，另一个永远可能拿到空。若 A 每 250ms 总比 B 早几毫秒，B 可能几乎收不到任何 `TEL`——而 `aipc.rs:147` 注释里客户端数量是「编辑器 + AI」量级（多连接是预期场景），`app_update.rs` 也每帧推送。
  2. **OK 后先收到旧 TEL**：`pump` 在 `exec` 后立即 `reply.send`，连接线程被唤醒、写回执、随后检查 `last_push.elapsed() >= 250ms` 并 `take`；而主线程的 `push_telemetry` 是在 `pump` 返回后才调用（`app_update.rs:207`）。中间有一个调度缝：连接线程可能在主线程 push 之前取走**上一帧**的 telemetry（`entities=` 是旧值），紧接着把 `TEL ...` 发给客户端。这违反了 `app_update.rs:127-130` 注释声称的「回执与下一帧读到同一个世界状态」。
  3. 注：`TEL` 行本身只是「最近一行」，单客户端时丢失可接受；问题在**多客户端**与**回执后紧邻 TEL** 两个场景。
- **建议修法**：
  - 把 telemetry 改成「版本化最新值」`Mutex<(u64, String)>`：主线程每次 `push` 自增版本；每个连接保存 `last_sent_version`，循环时若 `now_version > last_sent` 则发送当前值（不 take），多订阅者都能收到最新状态。若仍要限频，按 `TELEMETRY_PERIOD` 发送即可。
  - 若要求「回执与上报严格同帧」：在 `pump` 内把回执暂存，主线程执行完所有命令并 `push_telemetry` 后再统一写回执；或把 `TEL` 的 `t=`/`entities=` 带版本号让客户端对齐。最低限度应把 `app_update.rs:127-130` 的注释改成「最多一帧旧」。
- **回归测试**：两个客户端 `SUB`；主线程 push 三次；断言**两个客户端**最终都观察到 `TEL entities=3`（当前一个会漏/饿死）；另一条：长客户端先 SUB 并使 `last_push` 超过 250ms，发 `CMD` 后读回执，再读第一条 `TEL`，断言 `entities` 与回执同值（当前可能返回上一帧）。

---

### F-03【Medium｜AIPC：读超时后丢弃半行（协议损坏）】

- **位置**：`src/engine/aipc.rs:194-195`（每轮 `line.clear()` 后 `read_line`）、`:247-252`（把 `WouldBlock/TimedOut` 当普通读超时继续）、`:198-204`（按行解析）、`:168`（200ms 读超时）。
- **类别**：阻塞/超时语义错误（不是内存数据竞争，但会让客户端命令静默损坏）。
- **证据摘录**：

```rust
loop {
    ...
    line.clear();                       // :194
    match reader.read_line(&mut line) { // :195
        Ok(0) => break,
        Ok(_) => { ... }
        Err(ref e) if e.kind() == WouldBlock || e.kind() == TimedOut => { /* 忽略 */ }
        ...
    }
}
```

std 1.96.1 的 `read_until` 实现（`.../library/std/src/io/mod.rs`，`read_line` 复用）在 `fill_buf()` 返回 `Err` 时直接 `return Err(e)`，而**之前已经从 `available` 追加进 `buf` 的字节不会回滚**：

```rust
let available = match r.fill_buf() {
    Ok(n) => n,
    Err(e) => return Err(e),          // 此时 buf 里已有前半行
};
buf.extend_from_slice(available);
```

- **触发路径 / 为什么是竞态**：
  - 客户端先发 `CMD scene.` 然后 >200ms 再发 `count\n`（或一个较长命令被 TCP 分段、中间调度/写端阻塞超过 200ms）。第一次 `read_line` 把 `CMD scene.` 追加进 `line` 后因下一段未到而超时返回 `Err`；`serve_conn` 吞掉错误，下一轮 `line.clear()` 丢掉前半行；剩余 `count\n` 被解析成未知动词 `count` ⇒ 客户端收到 `ERR 未知动词`，而它以为发的是一条合法命令。
  - 同类：客户端暂停 >200ms 后继续发送；高负载下本地回环也可能出现分段延迟。
  - 另：`read_line` 对单行长度没有上限；一个持续发送且不带 `\n` 的本地客户端可以让 `line` 无界增长（见 F-05）。
- **建议修法**：
  - 把超时错误当作「本轮没读完整」：**不要**在每轮开头 `line.clear()`；改为只在成功解析完一整行后清空，或自己维护 `partial: Vec<u8>` + 逐次 `read_until`。最小改法：删掉 `:194` 的 `line.clear()`，在 `Ok(_)` 处理完后 `line.clear()`；`Err(TimedOut)` 时保留 `line`（注意 `read_line` 追加语义，配合 `set_read_timeout` 即可续读）；`Ok(0)` 退出前若 `!line.trim().is_empty()` 可按最后一行处理或不处理（需明确协议）。
  - 加 `MAX_LINE_BYTES`（如 64 KiB）：超过即回 `ERR line too long` 并断开/丢弃该行，防止内存无界增长；拆行后继续正常读。
- **回归测试**：本地 TCP 客户端：`write_all(b"CMD scene.")` → sleep 300ms → `write_all(b"count\n")`；断言收到 `OK scene.count`（当前会收到未知动词错误）。再补超长行测试（>上限）断言 `ERR` 且连接仍可用（不 panic、不 OOM）。

---

### F-04【Medium｜LLM 回合重置 / 在途决策 / 态势输入：三处缺少统一临界区（TOCTOU）】

- **位置**：`src/llm_cmd.rs:619-677`（`decide_side`）、`:663`（epoch 检查）、`:668-677`（写 `latest`/`history`）、`:758-774`（`push_red/blue` 两个锁）、`:809-821`（`clear_orders`）；调用方：`src/engine/game/waves.rs:580-595`（`clear_orders` 在回合重置）、`src/engine/game/npc_ai.rs:623-628`（每帧 `push_red/blue`）。
- **类别**：竞态 / TOCTOU（后台 HTTP 线程 vs 主线程回合重置）。
- **证据摘录**：

```rust
// decide_side（后台线程）
let epoch = side.epoch.load(Ordering::Acquire);          // :619
let situation = side.situation.lock()...;               // :620
let n = *side.n_companies.lock()...;                    // :624
let history = side.history.lock()...;                   // :625
match http_post_json(url, &body, Duration::from_secs(150)) { // :649 最长 150s
    Ok(resp) => {
        ...
        if side.epoch.load(Ordering::Acquire) != epoch { // :663 ← 检查
            ...
            return;
        }
        if let Ok(mut m) = side.latest.lock() { *m = Some(cmds.clone()); } // :668 ← 写
        if let Ok(mut h) = side.history.lock() { h.push((situation.clone(), content.clone())); ... } // :672
    }
}
// clear_orders（主线程）
for side in [&self.shared.red, &self.shared.blue] {
    if let Ok(mut m) = side.latest.lock() { *m = None; }   // :811
    if let Ok(mut h) = side.history.lock() { h.clear(); }  // :816
    side.epoch.fetch_add(1, Ordering::AcqRel);             // :820
}
```

- **触发路径 / 为什么是竞态**（三处相关窗口）：
  1. **检查-写入 TOCTOU**：`decide_side` 在 `:663` 看到 epoch 仍相等（旧回合），紧接着主线程执行 `clear_orders`：清 `latest`/`history`、`epoch += 1`；随后后台线程在 `:668`/`:672` 把**旧回合**决策写回 ⇒ 新回合立即继承旧命令，且 `history` 混入旧态势。窗口是「`:663` 的 load 与 `:668` 的 lock 之间」，并发调度下真实存在；`:663` 之后到 `:668` 之间若被抢占，窗口可放大到整段调度延迟。`:668` 与 `:672` 之间还可能被 `clear_orders` 插入：`latest` 被清而 `history` 留下旧记录（或反之）。
  2. **`clear_orders` 先清数据、后自增 epoch**：`:811-820` 之间，`:663` 的检查可能看到旧 epoch 并放行，然后写入；`epoch` 自增发生在清空之后，不能与清空构成一个原子边界。
  3. **`clear_orders` 不清 `situation`**：重置后、下一次 `push_red` 之前（正常约一帧；若 `sim` 暂停/编辑态不跑 `update_ai` 可无限长），后台线程醒来时读到的是**新 epoch + 旧回合 situation**（`n_companies`/`history` 可能是新的空值）。它用旧态势发起 HTTP；返回时 epoch 未再变 ⇒ `:663` 通过，**旧回合态势的决策被当作新回合决策采纳**。
  4. **`push_red/push_blue` 两把锁不是原子快照**（`:758-774`）：主线程先写 `situation`、再写 `n_companies`；后台可能在两次写之间读到「新 situation + 旧 n」。`decide_side` 用 `n` 校验 `parse_company_cmds`（`:660`），会生成数量和当前部队不一致的 prompt/校验，导致本可采纳的决策被拒或提示词错位（窗口很小，但真实存在）。
  5. 附带的**假丢弃**：`:619` 在请求前就读 epoch、`:620-629` 才读输入；若主线程在两者之间完成重置并推入新态势，后台会拿着旧 epoch 去请求**新回合**的态势，返回后 `:663` 因 epoch 已变而丢弃一份本来有效的新决策（浪费一个 90s 周期）。严格说不是数据损坏，但属于同一「多字段分锁 + 早读 epoch」设计缺陷的后果。
- **建议修法**（一次解决上面全部）：
  - 把 `SideCtx` 的可变状态收进**一个** `Mutex<SideState>`：`struct SideState { epoch: u64, situation: String, n_companies: usize, latest: Option<Vec<CompanyCmd>>, history: Vec<(String,String)> }`；`push_red/blue` 一次锁写两个字段；`clear_orders` 持锁清 `latest`/`history`/`situation` 并 `epoch += 1`；`decide_side` 开始时在一次锁里取 `(epoch, situation, n, history)` 快照，结束时**再次持同一把锁**做 `if state.epoch == snapshot_epoch { state.latest = ...; state.history.push(...) }`。这样检查与写入不可分割，且 `situation` 随回合清空（`decide_side` 对空态势直接 return，不会旧态势新回合）。
  - 若不想大改结构，至少加一个 `apply_lock: Mutex<()>`：`clear_orders` 持它完成 clear+epoch，decide 的 epoch 检查+写 latest/history 持它；并在 `clear_orders` 里 `situation.clear()`。
- **回归测试**：
  - 把「epoch 校验 + 写入」抽成可注入的纯函数/方法（例如 `commit_decision(side, epoch, cmds, situation, content)`），用 `Barrier` 让 `clear_orders` 精确卡在「检查后、写入前」；断言 `latest`/`history` 为空且 epoch 已增。当前实现会红。
  - 直接把 `clear_orders` 的测试扩展：塞 `situation`，调用后断言 `situation` 为空（或下次 `decide_side` 不会发请求）。
  - 多线程压力测试：伪 URL 只做本地慢服务器，循环 1000 次 clear + 决策，断言每次 clear 之后不会出现旧 `history` 条目（用带回合标记的内容校验）。

---

### F-05【Low/Medium｜AIPC：连接/行/写无上限 + stop 不打断阻塞写】

- **位置**：`src/engine/aipc.rs:141-158`（每 accept 一个线程，无上限）、`:147-151`（spawn `.ok()` 忽略失败）、`:190-193`（循环只在顶部查 stop）、`:195`（`read_line` 无长度上限）、`:233-238,262`（`write_all` 无 write timeout）、`:168`（仅 read timeout）。
- **类别**：资源边界 / 阻塞与关停。
- **证据摘录**：

```rust
// accept_loop：每来一个连接就 spawn 一个线程，无 MAX_CONNS / 空闲超时
thread::Builder::new().name("aipc-conn".to_string())
    .spawn(move || serve_conn(stream, stop2, tx, tel)).ok();
// serve_conn：writer 只有 read timeout，没有 set_write_timeout
let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
...
if writer.write_all(format!("TEL {l}\n").as_bytes()).is_err() { return; }
```

- **触发路径 / 为什么是问题**：
  - 本机任意进程（或本地恶意程序）可连上 `127.0.0.1:RV3D_AIPC` 开大量连接；每个连接线程在 `read_line` 上以 200ms 读超时轮询、**不会因空闲退出**，线程/句柄数无上限。默认关 + 仅回环，所以低危，但「AI 端口忘了关」的场景下可控。
  - 一个订阅客户端若停止读 TCP，`writer.write_all("TEL ...")` 在发送缓冲满后会**永久阻塞**；此时线程不再检查 `stop`（`:191` 在 read 循环顶部），`AiServer::drop` 只置位，不 join，也不关闭该连接；进程退出才会回收。
  - 单个不带换行的大行可持续撑大 `line`（`read_line`），直到内存耗尽。
- **建议修法**：设 `MAX_CONNECTIONS`（如 8/16，用 `AtomicUsize` 计数或信号量，断开时减）；给 accept 的 `TcpStream` 设 `set_write_timeout(Some(200ms))` 并在写失败/超时时关闭连接；对 `line` 设上限（同 F-03）；可选地将连接线程改为线程池或 poll 循环；`Drop` 时除 stop 外，保存连接句柄列表并 shutdown 以唤醒阻塞写（当前结构只传了 stop，可改为 `Arc<Mutex<Vec<TcpStream>>>` 或每连接持 `Arc<TcpStream>` 关闭）。
- **回归测试**：开 `MAX_CONNECTIONS + 1` 个连接，断言超限连接被拒/被关闭而不阻塞主线程；一个慢读者（不读）＋主线程持续 push telemetry，断言 `AiServer::drop` 后相关线程在有限时间内退出（当前无法从外部直接观测，需加计数器/句柄）；发送 1MB 无换行数据断言服务仍可用（当前会吃内存，无法安全在单测里放大到 OOM，可用小上限参数化）。

---

### F-06【Low｜AIPC：accept 瞬时错误导致服务永久停止】

- **位置**：`src/engine/aipc.rs:142-157`。
- **类别**：错误处理 / 生命周期。
- **证据摘录**：

```rust
match listener.accept() {
    Ok((stream, _addr)) => { ... }
    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => sleep(20ms),
    Err(_) => break,                       // ← 任何其它错误都退出 accept 循环
}
```

- **触发路径**：对端在 accept 前 RST（`ECONNABORTED`）、`EMFILE`（进程 FD 耗尽）、Windows 上短暂 `WSAECONNRESET` 等，都会让 `accept_loop` 退出；listener 随线程结束被 drop，但 `AiServer` 还活着、`port` 仍在对象里，主线程不会知道服务已死，也不会重启（`start` 只在 `GameApp::new` 调一次）。
- **建议修法**：区分 fatal 与可重试：`WouldBlock` → 20ms backoff 继续；`Interrupted`/`ConnectionAborted`/`ConnectionReset`/`TimedOut` → 记一次 warn + 短退避后 continue；仅在 `stop` 置位或明确的不可恢复错误（如 listener 被关闭）时 break。`Err(_)` 退出前至少 `log::warn!` 留痕；主线程如需可知，可加一个 `Arc<AtomicBool> accept_dead` 状态供诊断/重启。
- **回归测试**：较难在单测里稳定制造 `ECONNABORTED`；可把 `accept_loop` 的错误分类抽成纯函数 `accept_error_action(kind) -> Retry/Continue/Fatal` 做表驱动测试，并把「非 WouldBlock 也继续」的行为通过注入 fake listener 验证（或至少确保 fatal 路径有日志/状态位）。

---

### F-07【Low｜LLM 线程停止粒度、join 与退出期写盘】

- **位置**：`src/llm_cmd.rs:697-706`（`Drop` 只 `stopped.store(true, Release)`）、`:732-754`（线程循环）、`:737`（仅循环头检查）、`:744-750`（一个 cycle 内红、蓝各发一次 HTTP）、`:76`（`handle` 保存但 `#[allow(dead_code)]` 从不 join）、`:552-569`（`log_decision` 追加写 `data/llm_decisions.jsonl`）。
- **类别**：线程生命周期 / 关停延迟（代码注释已承认「不 join」，但停止粒度有一处未覆盖）。
- **证据摘录**：

```rust
// Drop :703-705
self.shared.stopped.store(true, Ordering::Release);
// 线程 :737-750
while !sh2.stopped.load(Ordering::Relaxed) {
    sleep(250ms);
    if Instant::now() < next_run { continue; }
    next_run = ...;
    if cycle % 2 == 0 { decide_side(&sh2.red, ...); decide_side(&sh2.blue, ...); }
    else { decide_side(&sh2.blue, ...); decide_side(&sh2.red, ...); }
}
```

- **触发路径 / 为什么是问题**：
  - `stopped` 只在每个 cycle 头检查。若 `Drop` 发生在红方 HTTP 中（`http_post_json` 超时 150s），红方返回后线程**不检查 stopped**，立刻发起蓝方 HTTP（再来 150s）；极端情况下 drop 后后台仍可继续运行/写盘约 300s。`LlmCommander` 持有 `Arc<Shared>`，不会 UAF（安全这点是成立的），但「Drop 后不再发请求」的预期不成立。
  - `handle` 从不 join（注释已说明是为避免 150s HTTP 卡退出）；因此 `data/llm_decisions.jsonl` 可能写到一半进程退出/被截断（注释也提到）。测试里没有 `LlmCommander::start` 的线程（测试只用 `Shared` 直构），所以不是测试泄漏；但生产关闭路径确实没有「等它收尾」的手段。
  - 如果线程因 panic 退出（见 F-15 的 `interval=inf`，或未来代码 panic），`handle` 不检查 `is_finished()`，`stopped` 永远无人再读；指挥官静默停止，无日志。
- **建议修法**：
  - 至少把 stopped 检查放进 cycle 内每个 `decide_side` 之前（`if sh2.stopped.load(...) { break; }`），并在 `choose`/HTTP 之间插可达的取消检查；给 `http_post_json` 传 `&AtomicBool` 无法中断阻塞读，但可把 150s 超时与 stop 结合（例如用较短的分片读超时循环检查 stop，或至少缩小单次 HTTP 上限）。
  - 在 `LlmCommander::drop` 里 `if let Some(h) = self.handle.take() { if h.is_finished() { let _ = h.join(); } }`（只回收已结束线程，不阻塞）；线程启动处 `std::panic::catch_unwind` 或在线程返回路径记日志/置状态位，避免静默死亡。
  - `log_decision` 的 `OpenOptions::open` 失败目前用 `if let Ok` 静默忽略（写失败有 `warn`）；打开失败（如 `data/` 被删/权限）也应至少 `warn` 一次（非并发，但会影响「数据集完整性」判断）。
- **回归测试**：把「一个 cycle 内红/蓝之间是否检查 stop」抽成可测逻辑，或在测试中启动一个假的慢 HTTP 端点（回复延迟 500ms），drop `LlmCommander` 后断言它不会再发出第二个请求（用本地 listener 的 accept 计数）。当前实现会红（会发第二个）。

---

### F-08【Low（潜在）｜ThreadPool 无重入保护，池任务内再调同池会自锁】

- **位置**：`src/engine/cpu.rs:1329-1415`（`par_for_each_mut_capped`）、`:1421-1437`（`run_sync`）、`:1468-1533`（两个全局池）；现有调用点：`src/engine/game/npc_ai.rs:446-479`、`src/engine/renderer/instances.rs:849-1007`、`src/engine/renderer/geometry.rs:753-769`、`src/engine/game/session.rs:553-555`。
- **类别**：死锁 / 可重入性（目前未触发）。
- **证据摘录**：

```rust
// run_sync：发给 senders[0] 后同步等结果
if self.senders[0].send(job).is_err() { ... return f(); }
rx.recv().expect("run_sync 执行失败");     // 若调用者本身就是 worker[0] ⇒ 等自己
// par_for_each_mut_capped：nw = worker_count + 1；
//   w in 1..nw 全部发给 senders[w-1]；调用线程执行首段后由 WaitOnDrop 自旋等 done
```

- **触发路径 / 为什么是问题**：
  - 当前所有调用点都在主线程（`Game::update` 里的 `step_ai_parallel`、渲染 `cull_and_upload`/`update_terrain_lod_morph`、加载期 `run_sync`），且 `step_npc` / `work_a` / `work_b` / `generate_level_map` 的闭包都不再调用池，所以**现在不会死锁**（已逐点核对）。
  - 潜在危险：`ThreadPool` 是 `pub`，`scene_pool()/ai_pool()` 是全局入口。若将来有人在池任务里调用同池 `run_sync`：调用者是 worker[0] 时任务排在自己 channel 后面，`recv()` 永远等不到；调用者是 worker[k] 时 `par_for_each_mut_capped` 会把含自己的那段发给自己的 channel，`WaitOnDrop` 自旋等自己执行 ⇒ 永久卡死。且 `WaitOnDrop` 没有超时（这是为 panic 安全刻意无界的）。
  - 不同池之间（`scene_pool` 里再调 `ai_pool`）不会死锁，因为互不占用对方的 worker。
- **建议修法**：加线程本地 `IN_POOL` 标记（`thread_local!`），在 `run_sync` 检测到 `IN_POOL` 时直接 `f()` 在调用线程执行；`par_for_each_mut_capped` 检测到 `IN_POOL` 时直接 `f(0, 0, data)` 串行执行（或至少 `debug_assert!` + 文档禁止）。同时把 `ThreadPool::new`/`run_sync` 的 doc 补上「不得在池任务中重入同池」。
- **回归测试**：本地 `ThreadPool::new(&[0], 1, "test-reentry")`，在 `run_sync` 的任务里调用同池 `run_sync`/`par_for_each_mut`，用 `catch_unwind` + 超时线程断言不会挂死（当前会挂死；测试应先设置 2s 超时防止测试进程被拖死——但 Rust 的挂死线程无法 kill，建议先实现 guard 再加测试）。至少加一个 `#[should_panic]` 或 debug 断言测试当前禁止行为。

---

### F-09【Low / NEEDS-RUNTIME｜Windows waveOut 关闭成功路径的回调生命周期】

- **位置**：`src/audio_out.rs:148-165`（`wave_callback` 把 `dw_user` 强转 `&CallbackCtx` 并 `free.lock()`）、`:205-219`（`waveOutOpen` 传 `Arc::as_ptr`）、`:829-839`（`WaveOutSink` 字段：`ctx: Option<Arc<...>>` 在 `buffers` **之前**）、`:976-1015`（`Drop`：`waveOutReset` → 逐个 `waveOutUnprepareHeader` → `waveOutClose`；失败时 take+forget ctx/buffers）。
- **类别**：FFI 回调生命周期 / 对象析构顺序；仅 Windows 真实声卡路径（Linux 走 ALSA，无此回调）。
- **证据摘录**：

```rust
let ctx = unsafe { &*(dw_user as *const CallbackCtx) };   // :158 裸指针，不增引用计数
...
let rc = win::waveOutClose(self.handle);                   // :1000
if rc != 0 {                                               // 失败：刻意泄漏 ctx/buffers
    if let Some(ctx) = self.ctx.take() { std::mem::forget(ctx); }
    std::mem::forget(std::mem::take(&mut self.buffers));
    log::warn!(...);
}
// rc == 0：Drop 体结束 → 字段按声明顺序析构 → ctx（:835）先于 buffers（:837）释放
```

- **已核对正确之处**：
  - `open()` 里 `Arc` 由 `WaveOutSink.ctx` 持有，回调的裸指针在 sink 存活期间有效；`waveOutOpen` 之后、第一次 `waveOutWrite` 之前不会有 `WOM_DONE` 回调。
  - 失败路径（`waveOutClose` 返回非 0）**刻意泄漏** `ctx` 与 `buffers`，明确避免 UAF，这是正确取舍。
  - 回调只碰 `free` Mutex；主线程 `submit` 从 `free` pop 后写缓冲/`dw_user`；回调先把 `dw_user` 读入局部再 `push`，Mutex 的 release/acquire 建立了「读 `dw_user` 先于主线程复用写入」的顺序；`waveOutWrite` 失败会把 idx 推回 free，不会泄漏索引。未发现 Index 重复/越界。
  - ALSA 侧 `API: OnceLock<Option<Api>>`（`:370`）初始化无重入；`finish` 只在主线程 `Drop` 调用；`drain` 在非阻塞句柄上立即返回是已承认行为；不 `dlclose` 是刻意的。
- **不确定之处（NEEDS-RUNTIME）**：`waveOutClose` 返回成功时，WinMM 是否保证此前已派发的 `WOM_DONE` 回调不再执行。若存在「close 成功但回调线程已在飞行中」的窗口，`ctx` 会在回调解引用前被 `Arc` 释放（且字段析构顺序让 `ctx` 先于 `buffers`）⇒ UAF。静态无法证明 WinMM 的同步语义，需在真实 Windows 声卡 + 高频 open/write/drop 压力下验证。
- **建议修法**：把 `ctx` 移到 `buffers` 之后声明（至少让缓冲先释放）；或像失败路径一样在整个进程生命周期内保留/泄漏 `CallbackCtx`（`Arc` 泄漏几十字节，进程退出无成本），彻底消除成功路径的理论 UAF；`waveOutUnprepareHeader` 前等 `waveOutReset` 的回调静默（例如短暂让出/等待 `free` 计数回到预期）也可以作为加固。加一个 Windows-only 压力测试：循环 200 次 `WaveOutSink::new` + 若干 `write` + `drop`，在验证/ASan（若可用）下查 UAF 与句柄泄漏。

---

### F-10【Low｜环境变量：`set_var` 的 edition/平台契约（含测试与 Android）】

- **位置**：`src/lib.rs:808-810,813-826`；`src/syscfg.rs:101-120`；`launcher/src/main.rs:240-244,258-287`；核对证据见 §1。
- **类别**：跨线程环境写入 / API 契约；非 Rust 内部竞争（见 §1 的 `ENV_LOCK` 证据）。
- **证据摘录**：

```rust
// src/lib.rs:808-809（run_steel_front 启动早期）
if !crate::syscfg::is_set("RV3D_STRESS_AI") { std::env::set_var("RV3D_STRESS_AI", "128"); }
// src/syscfg.rs:102-106（测试，cargo test 默认并行）
std::env::set_var("RV3D_TEST_FLAG_UNIT", "1");
assert!(flag("RV3D_TEST_FLAG_UNIT"));
std::env::remove_var("RV3D_TEST_FLAG_UNIT");
```

- **判断**：
  - Windows：按 std 1.96.1 文档**单/多线程都安全**；`launcher`（仅 Windows）与 Windows 上的游戏/测试不受影响。
  - Linux：`run_steel_front` 的两个写入点在程序入口（`env_logger` 之后、winit/GameApp/任何我们的线程之前），桌面路径实际单线程 ⇒ 实践安全；但 `syscfg` 测试在 `cargo test` 的并行测试线程中写 env，**属于 Unix 多线程环境写入**，按 std 文档不健全（即便 std 内部 `ENV_LOCK` 保护 Rust 读写，C 库/`ToSocketAddrs` 等仍可能读 `environ`）。仓库支持 Linux 原生（AGENTS 铁律 E/开发环境），应处理。
  - Android：进程从启动起即多线程（ART/native），`lib.rs:809/823` 的写入属于 Unix 多线程；影响面有限（这些项本来就通过 `syscfg` 读取，Android 上另有 `setprop` 回退通道），但应按契约审计或改成内部覆盖表。
  - 迁移风险：edition 2024 下这些调用会要求 `unsafe`（`#[rustc_deprecated_safe_2024]`），现在没有任何 `unsafe` 包裹；未来升级 edition 会一次性暴露。
- **建议修法**：见 §1：用 `OnceLock<HashMap<String,String>>` 覆盖表替代启动期 `set_var`；测试避免写真实 env（改为给 `syscfg` 注入查询函数/表，或至少把 3 个 env 测试串行化并只在 Windows 运行）。若必须保留：显式注释「必须在创建线程前」，edition 2024 迁移时逐点 `unsafe` + 审计记录。
- **回归测试**：无直接并发测试（这是契约问题）；可加 `#[cfg(target_os = "linux")]` 的说明性测试/静态扫描，禁止在 `run_steel_front` 启动早期之后新增 `set_var`；CI 用 `cargo test -- --test-threads=1` 跑 `syscfg` 不是根治（生产 Android 仍多线程）。

---

### F-11【Low｜`app_assets` 的 `OnceLock` 缓存未按 `base_dir` 分键；先读后 set】

- **位置**：`src/app_assets.rs:250-262`；调用方 `src/app_update.rs:42`、`src/app_events.rs:234`、`src/app_render.rs:1540`；工程 base 变更 `src/engine/plugin.rs:2113-2124`；`project_base_dir` 定义 `src/engine/scene.rs:301-307`。
- **类别**：全局 `OnceLock` 状态 / 缓存键不完整 / 非原子 check-then-set（生产几乎全在主线程，并发后果有限）。
- **证据摘录**：

```rust
static CACHE: std::sync::OnceLock<Option<LoadedSoldierAsset>> = std::sync::OnceLock::new();
if let Some(cached) = CACHE.get() { return cached.clone(); }
let path = Self::default_soldier_path();
let loaded = Self::load_soldier_asset_from_path_with_base(&path, base_dir);
let _ = CACHE.set(loaded.clone());
loaded
```

- **触发路径 / 为什么是问题**：
  - 缓存只存「默认士兵资产」，但加载时 `base_dir` 会变：`RV3D_PROJECT` 启动加载、`project.load`/`project.save` 之后 `set_project_base_dir` 改变；`load_soldier_asset_with_base` 一旦在 `base_dir=None` 时缓存了默认 `assets/soldier/soldier.glb`，之后切到带自己 `assets/soldier/soldier.glb` 的工程仍返回旧资产（反之亦然）。
  - `get()` → 加载 → `set()` 非原子：两个线程同时 miss 会各自加载；`set` 只有一个成功，但**两个调用者会拿到不同的 `loaded`**，且缓存结果由先到者决定。生产调用都在主线程，实际主要风险是「工程切换后的陈旧缓存」，不是数据竞争；但一旦未来把这些调用移进线程池（例如资源预取），就会变成真正的双读竞态。
- **建议修法**：缓存键改为 `(String /*path*/, Option<PathBuf> /*base_dir*/)`（或 `OnceLock<Mutex<HashMap<...>>>`），`get_or_init` 只加载一次；工程切换时显式清缓存或按 base 分桶。`default_soldier_path()` 的 env 读取也应在缓存键里（或明确进程常量）。
- **回归测试**：用两个不同的临时 base 目录（各放一份不同的 soldier GLB）依次调用；断言两次得到各自 base 的资产（当前第二次会复用第一次的缓存而红）。再补多线程版本（可选）：两个线程在不同 base 同时调用，断言各自返回值与缓存最终值一致。

---

### F-12【Low｜锁中毒策略不统一：大量 `if let Ok` 静默失效】

- **位置**：`src/llm_cmd.rs:619-629,668-677,759-773,791-798`（`.lock().map(...)` / `if let Ok` 吞毒锁；`n_companies` 用 `unwrap_or_else(|e| e.into_inner())` 的混合策略）；`src/engine/aipc.rs:119,257-260`；`src/engine/scene.rs:1068-1080`；`src/engine/anim.rs:277-285`；`src/engine/game/collisions.rs:37`；`src/engine/game/types.rs:125-130`。
- **类别**：锁中毒 / 失败可观测性。
- **证据摘录**：

```rust
// llm_cmd.rs:668-677
if let Ok(mut m) = side.latest.lock() { *m = Some(cmds); }
if let Ok(mut h) = side.history.lock() { h.push(...); }
// llm_cmd.rs:791-798：锁中毒时 red_orders() 返回 None（不报错）
self.shared.red.latest.lock().ok().and_then(|m| m.clone())
// aipc.rs:119-122：中毒则 push_telemetry 静默丢弃
if let Ok(mut q) = self.telemetry.lock() { q.clear(); q.push(line.into()); }
```

- **触发路径 / 为什么是问题**：
  - 这些锁内的代码都很短（赋值/`clone`/`push`/`take`），正常不会 panic；但只要有一次 panic 在持锁期间发生（`Vec::push` 分配失败是 abort，不算；当前锁内 `CompanyCmd` 的 `clone` 也没有 panic 点；风险在于未来在锁内加入可能 panic 的逻辑），锁会永久中毒。
  - 采用 `if let Ok` 的路径会**静默跳过**：`latest` 不再写入但 `epoch` 照常走 ⇒ 该侧永远没有新命令；`history` 永远不更新；`push_red` 的 `situation` 永远不更新而 `n_companies` 正常；`aipc` 上报永久停止；`scene` 缓存不再命中（反复读盘）；`collisions` 事件不再被 drain/累计。进程不崩溃、无日志，属于本仓最忌讳的「静默失效」。
  - `n_companies` 的 `unwrap_or_else(|e| e.into_inner())` 与其它字段的 `if let Ok` 策略相反；`red_orders` 用 `.ok()` 吞掉毒锁后返回 `None`，会被上层当成「当前没有命令」。
- **建议修法**：统一为显式处理 poison（`unwrap_or_else(|e| e.into_inner())` 或 `match` + `log::warn!` 一次），至少在第一次遇到 poison 时留痕；对「必须保持可用」侧（llm 输入/命令、aipc telemetry）取 `into_inner()` 继续，而不是静默丢弃；`scene` 缓存可继续 `if let Ok`（只是退化为不缓存），但应注释说明。
- **回归测试**：在测试里故意让一个线程持锁 panic（`catch_unwind` 包裹 `let _g = side.latest.lock(); panic!()`），然后调用 `clear_orders`/`red_orders`/`push_red`；断言行为符合选定策略且没有静默错乱（例如 `latest` 可清空、`red_orders` 读到清空后的 None、至少一条 warn 日志——日志断言可用可注入 logger 或改为返回状态位）。

---

### F-13【Low｜启动器 `static mut APP` 与 `&'static mut` 别名风险（单线程 UI）】

- **位置**：`launcher/src/main.rs:203-207`（`static mut APP` / `unsafe fn app() -> &'static mut App`）、`:209-233`（`set_status`/`switch_page` 各自 `APP.as_mut()`）、`:310,396-405,412-419,435-438,646-653`；`launcher/src/wallpaper.rs:26-39`（`static mut TOKEN`）；`:481-490`（`pick_image_file` 同步调 PowerShell）；`check_update_ui` 的 `MessageBoxW`（`:506`）。
- **类别**：`static mut` / 别名 UB（Rust 抽象机层面），**不是线程数据竞争**。
- **证据摘录**：

```rust
static mut APP: Option<App> = None;
unsafe fn app() -> &'static mut App { APP.as_mut().unwrap() }
...
if let Some(a) = APP.as_mut() { ... }   // 多个入口各自取 &'static mut
```

- **判断**：
  - 启动器没有创建任何线程（`grep thread::spawn/thread::Builder` 无命中；`GdiplusStartup` 的 `suppress_background_thread: 0` 可能起 GDI+ 内部线程，但不触碰 `APP`/`TOKEN`）；Win32 消息在单 UI 线程派发。因此**没有跨线程数据竞争**，`TOKEN` 只在该线程初始化/读取。
  - 但 `&'static mut App` 只要在借出期间发生**重入**（同一线程再次进入 `wnd_proc`/`set_status` 并取 `APP.as_mut()`），就形成两个活跃 `&mut App` ⇒ Rust 别名 UB，即使单线程。`MessageBoxW` 会泵消息；当前 `check_update_ui` 调用 `MessageBoxW` 时不持有 `app()` 借用；`WM_PAINT` 内 `StretchBlt` 等不泵消息；`launch_game`/`switch_page` 调用 `set_status` 时前一个借用已结束（NLL）。**逐点看目前没有实际重叠**，但这是很容易被后续改动踩到的 footgun（例如在 `WM_PAINT` 借出 `a` 的块里调用 `MessageBoxW` 或 `set_status`）。
  - 附带（非并发）：`main.rs:621-638` 对壁纸调用两次 `wallpaper::load_bitmap`，第一次的 HBITMAP（`:624` 的 `let _ =`）被丢弃 ⇒ GDI 对象泄漏；与并发无关，建议一并清理。
- **建议修法**：启动器本来就是单线程，改用 `static APP: RefCell<Option<App>>`（或 `OnceLock<Mutex<Option<App>>>`）并在短暂借出后立即释放，或把 `&mut App` 作为参数贯穿 `wnd_proc`（通过 `GWLP_USERDATA` 存 `Box<App>`）；`wallpaper::TOKEN` 用 `OnceLock<usize>`/`AtomicUsize`。若保留 `static mut`，至少把 `app()` 限定在不会重入的调用点并写 SAFETY 注释。
- **回归测试**：静态检查/代码审查为主；可在启动器里加一个调试断言（借出计数 `Cell<u32>`，进入 `app()` +1、RAII 归还 -1，>1 时 `debug_assert!`），在手动打开 MessageBox 期间触发 WM_PAINT 验证当前没有重入。

---

### F-14【Low｜固定临时路径的跨进程冲突（config / launcher）】

- **位置**：`src/config.rs:207-226`（`tmp = path.with_extension("cfg.tmp")`：固定名，写后 `rename`）、`launcher/src/config.rs:36-44`（直接 `fs::write` 覆盖 `launcher.ini`，无原子替换/锁）、`launcher/src/update.rs:9,80-81`（固定 `%TEMP%\sf_release.json`/`sf_update.zip`/`sf_update_extract`）。
- **类别**：文件 IO 竞态 / TOCTOU（跨进程；同进程单线程写，不是线程数据竞争）。
- **证据摘录**：

```rust
// src/config.rs:207-220
let tmp = path.with_extension("cfg.tmp");   // 固定临时名
if let Err(e) = fs::write(&tmp, text) { ... }
if let Err(e) = fs::rename(&tmp, path) { ... }
```

- **触发路径 / 为什么是问题**：
  - 同进程：`config::save` 只在主线程（设置面板）；`scene_io`/`plugin` 的存盘也在主线程（AIPC pump 也在主线程），因此**没有线程竞争**。
  - 跨进程：同时开两个游戏实例（或一个游戏 + 测试/工具）保存配置时，二者写同一个 `~/.steel_front.cfg.tmp`，后写覆盖前写；随后各自的 `rename` 可能把对方未写完的临时文件改名成配置（`fs::write` 非原子截断+写），造成配置损坏或丢更新。`launcher` 的固定 `sf_update.zip`/`sf_update_extract` 与 `launcher.ini` 直接覆盖，双开启动器同样会互相删除/覆盖。仓库已有正例：`scene_io.rs:1600` 用 `unique_sibling_path(parent, "prefab_tmp")` 后 rename；`perf_log` 用时间戳文件名。
- **建议修法**：`config.rs` 用 `path.with_extension(format!("cfg.{}.tmp", std::process::id()))`（或带随机数 + `OpenOptions::create_new`），rename 失败清理；`launcher` 配置写入也走 tmp+rename，update 临时目录带 PID/随机；跨进程互斥可用 lock file（仅需本机单实例时）。
- **回归测试**：测试里起两个线程/两个子进程同时 `save_to`/`load_from` 同一路径（用 `unique_sibling` 前会随机失败），断言最终文件是完整合法配置；或静态测试确保临时名含 PID/随机数。

---

### F-15【Low / NEEDS-RUNTIME｜环境变量缺上限：LLM interval 溢出 + worker 线程数无界】

- **位置**：`src/llm_cmd.rs:716-719`（`RV3D_LLM_INTERVAL` 只过滤 `>= 1.0`）、`:735`（`Instant::now() + Duration::from_millis((interval * 1000.0) as u64)`）、`:742`；`src/engine/cpu.rs:1458-1463`（`env_workers` 仅 `.max(1)`，无上限）、`:1260-1279`（按 `threads` 次 `Builder::spawn`）。
- **类别**：输入校验 / 线程 panic / 资源耗尽。
- **证据摘录**：

```rust
let interval = crate::syscfg::cfg("RV3D_LLM_INTERVAL")
    .and_then(|s| s.parse::<f32>().ok())
    .filter(|v| *v >= 1.0)          // "inf" 通过；没有上限
    .unwrap_or(90.0);
...
let mut next_run = Instant::now() + Duration::from_millis((interval * 1000.0) as u64);
```

- **触发路径 / 为什么是问题**：
  - `RV3D_LLM_INTERVAL=inf`（或极大有限值，如 `1e30`）：`f32::INFINITY` 满足 `>= 1.0`；`(inf*1000.0) as u64` 在 Rust 中饱和成 `u64::MAX`；`Duration::from_millis(u64::MAX)` + `Instant::now()` 的 `Add` 在溢出时会 panic（std 的 `Instant + Duration` 使用 `checked_add` + `expect`）。该 panic 发生在 **spawn 的 llm 线程**内部，`handle` 不被检查（F-07），表现为「LLM 指挥官静默不工作」，日志里只有默认 panic 输出。**注：具体是否 panic 取决于平台 `Instant` 表示；未在运行中实测 ⇒ 标 NEEDS-RUNTIME。**
  - `RV3D_SCENE_WORKERS=100000` / `RV3D_AI_WORKERS=100000`：`env_workers` 不封顶；`ThreadPool::new` 逐个 `spawn`（失败会 fallback 执行，不会死等，但尝试创建大量线程会消耗句柄/栈内存并拖慢启动）。`cull_segment_count` 有 64 段上限，但线程数本身没上限。
- **建议修法**：`RV3D_LLM_INTERVAL` clamp 到 `[1, 3600]`（并拒绝非有限数）；`env_workers` clamp 到 `[1, 64]`（或 `hardware_concurrency` 的某个倍数）；`ThreadPool::new` 记录实际 spawn 成功数，失败时 `log::warn!` 并把 `worker_count` 设为真实数（`workers()` 当前口径见 §3.3）。
- **回归测试**：`env_workers`/interval 解析抽纯函数，表驱动测 `inf`、`NaN`、`0`、`1e30`、负数、超大值；断言 clamp 结果；`LlmCommander::start` 用一个可注入 interval 的纯函数测 `next_run` 计算。

---

## 3. 已核对 OK / 设计确认（避免误报）

以下项目是**实际核对后认为没问题**或**属于有意设计**，不是 finding：

1. **线程清单（生产 vs 测试）**
   - 生产 spawn 只有三处：`src/llm_cmd.rs:732`（`llm-commander`，仅 `RV3D_LLM`）、`src/engine/aipc.rs:75`（`aipc` accept）与 `:148`（`aipc-conn`，仅 `RV3D_AIPC`）、`src/engine/cpu.rs:1265`（`scene`/`ai` 池 worker，首次用池时创建）。
   - 测试专用：`llm_cmd.rs:847,1241,1259`（本地 HTTP 假服务器，均 join）、`cpu.rs:1784`（worker panic 测试）；`aipc` 测试启动的是生产 accept/conn 线程但 server drop 后 20ms/200ms 内退出；`net.rs` 无 spawn；`renderer`/`audio`/`app_*` 无 spawn。**没有把测试线程算成生产泄漏**；`aipc` 测试线程不 join 属 daemon 语义，生命周期短（见 F-05 的改进建议）。
2. **渲染不拆线程（AGENTS 铁律 E）**：`renderer/*` 只有主线程；`Renderer` 内 `pt_frame`/`pt_reset`/`pt_view_sig` 等 `Cell` 与 `seg_near_counts: Vec<AtomicU32>` 只在主线程 + `scene_pool` 并行工作段使用；`cull_and_upload` 的 stage A/B 通过 `par_for_each_mut_capped` join 后才进入下一阶段，`prefix` 数组只在主线程读写（`instances.rs:877-1008`）。`cull_segment_count` 上限 64 与 `CULL_MAX_SEGMENTS` 一致（`helpers.rs:642-643`、`gpu_layout.rs:286`），超 64 worker 的越界 bug 已有修复与测试。
3. **`scene_pool` / `ai_pool` 并行正确性**：
   - `par_for_each_mut_capped` 的 `done` 用 `AtomicUsize(nw-1)`，worker `_sub` `fetch_sub(AcqRel)`，`WaitOnDrop` `load(Acquire)` 自旋；`_wait` 在 `done` 之后、`f` 之前建立，局部变量逆序析构 ⇒ `_wait` 先于 `done` 销毁，参数 `f` 在局部变量之后析构（析构顺序保证先等 worker 再销毁栈上对象），首段 panic 也等待（测试 `head_segment_panic_still_waits_for_workers`、`worker_panic_does_not_hang_the_caller`）。
   - 发送失败路径由调用线程补做该段（`:1384-1399`），不再丢 1/nw 工作（测试 `dead_worker_segments_are_executed_on_the_caller`）。
   - `run_sync` 的 `slot.lock()` 只在取 `f` 时持有，`f()` 在锁外执行；worker spawn 失败时调用线程直接执行。
   - `ThreadPool::new` 的 `.spawn(...).ok()` 失败时仍把 sender 放进 `senders` 且 `worker_count = threads`（`cpu.rs:1265-1283`）⇒ `workers()` 报的是请求数而非存活数；`if pool.workers() == 0` 的跳过条件实际永假（`threads.max(1)`）。不过 `send` 失败时 `par_for_each_mut_capped` 与 `run_sync` 都会在调用线程回退执行，**正确性不受影响**，只影响测试跳过逻辑与段数（多切出的空/失效段由回退补做）。建议记录实际 spawn 成功数（F-15）。
   - `SendPtr` 的 `unsafe impl Send/Sync`（`:1180-1182`）目前只用于 `cpu.rs` 内部（`done`/`f`/切片尾段）与两个渲染调用（`geometry.rs:753` 的映射顶点 y 分量、`instances.rs:964` 的当前帧实例槽）；各段互不相交、指针指向调用方栈/映射缓冲、join 后才返回，**当前用法成立**。建议把 `SendPtr` 收窄为 `pub(crate)` 并写「仅允许 join 语义使用」的文档（见 F-08 建议）。
4. **AI 并行 (`step_ai_parallel`)**：`AiStepCtx` 全部是共享只读切片/标量（`game.rs:830-872`）；`step_npc` 只写各自 `&mut Npc` 与 `ai.rs` 的 `thread_local! ASTAR_SCRATCH`（A* 的 `RefCell` scratch，`RefCell` 无跨线程共享）；诊断计数器全部 `AtomicU64` 且 `Relaxed` 仅用于统计（`ai.rs:160-177`、`game.rs:332-345`）；`npc_vis`/`occl_*` 在主线程更新；`partition_ai_tiers` 在并行前完成。未发现未同步共享可变状态。
5. **事件缓冲**：`Game.event_buf: Arc<Mutex<Vec<CollisionEvent>>>`（`game.rs:480,548`）的 physics 回调与 `drain_collisions` 都在主线程同步执行（`game.update` 内），`Arc<Mutex>` 实际是单线程；无数据竞争（锁中毒见 F-12）。
6. **AIPC 并发结构**：监听非阻塞 + 20ms 轮询（`aipc.rs:66-68,141-155`），连接读超时 200ms；`stop` 是 `AtomicBool` 且无「通过它发布其它数据」的依赖 ⇒ `Relaxed` 可接受（无数据可见性要求）；`Drop` 置位后 accept 最多 20ms、conn 最多 200ms 退出（无 join 是 daemon 设计，进程退出由 OS 回收）；`mpsc` 无界、`pump` 在 main 线程执行插件命令（与编辑器同一张表，`app_update.rs:177`），命令不在 worker 执行；`telemetry` 锁内只做 `clear/push` 或 `take`，不在持锁时做 socket I/O；`pump` 不在持锁状态调 `exec`。除 F-01/F-02/F-03/F-05/F-06/F-12 外未发现锁序/死锁。
7. **`llm_cmd` 安全的方面**：`stopped` `Release/Relaxed` 仅作终止标志（无负载发布）；`epoch` 的 `Acquire/AcqRel` 顺序正确（问题是检查-写入不原子，不是内存序）；所有锁都是「逐个字段、语句内释放」，没有嵌套锁/锁序死锁；`Shared` 由 `Arc` 持有，drop 后后台线程不会访问已释放内存；`log_decision` 的 `data/llm_decisions.jsonl` 在生产路径（一个进程一个 `Game`）由唯一 llm 线程写（主线程不写该文件）；HTTP 单测服务器都 join。除 F-04/F-07/F-12/F-15 外 OK。
8. **网络无 socket 线程（重要，防止误报）**：`src/net.rs` 全文件无 `thread::spawn`/`Arc`/`Mutex`/`static`；`Server::bind`（`:1804-1807`）与 `Client::connect`（`:2306-2310`）都 `set_nonblocking(true)`；`Game::step_net`（`engine/game/net.rs:210-212`）在主线程 `update()` 内轮询；服务端 `step_net_server` 用 `server.recv()` 非阻塞并限制 `MAX_PACKETS_PER_FRAME=256`（`:253-260`）；客户端 `step_net_client` 的 `client.recv()` 非阻塞（`:499-503`）；`Client` 的 `Cell`/`RefCell` 字段（`net.rs:2221-2230`）使其 `!Sync`，编译期阻止跨线程共享；`recv_timeout`（`:2018-2029`）仅测试调用；`rdv_register`/`rdv_resolve`（`:917-965`）用独立临时 UDP socket 做 2s/5s 阻塞，仅在启动期 `run_steel_front` 调用（`:963,978`），不在游戏循环。**不存在「net 线程与主线程共享」；如果报告里有人说有 socket 线程，是误报。**
9. **音频（ALSA/主线程）**：`AlsaSink` 的 `Pcm` 裸指针/`scratch` 只主线程；`API: OnceLock<Option<Api>>` 初始化无重入（`dlopen` + `dlsym` 静态函数）；`warn_write_error` 里的 `api()` 也在打开成功之后，不会在 `OnceLock` 初始化中递归；`finish` 的 `drain` 非阻塞立即返回是已记录行为；`dlclose` 刻意不做。Windows 侧见 F-09；回调 `free` 的 Mutex 使用、`waveOutWrite` 失败归还 idx、`Arc` 由 sink 持有均核对为正确；**不报告「音频回调与主线程共享 bool」之类误报**（没有这种共享状态；`queued` 字段已删）。
10. **`OnceLock` 初始化无重入**：通读/抽查 `asset_source::GLOBAL`（`install` 在 `run_steel_front` 早期、任何线程前）、`audio_out::API`、`cpu::TOPOLOGY/AVX512_ALLOWED/SCENE_POOL/AI_POOL`、`app_assets::CACHE`、`app_window::no_capture`、`app_update` 的 DIAG/AUTO_* / BOOM_PERIOD、`game/diag.rs`、`lighting::SIZE`、`simd::WARNED`、`renderer/*` 的 OnceLock/Once：初始化闭包都不回调自身或同一锁；`SCENE_POOL`/`AI_POOL` 初始化里 `ThreadPool::new` 会调用 `topology()`（另一个 OnceLock，且先初始化），worker 启动后只做 pin + recv，不会反向等待池初始化（`spawn` 不 join）⇒ 无死锁。`asset_source::GLOBAL` 的 `install` 若晚于首次 `global()` 会被 `let _ = GLOBAL.set` 忽略（`asset_source.rs:186-189`），这是「首次安装生效」的已文档行为；启动顺序保证 `install` 在第一次读资产前。
11. **主线程 `Atomic*` 诊断闩**：`app_update.rs` 的 `AUTO_STARTED`/`LAST`/`NEXT_BOOM`/`FRAMES`、`app_render.rs` 的 `DUMPED*`/`N`、`app_window.rs` 的 `last_fg_pid`、`renderer/*` 的 `TICK`/`WARNED`/`ONCE`、`game/npc_ai.rs` 的 `TICK`、`game.rs` 的 `NOTE_*`、`game/projectiles.rs` 的 `PROJ_*`：要么只在主线程（`Atomic` 是过度设计但无错），要么只在并行 AI 的诊断计数（`Relaxed` 统计可接受）。`last_fg_pid` 的 `Relaxed` 仅用于日志，无发布语义。**不建议把 `Relaxed` 统计计数改 `SeqCst`。**
12. **`file IO` 线程归属**：`perf_log`（`logs/perf_*.log`）只在主线程 `GameApp` 内，退出 `finish`；`scene_io`/`plugin` 的保存/导出/读取由主线程（编辑器或 AIPC pump）执行；`llm_cmd` 的 `data/llm_decisions.jsonl` 由后台 llm 线程写（每行一次 `open(append)+writeln`；生产路径一个进程一个 `Game` ⇒ 只有一条 llm 线程；若同进程构造多个 `Game`（测试/未来重开）则可能多条线程追加交错——不是数据竞争但会插行）；`config.rs` 主线程原子写；`app_render` 的调试导出（`RV3D_DUMP_ALL` 等）主线程一次性；`renderer/pt_render.rs:497` 的 `screenshots/pt_ref.bmp` 主线程。**同进程生产路径内没有两条线程写同一文件**（除 F-14 的跨进程临时路径）。
13. **等待有界性抽查**：`renderer/frame.rs:480-516` 的 acquire 重试有 `ACQUIRE_STALL_FALLBACK`/`ACQUIRE_STALL_MAX` 上界，`sleep(2ms)` 在重试路径内；`net.rs::recv_timeout` 只在测试；`rdv_register/rdv_resolve` 有 2s/5s 超时；`aipc` 读/回执超时均有界。未发现「持锁做阻塞 IO」或「无限阻塞主线程」的生产路径（F-01 是「超时后仍执行」，不是主线程被无限阻塞）。Vulkan fence/acquire 的完整上界审计不在本次竞争态范围（AGENTS 已有 `swapchain_waits_are_bounded` 等判据；本轮未重跑）。
14. **`launcher` 单线程 Win32 GUI**：没有线程创建；`set_default_env`/`CreateProcessW`/环境恢复是同一 UI 线程同步顺序，子进程在 `CreateProcessW` 时已复制环境，随后恢复父环境不影响子进程；`static mut` 风险见 F-13（非数据竞争）。
15. **测试侧的线程边界**：`llm_cmd` 的单测本地 HTTP 服务器线程都 `join()`（`:871,1255,1273`）；`cpu` 的 panic 测试用本地 `ThreadPool` 避免污染全局池（`:1774-1775` 注释）；`aipc` 测试只断言单客户端，未覆盖多客户端/超时后执行（见 F-01/F-02 的测试缺口）；`syscfg` 的 env 测试是唯一直接改进程 env 的测试（F-10）；`net` 的环回测试没有线程，靠多轮 `update` 推进。

---

## 4. 覆盖清单

| 文件 / 范围 | 覆盖方式 | 结论 |
|---|---|---|
| `src/llm_cmd.rs` | 通读 540-900 + 900-1310（含全部线程/锁/epoch/Drop/测试），grep 全文件 | **F-04/F-07/F-12/F-15**；`handle` 不 join 已文档；HTTP 测试线程 join |
| `src/engine/aipc.rs` | **全文 364 行通读**（生产 + 测试） | **F-01/F-02/F-03/F-05/F-06/F-12**；stop/锁/通道结构 OK |
| `src/engine/cpu.rs` | 通读 330-620、1160-1533、1550-1870；grep 全部 `SendPtr`/池调用点 | **F-08**；panic 安全/内存序/回退 OK；`workers()` 口径见 §3.3 |
| `src/audio_out.rs` | 通读 1-280、360-500、620-1276；grep 全部回调/OnceLock/Drop | **F-09（NEEDS-RUNTIME）**；其余 OK |
| `src/audio.rs` | grep 无线程/无共享 `static`；`spawn` 为声部（voice）非线程 | OK |
| `src/net.rs` + `src/engine/game/net.rs` | grep 全部线程/同步原语（net.rs 零命中）+ 读 `Server`/`Client`/`step_net*`/`recv_timeout`/RDV | **无 socket 线程**；主线程非阻塞；OK |
| `src/app_update.rs` | 通读 1-250、500-1091；grep 全部 `static`/AIPC 调用 | AIPC pump/telemetry 归 F-01/F-02；主线程闩 OK |
| `src/app_init.rs` | 通读 1-160、160-266 | AIPC 启动时机是 F-01 触发条件之一 |
| `src/app_assets.rs` | 读 220-305、330-350；grep 调用点 | **F-11** |
| `src/app_window.rs` | 读 40-159、230-290；grep `static` | 主线程 Atomic/OnceLock OK |
| `src/app_render.rs` / `app_gun.rs` / `app_events.rs` | grep 全部线程/同步原语；读 AIPC 无关的 `OnceLock`/导出/渲染初始化点 | 主线程；OK |
| `src/lib.rs` | 通读 660-1010 + grep `static`/`env`/`GameApp` 字段；核对字段析构顺序 | 启动 env 写入（F-10）；AIPC/网络启动顺序（F-01）；`EXIT_T0` 主线程 |
| `src/syscfg.rs` | 全文 122 行 | F-10（env 测试/契约）；`cfg` 读取本身无共享写 |
| `src/engine/game.rs` / `session.rs` / `npc_ai.rs` / `ai_util.rs` / `diag.rs` / `waves.rs` / `map_util.rs` / `player.rs` / `projectiles.rs` / `collisions.rs` / `types.rs` | grep 全部线程/锁/原子/`static`；读并行 AI、`AiStepCtx`、`LlmCommander` 调用、`EventBuffer`、`game.update` 顺序 | AI 并行 OK；`EventBuffer` 单线程；F-04 调用链；F-12 毒锁 |
| `src/engine/ai.rs` | 读 150-230、320-409 + grep 全部 `static`/`thread_local` | thread_local scratch / 原子诊断 OK |
| `src/engine/scene.rs` / `anim.rs` / `asset_source.rs` / `lighting.rs` / `config.rs` / `perf_log.rs` / `scene_io.rs` / `plugin.rs` / `simd.rs` | grep 同步原语/线程；读缓存、锁、文件写、环境读取 | 缓存/毒锁（F-11/F-12/F-14）；其余 OK |
| `src/engine/renderer/{instances,geometry,frame,helpers,shadow,descriptors,record,parts}.rs`、`renderer.rs` | 重点读并行剔除/地形写入；grep 全部线程/OnceLock/Atomic | 并行段 Disjoint + join OK；主线程闩 OK；Vulkan 等待未重审 |
| `launcher/src/*`（6 文件） | 通读 main.rs 相关段 + config/update/install/wallpaper/shortcut；grep 线程/unsafe/env/文件 | **F-13/F-14/F-10**；单线程无数据竞争；壁纸重复加载为顺带观察 |
| 测试 | grep 全部 `thread::spawn`/`#[test]` 相关；核对 llm/aipc/cpu/net/syscfg 测试 | 测试线程边界见 §3.15；F-01/F-02/F-04 的测试缺口已列 |

---

## 5. 附：按优先级的落地建议

1. **先修 F-01**（AIPC 过期请求）：改动小（`AiRequest.deadline` + `pump` 跳过过期），收益明确 —— 直接消除「回 ERR 但副作用仍发生」这一最容易被 AI 客户端放大的竞态。
2. **再修 F-02 + F-03**（AIPC telemetry 广播与半行保留）：两者都在 `aipc.rs`，可一次补多客户端/分段发送测试。
3. **F-04**（LLM 状态收拢到一个 `Mutex<SideState>`）：一次解决 epoch/clear/situation/双锁四个窗口，并补确定性交错测试。
4. **F-05/F-06**（AIPC 资源上限/accept 错误分类）与 **F-07/F-15**（LLM 停止粒度/参数上限）作为健壮性批次。
5. **F-09**（Windows 音频析构）在真机 Windows 跑压力测试确认；在确认前，建议至少把 `ctx` 字段移到 `buffers` 之后或成功路径也保留 `Arc` 到进程结束（零成本换确定性）。
6. **F-10/F-11/F-12/F-13/F-14** 属于契约/可维护性/跨进程/测试隔离，可随对应模块的下一次改动一并处理。

**没有发现需要立即中断本轮审查的 Critical 级内存安全/死锁缺陷。** 需要 lead 决定优先级的主要是 F-01（AIPC 默认关但一旦启用是确定性错误行为）与 F-04（LLM 模式、低概率但要靠确定性测试才能防回归）。
