// 由 src/engine/renderer.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

impl Renderer {
    /// Gribb–Hartmann：从 proj*view 提取 6 个视锥平面（法线朝内、归一化）
    ///
    /// 公式来源：G. Gribb, K. Hartmann, "Fast Extraction of Viewing Frustum
    /// Planes from the World-View-Projection Matrix" (2001)。
    /// 平面系数来自 M 的行向量组合：左=r3+r0、右=r3−r0、下=r3+r1、上=r3−r1；
    /// Vulkan NDC z∈[0,1]，故近=r2、远=r3−r2。内部满足 dot(n,c)+d ≥ 0。
    pub(crate) fn extract_frustum_planes(
        view: glam::Mat4,
        proj: glam::Mat4,
    ) -> [[f32; 4]; 6] {
        Self::extract_frustum_planes_from(proj * view)
    }
    /// 与 `extract_frustum_planes` 同一套数学，但直接吃**已相乘**的矩阵。
    ///
    /// 加它的理由：阴影 pass 需要的是**光源**视锥（`light_data.shadow.light_view_proj`），
    /// 而那一条路径上只有乘积、没有分开的 view/proj。把平面提取收敛到一处，
    /// 比在阴影 pass 里手抄一遍 6 个平面的符号组合安全 —— 抄错一个符号就是
    /// "影子随机缺一块"，且不报任何错。
    pub(crate) fn extract_frustum_planes_from(m4: glam::Mat4) -> [[f32; 4]; 6] {
        let m = m4.to_cols_array_2d(); // m[col][row]
        let row = |i: usize| [m[0][i], m[1][i], m[2][i], m[3][i]];
        let r0 = row(0);
        let r1 = row(1);
        let r2 = row(2);
        let r3 = row(3);

        let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
        let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
        let normalize = |p: [f32; 4]| {
            let len = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
            [p[0] / len, p[1] / len, p[2] / len, p[3] / len]
        };

        [
            normalize(add(r3, r0)), // 左
            normalize(sub(r3, r0)), // 右
            normalize(add(r3, r1)), // 下
            normalize(sub(r3, r1)), // 上
            normalize(r2),          // 近
            normalize(sub(r3, r2)), // 远
        ]
    }
    /// 标量视锥剔除（回退路径）：对每个实例判 6 平面，d = dot(n,c)+d，
    /// 任一平面 d < -r 即剔除；全部平面 d >= -r 才可见。
    pub(crate) fn cull_spheres_scalar(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        for i in 0..cx.len() {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[i] + p[1] * cy[i] + p[2] * cz[i] + p[3];
                if d < -radii[i] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(i as u32);
            }
        }
    }
    /// AVX2 批量视锥剔除：8 实例/批（256 位 8×f32），6 平面点积全部向量化。
    /// 与标量版逐位一致：非 FMA，累加顺序严格 ((nx*x+ny*y)+nz*z)+d，
    /// 比较 d >= -r 得保留掩码并按实例序输出，无 NaN 输入（全部有限数）。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    pub(crate) unsafe fn cull_spheres_avx2(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        use std::arch::x86_64::*;
        let n = cx.len();
        debug_assert_eq!(n, cy.len());
        debug_assert_eq!(n, cz.len());
        debug_assert_eq!(n, radii.len());

        let mut i = 0usize;
        while i + 8 <= n {
            let xv = _mm256_loadu_ps(cx.as_ptr().add(i));
            let yv = _mm256_loadu_ps(cy.as_ptr().add(i));
            let zv = _mm256_loadu_ps(cz.as_ptr().add(i));
            let rv = _mm256_loadu_ps(radii.as_ptr().add(i));
            // 可见掩码：初始全 1，任一平面剔除则清零
            let mut vis = _mm256_castsi256_ps(_mm256_set1_epi32(-1));
            let neg_r = _mm256_sub_ps(_mm256_setzero_ps(), rv);
            for p in planes {
                let nx = _mm256_set1_ps(p[0]);
                let ny = _mm256_set1_ps(p[1]);
                let nz = _mm256_set1_ps(p[2]);
                let pd = _mm256_set1_ps(p[3]);
                // d = ((nx*x + ny*y) + nz*z) + pd，与标量加法顺序一致（无 FMA）
                let d = _mm256_add_ps(
                    _mm256_add_ps(
                        _mm256_add_ps(_mm256_mul_ps(nx, xv), _mm256_mul_ps(ny, yv)),
                        _mm256_mul_ps(nz, zv),
                    ),
                    pd,
                );
                // 保留条件 d >= -r（NaN 不可能出现，有序比较安全）
                let keep = _mm256_cmp_ps(d, neg_r, _CMP_GE_OQ);
                vis = _mm256_and_ps(vis, keep);
            }
            let mask = _mm256_movemask_ps(vis) as u32;
            for k in 0..8u32 {
                if mask & (1 << k) != 0 {
                    out.push((i + k as usize) as u32);
                }
            }
            i += 8;
        }
        // 尾部不足 8 个走标量
        for j in i..n {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[j] + p[1] * cy[j] + p[2] * cz[j] + p[3];
                if d < -radii[j] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(j as u32);
            }
        }
    }
    /// AVX-512 批量视锥剔除：16 实例/批（512 位 16×f32），6 平面点积全部向量化。
    /// 与标量版逐位一致：非 FMA，累加顺序严格 ((nx*x+ny*y)+nz*z)+d，
    /// 比较 d >= -r 得 16 位掩码并按实例序输出，无 NaN 输入（全部有限数）。
    /// 适用 Zen4/Zen5（7000/9000 系）原生 512 位单元，功耗增量可忽略。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx512f")]
    pub(crate) unsafe fn cull_spheres_avx512(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        use std::arch::x86_64::*;
        let n = cx.len();
        debug_assert_eq!(n, cy.len());
        debug_assert_eq!(n, cz.len());
        debug_assert_eq!(n, radii.len());

        let mut i = 0usize;
        while i + 16 <= n {
            let xv = _mm512_loadu_ps(cx.as_ptr().add(i));
            let yv = _mm512_loadu_ps(cy.as_ptr().add(i));
            let zv = _mm512_loadu_ps(cz.as_ptr().add(i));
            let rv = _mm512_loadu_ps(radii.as_ptr().add(i));
            // 可见掩码：初始全 1，任一平面剔除则清零
            let mut vis: __mmask16 = 0xFFFF;
            let neg_r = _mm512_sub_ps(_mm512_setzero_ps(), rv);
            for p in planes {
                let nx = _mm512_set1_ps(p[0]);
                let ny = _mm512_set1_ps(p[1]);
                let nz = _mm512_set1_ps(p[2]);
                let pd = _mm512_set1_ps(p[3]);
                // d = ((nx*x + ny*y) + nz*z) + pd，与标量加法顺序一致（无 FMA）
                let d = _mm512_add_ps(
                    _mm512_add_ps(
                        _mm512_add_ps(_mm512_mul_ps(nx, xv), _mm512_mul_ps(ny, yv)),
                        _mm512_mul_ps(nz, zv),
                    ),
                    pd,
                );
                // 保留条件 d >= -r（NaN 不可能出现，有序比较安全）
                let keep = _mm512_cmp_ps_mask(d, neg_r, _CMP_GE_OQ);
                vis &= keep;
            }
            for k in 0..16u32 {
                if vis & (1 << k) != 0 {
                    out.push((i + k as usize) as u32);
                }
            }
            i += 16;
        }
        // 尾部不足 16 个走标量
        for j in i..n {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[j] + p[1] * cy[j] + p[2] * cz[j] + p[3];
                if d < -radii[j] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(j as u32);
            }
        }
    }
    /// AVX（非 AVX2，第 3/4 代酷睿与初代锐龙）批量剔除：8 实例/批（256 位 8×f32）。
    /// 与标量逐位一致（非 FMA 累加顺序相同）；浮点 add/mul/cmp 在 AVX 即已具备，
    /// 无 AVX2 的 FMA/gather 需求，故可独立成档。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx")]
    pub(crate) unsafe fn cull_spheres_avx(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        use std::arch::x86_64::*;
        let n = cx.len();
        debug_assert_eq!(n, cy.len());
        debug_assert_eq!(n, cz.len());
        debug_assert_eq!(n, radii.len());

        let mut i = 0usize;
        while i + 8 <= n {
            let xv = _mm256_loadu_ps(cx.as_ptr().add(i));
            let yv = _mm256_loadu_ps(cy.as_ptr().add(i));
            let zv = _mm256_loadu_ps(cz.as_ptr().add(i));
            let rv = _mm256_loadu_ps(radii.as_ptr().add(i));
            let mut vis = _mm256_castsi256_ps(_mm256_set1_epi32(-1));
            let neg_r = _mm256_sub_ps(_mm256_setzero_ps(), rv);
            for p in planes {
                let nx = _mm256_set1_ps(p[0]);
                let ny = _mm256_set1_ps(p[1]);
                let nz = _mm256_set1_ps(p[2]);
                let pd = _mm256_set1_ps(p[3]);
                let d = _mm256_add_ps(
                    _mm256_add_ps(
                        _mm256_add_ps(_mm256_mul_ps(nx, xv), _mm256_mul_ps(ny, yv)),
                        _mm256_mul_ps(nz, zv),
                    ),
                    pd,
                );
                let keep = _mm256_cmp_ps(d, neg_r, _CMP_GE_OQ);
                vis = _mm256_and_ps(vis, keep);
            }
            let mask = _mm256_movemask_ps(vis) as u32;
            for k in 0..8u32 {
                if mask & (1 << k) != 0 {
                    out.push((i + k as usize) as u32);
                }
            }
            i += 8;
        }
        // 尾部不足 8 个走标量
        for j in i..n {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[j] + p[1] * cy[j] + p[2] * cz[j] + p[3];
                if d < -radii[j] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(j as u32);
            }
        }
    }
    /// SSE4.2（2008 年后所有 Intel/AMD 消费级）批量剔除：4 实例/批（128 位 4×f32）。
    /// 与标量逐位一致（非 FMA 累加顺序相同）；比标量约 2-3×，覆盖无 AVX 的老平台。
    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "sse4.2")]
    pub(crate) unsafe fn cull_spheres_sse(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        use std::arch::x86_64::*;
        let n = cx.len();
        debug_assert_eq!(n, cy.len());
        debug_assert_eq!(n, cz.len());
        debug_assert_eq!(n, radii.len());

        let mut i = 0usize;
        while i + 4 <= n {
            let xv = _mm_loadu_ps(cx.as_ptr().add(i));
            let yv = _mm_loadu_ps(cy.as_ptr().add(i));
            let zv = _mm_loadu_ps(cz.as_ptr().add(i));
            let rv = _mm_loadu_ps(radii.as_ptr().add(i));
            let mut vis = _mm_castsi128_ps(_mm_set1_epi32(-1));
            let neg_r = _mm_sub_ps(_mm_setzero_ps(), rv);
            for p in planes {
                let nx = _mm_set1_ps(p[0]);
                let ny = _mm_set1_ps(p[1]);
                let nz = _mm_set1_ps(p[2]);
                let pd = _mm_set1_ps(p[3]);
                let d = _mm_add_ps(
                    _mm_add_ps(
                        _mm_add_ps(_mm_mul_ps(nx, xv), _mm_mul_ps(ny, yv)),
                        _mm_mul_ps(nz, zv),
                    ),
                    pd,
                );
                let keep = _mm_cmp_ps(d, neg_r, _CMP_GE_OQ);
                vis = _mm_and_ps(vis, keep);
            }
            let mask = _mm_movemask_ps(vis) as u32;
            for k in 0..4u32 {
                if mask & (1 << k) != 0 {
                    out.push((i + k as usize) as u32);
                }
            }
            i += 4;
        }
        // 尾部不足 4 个走标量
        for j in i..n {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[j] + p[1] * cy[j] + p[2] * cz[j] + p[3];
                if d < -radii[j] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(j as u32);
            }
        }
    }
    /// NEON（AArch64，Apple Silicon / Android / 高通 X Elite 通用）批量剔除：
    /// 4 实例/批（128 位 4×f32）。与标量逐位一致（非 FMA 累加顺序相同）；
    /// Apple Silicon 的 SIMD 即标准 NEON（AMX 为私有协处理器，SVE 苹果不支持）。
    #[cfg(target_arch = "aarch64")]
    #[target_feature(enable = "neon")]
    pub(crate) unsafe fn cull_spheres_neon(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        use std::arch::aarch64::*;
        let n = cx.len();
        debug_assert_eq!(n, cy.len());
        debug_assert_eq!(n, cz.len());
        debug_assert_eq!(n, radii.len());

        let mut i = 0usize;
        while i + 4 <= n {
            let xv = vld1q_f32(cx.as_ptr().add(i));
            let yv = vld1q_f32(cy.as_ptr().add(i));
            let zv = vld1q_f32(cz.as_ptr().add(i));
            let rv = vld1q_f32(radii.as_ptr().add(i));
            // 可见掩码：初始全 1（u32 lane），任一平面剔除则清零
            let mut vis = vdupq_n_u32(0xFFFF_FFFF);
            let neg_r = vsubq_f32(vdupq_n_f32(0.0), rv);
            for p in planes {
                let nx = vdupq_n_f32(p[0]);
                let ny = vdupq_n_f32(p[1]);
                let nz = vdupq_n_f32(p[2]);
                let pd = vdupq_n_f32(p[3]);
                // d = ((nx*x + ny*y) + nz*z) + pd，与标量加法顺序一致（无 FMA）
                let d = vaddq_f32(
                    vaddq_f32(
                        vaddq_f32(vmulq_f32(nx, xv), vmulq_f32(ny, yv)),
                        vmulq_f32(nz, zv),
                    ),
                    pd,
                );
                // 保留条件 d >= -r（NaN 不可能出现）
                let keep = vcgeq_f32(d, neg_r);
                vis = vandq_u32(vis, keep);
            }
            // 提取 4 位可见掩码（每 lane 全 1/全 0，取最低位）
            let mask = (vgetq_lane_u32(vis, 0) & 1)
                | ((vgetq_lane_u32(vis, 1) & 1) << 1)
                | ((vgetq_lane_u32(vis, 2) & 1) << 2)
                | ((vgetq_lane_u32(vis, 3) & 1) << 3);
            for k in 0..4u32 {
                if mask & (1 << k) != 0 {
                    out.push((i + k as usize) as u32);
                }
            }
            i += 4;
        }
        // 尾部不足 4 个走标量
        for j in i..n {
            let mut visible = true;
            for p in planes {
                let d = p[0] * cx[j] + p[1] * cy[j] + p[2] * cz[j] + p[3];
                if d < -radii[j] {
                    visible = false;
                    break;
                }
            }
            if visible {
                out.push(j as u32);
            }
        }
    }
    /// 每帧视锥剔除 + 距离 LOD 分档：
    /// 设置世界障碍 marker（关卡切换时由 main.rs 调用；容量截断到 MAX_MARKER_INSTANCES）
    /// **"静态世界障碍的内容变没变"的判据**（纯函数：可单测，不必造 `Renderer`）。
    ///
    /// 🔴 `stored_static_len` 是**静态前缀**的长度，**不是** `stored.len()`。
    /// 两者在"场上有弹孔"时必然不等 —— 那正是这条判据存在的理由，
    /// 详见 `set_world_markers` 里的说明。
    ///
    /// `zip` 会在较短的一侧停下 ⇒ 拿 `stored`（可能更长，尾部是弹孔）去 zip
    /// `incoming[..n]` 正好只比前 n 项，动态那一段不参与比较
    /// （它的变化由 `append_markers` 自己升版本负责）。
    pub(crate) fn world_markers_unchanged(
        incoming: &[WorldMarker],
        stored: &[InstanceData],
        stored_static_len: usize,
    ) -> bool {
        let n = incoming.len().min(MAX_MARKER_SLOTS as usize);
        n == stored_static_len
            && incoming[..n].iter().zip(stored.iter()).all(|(m, inst)| {
                m.tint == inst.tint && m.model.to_cols_array() == inst.model
            })
    }

    pub(crate) fn set_world_markers(&mut self, markers: &[WorldMarker]) {
        let n = markers.len().min(MAX_MARKER_SLOTS as usize);
        // 🔴 **内容没变就不重建、也不升版本**（2026-10-13）：上游每帧都会重新构造一份
        // 内容相同的列表（静态城市场景障碍 ~1789 件），而重建 + 上传实测 190~570µs。
        // 判据是"内容比较"而不是"调用次数" —— 调用次数每帧都在涨，没有区分度。
        // 🔴 **比的是"静态前缀"的长度，不是整表的长度**（2026-10-15，外部复核指出，已确认）：
        //
        // 原来写的是 `n == self.markers.len()`。而同一帧紧随其后的 `append_markers`
        // （`lib.rs` 里两句相邻）会把**弹孔**追加到 `self.markers` 表尾 ⇒
        // 只要场上有 ≥1 个弹孔，下一帧 `self.markers.len()` = `静态数 + 弹孔数`，
        // 与这里的 `n`（纯静态件数）**恒不相等** ⇒ `same` 恒假 ⇒
        //   · 每帧清空重建 1789 件；
        //   · `markers_version` 每帧自增 **2** 次；
        //   · `upload_markers` 的 `slot_version == markers_version` 也恒不通过
        //     ⇒ 退回每帧全量拷贝上传（正是当初要省掉的那 190~570µs）。
        //
        // 弹孔寿命 30s ⇒ **开一枪打在墙上，之后 30 秒每帧都全量上传**。
        // ⇒ 2026-10-13 报的 `mk_up_us 190~570 → 0` **只在纯跑图不开火时成立**。
        //
        // 判据仍然只看**前缀**：`zip` 会在较短的一侧停下，所以拿 `self.markers`
        // （可能更长）去 zip `markers[..n]` 正好只比前 n 项 —— 动态那一段不参与比较，
        // 它的变化由 `append_markers` 自己升版本负责。
        if Self::world_markers_unchanged(markers, &self.markers, self.world_marker_len) {
            return;
        }
        self.markers.clear();
        self.markers.extend(markers[..n].iter().map(|m| InstanceData {
            model: m.model.to_cols_array(),
            tint: m.tint,
        }));
        // 记住静态前缀长度 —— 下一次判据要用它，而不是重建后的 `self.markers.len()`
        // （后者此刻恰好等于 n，但随后就会被 `append_markers` 改掉）。
        self.world_marker_len = n;
        self.markers_version = self.markers_version.wrapping_add(1);
    }
    /// 追加一批世界 marker（弹孔等每帧变化的实例），容量仍截断到 `MAX_MARKER_INSTANCES`。
    ///
    /// 与 `set_world_markers` 分开的理由是 **PT 场景不吃这一批**：弹孔每次开枪都变，
    /// 混进 `pt_set_scene_markers` 会让 BLAS 指纹每帧判"场景变了"而重建，
    /// 还会白占 PT 盒容量（`PT_MAX_BOXES`）。
    /// **渲染器消费 SceneView 的唯一入口**（引擎化 P1b）。
    ///
    /// 渲染器不认识 `Scene`/`EntityId`/`Transform` —— 只认快照里的 `model` 与 `tint`。
    /// 这条边界就是"把游戏和引擎分开"的落点：以后编辑器、关卡预览、AI 生成的场景
    /// 都走同一条路，渲染器不用为它们各写一份。
    ///
    /// 实现上复用 marker 批次（同一个实例槽位、同一个管线），因此这条路径**不新增 draw call**；
    /// 代价是场景实体与 marker 共享 `MAX_MARKER_INSTANCES` 上限（超了会被截断并告警）。
    pub(crate) fn append_scene_view(&mut self, view: &crate::engine::scene_view::SceneView) {
        if view.is_empty() {
            return;
        }
        let before = self.markers.len();
        for it in &view.items {
            let room = (MAX_MARKER_SLOTS as usize).saturating_sub(self.markers.len());
            if room == 0 {
                log::warn!(
                    "scene_view: marker 槽位已满，丢弃 {} 个场景实体",
                    view.len() - (self.markers.len() - before)
                );
                break;
            }
            self.markers.push(InstanceData {
                model: it.model.to_cols_array(),
                tint: it.tint,
            });
        }
        if self.markers.len() != before {
            // 同 `append_markers`：不升版本就不会重新上传。
            self.markers_version = self.markers_version.wrapping_add(1);
        }
    }

    pub(crate) fn append_markers(&mut self, extra: &[WorldMarker]) {
        let room = (MAX_MARKER_SLOTS as usize).saturating_sub(self.markers.len());
        let take = extra.len().min(room);
        if take == 0 {
            return;
        }
        self.markers
            .extend(extra[..take].iter().map(|m| InstanceData {
                model: m.model.to_cols_array(),
                tint: m.tint,
            }));
        // ⚠️ **必须升版本**：否则 `upload_markers` 会因为"槽位已是当前版本"而跳过上传，
        // 弹孔/动态 marker 就永远不上屏。
        self.markers_version = self.markers_version.wrapping_add(1);
    }
    /// 每帧上传世界障碍 marker 到实例 buffer 的 MARKER_SLOT_BASE 之后区域
    /// （跳过 65536 identity slot，见 MARKER_SLOT_BASE 注释），返回 (近档, 远档) 计数。
    /// marker 数量**不小**（全城实测 ~1789 件，容量 `MAX_MARKER_INSTANCES`=8192），
    /// 但历史上不做视锥剔除，只按距离分近/远档；且当前 `near_sq = f32::MAX`
    /// ⇒ 远档恒空（障碍 marker 恒走近档立方体，见下方 `upload_markers`）。
    pub(crate) fn upload_markers(&mut self, cam_pos: glam::Vec3) -> (u32, u32) {
        let slot = match self.instance_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => return (0, 0),
        };
        let stride = std::mem::size_of::<InstanceData>();
        // 🔴 **内容未变且本槽位已写过这个版本 ⇒ 跳过搬运**（2026-10-13）。
        // 障碍 marker 是静态的，每帧重传那 ~1789 件（143KB）实测要 190~570µs。
        // 判据必须**按槽位**看（`marker_slot_version[slot] == markers_version`）：
        // 缓冲按在飞帧槽位分开，只看全局版本会在"版本升了但本槽还没写"时跳过 ⇒ 那一帧用旧数据。
        // 两条路径（mesh / 非 mesh）在 `near_sq = f32::MAX` 下都返回 `(count, 0)`，故可共用这个早退。
        let slot_idx = self.current_frame.min(self.marker_slot_version.len() - 1);
        // UR-16：marker 区只剩 MAX_MARKER_SLOTS 槽（最后一格是 chunk）；越界路径也在这里兜底截断。
        debug_assert!(
            self.markers.len() <= MAX_MARKER_SLOTS as usize,
            "markers 超过 MAX_MARKER_SLOTS（会覆盖 CHUNK_INSTANCE_INDEX）"
        );
        let marker_count = (self.markers.len() as u32).min(MAX_MARKER_SLOTS);
        if marker_count > 0 && self.marker_slot_version[slot_idx] == self.markers_version {
            return (marker_count, 0);
        }
        self.marker_slot_version[slot_idx] = self.markers_version;
        if self.mesh_enabled {
            // mesh 路径：不做近/远压缩，顺序写槽位（几何由 shader 按距离自选）。
            // 返回 (count, 0)：计数仍供 draw 范围与性能日志使用。
            let count = self.markers.len() as u32;
            for (i, inst) in self.markers.iter().take(marker_count as usize).enumerate() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((MARKER_SLOT_BASE + i as u32) as usize) * stride),
                        stride,
                    );
                }
            }
            return (count, 0);
        }
        // 近/远档分界距离随画质预设变化（Medium 与原 LOD_DISTANCE 一致）。
        // 障碍 marker 恒走近档立方体：远档十字 quad 俯视呈"方块贴图+缝隙"（用户反馈）。
        let near_sq = f32::MAX;
        let mut near_count = 0u32;
        // 近档先写（base..base+near-1），远档紧随（base+near..），两遍遍历避免槽位交错
        for inst in self.markers.iter().take(marker_count as usize) {
            let dx = inst.model[12] - cam_pos.x;
            let dy = inst.model[13] - cam_pos.y;
            let dz = inst.model[14] - cam_pos.z;
            if dx * dx + dy * dy + dz * dz < near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((MARKER_SLOT_BASE + near_count) as usize) * stride),
                        stride,
                    );
                }
                near_count += 1;
            }
        }
        let mut far_count = 0u32;
        for inst in self.markers.iter().take(marker_count as usize) {
            let dx = inst.model[12] - cam_pos.x;
            let dy = inst.model[13] - cam_pos.y;
            let dz = inst.model[14] - cam_pos.z;
            if dx * dx + dy * dy + dz * dz >= near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(
                            ((MARKER_SLOT_BASE + near_count + far_count) as usize) * stride,
                        ),
                        stride,
                    );
                }
                far_count += 1;
            }
        }
        (near_count, far_count)
    }
    /// 设置自发光实体（爆炸闪光等；每帧由 main.rs 传入，容量截断到 MAX_EMISSIVE_INSTANCES）
    pub(crate) fn set_emissive_markers(&mut self, markers: &[WorldMarker]) {
        self.emissive_markers = markers
            .iter()
            .take(MAX_EMISSIVE_INSTANCES as usize)
            .map(|m| InstanceData {
                model: m.model.to_cols_array(),
                tint: m.tint,
            })
            .collect();
    }
    /// 每帧上传自发光实体到实例 buffer 的 EMISSIVE_SLOT_BASE 之后区域，返回 (近档, 远档) 计数。
    /// 与 marker 同构：量小不剔除，仅按距离分近/远档（shader 侧 flat+fade>1 直出自发光色）。
    pub(crate) fn upload_emissive(&mut self, cam_pos: glam::Vec3) -> (u32, u32) {
        let slot = match self.instance_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => return (0, 0),
        };
        let stride = std::mem::size_of::<InstanceData>();
        if self.mesh_enabled {
            let count = self.emissive_markers.len() as u32;
            for (i, inst) in self.emissive_markers.iter().enumerate() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((EMISSIVE_SLOT_BASE + i as u32) as usize) * stride),
                        stride,
                    );
                }
            }
            return (count, 0);
        }
        let near_sq = quality_params(self.quality).instance_lod_distance;
        let near_sq = near_sq * near_sq;
        let mut near_count = 0u32;
        for inst in &self.emissive_markers {
            let dx = inst.model[12] - cam_pos.x;
            let dy = inst.model[13] - cam_pos.y;
            let dz = inst.model[14] - cam_pos.z;
            if dx * dx + dy * dy + dz * dz < near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((EMISSIVE_SLOT_BASE + near_count) as usize) * stride),
                        stride,
                    );
                }
                near_count += 1;
            }
        }
        let mut far_count = 0u32;
        for inst in &self.emissive_markers {
            let dx = inst.model[12] - cam_pos.x;
            let dy = inst.model[13] - cam_pos.y;
            let dz = inst.model[14] - cam_pos.z;
            if dx * dx + dy * dy + dz * dz >= near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(
                            ((EMISSIVE_SLOT_BASE + near_count + far_count) as usize) * stride,
                        ),
                        stride,
                    );
                }
                far_count += 1;
            }
        }
        (near_count, far_count)
    }
    /// 设置 NPC 士兵可视化（由 main.rs 传入全部 NPC 的位置/朝向/配色/动画态；
    /// 18 段/人（尸体 15 段 = 14 段人体 + 枪）展开存入 npc_parts，总段数截断到 MAX_NPC_INSTANCES）
    /// NPC 段数触顶时的**一次性**告警（2026-09-14）。
    ///
    /// 背景：`set_npc_visuals` / `set_dead_bodies` 里各有一处
    /// `if len < MAX_NPC_INSTANCES { push }`，超容时**静默丢弃** ——
    /// 不崩、不报 VUID，画面上只是"少了几个兵"。这就是未结案 #12 那一类失败模式
    /// （"溢出静默丢弃"），而它正是最难查的：没有任何东西告诉你人少了。
    ///
    /// 容量本身够用（`MAX_NPC_INSTANCES = 3072`，128v128 + 尸体实测峰值 2220），
    /// 所以这条**正常情况下永不触发**。它存在的意义是：一旦触发，
    /// 排查的人能立刻定位到"触顶"，而不必去怀疑剔除矩阵 / 模型 / 取景。
    ///
    /// 用闩而不是每次都记：这两个函数每帧都跑，每帧刷日志会把真正有用的行淹掉。
    pub(crate) fn warn_npc_cap_once(&mut self) {
        if self.npc_cap_warned {
            return;
        }
        self.npc_cap_warned = true;
        log::warn!(
            "npc: 段数触顶 MAX_NPC_INSTANCES={} (box={} cyl={} sph={}) => 超出部分被静默丢弃，场景里会少人",
            MAX_NPC_INSTANCES,
            self.npc_box_parts.len(),
            self.npc_cyl_parts.len(),
            self.npc_sph_parts.len()
        );
    }
    /// 每帧把 `soldier_parts` 写进实例缓冲的士兵区。返回实际写入数。
    ///
    /// **超出容量的部分直接不写**（并由调用方计数），**绝不越界** ——
    /// 越界写实例 storage buffer 的后果是驱动静默返回全零、几何塌成一点（铁律 B）。
    pub(crate) fn upload_soldiers(&mut self) -> u32 {
        self.soldier_drawn = 0;
        if self.soldier_vertex_count == 0 || self.soldier_parts.is_empty() {
            return 0;
        }
        let slot = match self.instance_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => return 0,
        };
        let stride = std::mem::size_of::<InstanceData>();
        let n = self.soldier_parts.len().min(MAX_SOLDIER_INSTANCES as usize);
        for (i, inst) in self.soldier_parts.iter().take(n).enumerate() {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    inst as *const InstanceData as *const u8,
                    slot.add((SOLDIER_INSTANCE_BASE as usize + i) * stride),
                    stride,
                );
            }
        }
        self.soldier_drawn = n as u32;
        self.soldier_parts.clear();
        self.soldier_drawn
    }
    /// 每帧上传 NPC 士兵段到实例 buffer 的 NPC_SLOT_BASE 之后区域，
    /// 仿照 upload_markers 按距离分近/远档（不剔除，仅距离分档），返回 (近档, 远档) 计数。
    /// 上传 NPC 三几何区（盒/圆柱/球），每区按距离分近/远档。
    /// 返回 ((盒 near,far),(圆柱 near,far),(球 near,far))。
    pub(crate) fn upload_npcs(
        &mut self,
        cam_pos: glam::Vec3,
    ) -> ((u32, u32), (u32, u32), (u32, u32)) {
        let slot = match self.instance_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => return ((0, 0), (0, 0), (0, 0)),
        };
        let stride = std::mem::size_of::<InstanceData>();
        if self.mesh_enabled {
            // mesh 路径：全量上传（无分档），计数 = 各组长度
            for (i, inst) in self.npc_box_parts.iter().enumerate() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((NPC_SLOT_BASE + i as u32) as usize) * stride),
                        stride,
                    );
                }
            }
            for (i, inst) in self.npc_cyl_parts.iter().enumerate() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((NPC_CYL_SLOT_BASE + i as u32) as usize) * stride),
                        stride,
                    );
                }
            }
            for (i, inst) in self.npc_sph_parts.iter().enumerate() {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((NPC_SPH_SLOT_BASE + i as u32) as usize) * stride),
                        stride,
                    );
                }
            }
            return (
                (self.npc_box_parts.len() as u32, 0),
                (self.npc_cyl_parts.len() as u32, 0),
                (self.npc_sph_parts.len() as u32, 0),
            );
        }
        // 近/远档分界距离随画质预设变化（与 marker/实例场同源）
        let near_sq = quality_params(self.quality).instance_lod_distance;
        let near_sq = near_sq * near_sq;
        let cam = glam::Vec3::new(cam_pos.x, cam_pos.y, cam_pos.z);
        let box_zone = Self::upload_zone_rel(&self.npc_box_parts, NPC_SLOT_BASE, near_sq, slot, stride, cam);
        let cyl_zone = Self::upload_zone_rel(&self.npc_cyl_parts, NPC_CYL_SLOT_BASE, near_sq, slot, stride, cam);
        let sph_zone = Self::upload_zone_rel(&self.npc_sph_parts, NPC_SPH_SLOT_BASE, near_sq, slot, stride, cam);
        (box_zone, cyl_zone, sph_zone)
    }
    /// 相对相机位置的分档上传（模型平移列 - 相机位置）
    pub(crate) fn upload_zone_rel(
        parts: &[InstanceData],
        base: u32,
        near_sq: f32,
        slot: *mut u8,
        stride: usize,
        cam: glam::Vec3,
    ) -> (u32, u32) {
        let mut near_count = 0u32;
        for inst in parts {
            let dx = inst.model[12] - cam.x;
            let dy = inst.model[13] - cam.y;
            let dz = inst.model[14] - cam.z;
            if dx * dx + dy * dy + dz * dz < near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((base + near_count) as usize) * stride),
                        stride,
                    );
                }
                near_count += 1;
            }
        }
        let mut far_count = 0u32;
        for inst in parts {
            let dx = inst.model[12] - cam.x;
            let dy = inst.model[13] - cam.y;
            let dz = inst.model[14] - cam.z;
            if dx * dx + dy * dy + dz * dz >= near_sq {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        slot.add(((base + near_count + far_count) as usize) * stride),
                        stride,
                    );
                }
                far_count += 1;
            }
        }
        (near_count, far_count)
    }
    /// 每帧视锥剔除 + 距离 LOD 分档（多核并行）：
    /// 可见实例按 [近档][远档] 连续压缩上传到当前帧 slot，返回 (near, far)。
    ///
    /// 并行结构（`cpu::scene_pool()`：AMD 绑首簇 CCD0、Intel 仅 P-core，与渲染主线程
    /// 同簇，杜绝跨 CCD 访问与 E-core 调度；渲染线程不固定 1-2 核——池与主线程同绑整簇
    /// 集合，由 OS 调度器把渲染侧工作分给集合内空闲率最高的核）：
    /// - 阶段 A：按段并行剔除（每段走 SIMD 选路，见 cull_spheres_dispatch），
    ///   可见全局索引写入 `culled_scratch` 对应段，同时统计各段近/远档计数；
    /// - 前缀和（串行，段数 ≤ 9，微秒级）：算出每段近/远档在 slot 中的写入起点；
    /// - 阶段 B：按段并行把 80B 实例拷贝到 slot 压缩偏移（段内近档在前、远档随后）。
    pub(crate) fn cull_and_upload(
        &mut self,
        view: glam::Mat4,
        proj: glam::Mat4,
        cam_pos: glam::Vec3,
    ) -> (u32, u32) {
        let planes = Self::extract_frustum_planes(view, proj);
        let near_sq = quality_params(self.quality).instance_lod_distance;
        let near_sq = near_sq * near_sq;
        let stride = std::mem::size_of::<InstanceData>();
        let slot = match self.instance_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => return (0, 0),
        };

        // 池大小（调用线程参与首段 → 并发 = workers+1）；段计数数组按需建一次
        let pool = crate::engine::cpu::scene_pool();
        // 段数硬夹 `CULL_MAX_SEGMENTS`（下面两张前缀和表是栈上定长数组，见该常量的注释）
        // 🔴 **默认完全绕开线程池**（单段、调用线程自己干）；`RV3D_CULL_PARALLEL=1` 可回退。
        //
        // 依据（2026-10-13 真机交替 A/B，n=8~9/臂 × 3 对，同轮轮转）：
        // ```
        //   第1对  并行 792   串行 778    (-1.8%)
        //   第2对  并行 1267  串行 444    (-65%)
        //   第3对  并行 1213  串行 790    (-35%)
        // ```
        // **串行三对全胜，中位 1213 → 778（-36%，约 -400µs）。**
        //
        // 背景：此前 `cull_us` 一直被当成"逐实例循环"的代价，但实测
        // **实例数减少 56% 只换来 10~13% 的下降**，而 `RV3D_SCENE_WORKERS` 4 vs 1 的加速是**零**
        // ⇒ 那笔时间不在循环里，在**每帧固定开销**上 ——
        // 剔除每帧调 `par_for_each_mut` **两次**（阶段 A/B），每次都要发作业、叫醒 worker、自旋 join。
        // 手机上这套固定成本 ≈ 单段工作量本身，池子白费。
        //
        // ⚠️ `RV3D_SCENE_WORKERS=1` **不是**串行 —— 仍有 1 个 worker 线程 + 主线程 = 2 段，
        //    所以那个开关量不出这件事，必须用本开关。
        // ⚠️ **两条路共用同一份每段实现**（`work_a`/`work_b`）⇒ 结果逐位一致，不是"近似"。
        // ⚠️ 桌面侧未做 A/B（微基准 `cull_parallel_vs_serial_microbench` 可以量）。
        let cull_serial = !crate::syscfg::flag("RV3D_CULL_PARALLEL");
        let nw = if cull_serial {
            1
        } else {
            cull_segment_count(pool.workers())
        };
        if self.seg_near_counts.len() != nw {
            self.seg_near_counts = (0..nw)
                .map(|_| std::sync::atomic::AtomicU32::new(0))
                .collect();
            self.seg_far_counts = (0..nw)
                .map(|_| std::sync::atomic::AtomicU32::new(0))
                .collect();
        }

        // 拆借引用（同一 self 的多字段并行借用；闭包 move 捕获各自引用）
        let cx = &self.instance_center_x;
        let cy = &self.instance_center_y;
        let cz = &self.instance_center_z;
        let radii = &self.instance_radii;
        let instances = &self.instances;
        let seg_near = &self.seg_near_counts;
        let seg_far = &self.seg_far_counts;
        let scratch = &mut self.culled_scratch;

        // 【临时诊断】分段计时：把 cull_us 拆成 视锥测试 / 搬运 两半，
        // 好判断该动哪一半（不重编就能读，`RV3D_CULL_DIAG=1`）。
        let t_a = std::time::Instant::now();
        // ---- 阶段 A：剔除 + 近/远分档计数（段内 SIMD 选路，见 cull_spheres_dispatch）----
        // 每段工作抽成具名闭包，**串行与并行共用同一份实现** ⇒ 两条路结果逐位一致。
        let work_a = |seg: usize, start: usize, seg_slice: &mut [u32]| {
            let end = start + seg_slice.len();
            // 每段局部剔除结果（段实例数为容量上限，可见数通常远小于此）
            let mut local: Vec<u32> = Vec::with_capacity(seg_slice.len());
            Self::cull_spheres_dispatch(
                &cx[start..end],
                &cy[start..end],
                &cz[start..end],
                &radii[start..end],
                &planes,
                &mut local,
            );
            // 段暂存写入全局索引（段内偏移 + 段起点）
            for (k, &li) in local.iter().enumerate() {
                seg_slice[k] = (start + li as usize) as u32;
            }
            // 近/远档计数（与串行版同一距离² 判定，结果一致）
            let mut near = 0u32;
            let mut far = 0u32;
            for &gi in &seg_slice[..local.len()] {
                let inst = &instances[gi as usize];
                let dx = inst.model[12] - cam_pos.x;
                let dy = inst.model[13] - cam_pos.y;
                let dz = inst.model[14] - cam_pos.z;
                if dx * dx + dy * dy + dz * dz < near_sq {
                    near += 1;
                } else {
                    far += 1;
                }
            }
            seg_near[seg].store(near, std::sync::atomic::Ordering::Relaxed);
            seg_far[seg].store(far, std::sync::atomic::Ordering::Relaxed);
        };
        if cull_serial {
            work_a(0, 0, scratch);
        } else {
            // 🔴 用**带段数上限**的版本：`seg_near_counts` 与那两张栈上前缀和表
            // 都只准备了 `nw`（= `cull_segment_count`）那么长，而
            // `par_for_each_mut` 自己按 `worker_count + 1` 切 ⇒ 64 worker 以上的机器上
            // 闭包会收到 `seg = 64` 而数组长 64 ⇒ 越界 panic。
            // ⚠️ 2026-09-22 那次只夹了调用方分配的长度，没夹实际段数 —— 见
            // `par_for_each_mut_capped` 的文档。
            pool.par_for_each_mut_capped(scratch, nw, work_a);
        }

        // 【临时诊断】阶段 A 结束的时刻（搬运从这之后算起）
        let t_b = std::time::Instant::now();

        // ---- 前缀和（串行，段数 ≤ 9，微秒级）：每段近/远档写入起点 ----
        // 表长 = `CULL_MAX_SEGMENTS`，而 `nw` 已由 `cull_segment_count` 夹到同一上限
        // （原来这里是一句 `debug_assert!(nw <= 64)` —— release 里不存在，等于没写）
        let mut near_prefix = [0u32; CULL_MAX_SEGMENTS];
        let mut far_prefix = [0u32; CULL_MAX_SEGMENTS];
        let mut near_total = 0u32;
        let mut far_total = 0u32;
        for w in 0..nw {
            near_prefix[w] = near_total;
            near_total += seg_near[w].load(std::sync::atomic::Ordering::Relaxed);
            far_prefix[w] = far_total;
            far_total += seg_far[w].load(std::sync::atomic::Ordering::Relaxed);
        }

        // ---- 阶段 B：按段并行压缩上传（近档在前、远档随后；段间偏移由前缀和保证互不相交）----
        let slot_ptr = crate::engine::cpu::SendPtr(slot);
        // 同样抽成具名闭包：串行/并行共用（`RV3D_CULL_SERIAL` 见阶段 A 的注释）
        let work_b = |seg: usize, _start: usize, seg_slice: &mut [u32]| {
            let count = (seg_near[seg].load(std::sync::atomic::Ordering::Relaxed)
                + seg_far[seg].load(std::sync::atomic::Ordering::Relaxed))
                as usize;
            let near_off = near_prefix[seg] as usize;
            let far_off = (near_total + far_prefix[seg]) as usize;
            let base = slot_ptr.get();
            let mut near_k = 0usize;
            let mut far_k = 0usize;
            for &gi in &seg_slice[..count] {
                let inst = &instances[gi as usize];
                let dx = inst.model[12] - cam_pos.x;
                let dy = inst.model[13] - cam_pos.y;
                let dz = inst.model[14] - cam_pos.z;
                // SAFETY: base 指向当前帧实例槽（映射内存），偏移由前缀和保证落在槽内
                let dst = unsafe {
                    if dx * dx + dy * dy + dz * dz < near_sq {
                        let d = base.add((near_off + near_k) * stride);
                        near_k += 1;
                        d
                    } else {
                        let d = base.add((far_off + far_k) * stride);
                        far_k += 1;
                        d
                    }
                };
                // SAFETY: 段内近/远档写入游标互不相交；段间偏移由前缀和保证互不相交；
                // par_for_each_mut join 后才返回，slot 在本次调用内不会再被触碰。
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        inst as *const InstanceData as *const u8,
                        dst,
                        stride,
                    );
                }
            }
        };
        if cull_serial {
            work_b(0, 0, scratch);
        } else {
            // 同上：阶段 B 也按 seg 索引（`far_prefix` / `seg_far`）
            pool.par_for_each_mut_capped(scratch, nw, work_b);
        }
        if crate::syscfg::flag("RV3D_CULL_DIAG") {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let n = N.fetch_add(1, Ordering::Relaxed);
            if n % 60 == 0 {
                log::info!(
                    "[cull-diag] 视锥+分档 {}µs  搬运 {}µs  合计 {}µs（visible={} 段数={} 串行={}）",
                    t_b.duration_since(t_a).as_micros(),
                    t_a.elapsed().as_micros().saturating_sub(t_b.duration_since(t_a).as_micros()),
                    t_a.elapsed().as_micros(),
                    near_total + far_total,
                    nw,
                    cull_serial
                );
            }
        }
        (near_total, far_total)
    }
    /// 按运行时指令集选路执行视锥剔除（各档路径与标量逐位一致，非 FMA）：
    /// x86_64：AVX-512（16 实例/批）> AVX2（8）> AVX（8）> SSE4.2（4）> 标量；
    /// aarch64：NEON（4）> 标量；其余平台：标量。
    /// ★ AVX-512 说明：本机 Zen4（8940HX，双 256 单元合并执行 512 位）实测走
    ///   16 实例/批路径；选路统一走 cpu::avx512_enabled()——硬件不支持、
    ///   RV3D_DISABLE_AVX512=1、Intel 11 代（能效差）与 12 代起（大小核）自动禁用回退。
    pub(crate) fn cull_spheres_dispatch(
        cx: &[f32],
        cy: &[f32],
        cz: &[f32],
        radii: &[f32],
        planes: &[[f32; 4]; 6],
        out: &mut Vec<u32>,
    ) {
        // 🔴 安全入口的硬长度不变量（2026-12-15 复核 U-06）：SIMD 内核按 `cx.len()` 裸读
        // 其余三个数组，失配即越界读（UB）；内核里的 `debug_assert_eq!` 在 release 被剔除
        // （本仓 `debug-assertions = false`），不能当守卫。标量路径 `cy[i]` 也只是碰巧 panic。
        assert_eq!(cy.len(), cx.len(), "cull_spheres: cy/cx 不等长");
        assert_eq!(cz.len(), cx.len(), "cull_spheres: cz/cx 不等长");
        assert_eq!(radii.len(), cx.len(), "cull_spheres: radii/cx 不等长");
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
                                Self::cull_spheres_avx512(cx, cy, cz, radii, planes, out);
                            }
                        }
                        "avx2" => {
                            // safety: 上面已确认 avx2 硬件支持
                            unsafe {
                                Self::cull_spheres_avx2(cx, cy, cz, radii, planes, out);
                            }
                        }
                        "avx" => {
                            // safety: 上面已确认 avx 硬件支持
                            unsafe {
                                Self::cull_spheres_avx(cx, cy, cz, radii, planes, out);
                            }
                        }
                        "sse4.2" => {
                            // safety: 上面已确认 sse4.2 硬件支持
                            unsafe {
                                Self::cull_spheres_sse(cx, cy, cz, radii, planes, out);
                            }
                        }
                        _ => Self::cull_spheres_scalar(cx, cy, cz, radii, planes, out),
                    }
                    return;
                }
                // 每帧调用（morph 每级 / 剔除每段）⇒ 走一次性告警，见 `simd::warn_forced_simd_unsupported`
                crate::engine::simd::warn_forced_simd_unsupported(forced);
            }
            if crate::engine::cpu::avx512_enabled() {
                // safety: 上面已运行时检测 AVX-512，CPU 支持才进入该分支
                unsafe {
                    Self::cull_spheres_avx512(cx, cy, cz, radii, planes, out);
                }
            } else if std::is_x86_feature_detected!("avx2") {
                // safety: 上面已运行时检测 AVX2
                unsafe {
                    Self::cull_spheres_avx2(cx, cy, cz, radii, planes, out);
                }
            } else if std::is_x86_feature_detected!("avx") {
                // safety: 上面已运行时检测 AVX
                unsafe {
                    Self::cull_spheres_avx(cx, cy, cz, radii, planes, out);
                }
            } else if std::is_x86_feature_detected!("sse4.2") {
                // safety: 上面已运行时检测 SSE4.2
                unsafe {
                    Self::cull_spheres_sse(cx, cy, cz, radii, planes, out);
                }
            } else {
                Self::cull_spheres_scalar(cx, cy, cz, radii, planes, out);
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            if std::arch::is_aarch64_feature_detected!("neon") {
                // safety: NEON 在 AArch64 是基线特性（此处仍运行时确认）
                unsafe {
                    Self::cull_spheres_neon(cx, cy, cz, radii, planes, out);
                }
            } else {
                Self::cull_spheres_scalar(cx, cy, cz, radii, planes, out);
            }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        {
            Self::cull_spheres_scalar(cx, cy, cz, radii, planes, out);
        }
    }

    /// 把固定上限关节矩阵缓冲全部初始化为单位阵（`MAX_SOLDIER_INSTANCES * MAX_SOLDIER_JOINTS` 格）。
    pub(crate) fn init_joint_buffer_identity(buf: &mut [u8]) {
        let id_cols = glam::Mat4::IDENTITY.to_cols_array();
        let stride = SOLDIER_JOINT_MAT_BYTES;
        let total = buf.len() / stride;
        let id_raw =
            unsafe { std::slice::from_raw_parts(id_cols.as_ptr() as *const u8, stride) };
        for j in 0..total {
            let off = j * stride;
            buf[off..off + stride].copy_from_slice(id_raw);
        }
    }

    /// 把单个士兵的一组骨骼矩阵写入缓冲对应槽位，并用单位阵清零未用到的尾部关节。
    pub(crate) fn write_soldier_joint_slot(
        buf: &mut [u8],
        instance_idx: usize,
        mats: &[glam::Mat4],
    ) {
        if instance_idx >= MAX_SOLDIER_INSTANCES as usize {
            return;
        }
        let joints_cap = MAX_SOLDIER_JOINTS as usize;
        let slot_bytes = joints_cap * SOLDIER_JOINT_MAT_BYTES;
        let base = instance_idx * slot_bytes;
        if base + slot_bytes > buf.len() {
            return;
        }
        let active = mats.len().min(joints_cap);
        if active > 0 {
            let flat = crate::engine::skin::joint_matrix_buffer(&mats[..active]);
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    flat.as_ptr() as *const u8,
                    active * SOLDIER_JOINT_MAT_BYTES,
                )
            };
            buf[base..base + active * SOLDIER_JOINT_MAT_BYTES].copy_from_slice(bytes);
        }
        let id_cols = glam::Mat4::IDENTITY.to_cols_array();
        let id_raw = unsafe {
            std::slice::from_raw_parts(id_cols.as_ptr() as *const u8, SOLDIER_JOINT_MAT_BYTES)
        };
        for j in active..joints_cap {
            let off = base + j * SOLDIER_JOINT_MAT_BYTES;
            buf[off..off + SOLDIER_JOINT_MAT_BYTES].copy_from_slice(id_raw);
        }
    }

    /// 写入整帧士兵骨骼矩阵到单帧槽位缓冲，并把多出的旧实例槽位清零为单位阵。
    pub(crate) fn write_soldier_joints_frame(
        buf: &mut [u8],
        poses: &[&[glam::Mat4]],
        prev_instances: usize,
    ) -> usize {
        let cap = MAX_SOLDIER_INSTANCES as usize;
        let active = poses.len().min(cap);
        for (i, pose) in poses.iter().take(active).enumerate() {
            Self::write_soldier_joint_slot(buf, i, pose);
        }
        let prev = prev_instances.min(cap);
        for i in active..prev {
            Self::write_soldier_joint_slot(buf, i, &[]);
        }
        active
    }

    /// 按固定上限（`SOLDIER_JOINT_BUF_BYTES`）为每个在飞帧分配并持久映射骨骼矩阵存储缓冲。
    pub(crate) fn init_soldier_joint_buffers(&mut self) -> Result<(), String> {
        let size = SOLDIER_JOINT_BUF_BYTES;
        for _ in 0..self.max_frames_in_flight {
            let (buffer, memory) =
                self.create_host_buffer(vk::BufferUsageFlags::STORAGE_BUFFER, size)?;
            let mapped = match unsafe {
                self.device
                    .map_memory(memory, 0, size, vk::MemoryMapFlags::empty())
            } {
                Ok(p) => p,
                Err(e) => {
                    unsafe {
                        self.device.destroy_buffer(buffer, None);
                        self.device.free_memory(memory, None);
                    }
                    return Err(format!("映射骨骼矩阵缓冲失败: {e}"));
                }
            };
            unsafe {
                let slice = std::slice::from_raw_parts_mut(mapped as *mut u8, size as usize);
                Self::init_joint_buffer_identity(slice);
            }
            self.soldier_joint_buffers.push(buffer);
            self.soldier_joint_buffers_memory.push(memory);
            self.soldier_joint_mapped.push(mapped);
        }
        log::info!(
            "soldier-skin: 每飞帧骨骼矩阵存储缓冲就绪（{} 帧 × {} B，关节上限 {}/人）",
            self.max_frames_in_flight,
            size,
            MAX_SOLDIER_JOINTS
        );
        Ok(())
    }

    /// 接收上层推送的逐士兵骨骼变换矩阵（每帧由 `upload_soldier_joints` 消费）。
    pub(crate) fn set_soldier_joint_poses(&mut self, poses: Vec<Vec<glam::Mat4>>) {
        self.soldier_joint_poses = poses;
    }

    /// 把本帧骨骼矩阵写入当前在飞帧槽缓冲（`RV3D_NO_GPU_SKIN=1` 时跳过更新）。
    pub(crate) fn upload_soldier_joints(&mut self) -> u32 {
        if !self.gpu_skin_enabled {
            self.soldier_joint_poses.clear();
            return 0;
        }
        let slot_idx = self.current_frame.min(self.soldier_joint_prev_slots.len() - 1);
        let mapped = match self.soldier_joint_mapped.get(self.current_frame) {
            Some(&p) if !p.is_null() => p as *mut u8,
            _ => {
                self.soldier_joint_poses.clear();
                return 0;
            }
        };
        let prev = self.soldier_joint_prev_slots[slot_idx];
        let pose_refs: Vec<&[glam::Mat4]> = self
            .soldier_joint_poses
            .iter()
            .map(|v| v.as_slice())
            .collect();
        let active = unsafe {
            let slice =
                std::slice::from_raw_parts_mut(mapped, SOLDIER_JOINT_BUF_BYTES as usize);
            Self::write_soldier_joints_frame(slice, &pose_refs, prev)
        };
        self.soldier_joint_prev_slots[slot_idx] = active;
        self.soldier_joint_poses.clear();
        active as u32
    }

    /// 把自定义 `atlas_cell` 道具分桶的 `(col, row, uv_scale)` 写入当前帧实例缓冲 `PROP_ATLAS_SLOT_BASE..`。
    pub(crate) fn upload_prop_atlas_slots(&mut self) {
        if self.prop_atlas_slots.is_empty() {
            return;
        }
        let Some(&mapped) = self.instance_mapped.get(self.current_frame) else {
            return;
        };
        if mapped.is_null() {
            return;
        }
        let cap = (MAX_PROP_ATLAS_SLOTS as usize).min(self.prop_atlas_slots.len());
        let id_mat = glam::Mat4::IDENTITY.to_cols_array();
        for (i, &((col, row), uv_scale)) in self.prop_atlas_slots.iter().take(cap).enumerate() {
            let slot = PROP_ATLAS_SLOT_BASE as usize + i;
            let data = InstanceData {
                model: id_mat,
                tint: [col as f32, row as f32, uv_scale, crate::engine::geom::Shape::Authored.tag()],
            };
            unsafe {
                std::ptr::copy_nonoverlapping(
                    &data as *const InstanceData as *const u8,
                    (mapped as *mut u8).add(slot * std::mem::size_of::<InstanceData>()),
                    std::mem::size_of::<InstanceData>(),
                );
            }
        }
    }
}
