//! 战斗特效 SIMD 加速模块：爆炸冲击波压力场等纯浮点批量计算。
//!
//! 主玩法当前没有爆炸/冲击波系统，本模块默认不参与游戏逻辑：
//! - `RV3D_EXPLOSION_SIM=1`：每帧推进一个 4096 采样点的小规模波前压力场
//!   （纯 CPU 压力模拟，不产生画面/伤害，安全、确定性），1Hz 输出各指令集
//!   路径耗时与对标量的加速比，用于实测 AVX-512/AVX2 在爆炸类浮点运算上的收益；
//! - 选路策略与 renderer 剔除一致：AVX-512 > AVX2 > AVX > SSE4.2 > NEON > 标量，
//!   各路径与标量逐位一致（非 FMA，运算顺序相同）。
//!
//! 简化物理模型（波前压力场）：
//!   p(x) = A / (1 + k·d²) × max(0, 1 − d/R)
//!   - A：爆源幅度；R：冲击波半径；k = 1/R²；d：采样点到爆心距离
//!   - 单调递减、有限输入下无 NaN/Inf（d ≥ 0 且 A/k/R 有限）
//!
//! 采样点以 `[f32; 3]`（AoS，12B 步长）传入：x86 用无 gather 的标量 load
//! 转置内核（`transpose_aos3`）按分量取数后向量化运算（Zen4 实测 vpgatherdd
//! 微码取数淹没向量收益，仅 0.82–0.92×）；ARM 用 `vld3q_f32` 结构步长加载，
//! 均与标量逐位一致。

/// `RV3D_FORCE_SIMD` 指定了硬件不支持的档位 ⇒ 回退自动选路时的**一次性**告警。
///
/// 🔴 2026-09-23 复查：这条告警的调用方全都是**每帧**调用的（地形 morph 每级一次、
/// 视锥剔除**每段**一次最多 9 次、冲击波每帧一次），而"强制档位不受支持"是一个
/// **恒定条件** ⇒ 三个调用点原来都是**每次调用打一行**（一帧最多十几行）。
/// 这正是"不许静默"的反面：**该报的报一次，不该刷屏的一次都不刷。**
///
/// 返回值 = 本次是否真的打了日志（测试用；调用方可忽略）。
// 🔴 2026-10-03：与 `cpu::forced_simd_path` 同因 —— 生产调用点全在 x86_64 门控里。
// 这里是 `any(..., test)` 而不是纯 `x86_64`：判据 `forced_simd_warning_is_latched_to_once`
// 直接调它，不该因为换架构就丢掉这条覆盖。
#[cfg(any(target_arch = "x86_64", test))]
pub fn warn_forced_simd_unsupported(forced: &str) -> bool {
    use std::sync::OnceLock;
    static WARNED: OnceLock<bool> = OnceLock::new();
    // ⚠️ 不能用 `*WARNED.get_or_init(|| true)` —— 那样**每次**都返回 true（闩的是"打过"这件事，
    // 不是"这一次打没打"）。`set` 的 Err 才表示"已经设过 ⇒ 本次不打"。
    if WARNED.set(true).is_err() {
        return false;
    }
    log::warn!("cpu: 强制 {forced} 但硬件不支持，回退自动选路（后续同样情况不再提示）");
    true
}

/// 冲击波压力场选路入口：对每个采样点计算压力写入 `out`，返回实际启用的指令集路径名。
/// x86_64：AVX-512（16 点/批）> AVX2（8）> AVX（8）> SSE4.2（4）> 标量；
/// aarch64：NEON（4）> 标量；其余平台：标量。
/// ★ AVX-512 说明：Zen4/Zen5（7000/9000 系）双 256 单元合并执行 512 位请求；
///   选路走 `cpu::avx512_enabled()`——硬件不支持、RV3D_DISABLE_AVX512=1、
///   Intel 11 代（能效差）与 12 代起（大小核）自动禁用回退。
pub fn shockwave_pressure(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) -> &'static str {
    // 🔴 **硬断言，不是 `debug_assert_eq!`**（2026-10-15，外部复核指出，已对着代码确认）。
    //
    // 这是一个 **Safe 公开函数**，而下面的 SIMD 内核**只按 `points.len()` 做循环条件**，
    // 再用裸指针 `_mm512_storeu_ps(out.as_mut_ptr().add(i), …)` 写 `out`
    // （见 `while i + 16 <= points.len()` 那几处）。
    // `debug_assert_eq!` 在 `--release` 下**会被完全剔除** ⇒ 一旦调用方传进来的
    // `out` 比 `points` 短，Safe Rust 代码就会**堆越界写（UB）**，而且不报错。
    // 标量那条路径用的是安全索引 `out[i]`（越界会 panic）—— 同一个函数的两条路
    // 行为不一致本身就是缺陷：**不能让"走哪条指令集"决定是 panic 还是 UB。**
    //
    // 契约与 `copy_from_slice` 同款：长度不等就 panic。
    assert_eq!(
        points.len(),
        out.len(),
        "shockwave_pressure: points 与 out 必须等长（SIMD 内核按 points.len() 用裸指针写 out）"
    );
    // 退化输入：`radius <= 0` 时 `k = 1/(r*r) = +inf`，若某点恰与 center 重合则
    // `k*d2 = inf*0 = NaN` ⇒ `a/(1+NaN) * 0` 仍是 **NaN**（`falloff=0` 救不回来），
    // 破坏本函数"有限输入下不产生 NaN/Inf"的约定。直接给零场。
    // 🔴 极小正半径也要拦（2026-10-20 第 16 批复核第 3 条）：
    // `radius = 1e-20` 是有限正数（过了"大于 0"检查），但 `1/(r*r)` 溢出成 +inf，
    // 爆心处 `inf * 0 = NaN` ⇒ 输出 NaN，破坏"有限输入无 NaN"契约。
    let inv_r2 = 1.0 / (radius * radius);
    if !(radius > 0.0)
        || !inv_r2.is_finite()
        || !amplitude.is_finite()
        || amplitude == 0.0
    {
        out.fill(0.0);
        return "scalar";
    }
    #[cfg(target_arch = "x86_64")]
    {
        // 基准用强制选路（RV3D_FORCE_SIMD，见 cpu::forced_simd_path）；仍要求硬件支持
        if let Some(forced) = crate::engine::cpu::forced_simd_path() {
            let supported = match forced {
                // 强制 avx512 也走 `avx512_enabled()` 策略（2026-12-15 复核 U-07）
                "avx512" => crate::engine::cpu::avx512_enabled(),
                "avx2" => std::is_x86_feature_detected!("avx2"),
                "avx" => std::is_x86_feature_detected!("avx"),
                "sse4.2" => std::is_x86_feature_detected!("sse4.2"),
                "scalar" => true,
                _ => false,
            };
            if supported {
                match forced {
                    "avx512" => {
                        // safety: 上面已确认 AVX-512 可用且未被策略禁用（cpu::avx512_enabled）
                        unsafe {
                            shockwave_pressure_avx512(center, radius, amplitude, points, out);
                        }
                    }
                    "avx2" => {
                        // safety: 上面已确认 avx2 硬件支持
                        unsafe {
                            shockwave_pressure_avx2(center, radius, amplitude, points, out);
                        }
                    }
                    "avx" => {
                        // safety: 上面已确认 avx 硬件支持
                        unsafe {
                            shockwave_pressure_avx(center, radius, amplitude, points, out);
                        }
                    }
                    "sse4.2" => {
                        // safety: 上面已确认 sse4.2 硬件支持
                        unsafe {
                            shockwave_pressure_sse(center, radius, amplitude, points, out);
                        }
                    }
                    _ => shockwave_pressure_scalar(center, radius, amplitude, points, out),
                }
                return forced;
            }
            // 每次调用都会走到这里（每帧一次）⇒ 必须走一次性告警，见函数注释
            warn_forced_simd_unsupported(forced);
        }
        if crate::engine::cpu::avx512_enabled() {
            // safety: 上面已运行时检测 AVX-512（含 Intel 11/12 代型号过滤）
            unsafe {
                shockwave_pressure_avx512(center, radius, amplitude, points, out);
            }
            return "avx512";
        }
        if std::is_x86_feature_detected!("avx2") {
            // safety: 上面已运行时检测 AVX2
            unsafe {
                shockwave_pressure_avx2(center, radius, amplitude, points, out);
            }
            return "avx2";
        }
        if std::is_x86_feature_detected!("avx") {
            // safety: 上面已运行时检测 AVX
            unsafe {
                shockwave_pressure_avx(center, radius, amplitude, points, out);
            }
            return "avx";
        }
        if std::is_x86_feature_detected!("sse4.2") {
            // safety: 上面已运行时检测 SSE4.2
            unsafe {
                shockwave_pressure_sse(center, radius, amplitude, points, out);
            }
            return "sse4.2";
        }
        shockwave_pressure_scalar(center, radius, amplitude, points, out);
        "scalar"
    }
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("neon") {
            // safety: NEON 在 AArch64 是基线特性（此处仍运行时确认）
            unsafe {
                shockwave_pressure_neon(center, radius, amplitude, points, out);
            }
            return "neon";
        }
        shockwave_pressure_scalar(center, radius, amplitude, points, out);
        "scalar"
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        shockwave_pressure_scalar(center, radius, amplitude, points, out);
        "scalar"
    }
}

/// 标量冲击波压力（基准语义，供指令集路径逐位对照与加速比测量）：
/// p = A/(1+k·d²) × max(0, 1−d/R)；d² = ((dx²+dy²)+dz²)，运算顺序固定。
pub fn shockwave_pressure_scalar(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    let k = 1.0 / (radius * radius);
    let a = amplitude;
    let r = radius;
    for i in 0..points.len() {
        let dx = points[i][0] - center[0];
        let dy = points[i][1] - center[1];
        let dz = points[i][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < r { 1.0 - d / r } else { 0.0 };
        out[i] = a / (1.0 + k * d2) * falloff;
    }
}

/// 无 gather 转置内核：从 AoS `[f32;3]`（12B 步长）连续取 N 个点，按分量转置成
/// 三个独立数组。纯标量 load（与标量取数逐位一致），供 AVX-512/AVX2/AVX 共用，
/// 避免 `vpgatherdd` 微码取数淹没向量收益（Zen4 实测 gather 路径仅 0.82–0.92×）。
#[cfg(target_arch = "x86_64")]
#[inline(always)]
unsafe fn transpose_aos3<const N: usize>(base: *const f32) -> ([f32; N], [f32; N], [f32; N]) {
    let mut px = [0.0f32; N];
    let mut py = [0.0f32; N];
    let mut pz = [0.0f32; N];
    for k in 0..N {
        px[k] = *base.add(k * 3);
        py[k] = *base.add(k * 3 + 1);
        pz[k] = *base.add(k * 3 + 2);
    }
    (px, py, pz)
}

/// AVX-512 冲击波压力：16 点/批。采样点 [f32;3] 步长 12B，`transpose_aos3`
/// 无 gather 标量 load 转置取 x/y/z 分量；运算顺序与标量逐位一致
/// （无 FMA；sqrt/div 均 IEEE 正确舍入）。
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f")]
unsafe fn shockwave_pressure_avx512(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    use std::arch::x86_64::*;
    let c0 = _mm512_set1_ps(center[0]);
    let c1 = _mm512_set1_ps(center[1]);
    let c2 = _mm512_set1_ps(center[2]);
    let rv = _mm512_set1_ps(radius);
    let av = _mm512_set1_ps(amplitude);
    let kv = _mm512_set1_ps(1.0 / (radius * radius));
    let one = _mm512_set1_ps(1.0);
    let base = points.as_ptr() as *const f32;
    let mut i = 0usize;
    while i + 16 <= points.len() {
        let (pxa, pya, pza) = transpose_aos3::<16>(base.add(i * 3));
        let px = _mm512_loadu_ps(pxa.as_ptr());
        let py = _mm512_loadu_ps(pya.as_ptr());
        let pz = _mm512_loadu_ps(pza.as_ptr());
        let dx = _mm512_sub_ps(px, c0);
        let dy = _mm512_sub_ps(py, c1);
        let dz = _mm512_sub_ps(pz, c2);
        let d2 = _mm512_add_ps(
            _mm512_add_ps(_mm512_mul_ps(dx, dx), _mm512_mul_ps(dy, dy)),
            _mm512_mul_ps(dz, dz),
        );
        let d = _mm512_sqrt_ps(d2);
        // falloff = d < r ? 1 - d/r : 0（NaN 时比较为 false → 0，与标量一致）
        let inside = _mm512_cmp_ps_mask(d, rv, _CMP_LT_OQ);
        let falloff = _mm512_mask_blend_ps(
            inside,
            _mm512_setzero_ps(),
            _mm512_sub_ps(one, _mm512_div_ps(d, rv)),
        );
        // p = a / (1 + k·d2) × falloff
        let p = _mm512_mul_ps(
            _mm512_div_ps(av, _mm512_add_ps(one, _mm512_mul_ps(kv, d2))),
            falloff,
        );
        _mm512_storeu_ps(out.as_mut_ptr().add(i), p);
        i += 16;
    }
    // 尾部不足 16 个走标量
    for j in i..points.len() {
        let dx = points[j][0] - center[0];
        let dy = points[j][1] - center[1];
        let dz = points[j][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < radius { 1.0 - d / radius } else { 0.0 };
        out[j] = amplitude / (1.0 + (1.0 / (radius * radius)) * d2) * falloff;
    }
}

/// AVX2 冲击波压力：8 点/批（`transpose_aos3` 无 gather 标量 load 转置取数；
/// 与标量逐位一致，无 FMA）
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn shockwave_pressure_avx2(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    use std::arch::x86_64::*;
    let c0 = _mm256_set1_ps(center[0]);
    let c1 = _mm256_set1_ps(center[1]);
    let c2 = _mm256_set1_ps(center[2]);
    let rv = _mm256_set1_ps(radius);
    let av = _mm256_set1_ps(amplitude);
    let kv = _mm256_set1_ps(1.0 / (radius * radius));
    let one = _mm256_set1_ps(1.0);
    let base = points.as_ptr() as *const f32;
    let mut i = 0usize;
    while i + 8 <= points.len() {
        let (pxa, pya, pza) = transpose_aos3::<8>(base.add(i * 3));
        let px = _mm256_loadu_ps(pxa.as_ptr());
        let py = _mm256_loadu_ps(pya.as_ptr());
        let pz = _mm256_loadu_ps(pza.as_ptr());
        let dx = _mm256_sub_ps(px, c0);
        let dy = _mm256_sub_ps(py, c1);
        let dz = _mm256_sub_ps(pz, c2);
        let d2 = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(dx, dx), _mm256_mul_ps(dy, dy)),
            _mm256_mul_ps(dz, dz),
        );
        let d = _mm256_sqrt_ps(d2);
        let inside = _mm256_cmp_ps(d, rv, _CMP_LT_OQ);
        let falloff = _mm256_blendv_ps(
            _mm256_setzero_ps(),
            _mm256_sub_ps(one, _mm256_div_ps(d, rv)),
            inside,
        );
        let p = _mm256_mul_ps(
            _mm256_div_ps(av, _mm256_add_ps(one, _mm256_mul_ps(kv, d2))),
            falloff,
        );
        _mm256_storeu_ps(out.as_mut_ptr().add(i), p);
        i += 8;
    }
    for j in i..points.len() {
        let dx = points[j][0] - center[0];
        let dy = points[j][1] - center[1];
        let dz = points[j][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < radius { 1.0 - d / radius } else { 0.0 };
        out[j] = amplitude / (1.0 + (1.0 / (radius * radius)) * d2) * falloff;
    }
}

/// AVX（非 AVX2，3/4 代酷睿与初代锐龙）冲击波压力：8 点/批。
/// AVX 无 gather：`transpose_aos3` 标量按 [f32;3] 步长取 8 点后再向量化运算（与标量逐位一致）。
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx")]
unsafe fn shockwave_pressure_avx(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    use std::arch::x86_64::*;
    let c0 = _mm256_set1_ps(center[0]);
    let c1 = _mm256_set1_ps(center[1]);
    let c2 = _mm256_set1_ps(center[2]);
    let rv = _mm256_set1_ps(radius);
    let av = _mm256_set1_ps(amplitude);
    let kv = _mm256_set1_ps(1.0 / (radius * radius));
    let one = _mm256_set1_ps(1.0);
    let base = points.as_ptr() as *const f32;
    let mut i = 0usize;
    while i + 8 <= points.len() {
        let (pxa, pya, pza) = transpose_aos3::<8>(base.add(i * 3));
        let px = _mm256_loadu_ps(pxa.as_ptr());
        let py = _mm256_loadu_ps(pya.as_ptr());
        let pz = _mm256_loadu_ps(pza.as_ptr());
        let dx = _mm256_sub_ps(px, c0);
        let dy = _mm256_sub_ps(py, c1);
        let dz = _mm256_sub_ps(pz, c2);
        let d2 = _mm256_add_ps(
            _mm256_add_ps(_mm256_mul_ps(dx, dx), _mm256_mul_ps(dy, dy)),
            _mm256_mul_ps(dz, dz),
        );
        let d = _mm256_sqrt_ps(d2);
        let inside = _mm256_cmp_ps(d, rv, _CMP_LT_OQ);
        let falloff = _mm256_blendv_ps(
            _mm256_setzero_ps(),
            _mm256_sub_ps(one, _mm256_div_ps(d, rv)),
            inside,
        );
        let p = _mm256_mul_ps(
            _mm256_div_ps(av, _mm256_add_ps(one, _mm256_mul_ps(kv, d2))),
            falloff,
        );
        _mm256_storeu_ps(out.as_mut_ptr().add(i), p);
        i += 8;
    }
    for j in i..points.len() {
        let dx = points[j][0] - center[0];
        let dy = points[j][1] - center[1];
        let dz = points[j][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < radius { 1.0 - d / radius } else { 0.0 };
        out[j] = amplitude / (1.0 + (1.0 / (radius * radius)) * d2) * falloff;
    }
}

/// SSE4.2 冲击波压力：4 点/批（2008 年后所有 Intel/AMD 消费级）。
/// SSE 无 gather：标量按 [f32;3] 步长取 4 点后再向量化运算。
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
unsafe fn shockwave_pressure_sse(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    use std::arch::x86_64::*;
    let c0 = _mm_set1_ps(center[0]);
    let c1 = _mm_set1_ps(center[1]);
    let c2 = _mm_set1_ps(center[2]);
    let rv = _mm_set1_ps(radius);
    let av = _mm_set1_ps(amplitude);
    let kv = _mm_set1_ps(1.0 / (radius * radius));
    let one = _mm_set1_ps(1.0);
    let base = points.as_ptr() as *const f32;
    let mut i = 0usize;
    while i + 4 <= points.len() {
        let p = base.add(i * 3);
        let mut pxv = [0f32; 4];
        let mut pyv = [0f32; 4];
        let mut pzv = [0f32; 4];
        for k in 0..4 {
            pxv[k] = *p.add(k * 3);
            pyv[k] = *p.add(k * 3 + 1);
            pzv[k] = *p.add(k * 3 + 2);
        }
        let px = _mm_loadu_ps(pxv.as_ptr());
        let py = _mm_loadu_ps(pyv.as_ptr());
        let pz = _mm_loadu_ps(pzv.as_ptr());
        let dx = _mm_sub_ps(px, c0);
        let dy = _mm_sub_ps(py, c1);
        let dz = _mm_sub_ps(pz, c2);
        let d2 = _mm_add_ps(
            _mm_add_ps(_mm_mul_ps(dx, dx), _mm_mul_ps(dy, dy)),
            _mm_mul_ps(dz, dz),
        );
        let d = _mm_sqrt_ps(d2);
        let inside = _mm_cmp_ps(d, rv, _CMP_LT_OQ);
        let falloff = _mm_blendv_ps(
            _mm_setzero_ps(),
            _mm_sub_ps(one, _mm_div_ps(d, rv)),
            inside,
        );
        let p = _mm_mul_ps(
            _mm_div_ps(av, _mm_add_ps(one, _mm_mul_ps(kv, d2))),
            falloff,
        );
        _mm_storeu_ps(out.as_mut_ptr().add(i), p);
        i += 4;
    }
    for j in i..points.len() {
        let dx = points[j][0] - center[0];
        let dy = points[j][1] - center[1];
        let dz = points[j][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < radius { 1.0 - d / radius } else { 0.0 };
        out[j] = amplitude / (1.0 + (1.0 / (radius * radius)) * d2) * falloff;
    }
}

/// NEON（AArch64，Apple Silicon/Android/高通 X Elite）冲击波压力：4 点/批。
/// `vld3q_f32` 按 [f32;3] 结构步长一次取 4 点的 x/y/z 分量，与标量加载逐位一致。
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn shockwave_pressure_neon(
    center: [f32; 3],
    radius: f32,
    amplitude: f32,
    points: &[[f32; 3]],
    out: &mut [f32],
) {
    use std::arch::aarch64::*;
    let c0 = vdupq_n_f32(center[0]);
    let c1 = vdupq_n_f32(center[1]);
    let c2 = vdupq_n_f32(center[2]);
    let rv = vdupq_n_f32(radius);
    let av = vdupq_n_f32(amplitude);
    let kv = vdupq_n_f32(1.0 / (radius * radius));
    let one = vdupq_n_f32(1.0);
    let zero = vdupq_n_f32(0.0);
    let mut i = 0usize;
    while i + 4 <= points.len() {
        // 🔴 2026-09-26：`points: &[[f32; 3]]` ⇒ `as_ptr()` 是 `*const [f32; 3]`，
        // 而 `vld3q_f32` 要 `*const f32`（它按 3 个交错分量取 4 个点）⇒ 原来这里
        // `E0308 mismatched types`，aarch64 那条交叉验证编译不过。
        // 布局本来就是 xyz 连续交错，所以这个 cast 是逐位等价的（判据：交叉验证 0 error）。
        let s = vld3q_f32(points.as_ptr().add(i) as *const f32);
        let px = s.0;
        let py = s.1;
        let pz = s.2;
        let dx = vsubq_f32(px, c0);
        let dy = vsubq_f32(py, c1);
        let dz = vsubq_f32(pz, c2);
        let d2 = vaddq_f32(
            vaddq_f32(vmulq_f32(dx, dx), vmulq_f32(dy, dy)),
            vmulq_f32(dz, dz),
        );
        let d = vsqrtq_f32(d2);
        let inside = vcltq_f32(d, rv);
        let falloff = vbslq_f32(inside, vsubq_f32(one, vdivq_f32(d, rv)), zero);
        let p = vmulq_f32(vdivq_f32(av, vaddq_f32(one, vmulq_f32(kv, d2))), falloff);
        vst1q_f32(out.as_mut_ptr().add(i), p);
        i += 4;
    }
    for j in i..points.len() {
        let dx = points[j][0] - center[0];
        let dy = points[j][1] - center[1];
        let dz = points[j][2] - center[2];
        let d2 = (dx * dx + dy * dy) + dz * dz;
        let d = d2.sqrt();
        let falloff = if d < radius { 1.0 - d / radius } else { 0.0 };
        out[j] = amplitude / (1.0 + (1.0 / (radius * radius)) * d2) * falloff;
    }
}

#[cfg(test)]
mod simd_shockwave_tests {
    use super::*;

    /// 简单确定性伪随机（SplitMix64），纯逻辑测试不碰 GPU
    struct Rng(u64);
    impl Rng {
        fn next_f32(&mut self) -> f32 {
            self.0 = self.0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as u32 as f64 / (1u64 << 31) as f64) as f32
        }
    }

    fn make_points(rng: &mut Rng, n: usize) -> Vec<[f32; 3]> {
        (0..n)
            .map(|_| {
                [
                    rng.next_f32() * 512.0 - 256.0,
                    rng.next_f32() * 40.0 - 20.0,
                    rng.next_f32() * 512.0 - 256.0,
                ]
            })
            .collect()
    }

    #[test]
    fn shockwave_all_paths_match_scalar() {
        // 覆盖各档批量倍数 + 尾部（33）+ 4096 点全场
        for n in [33usize, 4096usize] {
            let mut rng = Rng(0x5B0C_00 as u64 ^ n as u64);
            let points = make_points(&mut rng, n);
            let center = [rng.next_f32() * 60.0 - 30.0, 2.0, rng.next_f32() * 60.0 - 30.0];
            let radius = 40.0 + rng.next_f32() * 80.0;
            let amplitude = 500.0 + rng.next_f32() * 1500.0;

            let mut scalar_out = vec![0.0f32; n];
            shockwave_pressure_scalar(center, radius, amplitude, &points, &mut scalar_out);

            let mut out = vec![0.0f32; n];
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx512f") && crate::engine::cpu::avx512_enabled() {
                // safety: 已运行时检测 AVX-512 且未被型号过滤
                unsafe {
                    shockwave_pressure_avx512(center, radius, amplitude, &points, &mut out);
                }
                assert_eq!(out, scalar_out, "AVX-512 冲击波与标量逐位不一致 (n={})", n);
            }
            out.fill(0.0);
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx2") {
                // safety: 已运行时检测 AVX2
                unsafe {
                    shockwave_pressure_avx2(center, radius, amplitude, &points, &mut out);
                }
                assert_eq!(out, scalar_out, "AVX2 冲击波与标量逐位不一致 (n={})", n);
            }
            out.fill(0.0);
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("avx") {
                // safety: 已运行时检测 AVX
                unsafe {
                    shockwave_pressure_avx(center, radius, amplitude, &points, &mut out);
                }
                assert_eq!(out, scalar_out, "AVX 冲击波与标量逐位不一致 (n={})", n);
            }
            out.fill(0.0);
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("sse4.2") {
                // safety: 已运行时检测 SSE4.2
                unsafe {
                    shockwave_pressure_sse(center, radius, amplitude, &points, &mut out);
                }
                assert_eq!(out, scalar_out, "SSE4.2 冲击波与标量逐位不一致 (n={})", n);
            }
            out.fill(0.0);
            #[cfg(target_arch = "aarch64")]
            if std::arch::is_aarch64_feature_detected!("neon") {
                // safety: NEON 在 AArch64 是基线特性（此处仍运行时确认）
                unsafe {
                    shockwave_pressure_neon(center, radius, amplitude, &points, &mut out);
                }
                assert_eq!(out, scalar_out, "NEON 冲击波与标量逐位不一致 (n={})", n);
            }
            // dispatch 选路（当前机器实际启用档位）也必须与标量逐位一致
            out.fill(0.0);
            let path = shockwave_pressure(center, radius, amplitude, &points, &mut out);
            assert_eq!(out, scalar_out, "dispatch({}) 冲击波与标量逐位不一致 (n={})", path, n);
        }
    }

    /// 🔴 **长度不匹配必须 panic，不能在 Release 下变成堆越界写。**
    ///
    /// 存在理由（2026-10-15，外部复核指出）：本函数原本只用 `debug_assert_eq!` 校验长度，
    /// 而它在 `--release` 下**被完全剔除**，SIMD 内核又只按 `points.len()` 用裸指针写 `out`
    /// ⇒ Safe Rust 里可以静默堆越界。标量那条路用的是安全索引（会 panic）——
    /// **同一个函数的两条路一个 panic 一个 UB**，这本身就是缺陷。
    ///
    /// 判据：长度不等**必须 panic**（与 `copy_from_slice` 同款契约）。
    #[test]
    #[should_panic(expected = "必须等长")]
    fn shockwave_pressure_panics_on_length_mismatch() {
        let points = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]];
        // out 比 points **短** —— 旧写法在 release 下会越界写
        let mut out = vec![0.0f32; 1];
        let _ = shockwave_pressure([0.0, 0.0, 0.0], 10.0, 1.0, &points, &mut out);
    }

    /// 🔴 **退化输入不得产生 NaN**：`radius <= 0` 时 `k = 1/(r*r) = +inf`，
    /// 若某点恰与爆心重合则 `k*d2 = inf*0 = NaN`，`falloff = 0` 也压不住它
    /// （`NaN * 0.0` 仍是 NaN）。修法是入口直接给零场。
    #[test]
    fn shockwave_pressure_degenerate_radius_is_all_zero_and_finite() {
        // 采样点里**故意放一个与爆心完全重合的点** —— 这正是旧写法出 NaN 的那一格
        let points = [
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 2.0, 0.0],
            [3.0, 3.0, 3.0],
        ];
        for r in [0.0f32, -1.0] {
            let mut out = vec![1.0f32; points.len()];
            let _ = shockwave_pressure([0.0, 0.0, 0.0], r, 1000.0, &points, &mut out);
            assert!(
                out.iter().all(|v| *v == 0.0),
                "radius={r} 应给零场，实得 {out:?}"
            );
            assert!(
                out.iter().all(|v| v.is_finite()),
                "radius={r} 不得产生 NaN/Inf，实得 {out:?}"
            );
        }
        // amplitude = 0 同理（零振幅不该有任何输出）
        let mut out = vec![1.0f32; points.len()];
        let _ = shockwave_pressure([0.0, 0.0, 0.0], 50.0, 0.0, &points, &mut out);
        assert!(out.iter().all(|v| *v == 0.0), "amplitude=0 应给零场");
    }

    #[test]
    fn shockwave_physical_properties() {
        // 单调性/边界：爆心压力最大；R 外压力为 0；无 NaN/Inf
        let n = 64;
        let mut rng = Rng(0x5A17E_11);
        let points = make_points(&mut rng, n);
        let center = [0.0, 0.0, 0.0];
        let radius = 50.0;
        let amplitude = 1000.0;
        let mut out = vec![0.0f32; n];
        let _ = shockwave_pressure(center, radius, amplitude, &points, &mut out);
        for (p, v) in points.iter().zip(out.iter()) {
            let d = ((p[0] * p[0] + p[1] * p[1]) + p[2] * p[2]).sqrt();
            assert!(v.is_finite(), "压力必须是有限数: {}", v);
            assert!(*v >= 0.0 && *v <= amplitude, "压力应在 [0, A] 内: {}", v);
            if d >= radius {
                assert_eq!(*v, 0.0, "半径外压力应为 0 (d={})", d);
            }
        }
        // 中心点压力 = A（d=0 → p = A/(1+0) × 1）
        let mut c = vec![0.0f32; 1];
        let _ = shockwave_pressure(center, radius, amplitude, &[[0.0, 0.0, 0.0]], &mut c);
        assert!((c[0] - amplitude).abs() < 1e-3, "中心压力应等于幅度: {}", c[0]);
    }

    /// 指令级微基准（隔离进程、无渲染并发）：65536 点 × 200 轮，各档 vs 标量。
    /// 运行：`cargo test --release shockwave_path_microbench -- --nocapture --test-threads=1`
    #[test]
    fn shockwave_path_microbench() {
        let n = 65536usize;
        let mut rng = Rng(0xBEEF_2026);
        let points = make_points(&mut rng, n);
        let center = [12.0, 1.0, -30.0];
        let radius = 60.0;
        let amplitude = 1000.0;
        let mut scalar_out = vec![0.0f32; n];
        shockwave_pressure_scalar(center, radius, amplitude, &points, &mut scalar_out);

        let mut paths: Vec<(&'static str, Box<dyn Fn(&[[f32; 3]], &mut [f32])>)> = Vec::new();
        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx512f") {
                paths.push((
                    "avx512",
                    Box::new(|p: &[[f32; 3]], o: &mut [f32]| unsafe {
                        shockwave_pressure_avx512(center, radius, amplitude, p, o)
                    }),
                ));
            }
            if std::is_x86_feature_detected!("avx2") {
                paths.push((
                    "avx2",
                    Box::new(|p: &[[f32; 3]], o: &mut [f32]| unsafe {
                        shockwave_pressure_avx2(center, radius, amplitude, p, o)
                    }),
                ));
            }
            if std::is_x86_feature_detected!("avx") {
                paths.push((
                    "avx",
                    Box::new(|p: &[[f32; 3]], o: &mut [f32]| unsafe {
                        shockwave_pressure_avx(center, radius, amplitude, p, o)
                    }),
                ));
            }
            if std::is_x86_feature_detected!("sse4.2") {
                paths.push((
                    "sse4.2",
                    Box::new(|p: &[[f32; 3]], o: &mut [f32]| unsafe {
                        shockwave_pressure_sse(center, radius, amplitude, p, o)
                    }),
                ));
            }
        }
        paths.push((
            "scalar",
            Box::new(|p: &[[f32; 3]], o: &mut [f32]| {
                shockwave_pressure_scalar(center, radius, amplitude, p, o)
            }),
        ));

        let rounds = 200u32;
        let mut outs: Vec<Vec<f32>> = paths.iter().map(|_| vec![0.0f32; n]).collect();
        // 预热一轮，再正式计时（顺序：scalar 在最后，各档先后顺序对结果无影响）
        for (i, (_, f)) in paths.iter().enumerate() {
            f(&points, &mut outs[i]);
        }
        let mut us: Vec<u64> = vec![0; paths.len()];
        for (i, (_, f)) in paths.iter().enumerate() {
            let t0 = std::time::Instant::now();
            for _ in 0..rounds {
                f(&points, &mut outs[i]);
                std::hint::black_box(&outs[i]);
            }
            us[i] = t0.elapsed().as_micros() as u64 / rounds as u64;
        }
        let scalar_idx = paths.iter().position(|(n, _)| *n == "scalar").unwrap();
        println!("\n== shockwave SIMD 微基准（{} 点 × {} 轮，release，单线程） ==", n, rounds);
        println!("{:<8}{:>12}{:>10}{:>10}", "path", "us/round", "speedup", "eq");
        for (i, (name, _)) in paths.iter().enumerate() {
            let eq = outs[i] == scalar_out;
            let speedup = us[scalar_idx] as f64 / us[i].max(1) as f64;
            println!("{:<8}{:>12}{:>9.2}x{:>10}", name, us[i], speedup, eq);
        }
        assert!(us[scalar_idx] > 0, "scalar 计时异常");
    }

    /// 强制选路的"不支持"告警**必须只打一次**：
    /// 三个调用点（地形 morph 每级 / 视锥剔除每段 / 冲击波每帧）都是每帧路径，
    /// 而"强制档位不受支持"是恒定条件 ⇒ 不闩住就是每帧十几行日志。
    #[test]
    fn forced_simd_warning_is_latched_to_once() {
        let _ = warn_forced_simd_unsupported("test-path");
        assert!(
            !warn_forced_simd_unsupported("test-path"),
            "第二次必须被闩住 —— 否则每帧刷屏（这条红了说明 OnceLock 没了）"
        );
    }

    /// 🔴 **极小有限正半径不得产生 NaN**（2026-10-20 第 16 批复核第 3 条）：
    /// `radius = 1e-20` 满足 `radius > 0`，但 `1/(r*r)` 溢出 +inf，爆心处 `inf*0 = NaN`。
    /// 反向验证：把入口守卫改回只判 `!(radius > 0.0) || amplitude == 0.0` ⇒ 本判据红。
    #[test]
    fn tiny_positive_radius_never_produces_nan() {
        let points = [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let mut out = [0.0f32; 2];
        let _ = shockwave_pressure([0.0, 0.0, 0.0], 1e-20, 100.0, &points, &mut out);
        assert!(
            out.iter().all(|v| v.is_finite()),
            "1e-20 半径下产生了 NaN/Inf: {out:?}"
        );
        // 正对照：正常半径仍产生非零场（别把整条路径关掉）
        let _ = shockwave_pressure([0.0, 0.0, 0.0], 10.0, 100.0, &points, &mut out);
        assert!(out[0] > 0.0 && out.iter().all(|v| v.is_finite()));
    }
}
