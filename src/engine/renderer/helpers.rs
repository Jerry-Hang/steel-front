// 由 src/engine/renderer.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

/// `RV3D_HEADLESS=1`：**无窗口离屏取证模式**（2026-10-22）。
///
/// 存在理由：本机 Wayland 下 winit 的 `with_visible(false)` 并不保证窗口不被 map（实测仍会上到最前），
/// 用户明确要求"别再上屏"。离屏模式 **从不向窗口 attach buffer、也从不 present** ⇒
/// xdg-shell 不会映射窗口（零上屏、零抢焦点），渲染结果走既有 `capture_screenshot` 读回 PNG。
/// 它同时是唯一能在"不打扰用户"的前提下做视觉验收的路径。
pub(crate) fn headless_mode() -> bool {
    crate::syscfg::is_set("RV3D_HEADLESS")
}

/// 无头模式的离屏分辨率：`RV3D_HEADLESS_SIZE=1280x720`（缺省 1280x720，夹在 320..=8192）。
///
/// 为什么不用窗口尺寸：离屏不需要跟显示器一致，小一点能让取证更快（像素成本 ∝ 面积）。
pub(crate) fn headless_extent() -> vk::Extent2D {
    let (w, h) = parse_headless_size(crate::syscfg::cfg("RV3D_HEADLESS_SIZE").as_deref());
    vk::Extent2D { width: w, height: h }
}

/// `RV3D_HEADLESS_SIZE` 的纯解析（判据 = `parse_headless_size_clamps_and_falls_back`）。
///
/// 约定：`"WxH"`（大小写不敏感，允许 `*`），缺省 1280×720；宽夹在 320..=8192、
/// 高夹在 180..=8192（太小会触发交换链/附件的下限校验，太大浪费显存）。
pub(crate) fn parse_headless_size(raw: Option<&str>) -> (u32, u32) {
    let parsed = raw.and_then(|s| {
        let s = s.trim().to_ascii_lowercase();
        let (w, h) = s.split_once('x').or_else(|| s.split_once('*'))?;
        let w: u32 = w.trim().parse().ok()?;
        let h: u32 = h.trim().parse().ok()?;
        Some((w, h))
    });
    let (w, h) = parsed.unwrap_or((1280, 720));
    (w.clamp(320, 8192), h.clamp(180, 8192))
}

/// 交换链图像在本帧结束时应停留的布局。
///
/// 🔴 `PRESENT_SRC_KHR` **只能用于换链图像**（Vulkan 规定），离屏模式下那样做会触发验证层；
/// 离屏图像的正确落点 = `TRANSFER_SRC_OPTIMAL`（正好也是截图读回的源布局）。
pub(crate) fn swapchain_final_layout(headless: bool) -> vk::ImageLayout {
    if headless {
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL
    } else {
        vk::ImageLayout::PRESENT_SRC_KHR
    }
}

/// `RV3D_PT_SPLIT=<0..1>` 分屏对比：PT 画面只盖屏幕左侧 `frac`，右侧保留本帧光栅画面。
/// 返回 `(src_x1, dst_x1)` = PT 图 / 交换链上 blit 区域的右边界；源按同比例裁剪（不压扁）。
/// `dst_x1 == 0` = 不盖（只有光栅）；`frac >= 1`（缺省）= 两个 x1 都是全宽（旧的整帧 PT）。
/// 所有尺寸来自活参数（**禁止写死像素**）；判据 = `pt_split_rect_keeps_aspect_and_clamps`。
pub(crate) fn pt_split_rect(src_w: u32, dst_w: u32, frac: f32) -> (i32, i32) {
    let f = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 1.0 };
    let dst = if true { // pt_split_fraction
        ((dst_w as f32) * f).round() as i32
    } else {
        0
    };
    let dst = dst.clamp(0, dst_w as i32);
    if dst <= 0 || dst_w == 0 || src_w == 0 {
        return (0, if src_w == 0 || dst_w == 0 { 0 } else { dst });
    }
    let src = (((src_w as f32) * (dst as f32 / dst_w as f32)).round() as i32)
        .clamp(1, src_w as i32);
    (src, dst)
}

/// `RV3D_NO_GROUND_TEX=1` 时关掉地面微细节层（`light_data.flags.w` 保持 0）。
/// A/B 诊断门，与 `RV3D_NO_SHADOW` 同一套惯例。**读一次缓存住**：本函数在每帧构建
/// 光照 UBO 的路径上，不该每帧 `getenv`。
/// 🔴 **主 pass 的附件个数唯一真源**（2026-10-18 外部复核建议，采纳）。
///
/// 这个数在**三处**被独立写出来过，任一处漏改都是静默事故：
/// * `init_render_pass` —— 附件表 `[颜色, 深度]`（MSAA 关）或 `[颜色, resolve, 深度]`；
/// * `init_framebuffers` —— 帧缓冲绑定几个 View；
/// * `record_command_buffer` —— `clear_values` 的**元素个数**（按附件索引寻址，
///   少一个 ⇒ 深度清除值错位 ⇒ 深度不清 ⇒ 世界全被深度剔除）。
///
/// 历史上已经踩过两次（第一次 `clear_values` 2 个 vs 附件 3 个；第二次我改 TYPE_1 路径时
/// 附件变 2 个但 `clear_values` 仍 3 个）。⇒ 三处统一引用本函数 + `debug_assert_eq!`。
pub(crate) const fn main_pass_attachment_count(
    msaa: vk::SampleCountFlags,
    depth_resolve: bool,
) -> usize {
    let base = if msaa.as_raw() == vk::SampleCountFlags::TYPE_1.as_raw() {
        2
    } else {
        3
    };
    // 深度 resolve 附件只在 MSAA 开启时存在（单采样深度没有可 resolve 的对象）
    if depth_resolve && msaa.as_raw() != vk::SampleCountFlags::TYPE_1.as_raw() {
        base + 1
    } else {
        base
    }
}

/// SSAO 是否真正参与渲染（2026-10-23）：显式开关 + 画质档位。
///
/// 默认开（`RV3D_SSAO` 未设或非 "0"），但 **LOW 画质档关闭** —— 该档的定位是给弱机降负载，
/// 而 SSAO 是一次全屏 12-tap pass（实测 2560x1600 约 1.4% 帧成本）；MEDIUM/HIGH 保持开启。
/// 纯函数便于单测（判据见 `tests_geom.rs::ssao_runs_except_on_low_quality`）。
/// SSAO 强度按画质档位（2026-10-24）：画质档现在不只改 LOD 距离，也改 AO 强度。
///   LOW 档不跑 SSAO（见 `ssao_should_run`）⇒ 强度 0；
///   MEDIUM 0.45（轻接触暗部，保清晰度）；HIGH 0.75（更强的落地感）。
/// `RV3D_SSAO_STRENGTH` 显式设置时覆盖（A/B 取证用）。
/// 接触阴影强度按画质档：LOW 不跑到这里（SSAO 整体关），MEDIUM 0.30 / HIGH 0.45。
    /// 与 `ssao_strength_for` 分开：接触阴影在多采样路径上更贵，档位要能单独降。
    pub(crate) fn ssao_contact_strength_for(quality: QualityPreset) -> f32 {
        match quality {
            QualityPreset::Low => 0.0,
            QualityPreset::Medium => 0.30,
            QualityPreset::High => 0.45,
        }
    }

    pub(crate) fn ssao_strength_for(quality: QualityPreset) -> f32 {
    match quality {
        QualityPreset::Low => 0.0,
        QualityPreset::Medium => 0.45,
        QualityPreset::High => 0.75,
    }
}

pub(crate) fn ssao_should_run(enabled: bool, quality: QualityPreset) -> bool {
    enabled && !matches!(quality, QualityPreset::Low)
}

/// 本次运行是否启用深度 resolve 附件（SSAO 前置）：设备暴露支持的深度 resolve 模式
/// **且** MSAA 开启。注意 Vulkan **没有**这个特性的 feature flag，只有属性结构
/// `VkPhysicalDeviceDepthStencilResolveProperties`（`supportedDepthResolveModes`）——
/// 有属性（且含 MIN）即可用，无需在设备创建时启用。
pub(crate) fn use_depth_resolve(
    depth_resolve_available: bool,
    msaa: vk::SampleCountFlags,
) -> bool {
    depth_resolve_available && msaa.as_raw() != vk::SampleCountFlags::TYPE_1.as_raw()
}

/// SSAO 是否允许启用（`Renderer::ssao_enabled` 的唯一真源）。
///
/// **必须**用 `use_depth_resolve`（设备支持 depth resolve **且** MSAA 开启）作为门控：
/// MSAA 关闭时主 pass 不会创建 `depth_resolve_*`（`pipelines.rs` 的 `if use_depth_resolve`），
/// 而 `init_ssao` 会无条件索引 `depth_resolve_views[i]`。少了 MSAA 这一条，
/// `RV3D_MSAA=1` 时构造期就 `index out of bounds`（2026-12-15 实测复现，
/// 判据 `ssao_requires_msaa_and_depth_resolve`）。`RV3D_SSAO=0` 显式关闭（A/B 对照）。
pub(crate) fn ssao_should_enable(
    depth_resolve_available: bool,
    msaa: vk::SampleCountFlags,
    ssao_env: Option<&str>,
) -> bool {
    use_depth_resolve(depth_resolve_available, msaa) && ssao_env != Some("0")
}

pub(crate) fn no_ground_detail_tex() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| crate::syscfg::cfg("RV3D_NO_GROUND_TEX").as_deref() == Some("1"))
}
/// 纯函数：相机到地形中心地面距离 → 基础 LOD 级别
/// （默认 Medium 画质；非测试构建下仅被 #[cfg(test)] 单元测试调用）
#[allow(dead_code)]
pub(crate) fn terrain_lod_for_distance(dist: f32) -> TerrainLod {
    terrain_lod_for_distance_with_params(dist, quality_params(QualityPreset::DEFAULT))
}
/// 纯函数：按画质参数计算相机到地形中心地面距离 → 基础 LOD 级别
pub(crate) fn terrain_lod_for_distance_with_params(dist: f32, params: QualityParams) -> TerrainLod {
    if dist < params.terrain_lod_high_end {
        TerrainLod::High
    } else if dist < params.terrain_lod_med_end {
        TerrainLod::Medium
    } else {
        TerrainLod::Low
    }
}
/// 纯函数（默认 Medium 画质）：距离 → (要绘制的网格级别, morph 进度 t∈[0,1])。
/// （非测试构建下仅被 #[cfg(test)] 单元测试调用）
#[allow(dead_code)]
pub(crate) fn terrain_lod_blend(dist: f32) -> (TerrainLod, f32) {
    terrain_lod_blend_with_params(dist, quality_params(QualityPreset::DEFAULT))
}
/// 纯函数：按画质参数计算距离 → (要绘制的网格级别, morph 进度 t∈[0,1])。
/// t 为该级网格顶点高度向下一级（更粗）曲面三角形插值的进度：
/// t=0 完全细曲面，t=1 完全等于下一级曲面（几何重合，切换无 popping）。
pub(crate) fn terrain_lod_blend_with_params(dist: f32, params: QualityParams) -> (TerrainLod, f32) {
    if dist < params.terrain_lod_high_end {
        let t = ((dist - params.terrain_lod_high_morph_start)
            / (params.terrain_lod_high_end - params.terrain_lod_high_morph_start))
        .clamp(0.0, 1.0);
        (TerrainLod::High, smooth_t(t))
    } else if dist < params.terrain_lod_med_end {
        let t = ((dist - params.terrain_lod_med_morph_start)
            / (params.terrain_lod_med_end - params.terrain_lod_med_morph_start))
        .clamp(0.0, 1.0);
        (TerrainLod::Medium, smooth_t(t))
    } else {
        (TerrainLod::Low, 1.0)
    }
}
/// 纯函数：画质预设 → 参数表
pub(crate) fn quality_params(preset: QualityPreset) -> QualityParams {
    match preset {
        QualityPreset::Low => QUALITY_PARAMS[0],
        QualityPreset::Medium => QUALITY_PARAMS[1],
        QualityPreset::High => QUALITY_PARAMS[2],
    }
}

// ============================================================
// PNG 截图（swapchain 图像读回，纯逻辑部分）
// ============================================================
/// `(本次呈现耗时, 含本次在内的连续卡顿次数)` → 处置。判据
/// `present_stall_classifies_and_clears`。
pub(crate) fn present_stall(present_us: u64, consecutive: u32) -> PresentStall {
    if present_us < PRESENT_STALL_US {
        PresentStall::Ok
    } else if consecutive < PRESENT_STALL_FALLBACK {
        PresentStall::Warn
    } else {
        PresentStall::Degrade
    }
}
/// 连续卡顿计数的推进（纯函数）。**正常帧必须清零** ——
/// 漏了清零，几次**偶发**长卡顿会累积成"连续三次"从而误降级。
///
/// 🔴 单独抽出来的理由是**让测试真的钉住调用方**：状态机若写在测试里的局部闭包里，
/// 真实调用方忘了清零时测试照样绿（那只是把意图抄了一遍，不是判据）。
/// 抽成纯函数后，线上与测试跑的是同一份逻辑。
pub(crate) fn next_stall_count(current: u32, present_us: u64) -> u32 {
    match present_stall(present_us, current.saturating_add(1)) {
        PresentStall::Ok => 0,
        _ => current.saturating_add(1),
    }
}
/// 是否已经该判定 GPU 侧卡死（纯函数，可单测）
pub(crate) fn fence_stall_due(timeouts: u32) -> bool {
    timeouts >= FENCE_STALL_MAX
}
/// 纯函数：swapchain 像素格式 → 字节序策略。
/// 支持 B8G8R8A8 / R8G8B8A8 的 UNORM/SRGB 四种格式；SRGB 仅影响解码语义，
/// 存储字节序与 UNORM 相同，写 PNG 时保持原始编码；未知格式返回 Err。
pub(crate) fn pixel_order_for_format(format: vk::Format) -> Result<PixelOrder, String> {
    match format {
        vk::Format::B8G8R8A8_UNORM | vk::Format::B8G8R8A8_SRGB => Ok(PixelOrder::Bgra),
        vk::Format::R8G8B8A8_UNORM | vk::Format::R8G8B8A8_SRGB => Ok(PixelOrder::Rgba),
        _ => Err(format!("不支持的交换链像素格式: {:?}", format)),
    }
}
/// 纯函数：把 staging buffer 中的像素字节流（swapchain 格式字节序）转换为 RGBA8。
/// src/dst 长度必须相等且为 4 的倍数（每像素 4 字节）；未知格式返回 Err。
pub(crate) fn convert_pixels_to_rgba(format: vk::Format, src: &[u8], dst: &mut [u8]) -> Result<(), String> {
    if src.len() != dst.len() || src.len() % 4 != 0 {
        return Err("像素缓冲区长度非法".to_string());
    }
    match pixel_order_for_format(format)? {
        PixelOrder::Bgra => {
            for (chunk, out) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                out[0] = chunk[2];
                out[1] = chunk[1];
                out[2] = chunk[0];
                out[3] = chunk[3];
            }
        }
        PixelOrder::Rgba => dst.copy_from_slice(src),
    }
    Ok(())
}
/// 解析 `RV3D_GPU`：`igpu`/`integrated` → 集显；`dgpu`/`discrete` → 独显；
/// 其它非空值 → **按设备名子串匹配**（大小写不敏感，例如 `RV3D_GPU=radeon`）；空/未设 → `Auto`。
pub(crate) fn parse_gpu_preference(raw: Option<&str>) -> GpuPreference {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return GpuPreference::Auto;
    };
    match s.to_ascii_lowercase().as_str() {
        "igpu" | "integrated" => GpuPreference::Integrated,
        "dgpu" | "discrete" => GpuPreference::Discrete,
        other => GpuPreference::Name(other.to_string()),
    }
}
/// 设备类型排序权重（`Auto` 用：独显 2 > 集显 1 > 其它 0）
pub(crate) fn gpu_type_rank(t: vk::PhysicalDeviceType) -> u8 {
    match t {
        vk::PhysicalDeviceType::DISCRETE_GPU => 2,
        vk::PhysicalDeviceType::INTEGRATED_GPU => 1,
        _ => 0,
    }
}
/// 从候选里挑一个设备（**纯函数，可单测**）：返回下标；匹配不到返回 `None`
/// （调用方据此**报错退出**，不静默回退 —— 见调用点注释）。
pub(crate) fn pick_physical_device(
    candidates: &[(vk::PhysicalDeviceType, String)],
    pref: &GpuPreference,
) -> Option<usize> {
    match pref {
        GpuPreference::Discrete => candidates
            .iter()
            .position(|(t, _)| *t == vk::PhysicalDeviceType::DISCRETE_GPU),
        GpuPreference::Integrated => candidates
            .iter()
            .position(|(t, _)| *t == vk::PhysicalDeviceType::INTEGRATED_GPU),
        GpuPreference::Name(want) => candidates
            .iter()
            .position(|(_, n)| n.to_ascii_lowercase().contains(want.as_str())),
        // 与历史行为一致：`max_by_key` 取"最大的那个"，并列时取**最后一个**
        GpuPreference::Auto => candidates
            .iter()
            .enumerate()
            .max_by_key(|(_, (t, _))| gpu_type_rank(*t))
            .map(|(i, _)| i),
    }
}
/// 纯函数：`queue_present` 的返回值 → 处置方式。判据见 `PresentOutcome`。
pub(crate) fn classify_present(result: Result<bool, vk::Result>) -> PresentOutcome {
    match result {
        Ok(false) => PresentOutcome::Presented,
        Ok(true) => PresentOutcome::RecreateSwapchain,
        Err(vk::Result::ERROR_OUT_OF_DATE_KHR) => PresentOutcome::RecreateSwapchain,
        Err(_) => PresentOutcome::Failed,
    }
}
pub(crate) fn classify_acquire_err(e: vk::Result) -> AcquireOutcome {
    match e {
        vk::Result::TIMEOUT | vk::Result::NOT_READY => AcquireOutcome::Retry,
        vk::Result::ERROR_OUT_OF_DATE_KHR | vk::Result::ERROR_SURFACE_LOST_KHR => {
            AcquireOutcome::RecreateSwapchain
        }
        _ => AcquireOutcome::Failed,
    }
}
/// 纯函数：`(acquire 是否 SUBOPTIMAL, present 的结果)` → 本帧处置。
///
/// 🔴 2026-09-25 深夜复查补：**成功 acquire 之后、present 之前，不许再 return**。
///
/// `acquire_next_image` 成功 ⇒ `image_available_semaphores[current_frame]` 已被 signal，
/// 而这张图像只有走完 present 才会被交还；那个信号量是**渲染器生命周期对象**
/// （`init_sync_objects` 只建一次，`recreate_swapchain` 不会重建它），而 `current_frame`
/// 也只在整帧走完时才前进 ⇒ 成功 acquire 之后提前 return，会让**下一帧拿一个仍 signaled
/// 的二值信号量去 acquire** —— 未定义行为（`VUID-vkAcquireNextImageKHR-semaphore-01286`：
/// semaphore 必须 unsignaled；相关条 `-01779`：不得有未完成的 signal/wait）。本机默认不开
/// 验证层（`RV3D_VALIDATION=1` 才开）⇒ 这类问题**完全静默**，本仓历史上最贵的一类 bug 同形。
///
/// 旧写法把"acquire 说 suboptimal"与"present 说 suboptimal"混成了同一件事：前者直接
/// `return Err("交换链过期")` **丢掉了已经拿到手的图像**。现在两件事分开 ——
/// acquire 的 suboptimal 只是一个**登记**（本帧照常 record/submit/present），
/// 重建统一发生在 present 之后（与 present 自己返回 SUBOPTIMAL / OUT_OF_DATE 合流）。
///
/// 签名本身承载这条不变式：**present 结果必须作为参数传进来**，
/// 也就是"想返回 `RecreateAfterPresent` 就必须先 present 过"。
pub(crate) fn frame_action(acquire_suboptimal: bool, present: PresentOutcome) -> FrameAction {
    match present {
        PresentOutcome::Failed => FrameAction::Fail,
        PresentOutcome::RecreateSwapchain => FrameAction::RecreateAfterPresent,
        PresentOutcome::Presented if acquire_suboptimal => FrameAction::RecreateAfterPresent,
        PresentOutcome::Presented => FrameAction::Presented,
    }
}
/// 这一帧要不要**跳过渲染**（纯函数，可单测）。
///
/// 两种降级都必须跳过：① `gpu_stalled`（围栏连续超时 ⇒ GPU 侧已卡死，再提交也只是白等
/// 5 秒）；② `swapchain_broken`（**重建交换链中途失败** ⇒ `swapchain` 等句柄可能已被
/// `destroy_swapchain` 销毁，再 acquire/提交就是拿空句柄调 Vulkan）。
/// 两者都保持进程与输入响应；后者在下一次重建**成功**时自动清除（尺寸变化 / 5 秒
/// 尺寸自检都会重试）。
pub(crate) fn frame_suppressed(gpu_stalled: bool, swapchain_broken: bool) -> bool {
    gpu_stalled || swapchain_broken
}
/// **在「`acquire_next_image` 已经成功之后」的任何早退点上，必须做的处置。**
///
/// 🔴 为什么必须抽成纯函数（2026-10-15，外部复核指出 A3，已对着代码确认）：
/// 走到那个位置时有两件**有后果**的事已经发生 ——
///   ① `acquire` 成功 ⇒ `image_available_semaphores[current_frame]` 已被 signal，
///      而该信号量**不随交换链重建而重建**；
///   ② `reset_fences` 成功 ⇒ 本槽位围栏已是 **Unsignaled**。
/// 此时裸 `?` 返回 ⇒ `queue_submit` 永不执行 ⇒ **围栏永不 signal**；
/// 又因为末尾的 `current_frame` 自增也被跳过 ⇒ 下一帧仍用同一槽位，
/// 在 `wait_for_fences(5s)` 上死等，连续 3 次超时（**15 秒**）才落 `gpu_stalled`
/// —— 这段时间整个进程像卡死。
///
/// ⇒ 唯一的正确处置是**判定 `gpu_stalled`**：`frame_suppressed` 在 `render()` 开头、
///   **早于** `wait_for_fences` ⇒ 置位后下一帧在门口就返回，**走不到那个死等**。
///
/// ⚠️ 抽成纯函数**不只是为了好看**：第一版判据是"扫源码看 `return Err` 前 40 行内
/// 有没有 `gpu_stalled = true`"—— 我**把它放进 `if false {}` 死代码块里反向验证，
/// 判据照样通过**。文本扫描在这里就是**说谎的关口**（见 `pitfalls/lying-gates.md`）。
/// 结论抽成纯函数之后，判据可以直接断言它的返回值。
pub(crate) fn abort_after_acquire(reason: &str) -> (bool, String) {
    (
        true,
        format!(
            "{} ⇒ 判定 GPU 侧不可用，停止渲染循环\
             （本槽位围栏已重置却没有 submit，继续跑会在 wait_for_fences 上死等 15 秒）",
            reason
        ),
    )
}
/// 这一帧要不要重画阴影图（纯函数，可单测）。见 `Renderer::shadow_every`：隔帧重画，
/// `every = 1` 就是每帧（A/B 对照）；`void_mode`（检视模式）下从不画。
/// **重帧自适应**（2026-11-07 真机日志驱动）：上一帧"等 GPU 围栏"超过阈值时，
/// 本帧**跳过动态阴影重画**。
///
/// 依据（`logs/perf_20261106_204658.log`，523 样本）：最慢的 8 帧全是 `wait` 10–13.7 ms
/// 而 `record` 只有 60–165 µs ⇒ 帧时间尖峰来自 **GPU 被重帧拖住**（爆炸/多 NPC 同帧），
/// 而动态阴影每 2 帧整张重画正好在那一刻再多花一次。跳过一次阴影更新只让影子晚 1–2 帧跟上，
/// 换掉的是一次 10 ms 级尖峰。
///
/// 阈值取 6 ms：中位 `wait` 只有 0.12 ms，p90 4.8 ms ⇒ 6 ms 只在真正的重帧上触发。
pub(crate) fn shadow_due_adaptive(
    frame_seq: u64,
    every: u32,
    void_mode: bool,
    last_wait_us: u64,
    budget_us: u64,
) -> bool {
    if last_wait_us > budget_us {
        return false;
    }
    shadow_due(frame_seq, every, void_mode)
}

pub(crate) fn shadow_due(frame_seq: u64, every: u32, void_mode: bool) -> bool {
    !void_mode && frame_seq % every.max(1) as u64 == 0
}
/// **静态**阴影图这一帧要不要重画（纯函数，可单测）。
///
/// 静态图只装世界不动的那批投射者（地形/地面场/marker/道具），所以它只需要偶尔重画：
/// `every` 帧一次（默认 30 ≈ 半秒，安全网），`split = false`（A/B 关掉拆分）时不单独画
/// —— 那条路走"单张图、每帧两类投射者一起画"的旧逻辑。`void_mode`（检视模式）下从不画。
pub(crate) fn shadow_static_due(frame_seq: u64, every: u64, void_mode: bool, split: bool) -> bool {
    split && !void_mode && frame_seq % every.max(1) == 0
}
/// surface 未给出 `current_extent`（= `u32::MAX`）时的**兜底**尺寸：必须夹进
/// `[min_image_extent, max_image_extent]`（纯函数，可单测）。
///
/// Vulkan 规定 `current_extent` 未定义时 `imageExtent` 必须落在 surface 给的范围里
/// （`VUID-VkSwapchainCreateInfoKHR-imageExtent-01274`）。旧代码在这一支直接写死 `1280x720` ——
/// 只要某台设备的 `maxImageExtent` 比它小，创建交换链当场违规；而**本机 Win32 surface 恒给出
/// 具体尺寸，所以这条分支在默认配置上永远走不到**（与 §21.23 的 PT blit 写死 2560x1600 是同一类：
/// 默认配置恰好等于那个写死的值，于是缺陷永远被躲过去）。
///
/// 退化输入也要挡住：驱动若报 0 或 `max < min`，宁可退到 `min`（且不小于 1），
/// 也不要提交一个 `imageExtent = 0` 的交换链 —— 那没有兜底路径。
pub(crate) fn clamp_swapchain_extent(
    fallback: vk::Extent2D,
    min: vk::Extent2D,
    max: vk::Extent2D,
) -> vk::Extent2D {
    let lo_w = min.width.max(1);
    let lo_h = min.height.max(1);
    let hi_w = max.width.max(lo_w);
    let hi_h = max.height.max(lo_h);
    vk::Extent2D {
        width: fallback.width.clamp(lo_w, hi_w),
        height: fallback.height.clamp(lo_h, hi_h),
    }
}
/// 决定交换链到底用哪个尺寸 —— **窗口尺寸优先于那个写死的 1280x720**。
///
/// 🔴 **2026-09-28 修（Linux 适配，Wayland 阻断级）**：`currentExtent` 在
/// **Wayland 下是设计上就未定义的**（Mesa 明确填 `{UINT32_MAX, UINT32_MAX}`，见
/// `wsi_common_wayland.c::wsi_wl_surface_get_capabilities`），而在 Win32 / X11
/// 下它**恒等于窗口尺寸** ⇒ 这条兜底分支在 Windows 上**永远走不到**，于是
/// 「兜底 = 写死 1280x720」这个值一路漂到 Linux 才暴露，后果是三重错位：
/// 交换链恒为 1280x720、投影用窗口尺寸、HUD 排版也用窗口尺寸 ⇒ 画面比例错乱、
/// HUD 按窗口排版却画进 720p 视口；而 `Resized` 的重建**走的还是同一段代码**
/// ⇒ **永远不跟随窗口**。
///
/// 这与 §21.23 的「PT blit 写死 2560x1600」是同一类缺陷：默认配置恰好等于那个
/// 写死的值，于是缺陷永远被躲过去。
///
/// 语义（判据 `swapchain_extent_follows_the_window_when_current_extent_is_undefined`）：
/// - `currentExtent.width != u32::MAX`（Win32 / X11）⇒ **原样返回**，
///   与修复前逐字节一致，Windows 侧行为不变；
/// - 未定义（Wayland）⇒ 用**调用方给的窗口物理尺寸**；
/// - 窗口尺寸不可用（0，Wayland 首个 configure 之前）⇒ 才退到 1280x720 兜底。
///
/// 后两条都要夹进 `min/maxImageExtent`（`VUID-VkSwapchainCreateInfoKHR-imageExtent-01274`）。
pub(crate) fn swapchain_extent_choice(
    current: vk::Extent2D,
    window: vk::Extent2D,
    min: vk::Extent2D,
    max: vk::Extent2D,
) -> vk::Extent2D {
    if current.width != u32::MAX {
        return current;
    }
    let fallback = if window.width > 0 && window.height > 0 {
        window
    } else {
        vk::Extent2D {
            width: 1280,
            height: 720,
        }
    };
    clamp_swapchain_extent(fallback, min, max)
}
/// 设备扩展选择：**缺扩展要降级，不要让 `create_device` 直接失败**。
///
/// 🔴 **2026-09-29 修**。原代码在 `VK_EXT_mesh_shader` 可用时**无条件**追加 5 个光追扩展，
/// 而 `enumerate_device_extension_properties` 的结果只在**事后**用来打一行 warn ——
/// 于是"设备缺任一光追扩展"的后果不是降级，而是 **`create_device` 失败 = 游戏起不来**，
/// 而 PT 本来就是**默认关**的，根本不值得为它挡住启动。
/// 同一段还有第二处：`PhysicalDeviceRayQueryFeaturesKHR` 等**特性结构无条件挂进 pNext**，
/// 即使对应扩展没启用 —— 那本身就是无效用法。
///
/// 语义（判据 `device_extensions_degrade_instead_of_failing`）：
/// - `required`：逐个按实际支持情况启用；缺的**如实报出来**（是否致命由调用方决定，
///   本函数不替它决定 —— 这里只负责"别把可选的东西当必需"）；
/// - `all_or_nothing`：**全有或全无**的一组。
///   🔴 光追那 5 个必须同进同退：只启用一半时，特性链与后续代码路径都假设它们齐全，
///   半套就是未定义行为 —— 比"整组不用"危险得多。
///   ⇒ 缺任何一个就**整组不启用**，并把缺的那些报出来。
pub(crate) fn pick_device_extensions<'a>(
    available: &[String],
    required: &[&'a str],
    all_or_nothing: &[&'a str],
) -> (Vec<&'a str>, Vec<&'a str>) {
    let has = |n: &str| available.iter().any(|a| a == n);
    let mut enabled: Vec<&'a str> = required.iter().copied().filter(|n| has(n)).collect();
    let mut missing: Vec<&'a str> = required.iter().copied().filter(|n| !has(n)).collect();
    let absent: Vec<&'a str> = all_or_nothing.iter().copied().filter(|n| !has(n)).collect();
    if absent.is_empty() {
        enabled.extend(all_or_nothing.iter().copied());
    } else {
        // 整组不启用：把缺的那些报出去（**已存在的那几个也算"没启用"**，
        // 因为调用方要的是"这一组能不能用"，不是"哪几个名字恰好存在"）
        missing.extend(absent);
    }
    (enabled, missing)
}
/// 现在值不值得再试一次交换链重建（纯逻辑，可单测；"距上次尝试多久"由调用方折成秒）。
///
/// - 设备丢失 ⇒ **永远不值得**：本引擎没有重建设备的路径，重试只会失败。实测（2026-09-26）
///   设备被打掉之后，`main.rs` 的尺寸自检**每帧**重试重建，12 秒跑 1961 轮、刷 5900 行
///   错误日志，而进程看着还活着 —— "看起来在跑、其实一帧都画不出来"正是本仓最反对的静默。
/// - 上一次刚失败（< `RECREATE_RETRY_MIN_SECS`）⇒ 先不试（限流，别刷屏）；
/// - 其余 ⇒ 值得（重建成功即自动恢复 `swapchain_broken`）。
pub(crate) fn should_retry_swapchain(device_lost: bool, swapchain_broken: bool, secs_since_attempt: f32) -> bool {
    if device_lost {
        return false;
    }
    !(swapchain_broken && secs_since_attempt < RECREATE_RETRY_MIN_SECS)
}
/// 这条错误串是不是"设备丢了"（纯函数，可单测）。
///
/// 引擎各层的错误类型都是 `String`（只做前缀拼接），`VK_ERROR_DEVICE_LOST` 到这一层
/// 只剩 ash 的 Display 文本 `The logical device has been lost.` ⇒ 只能按子串判。
/// 判据独立成函数是为了**只有一处**定义"什么算不可恢复"。
pub(crate) fn is_device_lost_error(msg: &str) -> bool {
    msg.contains("device has been lost") || msg.contains("DEVICE_LOST")
}
/// `device_wait_idle` 失败时该打的日志（纯函数，可单测）：`None` = 这次不打。
///
/// 🔴 2026-09-26 复查发现全仓 6 处 `let _ = self.device.device_wait_idle();`
/// （`set_first_person_gun_mesh` / `set_props` ×2 / `set_shadow_props` /
/// `pt_set_scene_markers` / `Drop`）—— 全都是"**等空闲 → 销毁/重建在飞资源**"的关键路径，
/// 而**等待失败与等待成功在日志里长得一模一样**：后面那句 `destroy_buffer` 到底安不安全，
/// 排查的人手里没有任何证据。而这条命令最可能返回的错误正好是 `VK_ERROR_DEVICE_LOST`
/// ——本仓最贵的一类故障（铁律 B「设备丢失 = 不可恢复」）。
///
/// 消息**必须点名错误**：否则 `device lost` 与 `out of host memory` 在日志里分不清，
/// 而这两者的处置完全相反（前者不可恢复、后者可以少要点资源重试）。
/// 用闩而不是每次都记：这几条路径在换枪 / 重载 / 进出 PT 时反复跑。
///
/// 判据 = `wait_idle_failure_is_named_and_reported_once` +
/// `device_wait_idle_errors_are_never_silently_dropped`。
pub(crate) fn wait_idle_failure_message(err: vk::Result, already_warned: bool) -> Option<String> {
    if already_warned {
        return None;
    }
    Some(format!(
        "gpu: device_wait_idle 失败（{err:?}）—— 紧接着的 destroy/create 都发生在**尚未确认空闲**的\
         设备上；若为 device lost 则不可恢复，见铁律 B"
    ))
}
/// 道具缓冲要不要（重新）创建 —— 纯逻辑，可单测。
///
/// 判据是 `need > capacity`，**不是** `need != capacity`：写成 `!=` 时"道具变少"也会重建，
/// 而重建等于 destroy 正在被在飞帧与 PT BLAS 引用的缓冲。枪模那条路为此付过代价
/// （2026-09-15 实测按一下 2 = 整台设备消失，见 `set_first_person_gun_mesh` 的注释）。
pub(crate) fn prop_buffer_growth_needed(
    need_v: u32,
    cap_v: u32,
    need_i: u32,
    cap_i: u32,
    mapped_ok: bool,
) -> bool {
    !mapped_ok || need_v > cap_v || need_i > cap_i
}

/// 规划热重载或重传时的道具缓冲目标容量：仅在超出当前容量或未映射时按 2 的幂向上扩容。
pub(crate) fn plan_prop_buffer_capacity(
    need_v: u32,
    need_i: u32,
    cur_cap_v: u32,
    cur_cap_i: u32,
    mapped_ok: bool,
) -> (bool, u32, u32) {
    if prop_buffer_growth_needed(need_v, cur_cap_v, need_i, cur_cap_i, mapped_ok) {
        (
            true,
            need_v.next_power_of_two().max(65_536),
            need_i.next_power_of_two().max(65_536),
        )
    } else {
        (false, cur_cap_v, cur_cap_i)
    }
}
/// 启动时要不要构建 PT 常驻资源（纯函数，可单测）。
///
/// 🔴 2026-09-25 修：`RV3D_PT_LIVE=1` 自称"强制开"，但它**只**改 `pt_live_enabled`，
/// 而 PT 真正出画还要求 `pt_resident.is_some()`（判据见 `render()` 里那句
/// `if self.pt_live_enabled && self.pt_resident.is_some()`），常驻资源却只在
/// `config.pt_enable == true` 时构建 ⇒ **只设环境变量时 PT 一帧都跑不出来**，
/// 外面只看到"开关写着开了、画面没变"。那次"PT 验证"因此什么也没验到（§21.17）。
///
/// 现在三态一致：`1` 强制开（含常驻资源）、`0` 强制关（连资源都不建，省显存）、
/// 未设时跟随配置。
pub(crate) fn pt_resident_needed(configured: bool, live_env: Option<&str>) -> bool {
    match live_env {
        Some("0") => false,
        Some("1") => true,
        _ => configured,
    }
}
/// PT 实时渲染分辨率（纯函数，可单测）：`(窗口宽, 窗口高, RV3D_PT_SIZE)` → `(w, h)`。
///
/// 三态：`RV3D_PT_SIZE` 合法（128..=4096 且 8 的倍数）时**等比**缩放到该宽度；
/// 未设或非法时跟随窗口；两者都对齐到 8 的倍数（`%8==0` 是 PT 图像的硬要求），
/// 且窗口退化为 0 时也不会返回 0（驱动不接受 0 尺寸）。
///
/// 🔴 2026-09-25 修：注释一直写着"单值覆盖（**等比**）"，但实现只改了宽、高取窗口高，
/// 于是 `RV3D_PT_SIZE=512` 在 2560x1600 的窗口上得到 **512x1600** 的压扁图 ——
/// PT 参照帧与功耗 A/B 都因此失去可比性（判据 = 本函数上方那条单测）。
pub(crate) fn pt_render_extent(win_w: u32, win_h: u32, size_env: Option<u32>) -> (u32, u32) {
    let snap = |v: u32| (v & !7).max(8);
    let (w, h) = (snap(win_w.max(64)), snap(win_h.max(64)));
    match size_env {
        Some(s) if (128..=4096).contains(&s) && s % 8 == 0 => {
            // 等比：高 = 窗口高 × (s / 窗口宽)，再对齐 8
            let scaled = (h as f32 * (s as f32 / w as f32)).round() as u32;
            (s, snap(scaled.max(8)))
        }
        _ => (w, h),
    }
}
/// 某顶点 (x,z) 在下一级（更粗）网格曲面上的高度：
/// 先定位所在粗网格 cell，再用与地形索引一致的三角形剖分做重心插值。
/// 粗网格点与细网格点重合处返回值与该点粗网格高度完全一致。
pub(crate) fn terrain_coarse_height(x: f32, z: f32, coarse: &[f32], coarse_cells: usize) -> f32 {
    let cell = 512.0 / coarse_cells as f32;
    let uf = (x + TERRAIN_HALF) / cell;
    let vf = (z + TERRAIN_HALF) / cell;
    let cw = coarse_cells + 1;
    let cx = (uf.floor().max(0.0) as usize).min(coarse_cells - 1);
    let cz = (vf.floor().max(0.0) as usize).min(coarse_cells - 1);
    let u = uf - cx as f32;
    let v = vf - cz as f32;
    let h00 = coarse[cz * cw + cx];
    let h10 = coarse[cz * cw + cx + 1];
    let h01 = coarse[(cz + 1) * cw + cx];
    let h11 = coarse[(cz + 1) * cw + cx + 1];
    if u >= v {
        // 三角形 (v0,v1,v2)：右下三角
        (1.0 - u) * h00 + (u - v) * h10 + v * h11
    } else {
        // 三角形 (v0,v3,v2)：左上三角
        (1.0 - v) * h00 + (v - u) * h01 + u * h11
    }
}
/// 纯函数：worker 数 → 并行剔除段数（调用线程参与首段，故 +1），并以
/// [`CULL_MAX_SEGMENTS`] 为上限 —— 段数只影响并行度，不影响结果（前缀和按段相加，
/// 段边界怎么切都不改变可见集合与近/远分档）。**不碰线程调度策略**：池的拓扑、
/// 亲和、降频都在 `cpu.rs`，这里只决定"切几段"。
pub(crate) fn cull_segment_count(workers: usize) -> usize {
    (workers + 1).min(CULL_MAX_SEGMENTS)
}
/// 道具分桶边长（米）。全城约 ±175m ⇒ 约 9×9 格。
/// 🔴 2026-09-12 第 44 轮：由 40m 改为 20m。**原注释的理由已被实测推翻** ——
/// 「桶再小则 draw call 数上升（每桶一次 cmd_draw_indexed 与其绑定开销）」
/// 这条经 `RV3D_ONE_PROP_DRAW` 对照否定：把 28 个可见桶合并成 **1 个** draw
/// 反而**更慢**（126.7 → 82.6 fps，wait_fence 4164 → 9006µs），
/// 因为它没剔除、多画了 2.7 倍顶点。**draw call 数不是瓶颈。**
/// 而第 43 轮同时证明成本与**绘制的顶点数近似成正比**（2.69× 顶点 → 2.14× 时间）。
/// ⇒ 该优化的是"每帧画多少顶点"，切细桶正是为此；draw call 上升是安全的代价。
// 🔴 2026-09-12 第 104 轮：20.0 → **10.0**。
//
// 第 103 轮的同场 A/B 定案：**AI 侧 CPU 优化不再涨帧**（省 196µs `ai_us`，fps 纹丝不动）——
// 因为同期 `wait_fence_us` 3000~4000 = **CPU 在等 GPU**。⇒ 第②条只剩 GPU 侧，而**道具是最大分项
// （3.20ms / 34%）**，成本随**画的顶点数**走（第 44 轮实测：2.69x 顶点 → 2.14x 时间）。
//
// 分桶更细 ⇒ 每帧可见桶覆盖的顶点更少 ⇒ 直接减 GPU 顶点吞吐。**绘制调用数不是瓶颈**
// （第 44 轮实测：单桶全画反而更慢，82.6 fps）⇒ 细分安全。
// 第 44 轮 40→20 的已验证收益：三角形 −14%、顶点跨度 −15%、`wait_fence_us` 4164→2、fps 126.7→131.7。
// 🔴 2026-09-12：20.0 → **10.0**（第 104 轮，**实测 +1.35% fps**：中位 133.1→134.9、最差帧 125.6→131.4）。
//
// ⚠️ **5.0 试过并已按预先声明的判据退回**（第 105 轮）：中位 fps 一模一样（134.9），
// **而最差帧从 131.4 退到 125.5**。同场取证：桶 164/546 可见、提交三角形 199190、
// 顶点区间 474508（占顶点总数 1563020 的 **30%**）。
// ⇒ **10.0 是这条杠杆的拐点**：再细分只会增加绘制调用与剔除开销，不再减少顶点吞吐。
// **不要再往下调，除非先证明瓶颈已从"顶点吞吐"变成别的。**
/// 障碍种类 → 基础材质色（片元 marker 路径直出 tint × fade，无贴图混合）
pub(crate) fn obstacle_base_color(kind: ObstacleKind) -> [f32; 3] {
    match kind {
        ObstacleKind::Wall => [0.66, 0.38, 0.30], // 砖墙红
        ObstacleKind::Block => [0.46, 0.50, 0.56], // 金属掩体（钢灰蓝）
        ObstacleKind::Barrier => [0.60, 0.45, 0.28], // 木板路障
        ObstacleKind::Tree => [0.48, 0.36, 0.22], // 树干棕
        ObstacleKind::Building => [0.58, 0.58, 0.61], // 混凝土
        ObstacleKind::Ruin => [0.44, 0.39, 0.33], // 残骸土棕
    }
}
/// 障碍 marker 材质 tint：种类基础色 × 确定性逐障碍微变（1/8m 量化格点哈希）。
/// 同一障碍每帧/每关颜色恒定；三通道各自独立抖动形成材质颗粒感。
pub(crate) fn obstacle_material_tint(kind: ObstacleKind, x: f32, z: f32) -> [f32; 4] {
    let base = obstacle_base_color(kind);
    let qx = (x * 8.0).round() as i32;
    let qz = (z * 8.0).round() as i32;
    let unit = |ix: i32, iz: i32| (terrain_hash(ix, iz) & 0xFFFF) as f32 / 65535.0;
    let jr = 0.94 + 0.12 * unit(qx + 1, qz);
    let jg = 0.94 + 0.12 * unit(qx, qz + 1);
    let jb = 0.94 + 0.12 * unit(qx, qz);
    [
        (base[0] * jr).clamp(0.0, 1.0),
        (base[1] * jg).clamp(0.0, 1.0),
        (base[2] * jb).clamp(0.0, 1.0),
        1.0,
    ]
}
/// Hermite 平滑插值（LOD morph 过渡系数 / 地形抬升 / 值噪声插值共用）
pub(crate) fn smooth_t(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}
/// 确定性整数哈希（纯 u32 算术，跨平台逐位一致；值噪声格点采样用）
pub(crate) fn terrain_hash(ix: i32, iz: i32) -> u32 {
    let mut h = (ix as u32).wrapping_mul(0x1B873593) ^ (iz as u32).wrapping_mul(0xCC9E2D51);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846CA68B);
    h ^= h >> 16;
    h
}
/// 格点伪随机高度：[-1, 1)
pub(crate) fn terrain_lattice_height(ix: i32, iz: i32) -> f32 {
    (terrain_hash(ix, iz) & 0xFFFF) as f32 / 32768.0 - 1.0
}
/// 双线性 smoothstep 值噪声（确定性、低频平缓、C1 连续）
pub(crate) fn terrain_value_noise(x: f32, z: f32, cell: f32) -> f32 {
    let fx = x / cell;
    let fz = z / cell;
    let ix = fx.floor() as i32;
    let iz = fz.floor() as i32;
    let tx = smooth_t(fx - ix as f32);
    let tz = smooth_t(fz - iz as f32);
    let h00 = terrain_lattice_height(ix, iz);
    let h10 = terrain_lattice_height(ix + 1, iz);
    let h01 = terrain_lattice_height(ix, iz + 1);
    let h11 = terrain_lattice_height(ix + 1, iz + 1);
    let a = h00 + (h10 - h00) * tx;
    let b = h01 + (h11 - h01) * tx;
    a + (b - a) * tz
}
/// 地形高度：**正方形** `max(|x|,|z|) ≤ TERRAIN_FLAT_RADIUS` 内恒 y=0；方边之外按距离
/// smoothstep 抬升的确定性值噪声丘陵，幅值 ≤ TERRAIN_HILL_AMPLITUDE、坡度平缓。
///
/// 🔴 2026-10-22：平坦区从"圆盘半径 230m"改成**方盘 230m**。原因是城市是 6×6 街区**方阵**：
/// 街区外缘建筑中心在 (±215, ±215)，到原点**半径 304m** —— 按圆盘判定时四角街区落在坡上，
/// 实测楼基最深被埋 5.4m（判据 `city_sits_entirely_on_flat_ground` 查出）。
/// 改成方盘后整座城市都在平地（外缘 222m < 230m），丘陵从方边外开始抬升；
/// 中央 60×60 安全区、障碍环带 58–130m、两军接火区也仍在平坦区内。
pub(crate) fn terrain_height(x: f32, z: f32) -> f32 {
    let d = x.abs().max(z.abs());
    if d <= TERRAIN_FLAT_RADIUS {
        return 0.0;
    }
    let t = ((d - TERRAIN_FLAT_RADIUS) / TERRAIN_HILL_RAMP).clamp(0.0, 1.0);
    smooth_t(t) * TERRAIN_HILL_AMPLITUDE * terrain_value_noise(x, z, TERRAIN_HILL_CELL)
}
/// 地形渲染下沉量（米）：**只在平坦区**把地形压到地面砖下面，避免共面 z-fight。
///
/// 2026-10-22：原来全图恒定 `TERRAIN_RENDER_SINK`，结果是"丘陵区地面砖（4m 一格、
/// 按格心高度平铺）与地形之间形成台阶缝，远景地平线出现大量细亮线"。现在的分工是：
/// 平坦区 → 地面砖（2m/4m 铺得严实，地形压在 -0.35）；丘陵区 → 地面砖不生成，
/// 地形网格直接可见，因此下沉量沿 20m 半径带线性收到 0 —— 两区交界处高差 ≈ 0。
pub(crate) fn terrain_render_sink(x: f32, z: f32) -> f32 {
    // 度量与 `terrain_height` 同源：方盘距离（2026-10-22，见那里的注释）
    let d = x.abs().max(z.abs());
    let t = ((d - TERRAIN_FLAT_RADIUS) / 20.0).clamp(0.0, 1.0);
    TERRAIN_RENDER_SINK * (1.0 - smooth_t(t))
}

/// 供 CPU 侧（NPC/实例）查询地形高度，与 GPU 地形完全同源
pub(crate) fn terrain_height_at(x: f32, z: f32) -> f32 {
    terrain_height(x, z)
}

// ============================================================
// 渲染器
// ============================================================
pub(crate) fn load_spirv_with_base(
    base_dir: Option<&std::path::Path>,
    path: &str,
) -> Result<Vec<u32>, String> {
    // 2026-10-09：改走资产抽象层（Android 侧将换 AAssetManager，见 engine/asset_source.rs）。
    match crate::engine::asset_source::read_with_project_base(base_dir, path) {
        Ok(bytes) => {
            let mut cur = std::io::Cursor::new(bytes);
            util::read_spv(&mut cur).map_err(|e| format!("读取 SPIR-V 文件失败 '{}': {}", path, e))
        }
        Err(e) => {
            if let Some(words) = crate::shaders::embedded_spirv(path) {
                log::info!("shader: 磁盘未见 '{path}'，改用二进制内嵌同源 SPIR-V（{} words）", words.len());
                Ok(words.to_vec())
            } else {
                Err(format!("打开着色器文件失败 '{}': {}", path, e))
            }
        }
    }
}
/// POD → &[u8]（push constants 上传，零外部依赖）
#[inline]
pub(crate) fn bytemuck_bytes<T: Sized>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, std::mem::size_of::<T>()) }
}
/// PtBox.material → 反照率（与 WorldMarker 障碍调色板同源，PT 才可当烘焙参照）
pub(crate) fn pt_albedo_of(b: &crate::engine::ray_tracer::PtBox) -> [f32; 3] {
    let k = match b.material {
        1 => ObstacleKind::Building,
        2 => ObstacleKind::Block,
        3 => ObstacleKind::Tree,
        _ => return [0.34, 0.32, 0.29],
    };
    obstacle_base_color(k)
}
/// PT 道具逐三角属性表烘焙（纯函数，判据见 `pt_prop_attrs_tests`）：
/// 每三角 2×u32 = 量化面法线（(v·127+127) 每轴 u8）+ 平均顶点色（u8×3）。
/// 法线由世界坐标顶点直接算（道具是闭合壳，着色器再翻到迎向来射侧，绕序无关）；
/// 退化三角形回退 [0,1,0]（NaN 钳黑教训同源）。不足一整三角的尾索引被丢弃，
/// 由 build_pt_as 的 `prop_attr_tris*3 == prop_index_count` 等式把关兜底。
pub(crate) fn pt_bake_prop_attrs(verts: &[[f32; 11]], indices: &[u32]) -> Vec<u32> {
    let ntri = indices.len() / 3;
    let mut attrs: Vec<u32> = Vec::with_capacity(ntri * 2);
    let qn = |v: f32| -> u32 { (v.clamp(-1.0, 1.0) * 127.0 + 127.0).round() as u32 & 0xFF };
    let qc = |v: f32| -> u32 { (v.clamp(0.0, 1.0) * 255.0).round() as u32 & 0xFF };
    for tri in indices.chunks_exact(3) {
        let vp = |k: usize, c: usize| verts[tri[k] as usize][c];
        let e1 = [vp(1, 0) - vp(0, 0), vp(1, 1) - vp(0, 1), vp(1, 2) - vp(0, 2)];
        let e2 = [vp(2, 0) - vp(0, 0), vp(2, 1) - vp(0, 1), vp(2, 2) - vp(0, 2)];
        let mut n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let ln = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if ln > 1e-7 {
            n = [n[0] / ln, n[1] / ln, n[2] / ln];
        } else {
            n = [0.0, 1.0, 0.0];
        }
        let w0 = qn(n[0]) | (qn(n[1]) << 8) | (qn(n[2]) << 16);
        let cr = (vp(0, 8) + vp(1, 8) + vp(2, 8)) / 3.0;
        let cg = (vp(0, 9) + vp(1, 9) + vp(2, 9)) / 3.0;
        let cb = (vp(0, 10) + vp(1, 10) + vp(2, 10)) / 3.0;
        let w1 = qc(cr) | (qc(cg) << 8) | (qc(cb) << 16);
        attrs.push(w0);
        attrs.push(w1);
    }
    attrs
}
/// 场景指纹（坐标量化到 1m）：只有盒集合真的变了才重建 BLAS，避免逐帧重建
pub(crate) fn pt_scene_sig(boxes: &[crate::engine::ray_tracer::PtBox]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    {
        let mut mix = |v: u64| {
            h ^= v;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        mix(boxes.len() as u64);
        for b in boxes {
            for c in b.center.iter().chain(b.half.iter()) {
                mix(*c as i32 as u32 as u64);
            }
            mix(b.material as u64);
        }
    }
    h
}


// ---------------------------------------------------------------- 内部渲染分辨率档
// 2026-10-11 用户指定。规格与 10 处改动点见 `docs/android-render-scale-plan.md`。
//
// 🔴 比例用**整数分数**而不是百分比：用户给的是 83.4% / 66.8% / 50%，而它们其实是
// 5/6、2/3、1/2 的四舍五入。用分数算才落在**干净偶数**上 ——
// 在 2400×1080 的屏上分别是 2000×900 / 1600×720 / 1200×540；
// 直接用百分比会得到 2002×901 这类**奇数**（升采样的半纹素偏移不对称，
// 且部分 GPU 操作要求偶数宽高）。
//
// 立项依据（实测）：该屏 2400×1080 → 23~24 fps，1600×720 → 43~46，1200×540 → 61~67
// ⇒ 帧率随像素数单调上升 ⇒ **填充率/片元成本主导**，降内部分辨率是当前最大单一杠杆。

/// 内部渲染分辨率档。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RenderTier {
    /// 质量：屏幕 × 5/6（2400×1080 → 2000×900）
    Quality,
    /// 平衡：屏幕 × 2/3（2400×1080 → 1600×720）
    Balanced,
    /// 性能：屏幕 × 1/2（2400×1080 → 1200×540）
    Performance,
}

impl RenderTier {
    /// 缩放比例（分子, 分母）。**只此一处定义**，别在别处再写一套百分比。
    pub(crate) fn ratio(self) -> (u32, u32) {
        match self {
            RenderTier::Quality => (5, 6),
            RenderTier::Balanced => (2, 3),
            RenderTier::Performance => (1, 2),
        }
    }
    /// `RV3D_RENDER_SCALE` 的取值 → 档位。无法识别时返回 `None`（调用方保持全分辨率）。
    pub(crate) fn parse(v: &str) -> Option<Self> {
        match v.trim().to_ascii_lowercase().as_str() {
            "quality" | "high" | "质量" => Some(RenderTier::Quality),
            "balanced" | "medium" | "平衡" => Some(RenderTier::Balanced),
            "performance" | "low" | "性能" => Some(RenderTier::Performance),
            _ => None,
        }
    }
}

/// 由窗口尺寸与档位算出**内部渲染**尺寸（纯函数，可单测，不依赖任何 Vulkan 状态）。
///
/// 保证：① 两端都是**偶数**（向下取偶）；② 不小于 320×180（小窗口别退化成 0 ⇒ 建 0 尺寸图像）。
pub(crate) fn render_extent_choice(width: u32, height: u32, tier: RenderTier) -> (u32, u32) {
    const MIN_W: u32 = 320;
    const MIN_H: u32 = 180;
    let (num, den) = tier.ratio();
    let scale = |v: u32| -> u32 {
        // 用 u64 中间量：极端尺寸下 u32 乘法会溢出
        let scaled = (v as u64 * num as u64 / den as u64) as u32;
        scaled & !1 // 向下取到偶数
    };
    (scale(width).max(MIN_W), scale(height).max(MIN_H))
}

#[cfg(test)]
mod render_extent_tests {
    use super::*;

    /// 本机屏幕（<android-test-device>，2400×1080）三档必须落在**用户指定的干净值**上。
    /// ⚠️ 改比例常量时这三条会红 —— 那是预期的。
    #[test]
    fn render_tiers_hit_the_designed_extents_on_this_panel() {
        assert_eq!(render_extent_choice(2400, 1080, RenderTier::Quality), (2000, 900));
        assert_eq!(render_extent_choice(2400, 1080, RenderTier::Balanced), (1600, 720));
        assert_eq!(render_extent_choice(2400, 1080, RenderTier::Performance), (1200, 540));
    }

    /// 🔴 必须全是偶数。用**奇数输入**去逼（偶数输入测不出这个 bug）。
    #[test]
    fn render_extents_are_always_even() {
        for w in [2401u32, 2399, 1921, 1601, 1281, 801, 641] {
            for h in [1081u32, 1079, 901, 721, 481, 361, 181] {
                for t in [RenderTier::Quality, RenderTier::Balanced, RenderTier::Performance] {
                    let (rw, rh) = render_extent_choice(w, h, t);
                    assert_eq!(rw % 2, 0, "宽非偶数: {w}x{h} {t:?} -> {rw}x{rh}");
                    assert_eq!(rh % 2, 0, "高非偶数: {w}x{h} {t:?} -> {rw}x{rh}");
                }
            }
        }
    }

    /// 小窗口不许退化成 0（0 尺寸建图像 = 验证层报错）。
    #[test]
    fn tiny_windows_clamp_to_a_usable_minimum() {
        for (w, h) in [(0u32, 0u32), (1, 1), (2, 2), (100, 50), (319, 179)] {
            for t in [RenderTier::Quality, RenderTier::Balanced, RenderTier::Performance] {
                let (rw, rh) = render_extent_choice(w, h, t);
                assert!(rw >= 320 && rh >= 180, "{w}x{h} {t:?} -> {rw}x{rh} 低于下限");
            }
        }
    }

    /// 单调性：质量 > 平衡 > 性能。比例写错时这条会红。
    #[test]
    fn bigger_tier_never_renders_fewer_pixels() {
        let mk = |t| render_extent_choice(2560, 1440, t);
        let (q, b, p) = (mk(RenderTier::Quality), mk(RenderTier::Balanced), mk(RenderTier::Performance));
        assert!(q.0 * q.1 > b.0 * b.1, "质量应大于平衡: {q:?} vs {b:?}");
        assert!(b.0 * b.1 > p.0 * p.1, "平衡应大于性能: {b:?} vs {p:?}");
    }

    /// 字符串解析（`RV3D_RENDER_SCALE`）—— 认不出就返回 None，**不要静默给个默认档**。
    #[test]
    fn tier_parsing_is_explicit() {
        assert_eq!(RenderTier::parse("quality"), Some(RenderTier::Quality));
        assert_eq!(RenderTier::parse(" Balanced "), Some(RenderTier::Balanced));
        assert_eq!(RenderTier::parse("PERFORMANCE"), Some(RenderTier::Performance));
        assert_eq!(RenderTier::parse("质量"), Some(RenderTier::Quality));
        assert_eq!(RenderTier::parse("0.75"), None, "百分比/倍率不该被接受");
        assert_eq!(RenderTier::parse(""), None);
        assert_eq!(RenderTier::parse("ultra"), None);
    }
}


#[cfg(test)]
mod shadow_adaptive_tests {
    use super::shadow_due_adaptive;

    /// 正常帧（wait 远低于预算）⇒ 完全等于旧行为，隔帧重画照旧。
    #[test]
    fn normal_frames_keep_the_old_cadence() {
        assert!(shadow_due_adaptive(4, 2, false, 100, 6000));
        assert!(!shadow_due_adaptive(5, 2, false, 100, 6000));
    }

    /// 重帧（wait 超预算）⇒ 本帧**一定不画**，即使轮到了它。
    #[test]
    fn slow_frame_skips_the_shadow_update() {
        assert!(!shadow_due_adaptive(4, 2, false, 9_000, 6000));
        assert!(!shadow_due_adaptive(5, 2, false, 13_686, 6000));
    }

    /// 检视模式（void_mode）依旧从不画 —— 自适应不能把这条规矩打破。
    #[test]
    fn void_mode_still_never_draws() {
        assert!(!shadow_due_adaptive(4, 2, true, 0, 6000));
    }
}
