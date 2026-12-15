//! CPU 拓扑检测与线程亲和性（零第三方依赖：sysfs + CPUID + `sched_setaffinity` FFI）
//!
//! 目标（用户策略）：
//! - AMD 双 CCD：主线程（游戏逻辑/物理/渲染提交）绑首簇（vCPU 前半 = CCD0，默认频率偏高），
//!   次簇（后半 = CCD1）专供 AI/地图生成等后台线程（`ai_pool`），杜绝跨 CCD 访问。
//! - Intel 混合架构：主线程绑 P-core 组；渲染侧场景计算（剔除/上传/地形 morph）只用
//!   P-core（`scene_pool`，绝不丢到 E-core）；AI 分层负载（2026-08-11）：近组/与玩家
//!   交互的 NPC 走 `scene_pool`（P-core），远组/延迟不敏感 AI 走 E-core 组
//!   （`ai_pool`，有 E-core 即绑定，无论数量；无 E-core 平台回退 P-core）。
//! - 渲染线程不固定到 1-2 个核：主线程与 `scene_pool` 绑定的是「整簇集合」，
//!   由 OS 调度器把渲染工作分给集合内空闲率最高的核（多核共同承担线程渲染）。
//! - AVX-512：Zen4/Zen5（7000/9000 系）原生支持，运行时检测后由 renderer 选路启用。
//!
//! 注意：WSL2 虚拟化会抹平 L3/NUMA 分组（sysfs L3 `shared_cpu_list` 全 0-31、仅 node0），
//! 因此双簇推断采用「vCPU 枚举顺序 = 物理枚举顺序」：前半 = 首簇、后半 = 次簇，
//! 可用环境变量 `RV3D_CPU_PIN` 覆盖精确亲和性掩码（如 `RV3D_CPU_PIN=0-7,16-23`）。
//!
//! 物理核/超线程识别（2026-08-12，优化点 1）：sysfs `thread_siblings_list` 在 WSL2 下
//! 保留真实 SMT 配对（实测 8940HX：0-1/2-3/…，偶数 vCPU = 物理主线程），
//! 高性能线程（主线程/渲染/scene 池）严格绑定物理核集合，超线程仅在池线程数超过
//! 物理核数时作为溢出辅助（用户策略：延迟敏感任务避开超线程）。

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::__cpuid;

/// CPU 厂商（CPUID leaf 0x0 的 12 字节 vendor 串）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuVendor {
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    Amd,
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    Intel,
    Other,
}

/// 检测到的 CPU 拓扑摘要（启动时输出日志，供线程调度决策）
/// `efficiency` 里的哨兵：**这个 vCPU 没有对应的核条目**。
///
/// 用 `0xFF` 而**不是** `0`：按 Win32 的约定，`0` 是"能效核"的**合法取值**
/// （见 [`EfficiencyClass` 的极性说明](https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-processor_relationship)），
/// 拿它当"未设置"会把空缺位误判成 E 核。
///
/// 定义在**共享层**而不是 `win_topology` 里：写入侧（Windows 采集）与读取侧
/// （跨平台的分组逻辑）**两个平台都要看得见**它，放模块里会只在 Windows 上存在。
pub const EFF_UNKNOWN: u8 = 0xFF;

/// 按 `EfficiencyClass` 把 vCPU 分成 **(P, E, LE)** 三组（纯函数：**跨平台可单测**）。
///
/// 🔴 **极性依据微软官方文档**（2026-10-15 对着原文核实并更正）：
/// > A core with a **higher value** for the efficiency class has **intrinsically greater
/// > performance** and less efficiency than a core with a lower value.
/// > —— <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-processor_relationship>
///
/// ⇒ **值越大性能越高**：`1` = P（性能核）、`0` = E（能效核）、`2` = 更高一档。
/// 本仓原来写的是「0=P 主簇，1=E」——**整个反了**，在 Intel 混合架构上会把渲染绑到
/// **E 核**、AI 绑到 **P 核**。
///
/// ⚠️ `EFF_UNKNOWN`（空缺位）**不归任何一组** —— 上面那个"是否异构"的判据已经把它排除，
/// 但它也不该混进 P/E 里。
///
/// 抽成纯函数是为了**让这条极性判据在 Linux 上也能跑**（Windows 专有模块本地不编译）。
pub fn group_by_efficiency(efficiency: &[u8]) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let n = efficiency.len();
    (
        (0..n).filter(|&c| efficiency[c] == 1).collect(),
        (0..n).filter(|&c| efficiency[c] == 0).collect(),
        (0..n).filter(|&c| efficiency[c] == 2).collect(),
    )
}

pub struct CpuTopology {
    pub vendor: CpuVendor,
    /// 逻辑处理器总数（vCPU）
    pub threads: usize,
    /// 首簇 vCPU 集合（AMD = 前半 CCD0；Intel = P-core 组）
    pub primary_set: Vec<usize>,
    /// 次簇 vCPU 集合（AMD = 后半 CCD1；Intel = E-core 组，≤8 时仅轻任务）
    pub secondary_set: Vec<usize>,
    /// 首簇内物理核心主线程 vCPU（每个 SMT 对的最小 vCPU；sysfs 不可读时 = primary_set）
    pub primary_physical: Vec<usize>,
    /// 次簇内物理核心主线程 vCPU（AMD = CCD1 物理核；Intel E-core 无 SMT 时 = secondary_set）
    pub secondary_physical: Vec<usize>,
    /// 「超大核」集合（1+3+4 里的 1）：高容量簇中容量严格最高、且**唯一**的核。
    /// 空 = 本机没有这种核（同构簇）。只有 `RV3D_CPU_PRIME=1` 时才参与调度。
    pub prime_set: Vec<usize>,
    /// 重载线程集合（scene_pool：视锥剔除 / 实例上传 / 地形 morph）：
    /// 默认 = 首簇物理核；`RV3D_CPU_PRIME=1` 时 = 首簇去掉超大核（1+3+4 里的 3）；
    /// `RV3D_SCENE_CPUS=4-6` 可显式覆盖。
    pub scene_set: Vec<usize>,
    /// 全部超线程 vCPU（SMT 对的最大 vCPU；无 SMT/sysfs 不可读时为空）
    pub smt_set: Vec<usize>,
    /// Intel 能效核数量（CPUID leaf 0x1A hybrid；AMD 恒 0）
    pub e_cores: usize,
    pub avx2: bool,
    pub avx512: bool,
    /// CCX/L3 缓存组（每组的逻辑处理器集合；Windows 按 L3 缓存精确分组，
    /// Zen1/Zen2 为 4 核 CCX、Zen3+ 为 8 核 CCD——旧“半半”拆分在早期 Zen 上错误）
    pub ccx_groups: Vec<Vec<usize>>,
    /// 每逻辑处理器能效等级（0=P 大核, 1=E 能效核, 2=LE 低功耗核；未知恒 0）
    pub efficiency: Vec<u8>,
    /// 低功耗能效核（Intel LE/LP-E；AMD 无 = 空）
    pub le_set: Vec<usize>,
    /// 音频等简单低延迟任务集合（LE > E > 第三 CCX > 次簇 > 主簇）
    pub audio_set: Vec<usize>,
}

/// 全局拓扑缓存：`topology()` 首次调用检测一次，后续零成本取用（避免 Game/Renderer 重复探测）。
/// 平台精确拓扑中间结构（Windows 由 GetLogicalProcessorInformationEx 解析）
struct PlatformTopo {
    /// 物理核列表：每核 = 该核的逻辑处理器集合（SMT 配对，E-core 单成员）
    cores: Vec<Vec<usize>>,
    /// L3 缓存组（CCX）：每组的逻辑处理器集合
    ccx_groups: Vec<Vec<usize>>,
    /// 每逻辑处理器能效等级（**值越大性能越高**：0=E 1=P 2=更高一档；`EFF_UNKNOWN` = 空缺）
    efficiency: Vec<u8>,
}

/// Windows：GetLogicalProcessorInformationEx 解析物理核/CCX(L3)/能效等级。
/// 零第三方依赖（kernel32 直接 FFI）；失败返回 None 回退旧逻辑。
#[cfg(target_os = "windows")]
mod win_topology {
    // 哨兵定义在**共享层**（写入侧与读取侧两个平台都要看得见），这里显式引进来。
    // 🔴 这一条是 `cargo check --target x86_64-pc-windows-msvc` 抓到的 ——
    // Linux 构建**根本不编译本模块**，本地一路绿也发现不了。
    use super::EFF_UNKNOWN;
    use super::PlatformTopo;

    const REL_PROCESSOR_CORE: u32 = 0;
    const REL_CACHE: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct GroupAffinity {
        mask: usize,
        group: u16,
        reserved: [u16; 3],
    }

    #[repr(C)]
    struct ProcessorRel {
        flags: u8,
        efficiency: u8,
        reserved: [u8; 20],
        group_count: u16,
        group_mask: [GroupAffinity; 1],
    }

    #[repr(C)]
    struct CacheRel {
        level: u8,
        associativity: u8,
        line_size: u16,
        cache_size: u32,
        cache_type: u32,
        reserved: [u8; 20],
        group_mask: GroupAffinity,
    }

    #[repr(C)]
    struct InfoEx {
        relationship: u32,
        /// 🔴🔴 **`SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX` 是变长条目** ——
        /// 每条自带 `Size`，**必须按它前进**，不能用一个固定跨度扫。
        /// 原结构体缺了这个字段（`relationship` 后直接接联合体），于是遍历时
        /// 每步都落在错位数据上：本机 16 条里只有 6 条"看起来匹配"、4 条 mask 为空，
        /// **最终只解出 2 个物理核** ⇒ `physical_primary=[0]`
        /// ⇒ `ai_pool`/`scene_pool` 各只建 1 个工作线程 ⇒ 整局只有 2 个逻辑核在跑
        /// （任务管理器可见，GPU 因此被单线程 CPU 饿住）。见 [`detect`]。
        size: u32,
        // 联合体（核心/缓存关系），按 8 字节对齐
        data: [u64; 5],
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalProcessorInformationEx(
            relationship: u32,
            buffer: *mut InfoEx,
            returned_length: *mut u32,
        ) -> i32;
    }

    fn query(rel: u32) -> Option<Vec<u64>> {
        let mut len: u32 = 0;
        unsafe {
            GetLogicalProcessorInformationEx(rel, std::ptr::null_mut(), &mut len);
        }
        if len == 0 {
            return None;
        }
        // 2026-08-23：Win32 要求缓冲 64 字节对齐——改用 Vec<u64>（16 字节对齐，
        // 远超 InfoEx 内的 u64 字段要求），避免 Vec<u8> 仅 1 字节对齐的非对齐引用 UB
        let words = (len as usize + 7) / 8;
        let mut buf: Vec<u64> = vec![0u64; words];
        let mut cap = (words * 8) as u32;
        let ok = unsafe {
            GetLogicalProcessorInformationEx(
                rel,
                buf.as_mut_ptr() as *mut InfoEx,
                &mut cap,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(buf)
    }

    fn mask_members(mask: usize) -> Vec<usize> {
        let mut v = Vec::new();
        for b in 0..usize::BITS {
            if mask & (1usize << b) != 0 {
                v.push(b as usize);
            }
        }
        v
    }

    /// 这一条变长条目是否**够长**到按 `T` 解引用（`T` 从条目偏移 8 处开始）。
    ///
    /// 🔴 2026-09-23 复查：`sz` 是**系统给的**，`walk` 只保证 `sz >= 8` 且不越过缓冲末尾；
    /// 调用方要按 `ProcessorRel` / `CacheRel` 解引用 ⇒ 必须自己确认够长，
    /// 否则畸形/截断条目会读越界（UB）。这条判据零成本，且不动任何调度逻辑。
    /// （调度/亲和/降频这三样本轮一行都没改 —— 只加长度判据。）
    fn entry_fits<T>(sz: u32) -> bool {
        (sz as usize) >= 8 + std::mem::size_of::<T>()
    }

    /// 变长条目的 8 字节头（`Relationship` + `Size`）。
    ///
    /// 🔴 2026-12-15 复核 U-08：旧 `walk` 在只保证 `off + 8 <= bytes` 时就直接
    /// `&*(base.add(off) as *const InfoEx)` 建立 **48B** 引用 —— 缓冲若在条目中途被截断
    /// （剩 8..47 字节）就是超出分配的引用（UB），而 `size` 的边界检查在解引用**之后**。
    /// 现在只对 8 字节头做 `read_unaligned`（不产生整条引用）；数据解引用仍归调用方
    /// 用 `entry_fits::<T>(sz)` 自行确认。
    #[repr(C)]
    struct InfoExHeader {
        relationship: u32,
        size: u32,
    }

    /// 按 `Size` 遍历变长条目。`f(relationship, 条目数据指针, 条目字节数)`。
    ///
    /// 🔴 2026-09-13：**不能用固定跨度**。`GetLogicalProcessorInformationEx` 返回的是
    /// 一串**变长**的 `SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX`，每条首部含
    /// `Relationship` 与 `Size`；缓存关系的条目比核心关系长。原实现用
    /// `size_of::<InfoEx>()`（48）当固定跨度扫，**条目一多就整体错位**
    /// ⇒ 本机只解析出 2 个物理核（应为 8）⇒ 线程池各只建 1 个 worker。
    /// ⚠️ `Size` 只保证"条目本身"的边界，**不保证**它够长到能按具体关系结构解引用 ——
    /// 那一层判断归 [`entry_fits`]，调用方必须自己做。
    fn walk(buf: &[u64], mut f: impl FnMut(u32, *const u8, u32)) {
        let bytes = buf.len() * std::mem::size_of::<u64>();
        let base = buf.as_ptr() as *const u8;
        let mut off = 0usize;
        // 头部至少要有 relationship(4) + size(4) + 指针推进所需
        while off + 8 <= bytes {
            // 只读 8 字节头（见 `InfoExHeader` 文档：不建立 48B 整条引用）
            let hdr = unsafe { std::ptr::read_unaligned(base.add(off) as *const InfoExHeader) };
            let sz = hdr.size as usize;
            if sz < 8 || off + sz > bytes {
                break; // 越界/畸形：停止而不是继续读垃圾
            }
            f(hdr.relationship, unsafe { base.add(off) }, hdr.size);
            off += sz;
        }
    }

    pub fn detect() -> Option<PlatformTopo> {
        let mut cores: Vec<Vec<usize>> = Vec::new();
        let mut efficiency: Vec<u8> = Vec::new();
        let mut ccx: Vec<Vec<usize>> = Vec::new();

        if let Some(buf) = query(REL_PROCESSOR_CORE) {
            walk(&buf, |rel, p, sz| {
                if rel != REL_PROCESSOR_CORE {
                    return;
                }
                // 🔴 2026-09-23 复查：`sz` 是**系统给的**，`walk` 只保证 `sz >= 8` 且不越过缓冲末尾，
                // 而下面要按 `ProcessorRel` 解引用（偏移 8）⇒ 必须自己确认这一条够长。
                // 畸形/截断的条目会读越界（UB）；正常系统不会这样，但这条判据零成本。
                // ⚠️ 这里**没有**改任何调度/亲和/降频逻辑，只加一条长度判据。
                if !entry_fits::<ProcessorRel>(sz) {
                    return;
                }
                let pr = unsafe { &*(p.add(8) as *const ProcessorRel) };
                if pr.group_count < 1 {
                    return;
                }
                let members = mask_members(pr.group_mask[0].mask);
                if members.is_empty() {
                    return;
                }
                // 🔴 **按 vCPU 编号落位，不是按条目遍历顺序 push**（2026-10-15，外部复核指出，
                // 已确认）。原来是 `for _ in 0..members.len() { efficiency.push(..) }`
                // —— 那让 `efficiency` 的下标是**遍历序号**，而读取侧
                // （`(0..n).filter(|&c| pt.efficiency[c] == ..)`）把下标当**vCPU 编号**用。
                // `mask_members` 返回的是掩码里的**真实位号**（可能不从 0 开始、也可能不连续），
                // 一旦两者不一致，整套"哪些核是 P / 哪些是 E"就整体错位。
                // 空缺位填哨兵 `EFF_UNKNOWN`（**不能填 0** —— 0 是 E 核的合法取值）。
                for &c in &members {
                    if c >= efficiency.len() {
                        efficiency.resize(c + 1, EFF_UNKNOWN);
                    }
                    efficiency[c] = pr.efficiency;
                }
                cores.push(members);
            });
        }
        if let Some(buf) = query(REL_CACHE) {
            walk(&buf, |rel, p, sz| {
                if rel != REL_CACHE {
                    return;
                }
                // 同上的长度判据（缓存条目比核心条目长；按 `CacheRel` 解引用前先确认够长）
                if !entry_fits::<CacheRel>(sz) {
                    return;
                }
                let cr = unsafe { &*(p.add(8) as *const CacheRel) };
                if cr.level == 3 {
                    let members = mask_members(cr.group_mask.mask);
                    if !members.is_empty() {
                        ccx.push(members);
                    }
                }
            });
        }
        if cores.is_empty() {
            return None;
        }
        Some(PlatformTopo {
            cores,
            ccx_groups: ccx,
            efficiency,
        })
    }

    /// 变长条目的长度判据：**够长才允许按 `T` 解引用**（`T` 从条目偏移 8 处开始）。
    /// 红了说明 `entry_fits` 的比较被改坏（丢了 `8 +`、或把 `>=` 写成 `>`）——
    /// 那个方向就是"畸形条目读越界"（UB）。
    /// ⚠️ 放在本模块内是为了不改任何可见性（这些解析结构是私有的）。
    #[cfg(test)]
    mod entry_fits_tests {
        use super::{entry_fits, CacheRel, ProcessorRel};

        #[test]
        fn entry_fits_requires_room_for_the_full_struct() {
            let need_pr = 8 + std::mem::size_of::<ProcessorRel>();
            let need_cr = 8 + std::mem::size_of::<CacheRel>();
            assert!(!entry_fits::<ProcessorRel>(8), "只有头部（8B）时必须拒绝");
            assert!(
                !entry_fits::<ProcessorRel>((need_pr - 1) as u32),
                "差 1 字节也必须拒绝"
            );
            assert!(entry_fits::<ProcessorRel>(need_pr as u32), "刚好够长必须放行");
            assert!(entry_fits::<CacheRel>(need_cr as u32));
            assert!(
                need_cr > need_pr,
                "缓存条目比核心条目长（09-13 那次错位就是按固定跨度扫出来的）"
            );
        }

        /// 截断/畸形条目：`walk` 只能读 8 字节头，不许在只保证 `off+8 <= bytes` 时建立 48B 引用。
        ///
        /// 修复前（`&*(... as *const InfoEx)`）在 8..40 字节的缓冲上会建立越界引用（Miri 可抓）；
        /// 这里断言行为：不 panic、不越过声明长度、遇到非法 size 即停（2026-12-15 复核 U-08）。
        #[test]
        fn walk_stops_on_truncated_or_malformed_entries() {
            use super::walk;
            // 1) 缓冲只有 8..=40 字节，但条目声明 size=48（截断在中途）⇒ 必须直接停，不回调
            for n in 1..=5usize {
                let mut w = vec![0u64; n];
                w[0] = (48u64 << 32) | 7; // 小端：低 32 位 relationship=7，高 32 位 size=48
                let mut seen = 0;
                walk(&w, |_, _, _| seen += 1);
                assert_eq!(seen, 0, "{n} 个 u64 的缓冲不该被当成完整条目");
            }
            // 2) 第一条合法（rel=1, size=16），第二条声明 size=48 但缓冲只到 24B ⇒ 只回调第一条
            let mut w = vec![0u64; 3];
            w[0] = (16u64 << 32) | 1;
            w[2] = (48u64 << 32) | 2;
            let mut seen = Vec::new();
            walk(&w, |rel, _, sz| seen.push((rel, sz)));
            assert_eq!(seen, vec![(1u32, 16u32)], "只应回调第一条合法条目");
            // 3) sz < 8（畸形）也停
            let mut w = vec![0u64; 4];
            w[0] = (4u64 << 32) | 3;
            let mut seen = 0;
            walk(&w, |_, _, _| seen += 1);
            assert_eq!(seen, 0, "size<8 是畸形条目，必须停止");
        }
    }
}

static TOPOLOGY: OnceLock<CpuTopology> = OnceLock::new();

/// 按 sysfs 的 `cpu_capacity` 把在线核分成两簇（不硬编码任何核数组合）。
///
/// 为什么用容量而不是名字（见 KB「真机簇组合核实表」）：手机的组合有 1+3+4 / 2+4+4 /
/// 2+4+2+2 / 2+3+3…，还混着高通 Oryon、小米自研这类核心与 Arm 的 C1/C2 新命名，
/// **按名字匹配必然失效**；而 `cpu_capacity` 是内核 EAS 自己归一化到 1024 的容量值。
///
/// 返回 `(高容量簇, 低容量簇, 低容量簇核数)`；同构或读不到时返回 `None`（调用方回退旧逻辑）。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn sysfs_capacity_clusters(threads: usize) -> Option<(Vec<usize>, Vec<usize>, usize)> {
    let online = online_or_linear(threads);
    let mut caps: Vec<(usize, u32)> = Vec::new();
    for c in online.iter().copied() {
        let p = format!("/sys/devices/system/cpu/cpu{c}/cpu_capacity");
        let Ok(s) = std::fs::read_to_string(&p) else {
            continue;
        };
        if let Ok(v) = s.trim().parse::<u32>() {
            caps.push((c, v));
        }
    }
    // 离线核可能读不到：数量对不上就不能用（避免把簇切错）
    if caps.len() != online.len() || online.len() < 2 {
        return None;
    }
    let max = caps.iter().map(|x| x.1).max()?;
    let min = caps.iter().map(|x| x.1).min()?;
    if max == min {
        return None; // 同构拓扑：不拆
    }
    let mid = (max + min) / 2;
    let big: Vec<usize> = caps.iter().filter(|x| x.1 > mid).map(|x| x.0).collect();
    let little: Vec<usize> = caps.iter().filter(|x| x.1 <= mid).map(|x| x.0).collect();
    if big.is_empty() || little.is_empty() {
        return None;
    }
    let e = little.len();
    Some((big, little, e))
}

/// 从高容量簇里挑出「超大核」（1+3+4 的 1 / 2+4+2+2 的超大核）。
///
/// 判据：该核的 `cpu_capacity` 在同簇里**严格最高且唯一**，且比第二名高出 ≥2%。
/// 并列最高（同构簇，如 2+4 里 4 颗一样的大核）⇒ 返回空，不硬拆。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn sysfs_prime_split(big: &[usize]) -> Vec<usize> {
    if big.len() < 2 {
        return Vec::new();
    }
    let mut caps: Vec<(usize, u32)> = Vec::new();
    for &c in big {
        let p = format!("/sys/devices/system/cpu/cpu{c}/cpu_capacity");
        match std::fs::read_to_string(&p).ok().and_then(|s| s.trim().parse::<u32>().ok()) {
            Some(v) => caps.push((c, v)),
            None => return Vec::new(),
        }
    }
    let max = caps.iter().map(|x| x.1).max().unwrap_or(0);
    let n_max = caps.iter().filter(|x| x.1 == max).count();
    if max == 0 || n_max != 1 {
        return Vec::new();
    }
    let second = caps.iter().map(|x| x.1).filter(|&v| v < max).max().unwrap_or(0);
    if second == 0 || (max as f64) < (second as f64) * 1.02 {
        return Vec::new();
    }
    caps.iter().filter(|x| x.1 == max).map(|x| x.0).collect()
}

/// 取全局 CPU 拓扑（首次调用触发 `detect()`，幂等）
pub fn topology() -> &'static CpuTopology {
    TOPOLOGY.get_or_init(CpuTopology::detect)
}

// Linux `sched_setaffinity`（cpu_set_t = 1024 位，16×u64）；
// macOS/iOS 无该系统调用（Apple Silicon 交给系统 QoS）。
// Android 也是 Linux ⇒ 一并启用（2026-10-09）。
#[cfg(any(target_os = "linux", target_os = "android"))]
extern "C" {
    fn sched_setaffinity(pid: i32, cpusetsize: usize, mask: *const u64) -> i32;
    fn sched_getaffinity(pid: i32, cpusetsize: usize, mask: *mut u64) -> i32;
}

// Windows 线程亲和（Zero-dep：GetCurrentThread/SetThreadAffinityMask 直接 FFI）。
// 仅 x64 单处理器组（<64 逻辑线程）适用；>64 线程时 mask 截断并告警。
#[cfg(target_os = "windows")]
extern "system" {
    fn GetCurrentThread() -> *mut std::ffi::c_void;
    fn SetThreadAffinityMask(hThread: *mut std::ffi::c_void, dwThreadAffinityMask: usize) -> usize;
}

#[cfg(target_arch = "x86_64")]
fn cpu_vendor() -> CpuVendor {
    let r = __cpuid(0);
    let mut v = [0u8; 12];
    v[0..4].copy_from_slice(&r.ebx.to_le_bytes());
    v[4..8].copy_from_slice(&r.edx.to_le_bytes());
    v[8..12].copy_from_slice(&r.ecx.to_le_bytes());
    match &v {
        b"AuthenticAMD" => CpuVendor::Amd,
        b"GenuineIntel" => CpuVendor::Intel,
        _ => CpuVendor::Other,
    }
}

#[cfg(not(target_arch = "x86_64"))]
fn cpu_vendor() -> CpuVendor {
    // 非 x86_64（如 Apple Silicon AArch64）：无 CPUID，按"未知厂商"处理
    CpuVendor::Other
}

/// 全局缓存：AVX-512 是否允许启用（CPUID 支持 + 厂商/型号过滤 + 环境变量覆盖）
static AVX512_ALLOWED: OnceLock<bool> = OnceLock::new();

/// AVX-512 可用性判定（renderer 选路与日志共用）：
/// - 硬件不支持（`is_x86_feature_detected`）→ false；
/// - `RV3D_DISABLE_AVX512=1` 强制关闭 → false；
/// - Intel 11 代（Rocket Lake 0xA7 / Tiger Lake 0x8C/0x8D）：AVX-512 能效与降频极差，
///   游戏场景负收益，默认关闭（用户策略）；
/// - Intel 12 代起（model ≥ Alder Lake 0x97，含 13/14 代）：大小核，E-core 无 AVX-512，
///   出厂已熔丝禁用（CPUID 通常不报告）；此处防御性过滤，防虚拟化/BIOS 异常透传；
/// - AMD Zen4/Zen5 及 Intel 高性能平台（Ice Lake/Skylake-X 等）→ true。
pub fn avx512_enabled() -> bool {
    *AVX512_ALLOWED.get_or_init(|| {
        #[cfg(target_arch = "x86_64")]
        {
            avx512_allowed_x86()
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            // 非 x86_64 无 AVX-512
            false
        }
    })
}

/// x86_64 专用判定：硬件支持 + 环境变量 + Intel 型号过滤
#[cfg(target_arch = "x86_64")]
fn avx512_allowed_x86() -> bool {
        if !std::is_x86_feature_detected!("avx512f") {
            return false;
        }
        if crate::syscfg::flag("RV3D_DISABLE_AVX512") {
            return false;
        }
        if cpu_vendor() == CpuVendor::Intel {
            let eax = __cpuid(1).eax;
            let model = ((eax >> 4) & 0x0f) | ((eax >> 12) & 0xf0);
            // 11 代 Rocket Lake/Tiger Lake 与 12 代起的所有型号
            if model == 0xA7 || model == 0x8C || model == 0x8D || model >= 0x97 {
                return false;
            }
        }
        true
}

/// 基准/调试用强制选路：`RV3D_FORCE_SIMD=avx512|avx2|avx|sse4.2|scalar` 锁定指令集路径，
/// 供 SIMD 指令级 A/B 对比（shockwave 压力场 / 视锥剔除 / 地形 morph 共用）。
/// 默认空 = 自动选路；非法值告警一次并回退自动选路；强制档位仍要求硬件支持
/// （如强制 avx512 但 CPU 无 avx512f 则回退自动，防 SIGILL）。
/// 🔴 强制 avx512 还受 `avx512_enabled()` 策略约束（`RV3D_DISABLE_AVX512=1`、Intel 11/12 代
/// 型号过滤）—— 2026-12-15 复核 U-07：此前三处强制选路只查 `is_x86_feature_detected!`，
/// 把安全开关绕了过去（`RV3D_DISABLE_AVX512=1 + RV3D_FORCE_SIMD=avx512` 仍跑 AVX-512）。
// 🔴 2026-10-03：**只加这一行 cfg，没有碰本文件任何 CPU 亲和逻辑**
// （cpu.rs 在 AGENTS.md 里标着只读，红线针对的是亲和/拓扑）。
// 理由：三个生产调用点（simd.rs 的选路、renderer.rs 的 morph/剔除分派）**全都在
// `#[cfg(target_arch = "x86_64")]` 里** —— aarch64 走 NEON，没有强制选路这回事。
// 以前靠 main.rs 顶部的 blanket allow 把它压住，那条拆掉后 aarch64 交叉验证
// 就浮出这条"从未使用"。正确的处置是按平台门控，不是再加一条 allow。
#[cfg(target_arch = "x86_64")]
pub fn forced_simd_path() -> Option<&'static str> {
    static WARNED: OnceLock<bool> = OnceLock::new();
    let Some(v) = crate::syscfg::cfg("RV3D_FORCE_SIMD") else {
        return None;
    };
    let v = v.trim();
    let known = matches!(v, "avx512" | "avx2" | "avx" | "sse4.2" | "scalar");
    if !known {
        WARNED.get_or_init(|| {
            log::warn!("cpu: RV3D_FORCE_SIMD 值无效（{v}），忽略并回退自动选路");
            true
        });
        return None;
    }
    match v {
        "avx512" => Some("avx512"),
        "avx2" => Some("avx2"),
        "avx" => Some("avx"),
        "sse4.2" => Some("sse4.2"),
        _ => Some("scalar"),
    }
}

/// 从 sysfs `/sys/devices/system/cpu/online` 解析逻辑处理器总数（格式 "0-31" 或 "0,2,4"）
fn cpu_thread_count() -> usize {
    let Ok(s) = std::fs::read_to_string("/sys/devices/system/cpu/online") else {
        return std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    };
    let mut count = 0usize;
    for part in s.trim().split(',') {
        if let Some((a, b)) = part.split_once('-') {
            let (a, b) = (a.parse::<usize>().unwrap_or(0), b.parse::<usize>().unwrap_or(0));
            count += b.saturating_sub(a) + 1;
        } else if !part.is_empty() {
            count += 1;
        }
    }
    count.max(1)
}

/// 解析 `/sys/devices/system/cpu/online` 的格式（`"0-31"` / `"0,2,4"` / `"0-1,4-7"`）。
///
/// 🔴 **返回的是核编号列表，不是数量**（2026-10-19 外部复核第 2 条现象 B）：
/// 旧实现只有 `cpu_thread_count()`（数量），所有 `0..threads` 的循环在**非连续在线核**
/// （容器 `"0,2,4"`、Android 核上线/下线动态变化 `"0-1,4-7"`）上会去读不存在的 `cpu1/cpu3`
/// ⇒ 读失败整函数返回 `None`（SMT/容量聚类全失效），或把编号 ≥ 数量的合法核丢掉。
#[cfg(any(target_os = "linux", target_os = "android"))]
fn parse_online_list(s: &str) -> Option<Vec<usize>> {
    let cpus = parse_cpu_list(s.trim())?;
    if cpus.is_empty() { None } else { Some(cpus) }
}

/// 当前**在线**的逻辑核编号列表；sysfs 读不到时返回 `None`（调用方回退 `0..threads`）。
fn cpu_online_ids() -> Option<Vec<usize>> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        let s = std::fs::read_to_string("/sys/devices/system/cpu/online").ok()?;
        parse_online_list(&s)
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

/// 在线核列表；读不到时退化成 `0..threads`（与旧行为逐位一致）。
fn online_or_linear(threads: usize) -> Vec<usize> {
    cpu_online_ids().unwrap_or_else(|| (0..threads).collect())
}

/// 临时把当前线程绑到指定 vCPU，读一个 CPUID leaf，再恢复全集合绑定。
/// 用于遍历每核的 hybrid core type（Intel leaf 0x1A）。
#[cfg(all(target_arch = "x86_64", target_os = "linux"))]
fn probe_per_cpu(leaf: u32) -> Vec<u32> {
    let online = online_or_linear(cpu_thread_count());
    let mut out = Vec::with_capacity(online.len());
    // 🔴 **先保存原亲和掩码**（2026-10-19 外部复核第 2 条现象 C）：
    // 旧实现最后把掩码重置成 `0..threads` 全集 ⇒ 覆盖掉调用方（如 `taskset`/容器）设的亲和；
    // 且 `sched_setaffinity` 的返回值被忽略 ⇒ 绑核失败时仍按"已绑到 cpuN"读 CPUID，把 CPUID 记到错的核上。
    let mut original = [0u64; 16];
    let saved = unsafe { sched_getaffinity(0, std::mem::size_of::<[u64; 16]>(), original.as_mut_ptr()) } == 0;
    for cpu in online {
        let mut mask = [0u64; 16];
        mask[cpu / 64] = 1u64 << (cpu % 64);
        unsafe {
            let rc = sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), mask.as_ptr());
            if rc != 0 {
                static WARNED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
                WARNED.get_or_init(|| {
                    log::warn!("cpu: sched_setaffinity(cpu{cpu}) 失败，该核的 CPUID 探测结果不可信（记 0）");
                });
                out.push(0);
                continue;
            }
            out.push(__cpuid(leaf).eax);
        }
    }
    if saved {
        unsafe {
            sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), original.as_ptr());
        }
    }
    out
}

/// 解析用户掩码（`RV3D_CPU_PIN`），支持 "0-7"、"0-3,16-19" 形式
fn parse_cpu_list(spec: &str) -> Option<Vec<usize>> {
    let mut cpus = Vec::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        if let Some((a, b)) = part.split_once('-') {
            let a = a.trim().parse::<usize>().ok()?;
            let b = b.trim().parse::<usize>().ok()?;
            if a > b {
                return None;
            }
            for c in a..=b {
                cpus.push(c);
            }
        } else {
            cpus.push(part.parse::<usize>().ok()?);
        }
    }
    Some(cpus)
}

/// 从 SMT 兄弟列表划分物理主线程与超线程：
/// 每组 `siblings`（同一物理核心的 vCPU）取编号最小者为物理主线程，其余为超线程。
/// 单成员组（如 Intel E-core，无 SMT）= 自身即物理核。
fn split_smt_pairs(siblings: &[Vec<usize>]) -> (Vec<usize>, Vec<usize>) {
    let mut physical = Vec::new();
    let mut smt = Vec::new();
    for group in siblings {
        if group.is_empty() {
            continue;
        }
        let min = *group.iter().min().expect("非空组必有最小值");
        physical.push(min);
        for &c in group {
            if c != min {
                smt.push(c);
            }
        }
    }
    physical.sort_unstable();
    smt.sort_unstable();
    (physical, smt)
}

/// 🔴 **AMD 双簇按「物理核对半」切分**（2026-10-19 外部复核第 2 条，已确认）。
///
/// 原生 Linux 的 ACPI 拓扑：先编全部物理主线程（`0..half`），再编全部 SMT 兄弟（`half..threads`）。
/// 旧实现用「逻辑核号对半」的 `secondary_set = half..threads` 去和物理核集合求交 ⇒ **交集为空**
/// ⇒ 回退成 `secondary_set` 本身 ⇒ 次簇全是**超线程**（与"延迟敏感任务避开 SMT"相反）。
/// 这里改为：把物理核排序后对半切（CCD0 / CCD1），与逻辑编号方案无关。
fn amd_split_physical(physical_all: &[usize]) -> Option<(Vec<usize>, Vec<usize>)> {
    if physical_all.len() < 2 {
        return None;
    }
    let mut sorted = physical_all.to_vec();
    sorted.sort_unstable();
    let half = sorted.len() / 2;
    Some((sorted[..half].to_vec(), sorted[half..].to_vec()))
}

/// 读 sysfs 收集每个物理核心的 SMT 兄弟组，返回 `Vec<group>`。
/// 任意 CPU 的 `thread_siblings_list` 不可读时返回 None（调用方回退不区分物理/超线程）。
fn read_smt_siblings() -> Option<Vec<Vec<usize>>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    // 🔴 按**在线核编号**迭代，而不是 `0..数量`（非连续在线核时后者会读到不存在的核）
    for cpu in online_or_linear(cpu_thread_count()) {
        let path = format!("/sys/devices/system/cpu/cpu{}/topology/thread_siblings_list", cpu);
        let s = std::fs::read_to_string(&path).ok()?;
        let members = parse_cpu_list(s.trim())?;
        // 只保留编号最小者代表该组（同组在后续 CPU 重复出现，去重）
        let min = *members.iter().min()?;
        if min == cpu {
            out.push(members);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

impl CpuTopology {
    /// 场景计算集合（视锥剔除/实例上传/地形 morph 等渲染侧 CPU 工作）：
    /// AMD = 首簇 CCD0 物理核（与渲染主线程同簇，避免跨 CCD 访问，且避开超线程）；
    /// Intel = 仅 P-core 物理核（杜绝渲染工作被调度到 E-core/超线程）。
    pub fn scene_compute_set(&self) -> &[usize] {
        if self.scene_set.is_empty() {
            &self.primary_set
        } else {
            &self.scene_set
        }
    }

    /// AI/地图生成集合（用户策略，2026-08-11 修正）：
    /// - AMD = 次簇 CCD1（与主线程所在 CCD0 分离，AI 并行不吃主线程带宽）；
    /// - Intel = 有 E-core 即交 E-core 组（无论数量，接"远 AI"分层负载；E-core 少如
    ///   12600K/13400F/12700K 的 4E 也接远组），近组/交互 AI 走 scene_pool（仅 P-core）；
    ///   无 E-core（全 P-core 平台）回退 primary_set。
    pub fn ai_set(&self) -> &[usize] {
        // 手写调度（RV3D_CPU_PRIME=1）：延迟不敏感的重任务（AI / 地图生成）交给能效簇，
        // 别去抢超大核和大核的带宽。
        if crate::syscfg::flag("RV3D_CPU_PRIME") && !self.secondary_set.is_empty()
        {
            return &self.secondary_set;
        }
        if self.vendor == CpuVendor::Intel && !self.secondary_set.is_empty() {
            // E-core 无超线程，集合即物理核，直接使用
            &self.secondary_set
        } else if self.vendor == CpuVendor::Amd && !self.secondary_set.is_empty() {
            if self.secondary_physical.is_empty() {
                &self.secondary_set
            } else {
                &self.secondary_physical
            }
        } else {
            &self.primary_set
        }
    }

    /// 启动时检测（CPUID + sysfs），一次调用、毫秒级
    pub fn detect() -> CpuTopology {
        let vendor = cpu_vendor();
        let threads = cpu_thread_count();
        // 平台精确拓扑：Windows 用 GetLogicalProcessorInformationEx（物理核/CCX/能效等级），
        // 其它平台 None → 回退旧逻辑（sysfs + CPUID + 半半）。
        #[cfg(target_os = "windows")]
        let plat = win_topology::detect();
        #[cfg(not(target_os = "windows"))]
        let plat: Option<PlatformTopo> = None;

        let (primary_set, secondary_set, le_set, ccx_groups, efficiency, e_cores) =
            if let Some(pt) = &plat {
                // 🔴 **极性与本仓原来的写法相反**（2026-10-15，外部复核指出，已对着
                // **微软官方文档**核实）：
                //
                // > A core with a **higher value** for the efficiency class has
                // > **intrinsically greater performance** and less efficiency than a core
                // > with a lower value for the efficiency class.
                // > —— <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-processor_relationship>
                //
                // ⇒ **值越大性能越高**：`0` = 能效核（E），`1` = 性能核（P）。
                // 本仓原来写的是「0=P 主簇，1=E」——**整个反了** ⇒ 在 Intel 混合架构上
                // 把渲染绑到 **E 核**、AI 绑到 **P 核**，正好反着。
                //
                // ⚠️ 「全为 0 ⇒ 不是混合架构」这个判据**本身是对的**，别一起改掉：
                // 同文档写着 "EfficiencyClass is only nonzero on systems with a
                // heterogeneous set of cores" ⇒ 同构系统上全是 0。
                // 所以这里用 `e != 0 && e != EFF_UNKNOWN` 来判断"确实存在异构标记"，
                // 顺便把空缺位的哨兵排除掉。
                if pt
                    .efficiency
                    .iter()
                    .any(|&e| e != 0 && e != EFF_UNKNOWN)
                {
                    // 混合架构（Intel P/E/LE；AMD Zen4C/5C 被系统标记时同样生效）：
                    // 按能效等级分组 —— **值越大性能越高**：
                    //   0 = E（AI / 后台）· 1 = P（渲染 / 逻辑）· 2 = 更高一档（按"低延迟"用）
                    // ⚠️ `2` 的语义在不同世代上并不统一（有的机型把"低功耗能效核"也标成 2），
                    // 这里沿用既有的 `le`（音频/低延迟）用途，不额外加上含义。
                    // 分组规则见 `group_by_efficiency` 的文档（含极性的官方依据）
                    let (p, e, le) = group_by_efficiency(&pt.efficiency);
                    // E 核物理数：每物理核（cores 条目）只要有一成员为 E 即计 1
                    let mut ec = 0usize;
                    for core in &pt.cores {
                        // E 核 = EfficiencyClass **0**（值越小越省电，见上面的极性说明）
                        if core.iter().any(|&c| c < pt.efficiency.len() && pt.efficiency[c] == 0) {
                            ec += 1;
                        }
                    }
                    (p, e, le, pt.ccx_groups.clone(), pt.efficiency.clone(), ec)
                } else if pt.ccx_groups.len() >= 2 {
                    // AMD 双簇（CCX/L3 分组）：主簇 = 组 0（逻辑/渲染同簇，共享 L3），
                    // 次簇 = 组 1（AI/地图生成）。Zen1/Zen2 为 4 核 CCX 时精确成立。
                    (
                        pt.ccx_groups[0].clone(),
                        pt.ccx_groups[1].clone(),
                        Vec::new(),
                        pt.ccx_groups.clone(),
                        pt.efficiency.clone(),
                        0,
                    )
                } else {
                    // 无小核且无 L3 分组：回退半半
                    let half = threads / 2;
                    (
                        (0..half).collect(),
                        (half..threads).collect(),
                        Vec::new(),
                        pt.ccx_groups.clone(),
                        pt.efficiency.clone(),
                        0,
                    )
                }
            } else {
                // 旧逻辑（Linux sysfs / 其它平台）——语义不变
                // 在线核编号列表（非连续在线核时不能用 0..threads）
                let online = online_or_linear(threads);
                let (primary_set, secondary_set, e_cores) = match vendor {
                    CpuVendor::Amd => {
                        let half = online.len() / 2;
                        (online[..half].to_vec(), online[half..].to_vec(), 0)
                    }
                    CpuVendor::Intel => {
                        #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
                        {
                            let hybrid = probe_per_cpu(0x1A);
                            let mut seen = std::collections::HashSet::new();
                            for (i, &eax) in hybrid.iter().enumerate() {
                                if ((eax >> 24) & 0xff) == 0x20 {
                                    seen.insert(i);
                                }
                            }
                            // `probe_per_cpu` 的结果按**在线核编号顺序**排列 ⇒ 用 online[i] 取编号
                            let e_cpus: std::collections::HashSet<usize> =
                                seen.into_iter().filter_map(|i| online.get(i).copied()).collect();
                            let p: Vec<usize> = online.iter().copied().filter(|c| !e_cpus.contains(c)).collect();
                            let e: Vec<usize> = online.iter().copied().filter(|c| e_cpus.contains(c)).collect();
                            let e_count = e.len();
                            (p, e, e_count)
                        }
                        #[cfg(not(all(target_arch = "x86_64", target_os = "linux")))]
                        {
                            ((0..threads).collect(), Vec::new(), 0)
                        }
                    }
                    CpuVendor::Other => {
                        // Android / aarch64 等：先按 sysfs 容量聚类，读不到才退回全核主簇。
                        #[cfg(any(target_os = "linux", target_os = "android"))]
                        if let Some((big, little, e)) = sysfs_capacity_clusters(threads) {
                            (big, little, e)
                        } else {
                            (online.clone(), Vec::new(), 0)
                        }
                        #[cfg(not(any(target_os = "linux", target_os = "android")))]
                        {
                            (online.clone(), Vec::new(), 0)
                        }
                    }
                };
                (primary_set, secondary_set, Vec::new(), Vec::new(), Vec::new(), e_cores)
            };
        // 物理核/超线程识别：Windows 从核心关系直接获得（SMT 配对 = 每核逻辑集合）；
        // Linux sysfs；不可读时回退不区分
        let (primary_physical, secondary_physical, smt_set) = if let Some(pt) = &plat {
            let mut physical_all = Vec::new();
            let mut smt_all = Vec::new();
            for core in &pt.cores {
                let min = *core.iter().min().unwrap_or(&0);
                physical_all.push(min);
                for &c in core {
                    if c != min {
                        smt_all.push(c);
                    }
                }
            }
            let pp: Vec<usize> = primary_set
                .iter()
                .filter(|c| physical_all.contains(c))
                .copied()
                .collect();
            let sp: Vec<usize> = secondary_set
                .iter()
                .filter(|c| physical_all.contains(c))
                .copied()
                .collect();
            let pp = if pp.is_empty() { primary_set.clone() } else { pp };
            let sp = if sp.is_empty() { secondary_set.clone() } else { sp };
            (pp, sp, smt_all)
        } else {
            match read_smt_siblings() {
                Some(groups) => {
                    let (physical_all, smt_all) = split_smt_pairs(&groups);
                    let mut pp: Vec<usize> = primary_set
                        .iter()
                        .filter(|c| physical_all.contains(c))
                        .copied()
                        .collect();
                    let mut sp: Vec<usize> = secondary_set
                        .iter()
                        .filter(|c| physical_all.contains(c))
                        .copied()
                        .collect();
                    // 🔴 **AMD 双簇：按「物理核」对半切，不是按逻辑核号**（2026-10-19 外部复核第 2 条，已确认）。
                    //
                    // 原生 Linux 的标准 ACPI 拓扑是「先编全部物理主线程 0..half，再编全部 SMT 兄弟
                    // half..threads」（siblings 为 `0,16`、`1,17`…）。旧实现在这之上用
                    // `secondary_set = half..threads` 去和 physical_all 求交 ⇒ **交集为空**
                    // ⇒ 回退成 `secondary_set.clone()` ⇒ **ai_pool 被 100% 绑到超线程核**，
                    // 与模块头「延迟敏感任务避开超线程、杜绝跨 CCD」的目标完全相反。
                    // WSL2（成对相邻 `0,1`）下旧写法碰巧成立，所以一直没被发现。
                    let sp_empty = sp.is_empty();
                    if vendor == CpuVendor::Amd && sp_empty {
                        if let Some((a, b)) = amd_split_physical(&physical_all) {
                            log::info!(
                                "cpu: AMD 双簇按物理核对半切：主簇={} 个 次簇={} 个（逻辑核号对半在原生 Linux 上不可用）",
                                a.len(),
                                b.len()
                            );
                            pp = a;
                            sp = b;
                        }
                    }
                    let pp = if pp.is_empty() { primary_set.clone() } else { pp };
                    let sp = if sp.is_empty() { secondary_set.clone() } else { sp };
                    (pp, sp, smt_all)
                }
                None => (primary_set.clone(), secondary_set.clone(), Vec::new()),
            }
        };
        // 音频集合（简单/低延迟任务）：LE 核 > E 核 > 第三 CCX > 次簇 > 主簇
        let audio_set = if !le_set.is_empty() {
            le_set.clone()
        } else if !secondary_set.is_empty() && vendor == CpuVendor::Intel {
            secondary_set.clone()
        } else if ccx_groups.len() >= 3 {
            ccx_groups[2].clone()
        } else if !secondary_set.is_empty() {
            secondary_set.clone()
        } else {
            primary_set.clone()
        };
        // ---- 手写调度（1+3+4）：超大核跑主线程 / 三核跑重载 / 能效簇接不敏感重活 ----
        // 由 `RV3D_CPU_PRIME=1` 打开；默认关闭 ⇒ 与之前行为逐位一致（A/B 才可比）。
        let prime_mode = crate::syscfg::flag("RV3D_CPU_PRIME");
        let prime_set = {
            #[cfg(any(target_os = "linux", target_os = "android"))]
            {
                sysfs_prime_split(&primary_set)
            }
            #[cfg(not(any(target_os = "linux", target_os = "android")))]
            {
                Vec::new()
            }
        };
        if !prime_set.is_empty() {
            log::info!(
                "cpu: 检测到超大核 vCPU {:?}（1+3+4 里的 1；RV3D_CPU_PRIME={}）",
                prime_set,
                if prime_mode { "1（启用）" } else { "0（未启用，仅记录）" }
            );
        }
        let mut scene_set = if primary_physical.is_empty() {
            primary_set.clone()
        } else {
            primary_physical.clone()
        };
        if prime_mode && !prime_set.is_empty() {
            scene_set.retain(|c| !prime_set.contains(c));
            if scene_set.is_empty() {
                scene_set = primary_set.clone();
            }
        }
        if let Some(v) = crate::syscfg::cfg("RV3D_SCENE_CPUS") {
            match parse_cpu_list(&v) {
                Some(cpus) => scene_set = cpus,
                None => log::warn!("cpu: RV3D_SCENE_CPUS 格式无效（期望如 4-6），忽略"),
            }
        }
        CpuTopology {
            vendor,
            threads,
            primary_set,
            secondary_set,
            primary_physical,
            secondary_physical,
            prime_set,
            scene_set,
            smt_set,
            e_cores,
            avx2: {
                #[cfg(target_arch = "x86_64")]
                {
                    std::is_x86_feature_detected!("avx2")
                }
                #[cfg(not(target_arch = "x86_64"))]
                {
                    false
                }
            },
            avx512: avx512_enabled(),
            ccx_groups,
            efficiency,
            le_set,
            audio_set,
        }
    }


    /// 把当前线程（主线程）绑定到目标 vCPU 集合。
    /// `RV3D_CPU_PIN=off` 跳过；`RV3D_CPU_PIN=<掩码>` 精确覆盖；默认绑首簇。
    /// 返回实际生效的 vCPU 集合（未绑定时返回全集合）。
    pub fn pin_main_thread(&self) -> Vec<usize> {
        let target = match crate::syscfg::cfg("RV3D_CPU_PIN") {
            Some(v) if v == "off" => return (0..self.threads).collect(),
            Some(v) => match parse_cpu_list(&v) {
                Some(cpus) => cpus,
                None => {
                    log::warn!("cpu: RV3D_CPU_PIN 格式无效（期望如 0-7,16-23），使用默认首簇");
                    self.primary_set.clone()
                }
            },
            None => {
                // 手写调度（RV3D_CPU_PRIME=1）：游戏主线程独占超大核。
                if crate::syscfg::flag("RV3D_CPU_PRIME") && !self.prime_set.is_empty()
                {
                    self.prime_set.clone()
                } else if self.primary_physical.is_empty() {
                    self.primary_set.clone()
                } else {
                    self.primary_physical.clone()
                }
            }
        };
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            let mut mask = [0u64; 16];
            for &c in &target {
                // 🔴 上界用**掩码容量**（16×u64 = 1024 位），而不是在线核**数量**
                // （2026-10-19 外部复核第 2 条现象 B）：非连续在线核（"0,2,4"）时
                // `threads` 是数量 3，会把编号 4 这类合法核静默丢弃。
                if c < 1024 {
                    mask[c / 64] |= 1u64 << (c % 64);
                }
            }
            let ok = unsafe {
                sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), mask.as_ptr()) == 0
            };
            if ok {
                log::info!(
                    "cpu: 主线程已绑定物理核心 vCPU {:?}（{} 物理核 {} 逻辑线程，{}；SMT {}）",
                    target,
                    self.threads / 2,
                    self.threads,
                    match self.vendor {
                        CpuVendor::Amd => "AMD 双簇：主=CCD0，次=CCD1",
                        CpuVendor::Intel => "Intel 混合：主=P-core，次=E-core",
                        CpuVendor::Other => "未知厂商",
                    },
                    self.smt_set.len()
                );
            } else {
                log::warn!("cpu: sched_setaffinity 失败（环境不支持），保持默认调度");
            }
        }
        #[cfg(all(not(target_os = "linux"), not(target_os = "android"), not(target_os = "windows")))]
        {
            // 非 Linux/Windows（如未来 macOS/iOS Apple Silicon 构建）：无 sched_setaffinity，
            // 不手工绑核，线程调度交给系统 QoS/调度器
            log::info!("cpu: 非 Linux 平台，跳过线程手工绑定（交给系统调度）");
        }
        #[cfg(target_os = "windows")]
        {
            // Windows 线程亲和：GetCurrentThread/SetThreadAffinityMask 直接 FFI。
            // 仅 x64 单处理器组（<64 逻辑线程）适用；>64 线程时 mask 截断并告警。
            let mut mask: usize = 0;
            let mut truncated = false;
            for &c in &target {
                if c > 63 {
                    truncated = true;
                    continue; // 跳过编号 >63 的 vCPU（超出单 DWORD_PTR 掩码）
                }
                mask |= 1usize << c;
            }
            if truncated {
                log::warn!("cpu: Windows 线程亲和掩码截断（检测到 vCPU 编号 >63，仅单处理器组可用）");
            }
            let h = unsafe { GetCurrentThread() };
            let prev = unsafe { SetThreadAffinityMask(h, mask) };
            if prev == 0 {
                log::warn!("cpu: SetThreadAffinityMask 失败，保持默认调度");
            } else {
                log::info!(
                    "cpu: 主线程已绑定 vCPU {:?}（{} 逻辑线程，{}；SMT {}）",
                    target,
                    self.threads,
                    match self.vendor {
                        CpuVendor::Amd => "AMD 双簇：主=CCD0，次=CCD1",
                        CpuVendor::Intel => "Intel 混合：主=P-core，次=E-core",
                        CpuVendor::Other => "未知厂商",
                    },
                    self.smt_set.len()
                );
            }
        }
        target
    }

    /// 把「当前线程」绑定到目标 vCPU 集合（供池内工作线程/作用域线程启动时自绑）。
    /// 非 Linux 平台（如 macOS/iOS）无 `sched_setaffinity`，恒返回 false，调度交给系统。
    pub fn pin_current_thread(set: &[usize]) -> bool {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            // 🔴 上界用**掩码容量**（16×u64 = 1024 位），不是在线核的**数量** `topology().threads`：
            // 非连续在线核（如 "0,2,4"）时数量 3 会把编号 4/70 这类合法 vCPU 静默丢掉，
            // 池内工作线程就绑不到目标核上（`pin_main_thread` 在 2026-10-19 已改成 1024，
            // 这里当时漏改 —— 两处必须同一口径）。
            let mut mask = [0u64; 16];
            for &c in set {
                if c < 1024 {
                    mask[c / 64] |= 1u64 << (c % 64);
                }
            }
            unsafe {
                sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), mask.as_ptr()) == 0
            }
        }
        #[cfg(all(not(target_os = "linux"), not(target_os = "android"), not(target_os = "windows")))]
        {
            let _ = set;
            false
        }
        #[cfg(target_os = "windows")]
        {
            // Windows 线程亲和：GetCurrentThread/SetThreadAffinityMask 直接 FFI。
            let mut mask: usize = 0;
            for &c in set {
                if c <= 63 {
                    mask |= 1usize << c;
                } else {
                    log::warn!("cpu: pin_current_thread 跳过 vCPU 编号 >63（{}）", c);
                }
            }
            let h = unsafe { GetCurrentThread() };
            unsafe { SetThreadAffinityMask(h, mask) != 0 }
        }
    }

    /// 启动日志摘要（厂商/簇/E-core/指令集）
    pub fn log_summary(&self) {
        log::info!(
            "cpu: vendor={:?} threads={} primary={:?} secondary={:?} e_cores={} avx2={} avx512={} scene_set={:?} ai_set={:?} physical_primary={:?} physical_secondary={:?} smt={:?} ccx_groups={:?} efficiency={:?} le_set={:?} audio_set={:?}",
            self.vendor,
            self.threads,
            self.primary_set,
            self.secondary_set,
            self.e_cores,
            self.avx2,
            self.avx512,
            self.scene_compute_set(),
            self.ai_set(),
            self.primary_physical,
            self.secondary_physical,
            self.smt_set,
            self.ccx_groups,
            self.efficiency,
            self.le_set,
            self.audio_set
        );
    }
}

/// 原始指针的 Send/Sync 包装（供线程池任务捕获）。
/// SAFETY 契约：调用方保证池任务 join 前指针指向的缓冲区有效，且各段写入区间互不相交。
pub struct SendPtr<T: ?Sized>(pub *mut T);
unsafe impl<T: ?Sized> Send for SendPtr<T> {}
unsafe impl<T: ?Sized> Sync for SendPtr<T> {}
impl<T: ?Sized> SendPtr<T> {
    /// 取回裸指针。经方法调用整体捕获 `SendPtr`（Rust 2021 闭包会按 `ptr.0` 字段
    /// 粒度捕获裸指针本身导致 Send/Sync 检查失败，方法调用强制捕获整个包装）。
    pub fn get(self) -> *mut T {
        self.0
    }
}
/// **等 `done` 归零的守卫** —— `par_for_each_mut` 的异常安全命门。
///
/// 🔴 为什么必须是 RAII、而不能在函数末尾写一句 `while done != 0 {}`：
/// `par_for_each_mut` 会把**指向调用方栈上**的 `done` 与闭包 `f` 的裸指针发给 worker
/// （见那里的 SAFETY 注释，生命周期论证靠"join 之后才返回"）。
/// 若调用线程在 `f(0, 0, head)` 里 panic，栈展开会**跳过末尾那句等待**、直接销毁 `done` 与 `f`
/// —— 而 worker 此时可能仍在解引用它们 ⇒ **栈 Use-After-Free（UB）**。
/// 放进 `Drop` 之后，**正常返回与 panic 展开都会先等 worker 收工**，论证重新成立。
///
/// 判据：`par_for_each_mut_waits_for_workers_even_if_the_head_segment_panics`。
struct WaitOnDrop<'a>(&'a AtomicUsize);
impl Drop for WaitOnDrop<'_> {
    fn drop(&mut self) {
        while self.0.load(Ordering::Acquire) != 0 {
            std::thread::yield_now();
        }
    }
}

/// **worker 侧的递减守卫** —— 闭包 panic 时也必须递减计数。
///
/// 🔴 原来递减语句写在 `fref(w, start, seg)` **之后**：worker 里的闭包一旦 panic，
/// 这句就被跳过 ⇒ `done` 永远到不了 0 ⇒ **调用线程在那个无上界的 `while` 里死转**
/// （不报错、不超时、进程像卡死）。放进 `Drop` 之后，展开路径也会递减。
struct SubOnDrop(SendPtr<AtomicUsize>);
impl Drop for SubOnDrop {
    fn drop(&mut self) {
        unsafe { (*self.0.get()).fetch_sub(1, Ordering::AcqRel) };
    }
}

// 手工实现 Copy/Clone：派生会引入 `T: Copy` 隐式约束（AtomicUsize 等不可 Copy 会炸）
impl<T: ?Sized> Clone for SendPtr<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for SendPtr<T> {}

/// 亲和线程池：创建时把每个工作线程绑定到目标 vCPU 集合
/// （AMD = CCD1 / Intel = P-core 或 E-core，见 `ai_set`/`scene_compute_set`），
/// 避免 OS 把后台工作随意调度到主簇/能效核，也避免每帧临时 spawn 线程的开销。
pub struct ThreadPool {
    senders: Vec<std::sync::mpsc::Sender<PoolMsg>>,
    worker_count: usize,
}

enum PoolMsg {
    Run(Box<dyn FnOnce() + Send + 'static>),
    Stop,
}

impl ThreadPool {
    /// 创建线程池：`threads` 个工作线程全部绑定到 `set`（轮转分配 vCPU）。
    /// spawn 失败（资源耗尽）时静默降级：对应 sender 无接收端，`par_for_each_mut`
    /// 会检测 send 失败并自行补计完成数，不会死等。
    pub fn new(set: &[usize], threads: usize, name: &str) -> ThreadPool {
        let threads = threads.max(1);
        let mut senders = Vec::with_capacity(threads);
        let set_v = set.to_vec();
        // 超线程辅助（2026-08-12）：池线程数 ≤ 物理核集合大小时全部绑物理核；
        // 超出部分（如 RV3D_*_WORKERS 调大）绑定 物理核∪超线程 全集，
        // 由 OS 调度器平衡——物理核满载时超线程承接溢出任务。
        let topo = topology();
        let mut overflow_v: Vec<usize> = set.to_vec();
        for &s in &topo.smt_set {
            if !overflow_v.contains(&s) {
                overflow_v.push(s);
            }
        }
        for i in 0..threads {
            let (tx, rx) = std::sync::mpsc::channel::<PoolMsg>();
            senders.push(tx);
            let cpus = if i < set_v.len() { set_v.clone() } else { overflow_v.clone() };
            let tname = format!("{}-{}", name, i);
            std::thread::Builder::new()
                .name(tname)
                .spawn(move || {
                    if !cpus.is_empty() {
                        CpuTopology::pin_current_thread(&cpus);
                    }
                    while let Ok(msg) = rx.recv() {
                        match msg {
                            PoolMsg::Run(job) => job(),
                            PoolMsg::Stop => break,
                        }
                    }
                })
                .ok();
        }
        ThreadPool {
            senders,
            worker_count: threads,
        }
    }

    /// 池内工作线程数（不含调用线程；`par_for_each_mut` 总并发 = worker_count + 1）
    pub fn workers(&self) -> usize {
        self.worker_count
    }

    /// 池析构：通知各工作线程退出（全局静态池由 OnceLock 持有，进程结束才回收；
    /// 非静态场景下用于正常关停）
    fn shutdown(&self) {
        for tx in &self.senders {
            let _ = tx.send(PoolMsg::Stop);
        }
    }

    /// 同步并行遍历 `data`：调用线程处理首段，池内线程处理其余段，返回时全部段已执行完
    /// （join 语义）。`f(seg_idx, global_start, seg_slice)` 只允许访问 `seg_slice` 指向的
    /// 不相交段；`global_start` 为段在 `data` 中的全局起始下标（AI 步进等按全局 id 寻址用）。
    ///
    /// 段数与每次调用的 `worker_count+1` 相同；段过小（如 NPC<64）时并行收益有限，
    /// 调用方应按阈值自行选择串行路径（见 game.rs `PARALLEL_AI_MIN`）。
    pub fn par_for_each_mut<T, F>(&self, data: &mut [T], f: F)
    where
        T: Send,
        F: Fn(usize, usize, &mut [T]) + Sync,
    {
        self.par_for_each_mut_capped(data, usize::MAX, f)
    }

    /// 同 [`Self::par_for_each_mut`]，但**段数由调用方给上限**。
    ///
    /// 🔴 存在理由（2026-10-15，外部复核指出，已对着代码确认）：
    /// `par_for_each_mut` 固定按 `worker_count + 1` 切段，而调用方（`cull_and_upload`）
    /// 与段相关的数组有**上界**：`seg_near_counts` 按 `cull_segment_count(workers)`
    /// （= `(workers+1).min(CULL_MAX_SEGMENTS)`）分配，两张栈上前缀和表也是
    /// `[u32; CULL_MAX_SEGMENTS]`。
    ///
    /// **2026-09-22 那次"修"只夹了调用方分配的那份长度，没夹实际切出来的段数** ⇒
    /// 64 worker 以上的机器（64C/128T 起）闭包会收到 `seg = 64`，而数组长 64
    /// ⇒ `seg_near[64]` **越界 panic** —— **同一个 bug 只是从 `near_prefix[64]`
    /// 换到了 `seg_near[64]`**。（这正是本仓"两份实现静默分叉"的又一形态：
    /// 段数在两处各算各的，一处夹了一处没夹。）
    ///
    /// ⇒ 段数由**调用方**决定，池只负责按这个上限切。
    /// `max_segments` 为 0 时按 1 段处理（调用线程独做，不会除以 0）。
    pub fn par_for_each_mut_capped<T, F>(&self, data: &mut [T], max_segments: usize, f: F)
    where
        T: Send,
        F: Fn(usize, usize, &mut [T]) + Sync,
    {
        let n = data.len();
        if n == 0 {
            return;
        }
        // 段数上限由调用方给：它的段索引数组可能只准备了这个长度
        let nw = (self.worker_count + 1).min(max_segments.max(1));
        // 均匀段边界：bounds[0]=0 .. bounds[nw]=n（首段归调用线程）
        let mut bounds = Vec::with_capacity(nw + 1);
        for i in 0..=nw {
            bounds.push((n * i) / nw);
        }
        let (head, tail) = data.split_at_mut(bounds[1]);
        if tail.is_empty() {
            // 只有一个段：没有可并行的部分，直接做掉
            f(0, 0, head);
            return;
        }
        // 池作业闭包要求 'static：调用方数据/闭包/计数器都以裸指针传入（无生命周期），
        // 安全性由「join 后才返回」保证——与 thread::scope 同款生命周期论证。
        let ptr = SendPtr(tail.as_mut_ptr() as *mut u8);
        let off0 = bounds[1];
        let done = AtomicUsize::new(nw - 1);
        let done_ptr = SendPtr(&done as *const AtomicUsize as *mut AtomicUsize);
        // 🔴 **守卫必须在派发之前建立**：它保证"无论正常返回还是 panic 展开，
        // 都先等 worker 收工再销毁 `done`/`f`"。详见 `WaitOnDrop` 的文档。
        let _wait = WaitOnDrop(&done);
        // F/T 一律抹成 *mut u8 捕获（u8 恒 'static），作业体内再 cast 回具体类型，
        // 从而不要求调用方闭包/元素类型带 'static 约束（调用方闭包可借局部上下文）。
        let fptr: SendPtr<u8> = SendPtr(&f as *const F as *const u8 as *mut u8);
        for w in 1..nw {
            let (start, end) = (bounds[w], bounds[w + 1]);
            // 🔴 完成计数守卫必须**跟着作业走**（在派发处创建、被闭包捕获），不能建在闭包体内：
            //    worker 刚 panic 时 `send` 仍可能返回 Ok（消息进了通道，rx 要等线程展开完才 drop），
            //    该闭包永远不会被执行 —— 建在体内的计数器永不递减 ⇒ 调用线程在 `WaitOnDrop` 死转
            //    （2026-12-15 复核 U-02：`dead_worker_segments_...` 的 150ms sleep 正好掩盖了这段窗口）。
            //    守卫随闭包走：执行完 / 闭包 panic / 从未执行就被丢弃（SendError 或通道销毁）都恰好减一。
            let sub = SubOnDrop(done_ptr);
            let send_result = self.senders[w - 1].send(PoolMsg::Run(Box::new(move || {
                // SAFETY:（UB 论证不变）
                // - ptr 指向 tail 的可变缓冲区，[start-off0, end-off0) 各段互不相交；
                // - fptr 指向调用方闭包 f，done 计数器归零（AcqRel 同步）后调用方才返回，
                //   因此任务执行期间 f 必然存活（同 thread::scope 生命周期论证）；
                // - done_ptr 指向调用方栈上的计数器，join 后才被重新读取。
                let _sub = sub;
                let seg = unsafe {
                    std::slice::from_raw_parts_mut(
                        ptr.get().add((start - off0) * std::mem::size_of::<T>()) as *mut T,
                        end - start,
                    )
                };
                let fref: &F = unsafe { &*(fptr.get() as *const F) };
                fref(w, start, seg);
                // 递减交给 `_sub` 的 Drop（这里不再手写 —— 手写那句正是 panic 时被跳过的）
            })));
            if send_result.is_err() {
                // 🔴 **工作线程未存活时必须由调用线程补做这一段**（2026-10-19 外部复核 P0，已确认）：
                // 旧实现只 `fetch_sub` 补计数、**没有执行 `f(w, start, seg)`** ⇒ 该段数据被
                // **静默跳过**（无日志、无报错）：一旦某个 worker spawn 失败或 panic 退出，
                // 之后每一帧都会丢掉 `1/nw` 的剔除/并行 AI 工作。
                // 兄弟函数 `run_sync` 一直有这层回退（同一个坑的另一半），这里补齐。
                // `drop(send_result)` 丢弃没送出的闭包 ⇒ 捕获的 `sub` 在此减计数（先补计数再执行，
                // 万一段内 panic，`_wait` 仍能等到其他 worker 收工）。
                drop(send_result);
                unsafe {
                    let seg = std::slice::from_raw_parts_mut(
                        ptr.get().add((start - off0) * std::mem::size_of::<T>()) as *mut T,
                        end - start,
                    );
                    f(w, start, seg);
                }
            }
        }
        // 🔴 **先把池作业全部发出去，再让调用线程做首段**（2026-10-11 修）。
        //
        // 原实现是「调用线程先同步做完首段，然后才发池作业」⇒ 发出去的这段时间里
        // **池内每个 worker 都在空转**。nw 段等长时总耗时 = `T/nw + T/nw`，
        // 而最优是 `T/nw` —— **整整慢一倍**，且不报任何错、不改变任何结果，
        // 只是"并行看起来在跑、实际只拿到一半收益"。
        //
        // 本仓的剔除每帧调这里**两次**（阶段 A 剔除+计数、阶段 B 压缩上传），
        // 实机 `cull_us=1091µs` 里两次都吃这个损失。判据见
        // `par_for_each_mut_dispatches_before_working`。
        f(0, 0, head);
        // 等待交给 `_wait` 的 Drop（它在本函数作用域结束时跑，**panic 展开时也跑**）。
        // 原写法是在这里手写 `while done.load(Acquire) != 0 { yield_now() }` ——
        // 一旦上面那句 panic，这个等待会被整段跳过，直接销毁 `done`/`f`。
    }

    /// 在池的亲和核上同步执行单个任务并取回结果（线程优化第 3 步：低频重计算换核，
    /// 如地图/地形生成，避免占用主线程所在簇）。`f` 被 move 进工作线程执行，返回前
    /// 已 join（join 语义）。`f` 需 'static（捕获值语义，如地图种子）；spawn 失败降级
    /// 时回退调用线程执行，不 panic。
    pub fn run_sync<R: Send + 'static>(&self, f: impl FnOnce() -> R + Send + 'static) -> R {
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some(f)));
        let (tx, rx) = std::sync::mpsc::channel::<R>();
        let job = PoolMsg::Run(Box::new({
            let slot = std::sync::Arc::clone(&slot);
            move || {
                let f = slot.lock().unwrap().take().expect("run_sync 任务只能执行一次");
                let _ = tx.send(f());
            }
        }));
        if self.senders[0].send(job).is_err() {
            // 工作线程未存活（spawn 失败降级）：调用线程直接执行
            let f = slot.lock().unwrap().take().expect("run_sync 任务只能执行一次");
            return f();
        }
        rx.recv().expect("run_sync 执行失败")
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 读工作线程数配置（非法/缺省回退 `default`，下限 1）。
///
/// 🔴 **2026-10-15 改：走 `crate::syscfg::cfg`，不再直接用 `std::env::var`**
/// （外部复核指出，已确认）。本文件其余 **8 处**开关（`RV3D_DISABLE_AVX512` /
/// `RV3D_FORCE_SIMD` / `RV3D_CPU_PRIME` / `RV3D_SCENE_CPUS` / `RV3D_CPU_PIN` /
/// `RV3D_AI_CPUS` …）全都走 `syscfg`，**只有这一处漏了** ⇒
/// 在 Android 上用 `setprop debug.sf.scene_workers 4` 调线程数**不生效**
/// （Android 应用进程拿不到自定义环境变量，`setprop` 是不重编就能调参的唯一通道，
/// 见 `syscfg` 的文件头说明）。
///
/// 桌面行为**不变**：`syscfg::cfg` 同样是"环境变量优先"，只是额外多一层 Android 回退。
/// 唯一差别是空串/纯空白按"未设置"处理 —— 对 `parse::<usize>()` 而言结果一样（都回退 `default`）。
fn env_workers(key: &str, default: usize) -> usize {
    match crate::syscfg::cfg(key) {
        Some(v) => v.parse::<usize>().unwrap_or(default).max(1),
        None => default,
    }
}

/// 全局场景计算池（渲染侧 CPU 工作：视锥剔除/实例上传/地形 morph）：
/// AMD = 首簇 CCD0（与主线程同簇）；Intel = 仅 P-core。
/// 线程数：`RV3D_SCENE_WORKERS` 覆盖，默认 min(8, 集合大小)。
static SCENE_POOL: OnceLock<ThreadPool> = OnceLock::new();

pub fn scene_pool() -> &'static ThreadPool {
    SCENE_POOL.get_or_init(|| {
        let topo = topology();
        let set = topo.scene_compute_set();
        let default = set.len().min(8).max(1);
        let n = env_workers("RV3D_SCENE_WORKERS", default);
        log::info!("cpu: scene_pool 创建（{} 工作线程，绑定 vCPU {:?}）", n, set);
        ThreadPool::new(set, n, "scene")
    })
}

/// 全局 AI 池（NPC 状态机/A* 等后台判定，远组/延迟不敏感负载）：
/// AMD = 次簇 CCD1；Intel = 有 E-core 即 E-core 组（远 AI 分层负载，见 `ai_set`）。
/// 线程数：`RV3D_AI_WORKERS` 覆盖；绑定集合：`RV3D_AI_CPUS` 覆盖。
///
/// 🔴 2026-09-13：默认 worker 数 **8 → 4**，依据是实测（`scripts/test_ai_affinity.ps1`，
/// 重 AI 负载 `RV3D_STRESS_AI=128`，每档 16 个样本取中位）：
///
/// | 绑定 | worker | 中位 fps |
/// |---|---|---|
/// | 默认（CCD1 全 8 物理核） | 8 | 121.5 |
/// | `16,17`（1C2T） | 2 | **131.8** |
/// | `16..23`（4C8T） | 8 | 133.9 |
///
/// **1C2T → 4C8T 只差 1.6% ⇒ AI 在 2 个线程上就已饱和。**
/// 而**默认的 8 物理核反而最慢** —— 因为 `audio_set` 也绑在 CCD1（见 `detect` 的日志），
/// AI 铺满整簇会和音频抢同一个 CCD。**⇒ AI 不需要 8 个核，给它 4 个 worker 反而更快。**
/// 想回到旧行为：`RV3D_AI_WORKERS=8`。
static AI_POOL: OnceLock<ThreadPool> = OnceLock::new();

pub fn ai_pool() -> &'static ThreadPool {
    AI_POOL.get_or_init(|| {
        let topo = topology();
        // 🔴 2026-09-13：`RV3D_AI_CPUS` 允许**显式指定 AI 池绑定的 vCPU 列表**
        // （`RV3D_AI_WORKERS` 只能改线程数，改不了"绑哪几个核"）。
        //
        // 存在的理由：用户要验证"能不能把 AI 大胆扔到能效核上"。
        // 做法是**模拟 Intel 的 E-core 数量** —— 把 AI 池依次绑到 1C2T / 2C4T /
        // 3C6T / 4C8T，看帧率是否随之变化：
        //   * 从 1C2T 起帧率就**不再提高** ⇒ AI 根本不需要那么多核，
        //     当前"整个 CCD1 给 AI"属于过量配置，可以收窄；
        //   * 帧率随核数**显著上升** ⇒ AI 确实吃满，分配是对的。
        // 例：`RV3D_AI_CPUS=0,1`（1 物理核 2 线程）。
        let set: Vec<usize> = match crate::syscfg::cfg("RV3D_AI_CPUS") {
            Some(v) if !v.trim().is_empty() => match parse_cpu_list(v.trim()) {
                Some(list) if !list.is_empty() => {
                    log::info!("cpu: ai_pool 被 RV3D_AI_CPUS 覆盖为 {:?}", list);
                    list
                }
                _ => {
                    log::warn!("cpu: RV3D_AI_CPUS=\"{v}\" 解析失败，回退默认集合");
                    topo.ai_set().to_vec()
                }
            },
            _ => topo.ai_set().to_vec(),
        };
        let set = set.as_slice();
        // 实测：AI 在 2 个线程上就饱和（见 AI_POOL 的注释）。默认 4 留一倍余量。
        let default = set.len().min(4).max(1);
        let n = env_workers("RV3D_AI_WORKERS", default);
        log::info!("cpu: ai_pool 创建（{} 工作线程，绑定 vCPU {:?}）", n, set);
        ThreadPool::new(set, n, "ai")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

/// 🔴 **`EfficiencyClass` 的极性：值越大性能越高**（微软官方文档）。
    ///
    /// 存在理由（2026-10-15，外部复核指出，已对着官方文档原文核实）：
    /// > A core with a **higher value** for the efficiency class has **intrinsically greater
    /// > performance** … —— <https://learn.microsoft.com/en-us/windows/win32/api/winnt/ns-winnt-processor_relationship>
    ///
    /// 本仓原来写的是「0=P 主簇，1=E」——**整个反了**：在 Intel 混合架构上会把渲染
    /// 绑到 **E 核**、AI 绑到 **P 核**。
    ///
    /// ⚠️ 这条判据能在 Linux 上跑，是因为分组逻辑被抽成了纯函数
    /// （`win_topology` 是 Windows 专有模块，本地**根本不编译** —— 极性写反了本地一路绿）。
    /// 同批的下标错位（`efficiency` 原来按遍历顺序 push、读取却按下标当 vCPU 编号）
    /// 也是靠这条路径才暴露的。
    #[test]
    fn efficiency_class_polarity_is_higher_means_faster() {
        // 4 个 E 核（class 0）在前、4 个 P 核（class 1）在后
        let eff = [0u8, 0, 0, 0, 1, 1, 1, 1];
        let (p, e, le) = group_by_efficiency(&eff);
        assert_eq!(
            p,
            vec![4, 5, 6, 7],
            "class=1 是**性能核（P）** —— 值越大性能越高（旧写法会把它判成 E）"
        );
        assert_eq!(e, vec![0, 1, 2, 3], "class=0 是**能效核（E）**");
        assert!(le.is_empty(), "没有 class=2 的核");

        // 反过来排（P 在前）：分组必须按**值**走，不能按位置
        let eff2 = [1u8, 1, 0, 0];
        let (p2, e2, _) = group_by_efficiency(&eff2);
        assert_eq!(p2, vec![0, 1], "P 在前时也要分对");
        assert_eq!(e2, vec![2, 3]);

        // 三档齐全 + 哨兵
        let eff3 = [0u8, 1, 2, EFF_UNKNOWN];
        let (p3, e3, le3) = group_by_efficiency(&eff3);
        assert_eq!(p3, vec![1]);
        assert_eq!(e3, vec![0]);
        assert_eq!(le3, vec![2], "class=2 是更高一档（沿用既有 le 用途）");
        for g in [&p3, &e3, &le3] {
            assert!(
                !g.contains(&3),
                "EFF_UNKNOWN（空缺位）不能落进任何一组，实得 {g:?}"
            );
        }

        // 同构系统：全 0 ⇒ 全落 E 组。
        // ⚠️ 这里断言的是"分组函数如实反映输入"，**不是**"同构系统会走这条路" ——
        // 那条路由 `e != 0 && e != EFF_UNKNOWN` 的判据挡住（官方文档：EfficiencyClass
        // 只在异构核系统上非零）。
        let (p4, e4, _) = group_by_efficiency(&[0u8; 4]);
        assert!(p4.is_empty(), "全 0 时不该有 P 核");
        assert_eq!(e4.len(), 4);
    }

    #[test]
    fn parse_cpu_list_supports_ranges_and_lists() {
        assert_eq!(parse_cpu_list("0-7").unwrap(), (0..=7).collect::<Vec<_>>());
        assert_eq!(parse_cpu_list("0,2,4").unwrap(), vec![0, 2, 4]);
        assert_eq!(
            parse_cpu_list("0-3,16-19").unwrap(),
            vec![0, 1, 2, 3, 16, 17, 18, 19]
        );
        assert_eq!(parse_cpu_list("0").unwrap(), vec![0]);
        assert!(parse_cpu_list("x").is_none());
        assert!(parse_cpu_list("5-1").is_none());
    }

    #[test]
    fn split_smt_pairs_assigns_min_vcpu_as_physical() {
        // 模拟 8940HX WSL2：SMT 配对 0-1/2-3/…，偶数 vCPU 是物理主线程
        let groups = vec![
            vec![0, 1],
            vec![2, 3],
            vec![4],      // 无 SMT 的核心（如 Intel E-core）：自身即物理核
            vec![6, 7],
        ];
        let (physical, smt) = split_smt_pairs(&groups);
        assert_eq!(physical, vec![0, 2, 4, 6]);
        assert_eq!(smt, vec![1, 3, 7]);
    }

    #[test]
    fn split_smt_pairs_handles_empty_and_single() {
        let (physical, smt) = split_smt_pairs(&[]);
        assert!(physical.is_empty() && smt.is_empty());
        let (physical, smt) = split_smt_pairs(&[vec![5], vec![8, 9, 10]]);
        assert_eq!(physical, vec![5, 8]);
        assert_eq!(smt, vec![9, 10]);
    }

    #[test]
    fn thread_siblings_spec_parses_like_cpu_list() {
        // thread_siblings_list 常见格式 "0-1" / "0,1"，应能被 parse_cpu_list 解析
        assert_eq!(parse_cpu_list("0-1").unwrap(), vec![0, 1]);
        assert_eq!(parse_cpu_list("16-17").unwrap(), vec![16, 17]);
    }

    /// 🔴 **池作业必须"先全部发出去，调用线程再做自己的首段"**。
    ///
    /// 存在理由（2026-10-11）：原实现是「调用线程先同步做完首段，然后才发池作业」
    /// ⇒ 那段时间里**池内每个 worker 都在空转**；nw 段等长时总耗时 = `T/nw + T/nw`，
    /// 而最优是 `T/nw` —— **慢一倍，且不报错、不改结果**，纯属白扔。
    /// 本仓剔除每帧调它两次，实机 `cull_us=1091µs` 里两次都吃这个损失。
    ///
    /// 判据是**行为**的，不是文本匹配：
    ///   * 非首段在**进入**时就记下自己的段号；
    ///   * 首段**睡 30ms 之后**才记（把"先发后干"与"先干后发"的时序差拉开到必然可辨）；
    ///   * 若实现回退成"先干首段"，首段会在任何池作业发出之前就记完 ⇒ 断言失败。
    /// 🔴 **`par_for_each_mut_capped` 必须真的把段数夹到调用方给的上限。**
    ///
    /// 存在理由（2026-10-15，外部复核指出第 7 条后半，已对着代码确认）：
    /// `par_for_each_mut` 固定按 `worker_count + 1` 切段，而 `cull_and_upload` 里
    /// `seg_near_counts` 与两张栈上前缀和表**都只有 `cull_segment_count(workers)` 那么长**。
    /// **2026-09-22 那次"修"只夹了调用方分配的长度、没夹实际切出来的段数** ⇒
    /// 64 worker 以上的机器（64C/128T 起）闭包会收到 `seg = 64` 而数组长 64
    /// ⇒ `seg_near[64]` 越界 panic —— **同一个 bug 只是从 `near_prefix[64]`
    /// 换到了 `seg_near[64]`**。
    ///
    /// ⚠️ 判据**必须带正对照**：先证明"不带上限时这个池真的会切出更多段"，
    /// 否则"夹住了"可能只是因为池本来就只有 1 段 —— 那这条判据什么也没证明。
    #[test]
    fn capped_parallel_never_exceeds_the_callers_segment_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let pool = ThreadPool::new(&[0], 1, "test-capped-segs");
        if pool.workers() == 0 {
            eprintln!("跳过：线程池没有 worker，本判据不适用");
            return;
        }

        let mut data = vec![0u32; 4096];

        // ---- 正对照：不带上限 ⇒ 段号最大到 worker_count（共 workers+1 段）----
        let max_uncapped = AtomicUsize::new(0);
        pool.par_for_each_mut(&mut data, |seg, _s, _slice| {
            max_uncapped.fetch_max(seg, Ordering::Relaxed);
        });
        assert_eq!(
            max_uncapped.load(Ordering::Relaxed),
            pool.workers(),
            "正对照失败：不带上限时最大段号应当等于 worker_count —— \
             如果这里只有 0，说明池根本没并行，下面的判据就没有区分度"
        );

        // ---- 判据：上限 1 ⇒ 只许有第 0 段 ----
        let max_capped = AtomicUsize::new(0);
        pool.par_for_each_mut_capped(&mut data, 1, |seg, _s, _slice| {
            max_capped.fetch_max(seg, Ordering::Relaxed);
        });
        assert_eq!(
            max_capped.load(Ordering::Relaxed),
            0,
            "上限给 1 时出现了更大的段号 ⇒ 调用方按小数组索引会越界 panic。\
             `cull_and_upload` 的 `seg_near_counts` 就是这么被写坏的。"
        );

        // ---- 上限 2 ⇒ 段号不超过 1 ----
        let max2 = AtomicUsize::new(0);
        pool.par_for_each_mut_capped(&mut data, 2, |seg, _s, _slice| {
            max2.fetch_max(seg, Ordering::Relaxed);
        });
        assert!(
            max2.load(Ordering::Relaxed) <= 1,
            "上限给 2 时段号不该超过 1"
        );
    }

/// 🔴 **worker 里的闭包 panic 时，调用线程不能死转。**
    /// 🔴 **worker 已死时，它那一段必须由调用线程补做**（2026-10-19 外部复核 P0 缺陷）。
    ///
    /// 旧实现 `send_result.is_err()` 只 `fetch_sub` 补计数、**不执行 `f(w, start, seg)`**
    /// ⇒ 该段数据被静默跳过（无日志、无报错）：worker spawn 失败或 panic 退出后，
    /// 每一帧都会丢掉 `1/nw` 的剔除/并行 AI 工作。
    /// 反向验证：删掉 `f(w, start, seg)` 回退 ⇒ 本判据红（后半段保持初值）。
    #[test]
    fn dead_worker_segments_are_executed_on_the_caller() {
        let pool = ThreadPool::new(&[0], 1, "test-dead-worker");
        if pool.workers() == 0 {
            eprintln!("跳过：线程池没有 worker，本判据不适用");
            return;
        }
        // 第一步：让唯一的 worker 在闭包里 panic 而退出（worker 循环不吞 panic）
        let mut poison = vec![0u32; 64];
        pool.par_for_each_mut(&mut poison, |seg, _start, _slice| {
            if seg == 1 {
                panic!("故意让 worker 退出（本测试的输入）");
            }
        });
        // panic 在 worker 线程展开，需要一点时间让它真正退出
        std::thread::sleep(std::time::Duration::from_millis(150));
        // 第二步：worker 已死 ⇒ 尾段必须由调用线程补齐
        let mut data = vec![0u32; 4096];
        pool.par_for_each_mut(&mut data, |_seg, _start, slice| slice.fill(7));
        let skipped = data.iter().filter(|&&v| v == 0).count();
        assert!(
            skipped == 0,
            "worker 已死时仍有 {skipped} 个元素被静默跳过（旧实现在这里只补计数、不执行该段）"
        );
    }

    /// 🔴 **AMD 双簇必须按物理核对半切**（2026-10-19 外部复核第 2 条）。
    ///
    /// 原生 Linux 拓扑：物理核 `0..16`、SMT 兄弟 `16..32`（siblings 为 `(0,16),(1,17)…`）。
    /// 旧写法「逻辑核号对半（`16..32`）∩ 物理核」= **空** ⇒ 回退成超线程全集。
    /// 反向验证：把 `amd_split_physical` 的结果换成旧逻辑 ⇒ 次簇会落进 smt 集合，判据红。
    #[test]
    fn amd_dual_ccd_split_uses_physical_cores() {
        let groups: Vec<Vec<usize>> = (0..16).map(|c| vec![c, c + 16]).collect();
        let (physical, smt) = split_smt_pairs(&groups);
        assert_eq!(physical.len(), 16, "16 个物理核");
        assert!(smt.iter().all(|c| *c >= 16), "SMT 兄弟应为 16..32");
        let (a, b) = amd_split_physical(&physical).expect("必须能切分");
        assert_eq!(a, (0..8).collect::<Vec<_>>());
        assert_eq!(b, (8..16).collect::<Vec<_>>());
        assert!(
            b.iter().all(|c| !smt.contains(c)),
            "次簇必须全在物理核上，不能绑到超线程"
        );
        // 反证旧写法：逻辑核号对半后的次簇 ∩ 物理核 = 空（这正是缺陷本身）
        let secondary_set: Vec<usize> = (16..32).collect();
        let old = secondary_set
            .iter()
            .filter(|c| physical.contains(c))
            .count();
        assert_eq!(old, 0, "旧写法在原生 Linux 拓扑下的次簇必须为空");
    }

    ///
    /// 存在理由（2026-10-15，外部复核指出，已对着代码确认）：worker 闭包原来是
    /// ```text
    /// fref(w, start, seg);
    /// (*done_ptr.get()).fetch_sub(1, Ordering::AcqRel);   // ← 上一句 panic 就轮不到它
    /// ```
    /// 而调用方在末尾是 `while done.load(Acquire) != 0 { yield_now() }` —— **无上界、无超时**。
    /// ⇒ worker 一 panic，计数永远到不了 0 ⇒ **调用线程死转，进程像卡死**（不报错、不退出）。
    ///
    /// ⚠️ 用**本地池**而不是 `scene_pool()`：worker panic 会让那个线程永久退出，
    /// 污染全局池、影响同批次其他测试。
    #[test]
    fn worker_panic_does_not_hang_the_caller() {
        let pool = ThreadPool::new(&[0], 1, "test-panic-worker");
        if pool.workers() == 0 {
            eprintln!("跳过：线程池没有 worker，本判据不适用");
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut data = vec![0u32; 4096];
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                pool.par_for_each_mut(&mut data, |seg, _start, slice| {
                    if seg == 1 {
                        panic!("worker 段故意 panic（本测试的输入）");
                    }
                    slice.fill(1);
                });
            }));
            // 只要**走到了这里**就说明没死转。
            //
            // ⚠️ 判据**不能**断言"worker 的 panic 会传播到调用方"：那是**另一个线程**，
            // spawned 线程的 panic 由它自己展开、不会传给等它的人（`thread::scope` 的 join
            // 才会传）。所以"返回了"就是本判据要的全部——旧写法在这里会**永远回不来**。
            let _ = tx.send(());
        });
        if rx.recv_timeout(std::time::Duration::from_secs(5)).is_err() {
            panic!(
                "par_for_each_mut 在 worker panic 后【没有返回】—— `done` 计数卡在非零，\
                 调用线程在无上界的 while 里死转"
            );
        }
    }

    /// 首段 panic 时 worker 是否已收工（`head_segment_panic_still_waits_for_workers` 用）。
    ///
    /// 用 `'static` 计数器而不是局部变量：局部变量在展开时已被销毁，
    /// **而"读已销毁的栈内存"正是本判据要防的那件事**，不能自己再犯一次。
    static HEAD_PANIC_WORKERS_DONE: AtomicUsize = AtomicUsize::new(0);

    /// 🔴 **首段 panic 时，栈展开也必须先等 worker 收工。**
    ///
    /// 存在理由（2026-10-15，外部复核指出，已确认）：`par_for_each_mut` 会把
    /// **指向调用方栈上**的 `done` 与闭包 `f` 的裸指针发给 worker（生命周期论证靠
    /// "join 之后才返回"）。而 `2026-10-11` 把首段 `f(0, 0, head)` 移到了**派发之后**
    /// ⇒ 一旦首段 panic，栈展开会**跳过末尾那句等待**、当场销毁 `done`/`f`，
    /// 而 worker 可能仍在解引用它们 ⇒ **栈 Use-After-Free（UB）**。
    ///
    /// 判据：首段 panic 之后立刻检查——**worker 必须已经跑完**。
    /// worker 里先 sleep 50ms 再计数，让"没等"与"等了"在时间上分得开。
    #[test]
    fn head_segment_panic_still_waits_for_workers() {
        HEAD_PANIC_WORKERS_DONE.store(0, Ordering::SeqCst);
        let pool = ThreadPool::new(&[0], 1, "test-panic-head");
        if pool.workers() == 0 {
            eprintln!("跳过：线程池没有 worker，本判据不适用");
            return;
        }
        let mut data = vec![0u32; 4096];
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            pool.par_for_each_mut(&mut data, |seg, _start, _slice| {
                if seg == 0 {
                    panic!("首段故意 panic（本测试的输入）");
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
                HEAD_PANIC_WORKERS_DONE.fetch_add(1, Ordering::SeqCst);
            });
        }));
        assert!(r.is_err(), "首段的 panic 应传播到调用方");
        assert_eq!(
            HEAD_PANIC_WORKERS_DONE.load(Ordering::SeqCst),
            1,
            "首段 panic 后 worker 还没收工 —— `done`/`f` 已被销毁，worker 正在解引用\
             已释放的栈内存（Use-After-Free UB）"
        );
    }

    #[test]
    fn par_for_each_mut_dispatches_before_working() {
        use std::sync::Mutex;
        use std::time::Duration;

        let pool = scene_pool();
        if pool.workers() == 0 {
            // 单核/池起不来时无可并行部分，本判据不适用（显式跳过，不是"静默通过"）
            eprintln!("跳过：线程池没有 worker，本判据不适用");
            return;
        }

        let mut data = vec![0u32; 64 * 1024];
        let order: Mutex<Vec<usize>> = Mutex::new(Vec::new());
        pool.par_for_each_mut(&mut data, |seg, _start, _slice| {
            if seg == 0 {
                // 首段：故意慢，把时序差拉开
                std::thread::sleep(Duration::from_millis(30));
                order.lock().unwrap().push(0);
            } else {
                // 非首段：一进来就记
                order.lock().unwrap().push(seg);
            }
        });

        let seen = order.lock().unwrap().clone();
        assert_eq!(seen.len(), pool.workers() + 1, "段数不对: {seen:?}");
        let head_pos = seen.iter().position(|&s| s == 0).expect("首段没执行");
        assert_eq!(
            head_pos,
            seen.len() - 1,
            "首段没有排在最后 ⇒ 说明调用线程在【发池作业之前】就把首段干完了 \
             （池内 worker 全程空转，并行收益只剩一半）。顺序: {seen:?}"
        );
    }
    /// 🔴 **在线核解析必须返回编号列表，不是数量**（2026-10-19 外部复核第 2 条现象 B）。
    /// 反向验证：把 `parse_online_list` 改成返回 `count.max(1)` 的 Vec 就没法表达非连续核，
    /// 本判据会红。
    ///
    /// 🔴 **必须门到 linux/android**（2026-10-26 Windows 侧实测）：`parse_online_list` 本身是
    /// `#[cfg(any(target_os = "linux", target_os = "android"))]`（它只为读 sysfs 服务），
    /// 而本测试原先没有平台门 ⇒ **Windows 上 `cargo test --release` 直接编译不过**（E0425 ×5）。
    /// Windows 侧 `cpu_online_ids()` 恒返回 `None`（前面的 `if let` 已容错），但函数符号不存在，
    /// 所以只能用 cfg 门，不能靠运行时回退。
    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn parse_online_list_handles_non_contiguous_cores() {
        assert_eq!(parse_online_list("0-3").unwrap(), vec![0, 1, 2, 3]);
        assert_eq!(parse_online_list("0,2,4").unwrap(), vec![0, 2, 4]);
        assert_eq!(parse_online_list("0-1,4-7").unwrap(), vec![0, 1, 4, 5, 6, 7]);
        assert!(parse_online_list("").is_none());
        assert!(parse_online_list("bad").is_none());
        // 线上取到的真实列表必须非空，且每个编号都在掩码容量内
        if let Some(ids) = cpu_online_ids() {
            assert!(!ids.is_empty());
            assert!(ids.iter().all(|c| *c < 1024), "编号必须落在 cpu_set_t 的 1024 位容量内");
        }
    }

    /// 🔴 **CPUID 逐核探测必须恢复调用方原来的亲和掩码**（2026-10-19 外部复核第 2 条现象 C）。
    /// 旧实现最后把掩码重置成全集 ⇒ 覆盖 `taskset`/容器设的亲和。
    /// 反向验证：删掉 `saved`/恢复那段 ⇒ 本判据红（掩码被改成全集）。
    #[cfg(all(target_arch = "x86_64", target_os = "linux"))]
    #[test]
    fn probe_per_cpu_restores_the_original_affinity() {
        let read_allowed = || -> Option<String> {
            // 🔴 必须读**当前线程**的掩码：`/proc/self/status` 指线程组 leader（主线程）
            // ⇒ 探测改的是测试线程的掩码，读主线程永远"没变"，判据会变成恒真。
            let s = std::fs::read_to_string("/proc/thread-self/status").ok()?;
            s.lines()
                .find(|l| l.starts_with("Cpus_allowed_list:"))
                .map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())
        };
        // 保存本线程原始掩码
        let mut original = [0u64; 16];
        let saved = unsafe {
            sched_getaffinity(0, std::mem::size_of::<[u64; 16]>(), original.as_mut_ptr()) == 0
        };
        if !saved {
            eprintln!("跳过：读不到本线程亲和掩码");
            return;
        }
        // 🔴 关键：本机默认亲和就是全集，直接比对没有区分力 ⇒ **先主动绑到 cpu0 单核**
        // （模拟 taskset/容器）。旧实现探测后会重置成全集 ⇒ 这里必然红。
        let mut narrow = [0u64; 16];
        narrow[0] = 1;
        let narrowed = unsafe {
            sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), narrow.as_ptr()) == 0
        };
        if !narrowed {
            unsafe {
                sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), original.as_ptr());
            }
            eprintln!("跳过：本环境不允许改亲和（掩码不可写）");
            return;
        }
        let before = read_allowed().unwrap_or_default();
        let n_online = online_or_linear(cpu_thread_count()).len();
        let probed = probe_per_cpu(1);
        assert_eq!(probed.len(), n_online, "必须对每个在线核各探测一次");
        let after = read_allowed().unwrap_or_default();
        // 无论断言是否通过，都恢复本线程原始掩码，避免污染同批次其他测试
        unsafe {
            sched_setaffinity(0, std::mem::size_of::<[u64; 16]>(), original.as_ptr());
        }
        assert_eq!(before, after, "探测后亲和掩码被改写（原 {before}，后 {after}）");
    }

}
