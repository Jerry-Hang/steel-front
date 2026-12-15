# Steel Front — 非渲染器 unsafe / FFI 专项审查（task-2）

- **审查基线**：HEAD `8fee8a4`（lead 提供）；基线 `cargo build --release` 0 警告、`cargo test --release` 1148 passed + 4 ignored（lead 提供，本人未复跑）。
- **审查范围**：渲染器之外所有 `unsafe` / FFI：`src/engine/simd.rs`、`src/engine/cpu.rs`、`src/audio_out.rs`、`src/engine/renderer/geometry.rs` 的 `morph_heights_*`、`src/engine/renderer/instances.rs` 的 `cull_spheres_*`、`src/app_window.rs`、`src/syscfg.rs`、`src/android_log.rs`、`src/llm_cmd.rs`、`src/net.rs`、`src/lib.rs` 与 `src/app_*.rs` 中的 `unsafe`、`launcher/src/*.rs`（Win32 结构体/函数声明、`APP` 全局、`CreateProcessW`、GDI+、shell/对话框）。
- **方法 / 纪律**：只读 `read` / `grep`，对照本机 rust-src、Windows SDK `mmreg.h` / `mmsystem.h` 与 cargo registry 中 `windows-0.62.2` 的 Win32 元数据做 ABI 核对；**本轮没有运行 cargo / git / 任何构建、测试或改动仓库状态的命令**；**未修改 `src/`、`launcher/src/`**；唯一写入 = 本文件。
- **审查期间工作树变化（行号以最新 read 为准）**：
  - `src/audio_out.rs`：`WOM_DONE` 在审查开始时为 `0x0003`，已由 lead/他人修成 `0x03BD`（当前 `:131`），并加判据 `wom_done_matches_mmsystem_header`（`:1323`）。**本报告保留完整证据与影响分析**（U-01）。
  - `src/engine/cpu.rs`：`pin_current_thread` 的 `c < threads` 已修为 `c < 1024`（当前 `:1122-1131`），**本报告保留原缺陷与修复判定**（U-04）。
  - 其余范围内文件在本次审查期间未改（已用 mtime 复核）；若后续继续修复，**行号以 `read` 为准**。
- **与 task-3（`review_work/concurrency.md`）的去重**：U-03 与 task-3 F-09（Windows waveOut 关闭回调生命周期）、U-15 与 F-13（`static mut APP` 重入）、U-13 与 F-13 的「壁纸重复加载」顺带观察同源；本报告保留并**补充 FFI 契约 / ABI 角度的证据与修法**，交叉引用处标明。其余 finding 为 task-3 未覆盖项（死 worker 挂死窗口、SIMD 长度不变量、强制 AVX-512 策略、GLPI 头部解引用、launcher `update.rs` 解析、COM 初始化、`wnd_proc` panic 边界等）。
- **判定口径**：Critical = 现行生产路径的 UB/内存破坏/安全；High = 可确定性触发的严重功能破坏或挂死；Medium = 需特定条件/可选路径或潜在 UB；Comment-only = 健壮性/契约/注释/潜在风险。`NEEDS-RUNTIME` = 结论依赖真实设备/运行时，静态无法闭合。

---

## 0. Top findings 摘要

| 编号 | 严重度 | 位置 | 一句话 |
|---|---|---|---|
| U-01 | **High**（已修复；功能上接近 Critical） | `src/audio_out.rs:125`（现 `:131`）、`:161` | `WOM_DONE` 写成 `0x0003`（正确 `0x03BD`）⇒ waveOut 回调永远被忽略 ⇒ 4 块缓冲（≈170ms）后永久静音 |
| U-02 | **High**（NEEDS-RUNTIME 复现） | `src/engine/cpu.rs:1358-1414`、`:1268-1281` | worker panic 后线程未及 drop `rx` 时，下一次 `send` 可返回 `Ok` 但消息随 `rx` 丢弃 ⇒ `done` 永不归零 ⇒ `WaitOnDrop` 无上界死转（进程假死） |
| U-03 | Medium（NEEDS-RUNTIME） | `src/audio_out.rs:982-1021`、`:154-171`、`:835-843` | Drop 忽略 `waveOutUnprepareHeader` 返回值、不等回调静默；仅 `waveOutClose` 失败时泄漏；成功路径仍可能在回调/驱动仍持有对象时释放 `ctx`/`buffers` |
| U-04 | Medium（审查期间已修） | `src/engine/cpu.rs:1119-1135`（原 `1122-1131`） | `pin_current_thread` 用 `threads`（数量）当掩码上界；非连续在线核（`0,2,4`）会静默丢掉编号 ≥ 数量的核，可能空掩码绑核失败 |
| U-05 | Medium | `src/engine/renderer/geometry.rs:641-726`、`:546-638` | 安全入口 `morph_heights_dispatch` 不校验 `base/coarse/out` 等长；SIMD 按 `out.len()` 裸读 `base/coarse`，失配即越界读（标量路径只会 panic） |
| U-06 | Medium | `src/engine/renderer/instances.rs:1033-1125`、`:88-90` 等 | `cull_spheres_dispatch` 只有 `debug_assert_eq!`（release 被剔除）；`cx.len()` 来自 `cx`，其余三数组按它裸读，失配即越界读 |
| U-07 | Medium | `src/engine/simd.rs:91-128`；`geometry.rs:645-682`；`instances.rs:1044-1081` | 强制选路只查 `is_x86_feature_detected!`，绕过 `avx512_enabled()` ⇒ `RV3D_DISABLE_AVX512=1 + RV3D_FORCE_SIMD=avx512` 仍跑 AVX-512，与 AGENTS 铁律 E 及 `docs/progress/ai-net-audio.md:31-32` 的「可达回退组合」矛盾 |
| U-08 | Medium（潜在） | `src/engine/cpu.rs:241-255`（`:247`） | `walk` 在只保证 `off + 8 <= bytes` 后创建 48 字节 `&InfoEx`；截断/畸形条目（该函数声称要防的情况）会越界建立引用；`sz` 非 8 倍数时还假设了对齐 |
| U-09 | Medium | `launcher/src/update.rs:27-39` | JSON 子串偏移 off-by-one：tag 丢首字符（非 ASCII 首字符会触发非 char 边界 panic）；`browser_download_url` 偏移落在模式内部 ⇒ `zip_url` 恒为 `None`，自动更新永不下载 zip |
| U-10 | Medium | `launcher/src/main.rs:300-477`（`:205-207`）；`update.rs:28` | `wnd_proc` 是 `unsafe extern "system" fn`，无 `catch_unwind`；Rust 跨 C ABI 的 panic 会 abort 进程（非 UB，但用户可见崩溃），已有 `update.rs:28` 可触发 |
| U-11 | Medium（NEEDS-RUNTIME） | `launcher/src/main.rs:341-372`、`:421-441` | 调 `SHBrowseForFolderW` 前从未初始化 COM（文档要求 apartment-threaded，且用了 `BIF_NEWDIALOGSTYLE`）；返回的 PIDL 从未 `CoTaskMemFree`（每次浏览泄漏） |
| U-12 | Comment-only | `src/engine/cpu.rs:594-624` | `probe_per_cpu` 的 `mask[cpu / 64]` 无 `cpu < 1024` 保护；`saved == false` 时无法恢复原亲和且不告警（残留线程绑在最后探测的核上） |
| U-13 | Comment-only | `launcher/src/main.rs:621-638`；`launcher/src/wallpaper.rs:43-66` | 启动时对同一壁纸调用两次 `load_bitmap`，第一次 HBITMAP 丢弃 ⇒ GDI 对象泄漏；`load_bitmap` 在 `w==0/h==0` 的失败路径也会泄漏已创建的非空 `hbm` |
| U-14 | Comment-only | `src/engine/cpu.rs:1181-1192`、`:1224-1230` | `SendPtr` 字段 `pub` + 无 `unsafe` 构造 + 无条件 `Send/Sync`；当前解引用全在 unsafe 内且由 join 保证，但抽象边界脆弱 |
| U-15 | Comment-only | `launcher/src/main.rs:203-207`、`:209-233`、`:226-234`；`wallpaper.rs:26-40` | `static mut APP` + `app() -> &'static mut App`：单线程无数据竞争，但可重入 Win32 消息（`ShowWindow`/`SetWindowText` 通知/模态泵）与 `&'static mut` 别名是理论 UB 面；当前未发现实际重叠 |
| U-16 | Comment-only | `AGENTS.md:450-453`、`:501` vs `src/engine/cpu.rs:431`、`:567`、`:1120` | AGENTS 写「`sched_setaffinity` 仅 `target_os="linux"`」，代码实际 `linux + android`；AGENTS 的 AVX-512/FORCE 语义需与 U-07 修复同步 |
| U-17 | Comment-only | `src/engine/renderer/instances.rs:114-115`、`:183-184`、`:379-380` vs `:59-70` | NaN 输入下 cull 的 SIMD 与标量语义相反（SIMD 视为剔除、标量视为可见）；当前注释假定「NaN 不可能」，但无入口断言 |
| U-18 | Comment-only | `src/audio_out.rs:97-107`、`:202-210` | `WaveFormatEx` 用 `#[repr(C)]`（x64 大小 20），Win32 `WAVEFORMATEX` 在 `pshpack1` 下为 18；字段偏移相同、`cbSize=0` 且 `waveOutOpen` 无 size 参数 ⇒ 当前无害，但 ABI 非严格一致 |

> **未发现现行生产路径上的确定性 UB**；两处高风险是 U-02 的挂死窗口（非 UB、但不可恢复）与 U-03 的 NEEDS-RUNTIME 潜在 UAF，其余为潜在越界/契约/政策/功能问题。**没有把 AGENTS 记录的刻意设计当 bug**：AArch64 NEON 4 实例/批非 FMA 逐位一致、AVX-512 的 Zen4/Zen5 + Intel 过滤、`sched_setaffinity` 仅 Linux/Android、启动器单线程 Win32 GUI、`#![allow(non_snake_case, static_mut_refs)]` 均按设计处理；仅在与文档/约束实际矛盾处报告（U-07/U-16）。

---

## 1. Findings（按严重度）

### U-01【High（已修复）｜Windows waveOut 回调消息常量写错 ⇒ 约 170ms 后永久静音】

- **位置**：`src/audio_out.rs:125`（审查开始时的 `const WOM_DONE: u32 = 0x0003;`；**当前已修为 `:131`** `pub(super) const WOM_DONE: u32 = 0x03BD;`）；消费点 `wave_callback` 当前 `:154-171`（`:161` `if msg != WOM_DONE { return; }`）；新判据 `:1314-1333`。
- **类别**：Win32 FFI 消息常量 / ABI。
- **证据摘录**：

```rust
// 审查开始时 src/audio_out.rs:122-125
const WAVE_FORMAT_PCM: u16 = 0x0001;
const WAVE_MAPPER: u32 = 0xFFFF_FFFF;
const CALLBACK_FUNCTION: u32 = 0x0003_0000;
const WOM_DONE: u32 = 0x0003;          // ← 错：这是 CALLBACK_FUNCTION 的低半截

// src/audio_out.rs:154-170
extern "system" fn wave_callback(_hwo: usize, msg: u32, dw_user: usize, dw1: usize, _dw2: usize) {
    if msg != WOM_DONE { return; }     // 永真 ⇒ 永远提前返回
    let idx = unsafe { (*(dw1 as *const WaveHdr)).dw_user };
    if let Ok(mut free) = ctx.free.lock() { free.push(idx); }
}
```

- **为什么是问题**：
  1. `mmsyscom.h` / `mmeapi.h`：`#define MM_WOM_DONE 0x3BD`、`WOM_DONE = MM_WOM_DONE`；`windows-0.62.2` 元数据为 `MM_WOM_DONE = 957u32`（= `0x3BD`）。`0x0003` 与 `CALLBACK_FUNCTION = 0x30000` 的低 16 位相同，疑为抄错。
  2. 回调收到 `0x3BD`，`msg != 0x0003` 恒真 ⇒ `free` 空闲表**从不归还**。`WaveOutSink::submit` 初始 `free=(0..4)`，4 块（4×2048 帧，48kHz 下 ≈170.6ms）用完后再也拿不到缓冲，之后每帧走「队列已满 ⇒ 丢弃」，只打一条 `first_starved_drop` 告警。**听感：短暂有声后永久静音，不 panic、不报错、无 VUID**——正是 FFI 常量写错最典型的静默形态。
  3. 审查开始时该路径**没有任何单测**（全仓 `WOM_DONE` 仅此一处；Windows 专有代码也不在 Linux CI 里），基线 1148 tests 全绿抓不到。
- **修复 / 验证**：
  - 已改为 `0x03BD`（当前 `:131`），注释写明 `mmsyscom.h:176` 与正确/错误值对比；新判据 `wom_done_matches_mmsystem_header`（`:1323`）同时做源码文本断言与 Windows 下常量断言。
  - **待 lead 复跑**：`cargo build --release`（0 警告）+ `cargo test --release wom_done_matches_mmsystem_header`；Windows 真机播 >1s，确认不再出现 `audio: 4 个缓冲全在播…` 的一次性告警且声音持续。
  - 备选加固：把 3 个 waveOut 消息常量（`WOM_OPEN=0x03BB`/`WOM_CLOSE=0x03BC`/`WOM_DONE=0x03BD`）集中成一组带来源注释的常量（现在只用到 `WOM_DONE`）。

---

### U-02【High（NEEDS-RUNTIME 复现；逻辑可静态闭合）｜worker panic 后的「第二次 send 成功但消息被丢」⇒ `done` 永不归零、调用线程死转】

- **位置**：`src/engine/cpu.rs:1358-1414`（`done`/`_wait`/`send`/fallback/首段）；worker 循环 `:1268-1281`；相关测试 `:1716-1740`（`:1730` 睡 150ms）、`:1778-1807`。
- **类别**：线程池 / `mpsc` 生命周期竞态 / 无上界等待（liveness）。
- **证据摘录**：

```rust
// src/engine/cpu.rs:1268-1281（worker 循环；job 里 panic 直接展开出线程，rx 随闭包 drop）
std::thread::Builder::new().name(tname).spawn(move || {
    if !cpus.is_empty() { CpuTopology::pin_current_thread(&cpus); }
    while let Ok(msg) = rx.recv() {
        match msg { PoolMsg::Run(job) => job(), PoolMsg::Stop => break }
    }
}).ok();

// :1358-1362
let done = AtomicUsize::new(nw - 1);
let done_ptr = SendPtr(&done as *const AtomicUsize as *mut AtomicUsize);
let _wait = WaitOnDrop(&done);
// :1368
let send_result = self.senders[w - 1].send(PoolMsg::Run(Box::new(move || { let _sub = SubOnDrop(done_ptr); ... })));
// :1387-1402
if send_result.is_err() {
    unsafe {
        (*done_ptr.get()).fetch_sub(1, Ordering::AcqRel);
        ...
        f(w, start, seg);              // 只有 send 明确返回 Err 才补做
    }
}
// :1414
f(0, 0, head);
// 末尾没有等待；等待靠 _wait 的 Drop ⇒ 无上界自旋
```

- **为什么是问题（时序）**：
  1. 某 worker 的 `f` panic ⇒ `_sub`（`SubOnDrop`）在展开时 `fetch_sub`，`done` 可以降到 0；`_wait` 的 Drop 于是返回，**但 worker 线程还在展开中，`rx` 尚未 drop**（`rx` 是线程闭包捕获的局部变量，只有线程真正退出才析构）。
  2. 调用方马上发起下一次 `par_for_each_mut`（生产上：`npc_ai.rs:448-459` 每帧 near/far 两次；`geometry.rs:755` morph；`instances.rs:943,1007` 并行剔除阶段 A/B，`RV3D_CULL_PARALLEL=1` 时）。
  3. 此时 `mpsc::Sender::send` **可以返回 `Ok`**（接收端还在）；消息进入 channel 后，worker 完成展开、drop `rx`，队列里的消息被一并丢弃。
  4. 该段对应的 `done` 永远不会被递减（既没执行 `_sub` 构造，也没走 `send_result.is_err()` 的补做分支）⇒ `WaitOnDrop` 的 `while done != 0 { yield_now(); }` 永远转；**无超时、无日志、无 panic**，表现为进程/帧循环假死。
  - 之所以现有测试没抓到：`dead_worker_segments_are_executed_on_the_caller` 在 panic 后 `sleep(150ms)` 再发第二次（`:1730`），正好把竞态窗口让过去了；`worker_panic_does_not_hang_the_caller` 只测单次调用。
  - 附带：worker panic 不会传播给调用方（`done` 是唯一同步）；`run_sync` 的任务 panic 会让 worker[0] 死掉并把调用方在 `rx.recv().expect("run_sync 执行失败")`（`:1439`）处 panic，之后同一池的并行调用也会进入本 race。**不是 UB**（panic 后 worker 不再访问 `f`/`data`；捕获量均为 Copy），但属于不可恢复的挂死。
- **建议修法（任一，推荐 1+2）**：
  1. **让「消息被丢弃」也释放计数**：把 `PoolMsg::Run` 的闭包包一层 `RunGuard`（持有 `done_ptr`，`Drop` 时若未执行则 `fetch_sub`）。这样最坏情况该段被跳过但不挂死；为不静默丢段，可在 guard 的 Drop 里记录 `seg` 到调用方共享的「未执行段」表，调用线程在等待结束后补做（或至少 `log::error!`）。
  2. **worker 捕获 job panic**：在 `while let Ok(msg)` 内 `let r = std::panic::catch_unwind(AssertUnwindSafe(|| job())); if r.is_err() { log::error!(...); }`，保证线程不死（`_sub` 仍负责递减）；配合 `RunGuard` 处理线程真正退出/spawn 失败。
  3. 回归测试：本地 `ThreadPool::new(&[0], 1, ...)`，让 seg=1 panic，**不 sleep** 立刻再调一次 `par_for_each_mut`（外层用 `catch_unwind` + 独立线程/通道 2s 超时）；断言第二次调用返回且所有段被执行/或至少不挂死。当前实现有概率红/挂死，修后稳定通过。
- **验证**：本人未运行 cargo；静态时序如上。建议 lead 先按第 1 条补 `RunGuard`，再按第 3 条加无 sleep 回归。

---

### U-03【Medium（NEEDS-RUNTIME）｜`WaveOutSink::drop` 成功路径仍未证明回调静默；忽略 `waveOutUnprepareHeader` 返回值】

- **位置**：`src/audio_out.rs:982-1021`（Drop：`:989` reset、`:990-996` unprepare、`:1006-1016` close/失败泄漏）；回调 `:154-171`（`:164` 裸 `&CallbackCtx`）；字段顺序 `:835-843`（`ctx` 在 `buffers` 之前）。
- **类别**：FFI 回调生命周期 / 跨 FFI 对象析构 / 潜在 UAF；**与 task-3 F-09 同源**（task-3 记 Low/NEEDS-RUNTIME；本报告补 FFI 契约证据并建议 Medium）。
- **证据摘录**：

```rust
// src/audio_out.rs:988-1016
unsafe {
    win::waveOutReset(self.handle);
    for b in self.buffers.iter_mut() {
        win::waveOutUnprepareHeader(self.handle, &mut b.hdr as *mut _, size_of::<WaveHdr>() as u32);
        // ↑ 返回值被丢弃：WAVERR_STILLPLAYING 时缓冲仍在驱动手里
    }
    let rc = win::waveOutClose(self.handle);
    if rc != 0 { /* forget ctx + buffers（正确） */ }
    // rc == 0 路径：没有等待回调/未归还缓冲，Drop 结束即释放 ctx 与 buffers
}
```

- **为什么是问题**：
  1. `waveOutReset` 文档语义是「停止播放并把所有 pending 缓冲标为 done」，**不保证回调已执行完毕/不再派发**；对 `CALLBACK_FUNCTION`，`WOM_DONE` 由 winmm 的回调线程异步投递。
  2. `waveOutUnprepareHeader` 可能返回 `WAVERR_STILLPLAYING`（回调/驱动尚未完成）；代码**丢弃返回值**，继续 `waveOutClose`。`waveOutClose` 在 reset 之后可以返回成功（设备已不 playing），于是泄漏分支不触发。
  3. 此时 Drop 结束：`ctx`（`Arc<CallbackCtx>`）被释放，`buffers` 被释放；若仍有 `WOM_DONE` 在飞/已排队，回调的 `dw_user` 解引用得到悬垂 `&CallbackCtx` 并 `lock()` 已释放的 `Mutex`；`dw1` 指向已释放的 `WaveHdr`；若某块 unprepare 失败，驱动可能还握着已释放的 `lpData`。这是 UAF 窗口（任务-3 的 F-09 只点了「close 成功但回调在飞」；本报告补「unprepare 返回值被丢弃」使窗口更容易进入）。
  4. 外部对照：Chromium `waveout_output_win.cc` 的历史修复明确写「Stop watching... wait till all the callbacks are complete... before waveOutReset to avoid race condition」并专门处理「callback 销毁后仍被通知」；说明这确实是 WinMM 的已知契约边界，不能靠 close 返回值推断回调静默。参考：<https://codereview.chromium.org/186633008>、<https://chromium.googlesource.com/chromium/src/media/+/99593b41aa79c92dbf24ee9a789f848e1d4ab312/audio/win/waveout_output_win.cc>。
- **建议修法**：
  1. 在 `CallbackCtx` 维护 `submitted`/`returned` 计数（或只等待 `free.len()==BUFFER_COUNT`），`Drop` 里 `waveOutReset` 后**有界等待**（如 200ms，超时则按失败路径**泄漏** `ctx`+`buffers`，不释放）；每次 `waveOutUnprepareHeader` 检查返回值，非 0 时同样走泄漏路径。
  2. 简单稳妥（进程退出场景）：**无论 close 成败都泄漏** `ctx`/`buffers`（几十 KB；进程退出无成本），只在正常 `close==0` 时释放 handle；或将 `ctx` 改为进程级 `OnceLock` 永不 drop。若想释放，则必须等回调静默。
  3. 字段顺序把 `ctx` 放到 `buffers` 之后（至少保证缓冲先释放）——但**不能代替**回调静默证明。
  4. 验证：Windows 真机 + 高频 `new/write/drop` 压力（200 轮）+ ASan/PageHeap；`WOM_DONE` 修复后 `free` 能正常回收，但「退出时仍在播」窗口依然存在。
- **备注**：本 finding 的严重度依赖 WinMM 对 close 后回调的保证，标 **NEEDS-RUNTIME**；若 lead 按 task-3 F-09 的口径记为 Low，可保留其结论，但**请至少补上 unprepare 返回值检查/有界等待**，成本很低。

---

### U-04【Medium（审查期间已修复）｜`pin_current_thread` 用「在线核数量」当掩码上界，非连续在线核静默丢核】

- **位置**：当前 `src/engine/cpu.rs:1119-1135`（已修为 `c < 1024`，`:1122-1131` 注释写明）；对照 `pin_main_thread` `:1047-1052`（2026-10-19 已改 `c < 1024`）；文档 `docs/PROGRESS.md:918-927`。
- **类别**：CPU 亲和 / 非连续在线核（容器、Android 核上下线、高编号核）。
- **原缺陷证据**：

```rust
// 审查开始时 cpu.rs:1119-1131
pub fn pin_current_thread(set: &[usize]) -> bool {
    let threads = topology().threads;      // 在线核「数量」，不是最大编号
    let mut mask = [0u64; 16];
    for &c in set {
        if c < threads {                   // "0,2,4" ⇒ threads=3，编号 4 被静默丢弃！
            mask[c / 64] |= 1u64 << (c % 64);
        }
    }
    unsafe { sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), mask.as_ptr()) == 0 }
}
```

- **为什么是问题**：`topology().threads = cpu_thread_count()` 是 `/sys/devices/system/cpu/online` 的**数量**，而 `set` 里的 `c` 是 **vCPU 编号**。非连续在线核（如 `0,2,4` ⇒ `threads=3`）或高编号核（如 `70`）会被 `c < threads` 静默过滤；若 `set=[4]`（`RV3D_AI_CPUS=4` 或拓扑集合为 `[4]`）掩码为全 0，`sched_setaffinity` 返回 `EINVAL`、worker 保持未绑定（返回值被 `ThreadPool::new` 忽略，无告警）。这正是 2026-10-19 修 `pin_main_thread` 时点名的同一形态（`cpu.rs:1047-1052` 注释），而 `pin_current_thread` 当时漏改。
- **修复判定**：当前 `:1126-1131` 改为 `c < 1024`、`mask[c/64] |= 1u64 << (c%64)`，与 `pin_main_thread` 同口径；注释写清了原因。**修复正确**（掩码容量 16×u64=1024 位，与 `sched_setaffinity` 的 128B `cpu_set_t` 一致）。
- **仍缺 / 建议**：
  - 没有针对本函数的判据：`parse_online_list_handles_non_contiguous_cores` 只断言线上真实 id `<1024`，没测「`set=[4]` 在 `threads=3` 时仍置位 4」。建议抽出纯函数 `affinity_mask(set: &[usize]) -> [u64;16]`（或 `mask_bit`）并加单测：`set=[4,70]`、`set=[1024]`（越界应警告/忽略）、`set=[]`（应明确失败/告警）。
  - `probe_per_cpu` 仍有同类越界索引无保护，见 U-12。
  - 需 lead 重跑 `cargo build --release` 确认 0 警告（改动只在 cfg(linux/android) 与注释，交叉验证 aarch64 需过）。

---

### U-05【Medium｜`morph_heights_dispatch`（safe）未校验长度不变量；SIMD 内核按 `out.len()` 裸读 `base/coarse`】

- **位置**：`src/engine/renderer/geometry.rs:641-726`（分派）、`:546-638`（5 个内核）、生产调用 `:733-750`、数据构造 `:417-453`。
- **类别**：SIMD 指针算术 / 安全入口契约缺口（**潜在 UB**；与 `simd.rs:68-72` 已修的 shockwave 同形）。
- **证据摘录**：

```rust
// geometry.rs:641（safe fn）
pub(crate) fn morph_heights_dispatch(base: &[f32], coarse: &[f32], blend: f32, out: &mut [f32]) {
    ...
    // :659 / :690
    unsafe { Self::morph_heights_avx512(base, coarse, blend, out); }
}

// :550-556（AVX-512；其他 4 档同形）
while i + 16 <= out.len() {
    let bv = _mm512_loadu_ps(base.as_ptr().add(i));    // 只看 out.len()
    let cv = _mm512_loadu_ps(coarse.as_ptr().add(i));
    ...
    _mm512_storeu_ps(out.as_mut_ptr().add(i), y);
    i += 16;
}
for j in i..out.len() { out[j] = base[j] + (coarse[j] - base[j]) * blend; } // 标量：短则 panic（安全）
```

- **为什么是问题**：`morph_heights_dispatch` 是 safe 函数，契约要求 `base.len() == coarse.len() == out.len()`，但**没有断言**；SIMD 路径的循环上限只由 `out.len()` 决定，`base/coarse` 更短时 `loadu` 越界读（UB）；标量路径 `base[j]` 会 panic——两条路一个 panic 一个 UB，而走哪条由 CPU 特性/`RV3D_FORCE_SIMD` 决定。当前唯一生产调用 `update_terrain_lod_morph` 的 `base_heights`/`coarse_heights` 与 `verts` 均由 `create_terrain_lods` 同长度构造（`w*w`，`:417-453`），所以**当前不可达**；但 safe API 的不变量只靠调用方记忆，和 2026-10-15 外部复核指出的 `shockwave_pressure` 完全同形（那边已加硬断言 + `#[should_panic]` 测试）。
- **建议修法**：
  1. 在 `morph_heights_dispatch` 开头加**硬断言**（不是 `debug_assert_eq!`）：
     `assert_eq!(base.len(), out.len(), "morph_heights: base/out 不等长");`
     `assert_eq!(coarse.len(), out.len(), "morph_heights: coarse/out 不等长");`
     或在所有内核入口 `assert!(base.len() >= out.len() && coarse.len() >= out.len())`（等长更严格；`>=` 只保证不越界，仍会放过「base 更长」的语义失配）。
  2. 给 5 个内核的 `unsafe` 块补 SAFETY 注释（当前只写 CPU 特性，没写长度/别名）：`base/coarse/out 等长` + `i+16<=out.len()`；`out` 是独占 `&mut`、不与 base/coarse 别名（Rust 借用已保证）。
  3. 加 `#[should_panic]` 测试：`base=[0.0;8], coarse=[0.0;8], out=[0.0;16]` 必 panic（修复前 AVX 路径会越界读；修复后先断言）。
- **验证**：`cargo test --release morph` 相关；当前 `tests_gpu.rs:230-294` 用等长数组做逐位对照，未覆盖失配。

---

### U-06【Medium｜`cull_spheres_*` 只有 release 下被剔除的 `debug_assert_eq!`；安全分派入口无长度断言】

- **位置**：`src/engine/renderer/instances.rs:1033-1125`（`cull_spheres_dispatch`）、`:78-409`（5 个内核）、`:88-90,157-159,224-226,288-290,353-355`（`debug_assert_eq!`）、生产调用 `:905-912`、长度来源 `geometry.rs:815-823` 与测试 `tests_geom.rs:2797-2799`。
- **类别**：SIMD 指针算术 / release 诊断剥离（**潜在 UB**）。
- **证据摘录**：

```rust
// instances.rs:86-90（AVX2；其余 4 档同）
let n = cx.len();
debug_assert_eq!(n, cy.len());
debug_assert_eq!(n, cz.len());
debug_assert_eq!(n, radii.len());
while i + 8 <= n {
    let xv = _mm256_loadu_ps(cx.as_ptr().add(i));
    let yv = _mm256_loadu_ps(cy.as_ptr().add(i));   // 若 cy 短于 cx ⇒ 越界读（UB）
    ...
}

// Cargo.toml:83-85（release 明确关掉 debug-assertions）
[profile.release]
debug-assertions = false
overflow-checks = false
```

- **为什么是问题**：`cull_spheres_dispatch` 是 safe 函数，契约要求 `cx/cy/cz/radii` 等长；但 release 下 `debug_assert_eq!` 被剔除，SIMD 按 `cx.len()` 读其余三数组，失配即越界读；标量路径 `cy[i]` 只会 panic。当前所有调用方传的是同一 `[start..end]` 切片、`build_ground_field` 也构造等长数组（`tests_geom.rs:2797-2799` 断言），所以**当前不可达**；但这是 `shockwave_pressure` 已修问题的同一形态，且 `tests_geom.rs:1745/1771` 直接以 safe API 调用，未来新增调用/测试容易踩。
- **建议修法**：
  1. 在 `cull_spheres_dispatch` 开头加硬断言：`assert_eq!(cy.len(), cx.len(), ...); assert_eq!(cz.len(), cx.len(), ...); assert_eq!(radii.len(), cx.len(), ...);`（或在每个内核里 `assert!`；入口一处更省）。
  2. 把内核里的 `debug_assert_eq!` 保留为开发期复核，但在文档补 `# Safety`：要求四数组等长、`planes` 为 6×4 有限值；`out` 只 push 不按索引读，无别名问题。
  3. 加 `#[should_panic]` 测试：`cx` 长度 8、`cy` 长度 4、`out` 空 ⇒ 必 panic；再补「强制各档路径」的逐位对照（现有 `tests_gpu.rs:160-227` 覆盖等长；可在其外层加长度断言测试）。
- **验证**：`cargo test --release simd_cull` 相关；当前 `debug_assertions=false` 是仓库显式决策（`Cargo.toml:74-85`），不要靠打开 debug assertions 兜。

---

### U-07【Medium｜强制 SIMD 选路绕过 `avx512_enabled()` 策略；`RV3D_DISABLE_AVX512=1` 被 `RV3D_FORCE_SIMD=avx512` 覆盖】

- **位置**：`src/engine/simd.rs:88-132`；`src/engine/renderer/geometry.rs:642-686`；`src/engine/renderer/instances.rs:1041-1085`；策略源 `src/engine/cpu.rs:468-508`（`avx512_enabled`）与 `:510-542`（`forced_simd_path`）；文档 `AGENTS.md:450-453`、`docs/progress/ai-net-audio.md:31-32`、`docs/pitfalls/tooling.md:96`。
- **类别**：SIMD 选路 / 文档-代码矛盾（非内存安全；不会 SIGILL，因为 `is_x86_feature_detected!` 已查 OS 状态）。
- **证据摘录**：

```rust
// simd.rs:91-108（geometry/instances 同形）
if let Some(forced) = crate::engine::cpu::forced_simd_path() {
    let supported = match forced {
        "avx512" => std::is_x86_feature_detected!("avx512f"),   // ← 只查硬件
        ...
    };
    if supported { /* 直接调用 shockwave_pressure_avx512 ... */ return forced; }
}
...
if crate::engine::cpu::avx512_enabled() {                    // ← 自动路径才查策略
    unsafe { shockwave_pressure_avx512(...); } return "avx512";
}
```

- **为什么是问题**：
  1. `avx512_enabled()`（`cpu.rs:476-508`）包含 `RV3D_DISABLE_AVX512=1` 强关 + Intel 11 代（0xA7/0x8C/0x8D）与 12 代起（model ≥0x97）过滤；`forced_simd_path()` 的 `supported` 只看 `is_x86_feature_detected!("avx512f")`。⇒ 在 Zen4 上设 `RV3D_DISABLE_AVX512=1 RV3D_FORCE_SIMD=avx512` 仍会跑 AVX-512；Intel 11 代（硬件支持但策略关）同样；12 代若虚拟化透传 `avx512f=true` 也会绕过「防御性关闭」。
  2. **与文档直接矛盾**：`docs/progress/ai-net-audio.md:31-32` 把「`RV3D_DISABLE_AVX512=1` + `RV3D_FORCE_SIMD=avx512`」列为**可达组合**，说此时应走 `warn_forced_simd_unsupported` 一次性告警并回退；`docs/pitfalls/tooling.md:96` 重复；`AGENTS.md` 铁律 E 写「`RV3D_DISABLE_AVX512=1` 强制关」「Intel 11 代默认关、12 代起防御性关闭」。按当前代码，在该组合下 `supported=true`，警告路径根本不会走，`forced_simd_warning_is_latched_to_once` 测的也不是这个组合。
  3. 不是 UB：Rust 的 `is_x86_feature_detected!` 对 AVX-512F 会校验 OS XCR0 状态，所以不会出 SIGILL；问题是**策略/安全开关失效 + 文档失真 + 基准把强制档当自动档用**。
- **建议修法**：
  - 三处 `supported` 的 `"avx512"` 分支改为 `crate::engine::cpu::avx512_enabled()`（自动路径已用同一函数，口径唯一）；`"avx2"/"avx"/"sse4.2"` 保持硬件检测（无型号过滤）。这样 `RV3D_DISABLE_AVX512=1 + RV3D_FORCE_SIMD=avx512` 会走到 `warn_forced_simd_unsupported` 并回退自动（自动也因 disable 回退 avx2/avx/sse/scalar），与文档一致。
  - 若作者本意是「FORCE 就是调试覆盖、高于策略」，则**必须**改 `AGENTS.md` 与两份 docs，明确写「FORCE 覆盖 DISABLE/Intel 过滤」，并把 `forced_simd_warning` 注释的「可达组合」删掉；两者择一，不能一边说强制关一边绕过。
  - 测试：抽一个纯函数（或直接用 `cfg` 分支）验证 `forced_avx512_supported() == avx512_enabled()`；在 Zen4 上 `RV3D_DISABLE_AVX512=1 RV3D_FORCE_SIMD=avx512 RV3D_EXPLOSION_SIM=1` 跑一帧，日志应为警告一次 + path=avx2/avx/sse/scalar，而不是 avx512。
  - 顺带：`forced_simd_path` 的 `known` 列表含 `"neon"`，但 x86 上 `_ => Some("scalar")`、aarch64 上整个函数不编译 ⇒ `RV3D_FORCE_SIMD=neon` 静默变 scalar/无效；建议从列表删掉或单独文档说明（Comment-level）。

---

### U-08【Medium（潜在；正常 API 数据下不可达）｜`win_topology::walk` 在只保证 8 字节后建立 48 字节 `&InfoEx`】

- **位置**：`src/engine/cpu.rs:241-255`（`:247` `let e = unsafe { &*(base.add(off) as *const InfoEx) };`）、`:186-210`（`query`）、`:162-175`（`InfoEx` 定义 48B / align 8）；已知沿革 `docs/progress/engineering.md:36-50`（11.3 已加 `entry_fits`；11.4 64B 对齐记录为「不改」）。
- **类别**：FFI 变长结构解析 / 防御路径 UB（**NEEDS-RUNTIME 针对畸形缓冲**）。
- **证据摘录**：

```rust
// cpu.rs:241-254
fn walk(buf: &[u64], mut f: impl FnMut(u32, *const u8, u32)) {
    let bytes = buf.len() * 8;
    let base = buf.as_ptr() as *const u8;
    let mut off = 0usize;
    while off + 8 <= bytes {
        let e = unsafe { &*(base.add(off) as *const InfoEx) };  // &InfoEx 要求 48B 有效！
        let sz = e.size as usize;
        if sz < 8 || off + sz > bytes { break; }                // 检查在解引用之后
        f(e.relationship, unsafe { base.add(off) }, e.size);
        off += sz;
    }
}
```

- **为什么是问题**：
  1. `InfoEx` 大小 48（`relationship` 4 + `size` 4 + `data [u64;5]` 40）；`walk` 的循环守卫只保证 `off + 8 <= bytes`，若缓冲在条目中途被截断（长度恰好剩 8..47 字节），`&*(... as *const InfoEx)` 就建立了一个超出分配末尾的 48 字节引用——这正是本函数注释声称要处理的「截断/畸形条目」情形。`entry_fits::<ProcessorRel>/<CacheRel>`（`:228-230`、`:271`、`:304`）只保护**后续** `p.add(8)` 的强转，不保护这里的头部解引用。
  2. 若 `sz` 不是 8 的倍数（畸形），`off` 会落在非 8 字节对齐位置，`&InfoEx` 的对齐要求（8）也可能被违反。
  3. 正常路径：`query` 在 `GetLogicalProcessorInformationEx` 返回 0 时直接 `None`，成功时系统写入完整条目；实际 `RelationProcessorCore` 条目 ≥48B、`RelationCache` ≥56B，所以**真实 Windows 数据不会触发**；这是防御路径的潜在 UB，不是现行崩溃。
- **建议修法**：
  - 定义 8 字节头 `#[repr(C)] struct InfoExHeader { relationship: u32, size: u32 }`，用 `ptr::read_unaligned(base.add(off) as *const InfoExHeader)` 读 `relationship/size`；校验 `off % align_of::<GroupAffinity>() == 0`（或 `off % 8 == 0`）后，再在 `entry_fits` 通过时 `&*(base.add(off + 8) as *const ProcessorRel/CacheRel)`。这样「截断到只剩 8 字节」也能安全 break。
  - 给 `walk` 加合成缓冲单测（截断到 8/40/47 字节、`size` 非法、非对齐 `sz`）；`entry_fits` 已有 4 条测试，但 `walk` 没有。
  - `docs/progress/engineering.md:45-50` 的 64B 对齐已记录「不改、需对照」；本轮查 MS 文档并无 64B 要求，`Vec<u64>` 的 8/16B 对齐满足 `InfoEx` 的 8B 对齐；**不建议**在没有对照前动它，但注释「Win32 要求缓冲 64 字节对齐」应标为未证实/更正，避免误导。
- **验证**：Windows 上 `cargo test --release entry_fits` + 新增 `walk` 测试；真实 `detect()` 的日志 `physical_primary` 等可回归。

---

### U-09【Medium｜launcher `update.rs` 子串偏移 off-by-one：tag 丢字符、`zip_url` 恒 None（自动更新永不下载）】

- **位置**：`launcher/src/update.rs:27-39`（解析）、`:79-113`（`download_and_apply` 因 `zip_url=None` 不可达）、调用 `launcher/src/main.rs:492-530`。
- **类别**：JSON 子串解析 / 功能 bug（非内存安全）。
- **证据摘录**：

```rust
// update.rs:27-39
if let Some(i) = text.find("\"tag_name\":\"") {
    let rest = &text[i + 13..];                       // 模式长 12；值从 i+12 开始 ⇒ 跳过首字符
    tag = rest.chars().take_while(|c| *c != '"').collect();
}
for m in text.match_indices("browser_download_url\":\"") {   // 模式长 24
    let rest = &text[m.0 + 22..];                     // +22 落在模式内部（冒号）；+24 才是值
    let url: String = rest.chars().take_while(|c| *c != '"').collect();
    if url.ends_with(".zip") || url.ends_with(".exe") { zip_url = Some(url); break; }
}
```

- **实测偏移**（只读 PowerShell，不写仓库）：`"tag_name":"` 长度 **12**；`"browser_download_url":"` 长度 **24**；对 `{"tag_name":"v0.3.0","assets":[{"browser_download_url":"https://example.com/x.zip"}]}`：
  - `i+13` 得到 `0.3.0"`（丢 `v`）；
  - `m.0+22` 得到 `:"ht` ⇒ `take_while(!= '"')` 只得到 `":"`（或 `:`），永远不以 `.zip`/`.exe` 结尾。
- **为什么是问题**：
  1. **自动更新下载永远不触发**：`zip_url` 恒 `None`，`check_update_ui` 永远走「该版本无 zip 资产，请前往 GitHub Releases 手动下载」分支；`download_and_apply` 是死路径。
  2. `tag` 首字符被丢：v 前缀 tag（GitHub 常见）恰好因为后面 `trim_start_matches('v')` 抵消而比较正确，但 UI 显示少一个 `v`；无 `v` 前缀的 tag 比较恒错；**首字符为非 ASCII（中文/emoji tag）时 `i+13` 落在该字符中间，`&text[i+13..]` 直接 panic**（非 char 边界）——而这个 panic 发生在 `wnd_proc` 的 `WM_COMMAND` 里（见 U-10）。
  3. 解析假设 JSON 无空白（GitHub API 确实紧凑）；若返回 `"tag_name": "v..."` 带空格，则 `find` 不命中 ⇒ tag 空 ⇒ 报「暂无发布版本」。建议不依赖固定偏移。
- **建议修法**：
  - 用模式长度本身：`const TAG_PREFIX: &str = "\"tag_name\":\""; let rest = &text[i + TAG_PREFIX.len()..];`、`const URL_PREFIX: &str = "\"browser_download_url\":\""; let rest = &text[m.0 + URL_PREFIX.len()..];`；或 `strip_prefix` 后按 `find('"')` 取到 `text[i + TAG_PREFIX.len()..].split('"').next()`（`split('"')` 在 char 边界上切，不会产生非 UTF-8 边界）。更稳：手写小状态机或按 `"` 切分；至少要处理多字节。
  - 加 `#[cfg(test)]` 单元测试：v-tag + zip 资产、无 v tag、非 ASCII tag、无 assets、带空格 JSON；断言 `tag` 精确、`zip_url` 为 `Some("...zip")`、非 ASCII 不 panic。
  - 若一时不修，至少把 `check_update_ui` 里「无 zip 资产」文案改准确（当前是误报），但这不算修复。

---

### U-10【Medium｜`wnd_proc` 无 `catch_unwind`：跨 Win32 C 回调的 panic 会 abort 启动器；已有可达 panic 点】

- **位置**：`launcher/src/main.rs:300-477`（`unsafe extern "system" fn wnd_proc`）、`:205-207`（`app() -> APP.as_mut().unwrap()`）、`:492-530`（`check_update_ui`）、`:341-372`/`:421-441`（browse）；panic 源 `launcher/src/update.rs:28`。
- **类别**：跨 FFI panic / Win32 回调边界。
- **证据摘录**：

```rust
// main.rs:300
unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_COMMAND => {
            ...
            ID_BTN_UPDATE => { set_status("正在检查更新..."); check_update_ui(hwnd); }  // 可能调用 update.rs:28
            ...
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
// main.rs:205-207
unsafe fn app() -> &'static mut App { APP.as_mut().unwrap() }
```

- **为什么是问题**：
  1. `extern "system"`（x64 即 C ABI）函数内 panic：Rust 1.96 默认在 `extern "C"` 边界插入 abort-on-unwind（不是 UB，但**进程直接终止**，不会弹错误框/不返回 DefWindowProc）。
  2. 具体可达 panic：`update.rs:28` 在 tag 首字符非 ASCII 或响应截断到 `"tag_name":"` 时 `&text[i+13..]` 越界/非 char 边界 panic；`app().unwrap()` 若在 `APP` 初始化前收到已匹配 id 的 `WM_COMMAND`（当前初始化前的 `SetWindowTextW` 只触发未匹配的 edit id，`ShowWindow`/`UpdateWindow` 只触发 WM_PAINT，故**当前未实际触发**，但属于脆弱不变式）；`format!`/`wstr` OOM 属 abort。
  3. 启动器没有 tests（独立 crate，根 `cargo test` 不覆盖），这类崩溃只在真机点击「检查更新」时暴露。
- **建议修法**：
  - 在 `wnd_proc` 入口包 `std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| { ...原 match... }))`，`Err(_)` 时 `log`/`MessageBoxW` 提示并返回 `DefWindowProcW` 或 0；注意 catch 闭包里不能持有 `&mut` 跨 unwind 的别名问题（当前 `app()` 是 `&'static mut`，见 U-15；建议先改 U-15 或至少保证 catch 内不跨调用）。
  - `app()` 改为返回 `Option<&'static mut App>` 或在调用处 `if let Some(a) = APP.as_mut()`（避免 `unwrap`）。
  - 修 U-09，消除 `update.rs:28` 的切片 panic。
  - 可选：给 `update::check_latest` 增加长度/字符边界检查；`main` 的 `GetMessageW` 循环本身无需额外 catch（异常都在回调里）。
- **验证**：Windows 真机把 GitHub API 响应替换为截断/非 ASCII tag（可临时改 hosts/用本地文件模拟，或单测 `update` 解析）点击「检查更新」，确认不崩溃/有错误提示。当前无 launcher 测试，建议给 `update.rs` 加 `#[cfg(test)]` 并单独 `cargo test --manifest-path launcher/Cargo.toml`（由 lead 决定，不在本轮执行）。

---

### U-11【Medium（NEEDS-RUNTIME）｜`SHBrowseForFolderW` 前未初始化 COM；返回的 PIDL 未释放】

- **位置**：`launcher/src/main.rs:341-372`、`:421-441`（两处 `SHBrowseForFolderW`）；`:532-674`（`main` 全程无 COM 初始化）；`SHBrowseForFolderW` 声明 `:119-120`；`BROWSEINFO` `:172-176`。
- **类别**：Shell / 对话框 FFI 契约；功能 + 资源泄漏。
- **证据摘录**：

```rust
// main.rs:345-355（另处 :425-429 同）
let bi = BROWSEINFO {
    hwndOwner: hwnd, pidlRoot: ptr::null(), pszDisplayName: buf.as_mut_ptr(),
    lpszTitle: title.as_ptr(), ulFlags: 0x0001 | 0x0040,   // BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE
    lpfn: ptr::null(), lParam: 0, iImage: 0,
};
let pidl = SHBrowseForFolderW(&bi);
if !pidl.is_null() {
    let mut path = [0u16; 1024];
    if SHGetPathFromIDListW(pidl, path.as_mut_ptr()) != 0 { ... }
    // ← 从未 CoTaskMemFree(pidl)
}
// main() 里没有 CoInitialize/OleInitialize
```

- **为什么是问题**：
  1. MS 文档（`SHBrowseForFolderW`）：调用前**必须**初始化 COM；若用 `CoInitializeEx` 必须 `COINIT_APARTMENTTHREADED`；用 `COINIT_MULTITHREADED` 时 `BIF_NEWDIALOGSTYLE` 会失败。本启动器没有任何 COM 初始化，且 `ulFlags=0x41` 含 `BIF_NEWDIALOGSTYLE`。行为可能表现为对话框不弹/立即返回空/在某些系统上失败（NEEDS-RUNTIME；Wine/部分 shell 可能兜底）。
  2. `SHBrowseForFolderW` 返回的 `PIDLIST_ABSOLUTE` 由 shell 分配，必须 `CoTaskMemFree`（或 `ILFree`）；每次「浏览…」泄漏一小块 shell 堆内存（不是 GDI，不致命但明确违反 API 契约）。
  3. `BROWSEINFO` / `BROWSEINFOW` 布局已按 `windows-0.62.2` 对照无误；`lpfn=null` 无 Rust 回调，不涉及跨 FFI panic。
- **建议修法**：
  - `main` 开头（创建窗口前）`OleInitialize(std::ptr::null())` 或 `CoInitializeEx(null, COINIT_APARTMENTTHREADED)`；退出前对应 `OleUninitialize`/`CoUninitialize`（或进程退出由 OS 回收）。需要新增 `ole32` FFI（`extern "system"`）。
  - 每次 `SHBrowseForFolderW` 拿到非空 `pidl` 后，使用完 `CoTaskMemFree(pidl as *mut c_void)`（`ole32`，与 COM 同库）或 `ILFree`（shell32）。
  - 可选：`SHGetPathFromIDListW` 的 `path` 用 `[u16; 260]` 与 `MAX_PATH` 对齐（当前 1024 更大，安全；无功能问题）。
  - 验证：Windows 真机点击「浏览…」四处（安装目录/地图/音效/建模）确认弹窗与选择；用 GDI/shell 泄漏观察或 `Process Explorer` 句柄数；COM 初始化成功无失败返回。
- **参考**：MS Learn `SHBrowseForFolderW`（须 COM 初始化；`BIF_NEWDIALOGSTYLE` 与 MTA 不兼容）：<https://learn.microsoft.com/windows/win32/api/shlobj_core/nf-shlobj_core-shbrowseforfolderw>。

---

### U-12【Comment-only｜`probe_per_cpu` 掩码索引无上界保护；`saved == false` 时无法恢复亲和且不告警】

- **位置**：`src/engine/cpu.rs:594-624`（`:604` `mask[cpu / 64] = 1u64 << (cpu % 64)`；`:601` `saved`；`:618-622` 恢复）。
- **证据 / 问题**：
  - `online` 来自 `/sys/devices/system/cpu/online`（`cpu_online_ids`），编号没有 `<1024` 约束；若某核 id ≥1024（内核 `NR_CPUS>1024`、热插拔后高编号在线），`mask[cpu/64]` 是**数组越界 panic**（安全 panic，不是 UB），发生在启动 `detect()` 里；`tests` 只是断言线上真实 id `<1024`（`cpu.rs:1910`），生产未夹。
  - `sched_getaffinity(..., &mut original) == 0` 失败时 `saved=false`，循环仍逐个绑核，结束后**不恢复**（原亲和未知），线程留在最后成功探测的 CPU 上——在 >1024 核/容器等场景可能把主线程永久钉在单核；且无告警。
  - `sched_setaffinity` 的恢复返回值也未检查/告警（`docs/PROGRESS.md:918-927` 说明 2026-10-19 的修复只保证「成功保存则恢复」）。
- **建议**：`if cpu < 1024 { mask[...] } else { warn_once/skip }`；`saved == false` 时至少在循环前 `log::warn!` 并在结束后尝试 `sched_setaffinity` 恢复为 `online` 掩码或明确说明「可能停留在最后探测核」；恢复失败也告警。可抽出 `build_affinity_mask(&[usize]) -> Option<[u64;16]>` 加单测（含 `[4,70]`、`[1024]`、空集），与 U-04 的 mask 构造共用。
- **验证**：Linux 交叉验证 + 单测（无需真机多核）。

---

### U-13【Comment-only｜launcher 启动时壁纸加载两次（首次 HBITMAP 丢弃）；`load_bitmap` 失败路径泄漏 `hbm`】

- **位置**：`launcher/src/main.rs:621-638`；`launcher/src/wallpaper.rs:43-66`（`:59-63`）。
- **证据 / 问题**：
  - `main.rs:621-626` 先 `let _ = wallpaper::load_bitmap(wp);`（返回值直接丢，HBITMAP 未 `DeleteObject`），随后 `:630-638` 再 `load_bitmap(wp)` 一次并保存；每次启动带壁纸就**泄漏一张 HBITMAP**（4K 图约 32MB 位图数据，直到进程退出）+ 重复解码。
  - `wallpaper.rs:56-63`：`GdipGetImageWidth/Height` 返回码未检查（失败时 `w=0/h=0`）；`GdipCreateHBITMAPFromBitmap` 可能已成功并给出非空 `hbm`，随后 `if status != 0 || hbm.is_null() || w == 0 || h == 0 { return None; }` 直接返回，**`hbm` 未 `DeleteObject`** ⇒ 泄漏；`GdipDisposeImage` 已调用（正确）。
  - `main.rs:313-324`（WM_PAINT）：`CreateCompatibleDC`/`SelectObject`/`StretchBlt`/`DeleteDC`/`DeleteObject` 返回值均未检查；`CreateCompatibleDC` 失败返回 NULL 时，`SelectObject(NULL, hbm)`/`StretchBlt(NULL,...)`/`DeleteDC(NULL)` 只是失败（GDI 不崩），但会静默不画壁纸；不会 UB，属健壮性。
- **建议**：删除 `main.rs:621-626` 的首次加载；`load_bitmap` 在 `status != 0 || w == 0 || h == 0` 且 `!hbm.is_null()` 时先 `DeleteObject(hbm)` 再 `None`；检查 `GdipGetImageWidth/Height` 返回码。另可把 `GdiplusStartup` 失败也打印（`TOKEN==0` 时重试逻辑已有；`init` 不检查 `GpStatus`）；WM_PAINT 里 `CreateCompatibleDC` 为 NULL 时直接跳过绘制并 warn。
- **交叉引用**：task-3 F-13 已在 `concurrency.md:436` 顺带指出重复加载；本项补充错误路径泄漏与修法。
- **验证**：Windows 真机配置壁纸启动后检查 GDI 句柄数；`load_bitmap` 可对损坏图片跑一次看 `GetGuiResources` 不增长。

---

### U-14【Comment-only｜`SendPtr` 抽象边界：`pub` 字段 + 安全构造 + 无条件 `Send/Sync`】

- **位置**：`src/engine/cpu.rs:1181-1192`、`:1224-1230`；使用点 `:1356,1359,1365`、`geometry.rs:753`、`instances.rs:964`。
- **证据 / 问题**：
  - `pub struct SendPtr<T: ?Sized>(pub *mut T); unsafe impl<T: ?Sized> Send/Sync for SendPtr<T>;` —— 看齐 `SendPtr` 惯用法，但字段 `pub` 使**安全代码**可构造任意 `SendPtr(&mut x as *mut _)` 并跨线程发送；`get(self)` 返回裸指针。解引用仍需 `unsafe`，所以「SendPtr 本身」不直接制造 UB；真正的不变量是 `par_for_each_mut` 里的「join 后才返回 + 段不相交 + `f: Sync`」。
  - 当前 `SendPtr` 只在 `cpu.rs`/`renderer` 内部使用；`mod engine` 在 `lib.rs:68` 是私有，因此**不是 crate 外部 API 的公开出口**；`docs/progress/engineering.md:20` 也已把它记为「2 个 unsafe impl，旁有生命周期论证，未改」。**目前安全**。
  - 风险：未来若有人写一个 `pub fn`（crate 内）接收 `SendPtr` 并假设「已经 Send 就随便解引用」，安全代码就能触发数据竞争；`Sync` 无条件实现也让 `&SendPtr<T>` 可跨线程，虽然 `get` 按值取，风险低。
- **建议**：字段改私有，提供 `unsafe fn new`/`pub(crate) unsafe fn from_raw` 并在类型文档写 `# Safety`（「仅允许在调用方 join 保证存活/不相交的范围内解引用」）；或至少把类型文档的 SAFETY 契约从行注释升级为 `# Safety` 段落；`SendPtr` 保持 `pub(crate)` 可见性。无需改动现有逻辑。
- **验证**：编译器检查（可见性）；无需运行时。

---

### U-15【Comment-only｜`static mut APP` + `&'static mut` 的可重入别名风险（与 task-3 F-13 同源）】

- **位置**：`launcher/src/main.rs:203-207`、`:209-233`、`:226-234`、`:396-405`、`:410-419`、`:435-438`、`:646-653`；`launcher/src/wallpaper.rs:26-40`（`static mut TOKEN`）。
- **证据 / 问题**：
  - `static mut APP: Option<App>;` `unsafe fn app() -> &'static mut App { APP.as_mut().unwrap() }`；`set_status`/`switch_page` 等再从 `APP.as_mut()` 取可变引用。
  - 单线程 Win32 GUI ⇒ 没有数据竞争；但 Windows 消息可**重入**（模态对话框 `MessageBoxW` / `SHBrowseForFolderW` 会泵消息；`ShowWindow`/`SetWindowTextW` 可同步通知；`switch_page` 在 `let a = app();` 持有 `&'static mut` 期间调用 `show_controls` → `ShowWindow`）。若重入路径再取 `APP.as_mut()` 且外层的 `a` 之后仍被使用，就是两个 `&mut` 别名（Stacked Borrows 下 UB）。
  - 当前逐路径核对：可能泵消息的 `MessageBoxW`（`check_update_ui`）、`SHBrowseForFolderW`、`pick_image_file` 调用时**没有**外层 `a` 借用存活；`SetWindowTextW` 的 edit 通知 id（1006/1014/1015/1017/1019）在 `WM_COMMAND` 里不被匹配，不会回到 `app()`；`switch_page` 的 `ShowWindow` 对子控件通常不向父窗口同步派发 WM_PAINT/WM_COMMAND。⇒ **未发现实际重叠**，故 Comment-only。
  - 同类 `wallpaper::TOKEN` 只在 `init()` 单线程读写，且 `SuppressBackgroundThread=0` 时 GDI+ 的后台线程不碰 TOKEN；可接受。
- **建议**：长期改用 `static APP: RefCell<Option<App>>`/`OnceLock<Mutex<Option<App>>>` 或 `UnsafeCell` + 短借出封装；或把 `Box<App>` 存 `GWLP_USERDATA`，`wnd_proc` 从参数取 `&mut App`（彻底消除全局可变别名）。最低限度：在 `switch_page` 先拷出 `home/settings/install` 的 `HWND` 列表再调 `show_controls`，避免在 Win32 调用期间持有 `&mut App`；并给 `app()` 加 SAFETY 注释「调用点不得持有另一个 `&mut App` 或进入消息泵」。
- **验证**：单线程常规路径不可测；可用 `RUSTFLAGS=-Z...`/Miri 不适用于 Win32；代码审查 + 避免在持有 `&mut` 时调 Win32。

---

### U-16【Comment-only｜AGENTS 文档与代码/新语义的三处不一致】

- **位置**：`AGENTS.md:450-453`、`:501`；`src/engine/cpu.rs:431`（`#[cfg(any(target_os = "linux", target_os = "android"))]`）、`:567`、`:1120`；`docs/progress/ai-net-audio.md:31-32`。
- **证据 / 问题**：
  1. `AGENTS.md:451` 写「`sched_setaffinity` 仅 `target_os="linux"`」，但 `cpu.rs:431` 与 `:1120` 同时编译 Android（注释在 `:430` 明确写「Android 也是 Linux ⇒ 一并启用（2026-10-09）」），`parse_online_list` 也 `any(linux, android)`。AGENTS 与代码矛盾，应更新为「Linux/Android」。
  2. `AGENTS.md:453` 的 AVX-512 策略在 U-07 未修前与强制路径不一致；修 U-07 后 AGENTS 可保持；若选择「FORCE 覆盖 DISABLE」，则需在 AGENTS 加例外。
  3. `AGENTS.md:501` / 两份 docs 都把 `RV3D_DISABLE_AVX512=1 + RV3D_FORCE_SIMD=avx512` 当「强制档不可用 ⇒ 告警回退」的例子；当前代码不走该分支（U-07）。修 U-07 或改文档，二者必须一致。
- **建议**：修 U-07 后只需改 `AGENTS.md:451` 的 linux→linux/android（并可在铁律 E 加一句「`RV3D_FORCE_SIMD=avx512` 仍受 `avx512_enabled()` 策略约束」）；若选择另一语义，同步改 docs。注意 AGENTS 有 65,536B 硬上限，改完看字节数留 ≥1KB 余量（本次不改 AGENTS，留给 lead）。

---

### U-17【Comment-only｜cull SIMD 与标量在 NaN 输入下语义相反；契约只写在注释里】

- **位置**：`src/engine/renderer/instances.rs:114-115`（AVX2；AVX-512 `:183-184`、AVX `:248`、SSE `:312`、NEON `:380`）；标量 `:59-70`；注释 `:75`/`:143`「无 NaN 输入（全部有限数）」。
- **证据 / 问题**：
  - 标量：`if d < -radii[i] { visible = false; }`，NaN 时 `d < -r` 为 false ⇒ **保留**（visible）。
  - SIMD：`keep = _mm256_cmp_ps(d, neg_r, _CMP_GE_OQ)`，NaN 时有序比较 false ⇒ `vis` 被清零 ⇒ **剔除**。
  - 若 `cx/cy/cz/radii` 或视锥平面含 NaN（例如退化投影矩阵 `normalize` 出 NaN），「自动 SIMD」与「强制 scalar」会给出不同可见集；当前测试只喂有限随机数（`tests_gpu.rs:150-227`）。不是内存安全问题；属「与标量逐位一致」契约的显式例外。
- **建议**：二选一并写明：① 在 `extract_frustum_planes`/`cull_spheres_dispatch` 入口 `debug_assert!(...is_finite())`（或硬断言/夹紧）并在文档写「NaN 输入未定义」；② 让 SIMD 的 keep 与标量 `!(d < -r)` 在 unordered 下等价（用 `_CMP_NLT_UQ`/对 `_CMP_LT_OQ` 取反等，注意不要在 NaN 语义上猜；加 NaN 测试向量对照标量）。推荐 ①（入口有限性由投影/实例构造保证，成本低）。
- **验证**：`tests_gpu.rs` 加 NaN 用例（若选 ② 必须 SIMD 与 scalar 完全一致；若选 ① 断言入口拒绝）。

---

### U-18【Comment-only｜`WaveFormatEx` 的 `repr(C)` 大小 20 vs Win32 `WAVEFORMATEX` 18（`pshpack1`）；当前调用无害】

- **位置**：`src/audio_out.rs:97-107`（`#[repr(C)] struct WaveFormatEx`）、`:202-210`（`cb_size: 0`）、`:216-225`（`waveOutOpen` 无 size 参数）。
- **证据 / 问题**：
  - Windows SDK `mmreg.h:35` 在包含 `WAVEFORMATEX` 前 `#include "pshpack1.h"` ⇒ `sizeof(WAVEFORMATEX) = 18`（`windows-0.62.2` 也标 `#[repr(C, packed(1))]`）；Rust `#[repr(C)]` 因 4 字节对齐尾部补到 **20**。
  - 七个字段的偏移完全一致（`wFormatTag 0, nChannels 2, nSamplesPerSec 4, nAvgBytesPerSec 8, nBlockAlign 12, wBitsPerSample 14, cbSize 16`）；`waveOutOpen` 没有 `cbSize` 实参，只按 `pwfx` 读字段，`cb_size=0` 停止；传 20 字节对象（大于 API 读取的 18 字节）**当前安全**。
  - 但若未来有人拿 `size_of::<WaveFormatEx>()` 做 ABI 比较/扩展（如 `WAVEFORMATEXTENSIBLE`），20 是错的；同类错误不会报错。
- **建议**：改 `#[repr(C, packed(1))]` 并加 `const _: () = assert!(std::mem::size_of::<WaveFormatEx>() == 18);`（字段都自然对齐，Rust 访问无问题），或保留 `repr(C)` 但加编译期断言 `size_of == 20` 并在注释写「Win32 18B，多 2B 尾垫；API 无 size 参数，`cbSize=0` 时只读 18B」。`WaveHdr` 虽然也是 `packed(1)`（`windows` crate），但字段自然对齐 ⇒ x64 48B / x86 32B，与 Rust `repr(C)` 一致；可加 `assert_eq!(size_of::<WaveHdr>(), 48)`（x64）/ `cfg` 分平台，免得未来加字段错位。
- **验证**：编译期断言 + Windows 真机 `waveOutOpen` 成功（现有路径）；无需运行时改行为。

---

## 2. 已核对且 OK 的关键前提（避免误报）

### 2.1 SIMD 选路 / 指令门控

- **自动路径**：`simd.rs:133-175`、`geometry.rs:687-725`、`instances.rs:1086-1124`：`avx512` 一律经 `cpu::avx512_enabled()`（硬件 + `RV3D_DISABLE_AVX512` + Intel 型号过滤）；`avx2/avx/sse4.2` 经 `is_x86_feature_detected!`；aarch64 经 `is_aarch64_feature_detected!("neon")`（NEON 为 AArch64 基线）；其它平台 scalar。**没有「函数名带 avx512 但未检测就调」的路径**（除 U-07 的 FORCE 策略绕过，仍做了硬件检测）。
- **`#[target_feature]` 与使用指令**：逐个对照 rust-src（`core_arch/src/x86/avx.rs`、`avx512f.rs`、`sse4.1.rs`、`aarch64/neon.rs`）：
  - `shockwave_pressure_avx512` / `cull_spheres_avx512` / `morph_heights_avx512` 只用 AVX-512F（`_mm512_{loadu,storeu,set1,add,sub,mul,div,sqrt}_ps`、`_mm512_cmp_ps_mask`、`_mm512_mask_blend_ps`、`__mmask16`）——无需 AVX512VL/DQ/BW。
  - `*_avx2`：`_mm256_set1_ps`、`_mm256_loadu_ps`、`_mm256_add/sub/mul/div/sqrt_ps`、`_mm256_cmp_ps`、`_mm256_blendv_ps`、`_mm256_and_ps`、`_mm256_movemask_ps`、`_mm256_castsi256_ps`、`_mm256_set1_epi32`、`_mm256_setzero_ps`——均属 AVX/AVX2；已核对 `_mm256_set1_epi32` 在 `avx.rs`（不是 AVX2-only）。
  - `*_avx`：`_mm256_*` 浮点/整数 set/cast/movemask/cmp 均 AVX；`cull_spheres_avx` 无 AVX2-only 指令。
  - `*_sse`：`_mm_loadu_ps`/`_mm_sub_ps`/`_mm_mul_ps`/`_mm_add_ps`/`_mm_cmp_ps`/`_mm_blendv_ps`（SSE4.1，`sse4.2` 蕴含）/`_mm_movemask_ps`/`_mm_and_ps`；`morph_heights_sse` 只用 SSE1。
  - NEON：`vld3q_f32`/`vld1q_f32`/`vst1q_f32`/`vsubq`/`vmulq`/`vaddq`/`vdivq`/`vsqrtq`/`vcltq`/`vcgeq_f32`/`vbslq`/`vdupq`/`vgetq_lane`——均 AArch64 NEON；`vdivq_f32` 在 AArch64 存在。
- **指针/尾部**：
  - `shockwave_pressure` 入口**硬断言** `points.len() == out.len()`（`:68-72`），退化 `radius<=0`/`1e-20`/`amplitude=0`/非有限 `inv_r2` 直接零场（`:79-87`）；各 SIMD 路径 `while i+N <= points.len()`，尾部走标量；`transpose_aos3` 只读 `i+N` 个点（`k*3+0..2`），不越界、不要求对齐；`_mm*_loadu`/`storeu` 允许非对齐。
  - `cull_spheres_*`：`while i+N <= n`，尾部标量；`out` 只 `push`，无按索引写；`planes` 是 `&[[f32;4];6]`。
  - `morph_heights_*`：`while i+N <= out.len()`，尾部标量；`out` 独占 `&mut`，不与 `base/coarse` 别名（Rust 借用保证）。
- **逐位一致 / 非 FMA**：运算顺序与标量一致：`sqrt`/`div` IEEE 正确舍入；无 `_mm*_fmadd`；`cull` 累加 `((nx*x+ny*y)+nz*z)+d` 与标量同序；`morph` `b + (c-b)*t` 同序；测试 `shockwave_all_paths_match_scalar`、`simd_cull_matches_scalar`、`simd_morph_matches_scalar` 覆盖 33/4096/65536 及尾数；`simd_cull_microbench`；这些测试**不覆盖长度失配**（U-05/U-06）与 NaN（U-17）。
- **强制路径回退告警**：`simd::warn_forced_simd_unsupported`（`simd.rs:31-42`）用 `OnceLock<bool>` 的 `set(true).is_err()` 语义（不是 `get_or_init(|| true)`）——已核对正确；`forced_simd_warning_is_latched_to_once` 测试；但 U-07 下「可达组合」实际不触发。

### 2.2 `cpu.rs` 线程池 / 亲和 / 拓扑

- **`par_for_each_mut_capped` 的 unsafe 论证（除 U-02 竞态外）**：
  - `n == 0` 提前返回；`nw = (worker_count+1).min(max_segments.max(1))` ≥1；`bounds` 单调（`(n*i)/nw`，`bounds[0]=0`、`bounds[nw]=n`）；`head = data[..bounds[1]]`、`tail = data[bounds[1]..]`；`tail.is_empty()` 时直接 `f(0,0,head)` 返回；否则 `off0=bounds[1]`，`ptr` 指向 `tail`，`[start-off0, end-off0)` 各段互不相交、按 `size_of::<T>()` 字节偏移且对齐（`*mut T` 来自 `tail` 首地址 + 整元素偏移）；空段 `from_raw_parts_mut(ptr.add(tail_len*size), 0)` 是合法 one-past-end 空切片。
  - `done = AtomicUsize::new(nw-1)`；worker 的 `SubOnDrop` **第一句**建立，正常/panic 展开都 `fetch_sub(AcqRel)`；`_wait = WaitOnDrop(&done)` 在 `done` 之后、`fptr` 之前声明，局部变量逆序析构 ⇒ `_wait` 先于 `done`、`f` 销毁，首段 `f(0,..)` panic 时仍等待；`WaitOnDrop` 用 `Acquire` load，与 worker 的 `AcqRel` 递减构成同步（对 `data` 的写入对调用方可见）。测试 `head_segment_panic_still_waits_for_workers`、`worker_panic_does_not_hang_the_caller`（单次）、`dead_worker_segments_are_executed_on_the_caller`（带 150ms sleep）。
  - `send` 失败（spawn 失败/worker 已死）⇒ 调用线程先 `fetch_sub` 再执行该段（`:1387-1402`），不再静默漏段（2026-10-19 P0 修复）；`_wait` 仍等待其他 worker。
  - `F: Fn + Sync` 通过 `*const F` 在多线程共享；`f` 在调用线程以原引用 `f(0,..)` 同时调用是共享调用（`Fn` 取 `&self`，`Sync` 保证并发共享安全）；`f` 不产生可变借用；`T: Send` + 段互斥 ⇒ 无数据竞争。
  - `seg_idx` 上限由 `cull_segment_count` / 调用方 `max_segments` 约束；`nw` 与 `senders.len()=worker_count` 一致（`w-1 < nw-1 <= worker_count`），`senders[w-1]` 安全。
  - `Rust 2021` 的 `*mut u8` 捕获 / `SendPtr::get(self)` 强制整体捕获：已核对 `SendPtr` 的 `Copy` 与 `get(self)`，闭包确实实现 `Send`（编译通过基线）。
- **`run_sync`**：`slot: Arc<Mutex<Option<f>>>`；worker 取走 `f` 后释放锁再 `tx.send(f())`；`send` 失败（worker 0 spawn 失败/已死）→ 调用线程执行；`rx.recv().expect` 在 worker panic 时会 panic 调用方（task-3 F-15/`docs/progress/ai-net-audio.md:50` 已记录为保持原样；本报告在 U-02 附带提及：其后果是会杀死 worker[0]）。
- **拓扑解析**：
  - `InfoEx` 48B/align 8；`ProcessorRel` 40B（`GroupAffinity` 16B、`group_mask` 偏移 24）、`CacheRel` 48B（`group_mask` 偏移 32）；与 Windows SDK 一致；`entry_fits::<T>(sz) = sz >= 8 + size_of::<T>()` 覆盖 `ProcessorRel`（48）与 `CacheRel`（56）；`REL_PROCESSOR_CORE=0`/`REL_CACHE=2` 正确。
  - `walk` 按 `Size` 变长前进、检查 `sz>=8 && off+sz<=bytes`；`mask_members` 覆盖 64 位掩码；`efficiency` 按真实 vCPU 编号落位、空缺填 `EFF_UNKNOWN=0xFF`（不是 0）；`group_by_efficiency` 极性（1=P/0=E/2=LE/0xFF 不归组）与微软文档一致；Intel model 公式 `((eax>>4)&0x0f)|((eax>>12)&0xf0)` 正确；`0xA7/0x8C/0x8D/≥0x97` 过滤正确。
  - Windows `GetLogicalProcessorInformationEx` 首次 null 查询取 `len`、再分配 `Vec<u64>`（+7 向上取整）、`cap=words*8`；成功才 walk；`GetCurrentThread`/`SetThreadAffinityMask` 的 `extern "system"` 与参数类型正确；`GetCurrentThread` pseudo-handle 不需要 close。
  - `sched_setaffinity`/`sched_getaffinity` 声明为 `extern "C"`，`pid=0`（当前线程）、`cpusetsize=128`（1024 位 `cpu_set_t`）、`*const/*mut u64`；`pin_main_thread` 用 `c < 1024` 且检查返回；`sched_setaffinity` 失败告警。`#[cfg(any(linux, android))]` 与 Android 也是 Linux 的注释一致（仅 AGENTS 文案滞后，U-16）。
  - `probe_per_cpu` 仅 `x86_64+linux`；保存/恢复原掩码（成功路径）；`sched_setaffinity` 失败时 `out.push(0)`、一次性告警；`__cpuid` 在 `target_arch=x86_64` 下可用；`CpuVendor` 读取正确。
  - **Windows >64 逻辑线程**：`ProcessorRel.group_count > 1` 时只读 `group_mask[0]`；`pin_main_thread`/`pin_current_thread` 对 >63 的 vCPU 截断并告警（`cpu.rs:1083-1095`、`:1146-1150`）；属于源码已注明的单处理器组限制，不报为 bug（但高核 Windows 上 `primary_set` 可能只覆盖组 0）。
- **`efficiency`/`physical` 分组**：Windows `pt.cores` → 物理核 min vCPU；AMD 双簇按物理核对半（`amd_split_physical`，2026-10-19 修复）；`read_smt_siblings` 按在线核编号；`split_smt_pairs` 取每组最小；`ai_set`/`scene_compute_set` 回退已核对。

### 2.3 `audio_out.rs`

- **Windows waveOut ABI**：`WaveHdr` 字段/偏移与 `WAVEHDR` 一致（x64 48B；x86 32B）；`WaveFormatEx` 字段偏移一致（大小 20 vs 18，见 U-18）；`waveOutOpen/PrepareHeader/Write/UnprepareHeader/Close/Reset` 与 `winmm.dll` `extern "system"` 签名一致（`HWAVEOUT` 用 `usize`、`WAVEHDR*`、`UINT`、`DWORD_PTR` 均为同宽）；`WAVE_FORMAT_PCM=0x0001`、`WAVE_MAPPER=0xFFFF_FFFF`、`CALLBACK_FUNCTION=0x00030000`（windows crate `MIDI_WAVE_OPEN_TYPE(196608)`）；`WOM_DONE=0x03BD`（已修）。
- **缓冲/索引**：`WaveBuffer::new` 按 `wave_buffer_bytes(FRAMES_PER_BUFFER, channels)` 分配（含 `channels=0` 退化仍非零）；`submit` 的 `n = min(samples.len(), FRAMES_PER_BUFFER*channels)`，写入 `n*2` 字节 ≤ 缓冲长度；`channels` 与 `open` 分配一致；`WaveHdr` 在 `buffers` 收齐并固定容量后再 `waveOutPrepareHeader`（不在栈临时量上 prepare）；`lp_data` 指向 `Vec<u8>` 堆（移动 `WaveBuffer` 不改变）；`dw_buffer_length`/`dw_user` 在 `waveOutWrite` 前设置。
- **回调与并发**：`wave_callback` 只读 `dw1->dw_user`、把 idx `push` 到 `Mutex<Vec<usize>>`；无 panic 路径（`lock()` 失败被 `if let Ok` 忽略；`Vec::push` OOM 为 abort 非 unwind）；主线程 pop 后才复用缓冲（回调已读完 `dw_user`）；`waveOutWrite` 失败把 idx 放回 free；`free` 为 `Arc<Mutex<...>>`，`ctx` 裸指针在 sink 存活期间有效。**除 U-03 的 Drop 生命周期外**无数据竞争/索引重复/越界。
- **`WOM_DONE` 修复后的状态**：`WOM_DONE=0x03BD`；`wom_done_matches_mmsystem_header` 源码+常量断言；`WOM_DONE` 不再造成 U-01。
- **ALSA**：`dlopen("libasound.so.2", RTLD_NOW=2)`、7 个 `dlsym` 符号名 NUL 结尾；`Api` 函数指针签名逐项核对（`open/close/set_params/writei/recover/drain/strerror`），`c_ulong/c_long` 对应 `unsigned long/long`；`SND_PCM_STREAM_PLAYBACK=0`、`SND_PCM_ACCESS_RW_INTERLEAVED=3`、`SND_PCM_FORMAT_FLOAT_LE=14`、`SND_PCM_NONBLOCK=1`、`EAGAIN=11`、`EPIPE=32`、`ESTRPIPE=86` 与头文件/单测一致；`frames_from_samples` 防 0 声道除零、`write_slice` 夹紧不改长度、`write_frames` 帧数*声道 ≤ 样本数；`snd_pcm_recover` 重试一次；`drain` 返回值保留（非阻塞预期 `-EAGAIN` 打 debug）；不 `dlclose`（避免卸载后活对象/全局状态 UAF）；`AlsaSink` 非 `Send/Sync`（裸指针）且仅主线程使用；`Pcm` 只在 Drop 关一次。
- **`dlsym`/`transmute_copy`**：`sym<T>` 仅由本模块 7 个函数指针调用；`debug_assert_eq!(size_of::<T>(), size_of::<*mut c_void>())` 在 release 不生效，但调用点全是函数指针；`transmute_copy` 从 `&p`（指针大小）读出；建议未来加 `T: Copy` 约束/静态断言或改为具体类型函数（Comment 级，当前无风险）。
- **日志**：`syscfg`/`android_log` 的 FFI 指针均指向局部 `CString`/缓冲且在调用期间存活；`__system_property_get` 缓冲 160B > `PROP_VALUE_MAX=92`；`n` 边界检查；`__android_log_write` 分块 3500B 且 `split_by_bytes` 保 UTF-8 边界；`cstr_lossy` 去 NUL。

### 2.4 launcher Win32 ABI / 行为

- **结构体对照（`windows-0.62.2` + Windows SDK）**：`WNDCLASSW` 72（x64）、`MSG` 48、`POINT` 8、`RECT` 16、`PAINTSTRUCT` 72、`STARTUPINFOW` 104、`PROCESS_INFORMATION` 24、`BROWSEINFOW` 64 —— 字段顺序/类型/大小与 Rust 声明一致（`BOOL=i32`、`WPARAM=usize`、`LPARAM=isize`、`HANDLE=*mut c_void`、`DWORD_PTR=usize`）。
- **FFI 签名**：`RegisterClassW` 返回 ATOM(u16)、`CreateWindowExW` 11 参数、`DefWindowProcW`、`PostQuitMessage`、`GetMessageW`/`TranslateMessage`/`DispatchMessageW`、`ShowWindow`/`UpdateWindow`、`SetWindowTextW`/`GetWindowTextW`、`BeginPaint`/`EndPaint`、`GetClientRect`、`MessageBoxW`、`InvalidateRect`；`gdi32` 的 `CreateCompatibleDC/DeleteDC/SelectObject/StretchBlt/CreateSolidBrush/DeleteObject/FillRect/SetBkMode`；`shell32` 的 `ShellExecuteW`（HINSTANCE→isize）、`SHBrowseForFolderW`（`*const BROWSEINFO`）、`SHGetPathFromIDListW`；`kernel32` 的 `CreateProcessW`（`lpStartupInfo: *const`、`lpCommandLine: *mut u16` 可空）、`CloseHandle`、`GetModuleHandleW` —— 与 `windows-0.62.2` 声明一致，调用约定 `extern "system"` 正确。
- **`CreateProcessW`**：`si.cb = size_of::<STARTUPINFO>() = 104`；`exe`/`dir` 为 NUL 结尾 UTF-16 `Vec<u16>` 且活到调用结束；`lpCommandLine=null` 合法（`lpApplicationName` 非空；windows crate 也是 `Option<PWSTR>`）；`lpEnvironment=null` ⇒ 子进程继承当前环境（`set_var` 后的 `RV3D_EDIT`/`AUTOSTART` 生效）；`bInheritHandles=0`；成功后 `CloseHandle(hThread/hProcess)`；失败不泄漏句柄；`pi` 零初始化；env 在 CreateProcess 后恢复（子进程已快照）。
- **消息/UI**：`wstr` 用 `OsStr::encode_wide` + NUL，所有 `as_ptr()` 临时量在调用语句内存活（`create_btn`/`create_static` 的 `wstr(...).as_ptr()` 都是整条语句的临时量）；`GetWindowTextW` 1024 u16 缓冲；`WM_COMMAND` 低 16 位 id；`WM_CTLCOLORSTATIC` `SetBkMode(lp as HDC, TRANSPARENT=1)` + 返回 `NULL_BRUSH=5`；`WM_PAINT` `BeginPaint/EndPaint` 成对、`GetClientRect` 客户区、`StretchBlt` `SRCCOPY=0x00CC0020`、`SelectObject` 恢复旧位图后 `DeleteDC`；`WM_ERASEBKGND=>1`。
- **GDI+**：`GdiplusStartupInput`（24B：u32+pad+ptr+BOOL+BOOL）与 `windows` crate 一致；`GdiplusStartup`/`GdipLoadImageFromFile`/`GdipGetImageWidth`/`GdipGetImageHeight`/`GdipCreateHBITMAPFromBitmap`/`GdipDisposeImage` 签名一致（`GpStatus=i32`、`ARGB=u32`、`WCHAR*=*const u16`）；`GdiplusStartup` 成功 token 后 `load_bitmap` 检查失败返回 None；`GdipDisposeImage` 在 HBITMAP 创建后调用（成功路径）；HBITMAP 由 `DeleteObject` 释放（替换/清除时；退出由 OS 回收）；`GdiplusShutdown` 未调用（进程退出无影响）。
- **`APP` 单线程**：`wnd_proc` 只会在创建窗口的 UI 线程被调用（无自建线程）；`APP.as_mut()` 与 `app()` 的调用点逐条核对：`switch_page`/`show_controls`/`set_status`/各按钮分支；`WM_PAINT` 在 `APP` 初始化前安全（`if let Some`）；`app().unwrap()` 仅在初始化后匹配 id 的路径（当前安全，但脆弱，见 U-10/U-15）。`wallpaper::TOKEN` 只在 `init()` 中单线程读写；`GdiplusStartup` 的后台线程不访问它。
- **`ShellExecuteW`**：`open`/`url` 为 NUL 结尾 UTF-16 且活到调用；忽略返回值（HINSTANCE >32 成功）可以接受；`MessageBoxW` 的 `t`/`cap` 局部 `Vec<u16>` 存活；`wnd_proc` 中 `ID_BTN_SHORTCUT`/`ID_BTN_INSTALL`/`pick_image_file` 的阻塞行为不改变 FFI 安全性。
- **`update.rs`**：除 U-09 的解析偏移外，`curl.exe`/`tar`/`cmd /C` 调用、临时路径、`copy_dir_all_public` 备份/替换为外部进程/文件操作，不涉及 unsafe；固定临时文件名见 task-3 F-14（不重复）。
- **`config.rs`**：`GetModuleFileNameW(HMODULE, *mut u16, u32)` 签名正确（`m: *mut c_void` 同 HANDLE）；1024 缓冲；NULL 参数取当前 exe；忽略返回 0 时退化为 "."（安全）；无 unsafe 写入。

### 2.5 其它文件

- `src/app_window.rs`：`GetForegroundWindow() -> HWND`、`GetWindowThreadProcessId(HWND, *mut u32) -> u32`、`GetCurrentProcessId() -> u32` 声明/调用约定正确；`fg==null`/`pid==0` 回退；`last_fg_pid` 用 `AtomicU32`；无全局可变静态引用；非 Windows 返回 `None`。**无 finding**。
- `src/android_log.rs`：`__android_log_write(i32, *const c_char, *const c_char) -> i32` 与 `liblog` 一致；`ANDROID_LOG_DEBUG=3/INFO=4/WARN=5/ERROR=6` 正确；`tag`/`msg` CString 在调用期存活；`LogcatLogger` 可跨线程（`__android_log_write` 线程安全）；`split_by_bytes` 保 UTF-8/3500B；`init` 用 `set_boxed_logger` 忽略失败；`RV3D_LOG`/`RUST_LOG` 走 `syscfg`。**无 finding**。
- `src/syscfg.rs`：`android_getprop` 的 `__system_property_get` 声明/调用、160B 缓冲、`n<=0` 检查、UTF-8 转 String 安全；环境变量优先逻辑；**无 finding**（`set_var` 的 edition/线程契约见 task-3 F-10，不在本文件重复）。
- `src/engine/gpu_caps.rs`（虽不在点名列表，但属「渲染器之外 unsafe」）：pNext 链只指向仍存活的局部结构体（`f2`/`p2`/`dci` 均在调用期间存活）；扩展名字符串从 `[c_char; 256]` 的固定缓冲 `CStr::from_ptr`；`rt_features_chain` 的 `&mut`→裸指针在 `create_device` 前有效；`create_device` 探测成功 `destroy_device`；`names`/`priorities` 局部数组在调用期存活；`VK_KHR_*` 扩展名与 C 字符串字面量一致；无 UB。**无 finding**。
- `src/lib.rs` / `src/app_*.rs`（除 `app_window.rs`）/ `src/llm_cmd.rs` / `src/net.rs`：grep 确认 **无 `unsafe`、无 `extern`/`#[link]`、无 `'static mut`/`transmute`/`from_raw_parts`**；`lib.rs` 仅 `android_main`（`#[no_mangle] pub fn`，按 winit 0.30 文档约定 `android_main(app: AndroidApp)`，`AndroidApp` 由 winit/android-activity 提供；`run_steel_front` 无 unsafe）。`net.rs:83` 的 `unsafe_char` 只是变量名。**无 finding**。
- **`Cargo.toml` 的 release 设置**：`debug-assertions=false`、`overflow-checks=false`（`:83-85`），是 U-05/U-06 的关键依据；launcher 独立 crate（根 `cargo test` 不覆盖）。

---

## 3. Win32 ABI 对照表（`windows-0.62.2` + Windows SDK）

| Rust 类型（文件:行） | 对照来源 | 大小（x64） | 结论 |
|---|---|---|---|
| `WNDCLASS`（launcher/main.rs:134-146） | `WNDCLASSW` | 72 | 一致 |
| `MSG`（:148-149） | `MSG` | 48 | 一致（`pt` 后无尾垫） |
| `POINT` / `RECT`（:151-155） | `POINT` / `RECT` | 8 / 16 | 一致 |
| `PAINTSTRUCT`（:157-158） | `PAINTSTRUCT` | 72 | 一致（`fErase` 后 4B 对齐、`rcPaint` 12 起） |
| `STARTUPINFO`（:160-167） | `STARTUPINFOW` | 104 | 一致（`cb` 后 4B 对齐、`lpReserved2` 后 4B） |
| `PROCESS_INFORMATION`（:169-170） | `PROCESS_INFORMATION` | 24 | 一致 |
| `BROWSEINFO`（:172-176） | `BROWSEINFOW` | 64 | 一致（`lpfn` 为可空函数指针，`*const c_void` 当 NULL 同宽） |
| `WaveHdr`（audio_out.rs:109-120） | `WAVEHDR`（`packed(1)`） | 48（x86 32） | 一致（字段自然对齐，无垫） |
| `WaveFormatEx`（audio_out.rs:97-107） | `WAVEFORMATEX`（`mmreg.h` `pshpack1`；windows crate `packed(1)`） | **20 vs 18** | 字段偏移一致；尾 2B 垫。当前 `cbSize=0`、`waveOutOpen` 无 size 参数 ⇒ 只读 18B，安全；见 U-18 |
| `GdiplusStartupInput`（wallpaper.rs:8-14） | `GdiplusStartupInput` | 24 | 一致（`DebugEventCallback` 用 `*mut c_void` 对 `isize`，同宽 8） |
| `BROWSEINFO.lpfn` | `BFFCALLBACK` | 8 | 当前传 NULL；同宽同对齐 |
| `WaveHdr.lpNext` | `*mut WAVEHDR` | 8 | 当前传 NULL；同宽同对齐 |
| `WNDPROC` / `WAVEFORMATEX` 指针参数 | `unsafe extern "system" fn` | — | 调用约定/参数宽度一致 |

> 备注：`SHBrowseForFolderW` 的 `windows` crate 签名也是 `lpbi: *const BROWSEINFOW`；当前 `*const` 正确（不必改 `*mut`）。`SHGetPathFromIDListW` 的 `pszpath` 实际要求 `MAX_PATH`（260）缓冲，当前 1024 更大，安全。

---

## 4. 覆盖清单

| 文件 | 读取范围 / 重点 | 结果 |
|---|---|---|
| `src/engine/simd.rs` | 全文 796 行（分派 50-181、内核 211-520、测试 522-795）；`transpose_aos3`、AVX-512/2/AVX/SSE/NEON | 长度硬断言/退化场/门控/尾数/逐位一致均 OK；**U-07**（强制 avx512 绕过策略）；`center/points` 非有限值不在守卫范围（契约「有限输入」，不报） |
| `src/engine/cpu.rs` | 全文（当前 1963 行）：win_topology 123-351、avx512/forced 465-542、probe 591-624、pin 1018-1155、SendPtr/Wait/Sub 1181-1230、ThreadPool 1232-1447、测试 1535+ | **U-02**（死 worker 竞态）、**U-04**（pin_current_thread，已修）、**U-08**（walk 头部解引用）、**U-07**（forced）、**U-12**（probe 边界）、**U-14**（SendPtr）；其余线程安全论证 OK |
| `src/audio_out.rs` | 全文（当前 1483 行）：win 93-264、alsa 268-826、WaveOutSink/AlsaSink 828-1216、测试 1304-1483；改动后重读 93-274、974-1058、1308-1347 | **U-01**（WOM_DONE，已修）、**U-03**（Drop 回调生命周期）、**U-18**（WAVEFORMATEX 尾垫）；ALSA 常量/签名/帧换算/夹紧/drain 均 OK |
| `src/engine/renderer/geometry.rs` | `morph_heights_*` 与分派 536-769、地形 LOD 构造 387-534、实例数组构造 773-823；其余 Vulkan unsafe 不在本 task | **U-05**（长度不变量）、**U-07**（forced）；写回 `mapped` 偏移/长度/别名核对 OK |
| `src/engine/renderer/instances.rs` | `cull_spheres_*` 51-409、marker/emissive/NPC 上传 450-822、`cull_and_upload` 833-1026、`cull_spheres_dispatch` 1027-1125、soldier/joint 1127-1293；其余 Vulkan unsafe 不在本 task | **U-06**（长度不变量）、**U-17**（NaN 语义）、**U-07**（forced）；`work_b` 前缀和/偏移、soldier joint 长度/`from_raw_parts` 均核对 OK |
| `src/app_window.rs` | 全文 908 行；Win32 前景/进程查询 FFI + 抓取策略 | 无 finding；ABI/回退/原子日志均 OK |
| `src/syscfg.rs` | 全文 122 行；Android `__system_property_get` | 无 finding |
| `src/android_log.rs` | 全文 82 行；`__android_log_write`/分块/日志级别 | 无 finding |
| `src/llm_cmd.rs` | grep `unsafe`/`extern`/`static mut`/`transmute`/`from_raw_parts` | 无 unsafe/FFI（并发问题归 task-3） |
| `src/net.rs` | grep `unsafe`/`extern`/`static mut`/`transmute`/`from_raw_parts`；`debug_assert` 载荷长度（1316） | 无 unsafe/FFI；载荷截断有 `min`+warn，非 unsafe |
| `src/lib.rs` | grep `unsafe`/`extern`/`#[link]`/`target_feature`；`android_main` 1056-1066 | 无 unsafe；Android 入口符合 winit 0.30 约定 |
| `src/app_*.rs`（app_events/render/update/init/gun/assets/touch/tests） | grep `unsafe`/`extern`/`#[link]` | 仅 `app_window.rs` 有（已覆盖）；其余无 |
| `src/engine/gpu_caps.rs` | 全文 213 行（额外覆盖「渲染器之外 unsafe」） | 无 finding；pNext/探测 device/字符串生命周期 OK |
| `launcher/src/main.rs` | 全文 674 行：FFI 声明 74-132、结构体 134-176、wstr/APP 178-234、launch 236-298、wnd_proc 300-477、对话框/更新/主函数 479-674 | **U-09/U-10/U-11/U-13/U-15**；ABI/结构体/CreateProcessW/消息循环/GDI+ 对照 OK |
| `launcher/src/wallpaper.rs` | 全文 84 行；GDI+ 声明/结构体/启动/加载/cover | 无 FFI 布局问题；**U-13**（错误路径 hbm 泄漏）、**U-15**（TOKEN 单线程） |
| `launcher/src/update.rs` | 全文 114 行；JSON 解析、curl/tar、目录查找/备份 | **U-09**（off-by-one）；固定临时名见 task-3 F-14 |
| `launcher/src/config.rs` | 全文 84 行；`GetModuleFileNameW` | 无 finding |
| `launcher/src/shortcut.rs` | 全文 25 行；PowerShell 调用 | 无 unsafe；单引号未转义属功能/健壮性（未单列） |
| `launcher/src/install.rs` | 全文 59 行；目录复制/tar | 无 unsafe |
| `AGENTS.md` / `docs/*` | 铁律 E/F、PROGRESS 918-927、engineering 11.1-11.4、ai-net-audio 10.2、pitfalls 工13 | **U-16** 文档不一致；`engineering.md:45-50` 的 64B 对齐按「不改待对照」处理 |
| 外部参考（只读） | rust-src `avx.rs`/`avx2.rs`/`avx512f.rs`；`windows-0.62.2` 元数据；Windows SDK `mmreg.h`；winit-0.30.13 `android.rs`；Chromium waveOut 历史修复 | 用于 ABI/门控/契约核对，未改仓库 |

**未覆盖 / 边界**（避免与渲染器审查重复）：
- `src/engine/renderer.rs` 的 `vulkan_debug_callback`（`:1292`）及 `renderer/*` 的 Vulkan unsafe（`device.rs`/`frame.rs`/`drop.rs`/`descriptors.rs`/`record.rs`/`pipelines.rs`/`pt_*`/`shadow.rs`/`swapchain.rs`/`textures.rs`/`parts.rs` 等）**不在本 task**，归渲染器审查；本文只核了 `geometry.rs`/`instances.rs` 中点名的 SIMD 与其直接写回/调用路径。
- `src/audio_out.rs` 的 `WaveOutSink`/`AlsaSink` 真机运行、`Windows` 音频栈、`SHBrowseForFolder` 真机行为、`GetLogicalProcessorInformationEx` 畸形缓冲、`Launcher` 的资源泄漏曲线均未实测（本轮禁 cargo/git/构建/测试；无 Windows 音频/Shell 运行）。
- `launcher` 是独立 crate（根 `Cargo.toml` 无 workspace），**根 `cargo test --release` 不编译/不测试它**；其 `update`/`wallpaper`/`wnd_proc` 修复需单独验证（lead 决定是否跑 `cargo test --manifest-path launcher/Cargo.toml` 或真机点击）。
- 本报告未修改任何源文件；`review_work/` 外无写入。

---

## 5. NEEDS-RUNTIME 清单与建议验证顺序

1. **U-03**：Windows 真机 + 高频 `WaveOutSink::new/write/drop` 压力（最好 PageHeap/ASan）验证 close 成功路径是否可能回调在飞；在此之前按建议补 unprepare 返回值检查/有界等待/泄漏策略。
2. **U-11**：Windows 真机点「浏览…」验证 COM 未初始化是否导致对话框失败；加 `OleInitialize`/`CoTaskMemFree` 后复验。
3. **U-08**：Windows 上新增 `walk` 合成缓冲单测（Linux 不编译 `win_topology`）；真实 `detect()` 日志回归。
4. **U-07**：在 Zen4 上跑 `RV3D_DISABLE_AVX512=1 RV3D_FORCE_SIMD=avx512 RV3D_EXPLOSION_SIM=1`，确认当前会走 avx512（与文档矛盾）；修后确认只警告一次并回退 avx2/avx/sse/scalar。Intel 11/12 代按策略验证（12 代若 CPUID 不报 avx512f 则走不到）。
5. **U-02**：本地池 panic 后**不 sleep** 立刻二次调用，观察是否挂死；修后加超时线程回归。
6. **U-01**：Windows 真机 >1s 播放确认无 `first_starved_drop` 告警；`cargo test --release wom_done_matches_mmsystem_header`。
7. **U-09/U-10**：给 `update.rs` 加 JSON 样例单测（v-tag/非 v/非 ASCII/无资产/带空格），再在 launcher 真机点「检查更新」验证 `zip_url` 与错误提示；同时验证 `wnd_proc` 遇异常输入不再 abort。
8. **U-04/U-05/U-06/U-17**：纯 Rust 单测即可（无需真机）：mask 构造、长度失配 panic、NaN 对照（若选择对齐语义）。
9. **U-18/U-12**：编译期断言 + Linux 交叉验证（`cargo check --target aarch64-unknown-linux-gnu` 由 lead/构建轮执行；本轮未跑）。

---

## 6. 附：本次审查中发现但**未列为 finding** 的观察（防止后续误报）

- `simd.rs` 的 `shockwave_pressure` 入口已用硬 `assert_eq!` 修过长度问题（`:68-72`），并有一维退化/极小半径测试；**不要再按旧结论「只有 debug_assert」报**。
- `cull_spheres`/`morph_heights` 的**尾数处理**正确（4/8/16 批 + 标量尾）；`out` 只 push；`planes` 固定 `[f32;4];6`；无越界尾写。
- `geometry.rs` 的 `morph_heights_dispatch` 与 `update_terrain_lod_morph` 的 `base/coarse/verts` 长度在生产构造中**确实等长**（`w*w`）；当前不是现行 bug（U-05 是安全入口契约缺口）。
- `cull_and_upload` 的 `cx/cy/cz/radii` 在 `create_instance_buffer` 中来自同一 `build_ground_field`，`tests_geom.rs:2797-2799` 有等长断言；`culled_scratch` 按 `instances.len()` 重建；`nw` 经 `cull_segment_count` 夹到 64；`work_a`/`work_b` 的段索引/prefix 边界正确。
- `instances.rs` 的 `upload_markers`/`upload_emissive`/`upload_npcs`/`upload_soldiers`/`upload_prop_atlas_slots` 的槽位基址与容量由 `INSTANCE_BUFFER_ELEMS` 单一定义 + 编译期断言约束（`gpu_layout.rs:273-274`），计数都经 `MAX_*` 截断；本轮抽检未发现越界写。
- `soldier_joint_*` 的 `from_raw_parts`：`id_cols` 正好 64B（`[f32;16]`）、`SOLDIER_JOINT_MAT_BYTES=64`、`flat` 长度 `active*16` f32；`base+slot_bytes > buf.len()` 有界；映射大小 = `SOLDIER_JOINT_BUF_BYTES`；`prev_slots` 长度 `MAX_FRAMES_IN_FLIGHT_CAP > 0`。OK。
- `audio_out.rs` 的 `WOM_DONE` 修复后，`WaveOutSink::drop` 的 `waveOutClose` 失败泄漏路径、`WaveBuffer` 先收齐再 prepare、`submit` 越界修复（`wave_buffer_bytes`）、`first_starved_drop` 一次性闩、`tests_never_open_the_real_audio_device` 判据均有效。
- `app_window.rs` 的 `window_is_foreground` 走 PID 比较（不比较 HWND）是 2026-09-13 的刻意设计；`Focused` 初值 `false`、`Locked` 仅非 Windows、1×1 透明光标等均为 AGENTS 记录的设计，不重复报。
- `syscfg.rs` 的 `std::env::set_var` 在 rustc 1.96.1/edition 2021 仍可按 safe 调用（task-3 F-10 已核对，非本轮重点）；`android_log` 分块 3500B 与 4068B payload 上限留余量；`split_by_bytes` 已修 max 边界。
- `launcher` 的 `WNDCLASS`/`WNDPROC`/`WM_CTLCOLORSTATIC`/`WM_PAINT` GDI 资源释放（`SelectObject` 恢复旧对象 + `DeleteDC`/`DeleteObject`）已核对；`ShellExecuteW` 忽略返回值可接受。
- `launcher/src/update.rs` 的 `curl.exe` 命令行拼接（URL 含 `&`/`%` 的极端情况）与 `shortcut.rs` 的 PowerShell 单引号未转义属功能/健壮性；本轮未列为 finding（非 unsafe）；若需要可在后续功能校验轮覆盖。
