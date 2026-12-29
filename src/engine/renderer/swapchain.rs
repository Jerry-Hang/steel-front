// 由 src/engine/renderer.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

impl Renderer {
    /// 无窗口离屏渲染目标（`RV3D_HEADLESS=1`）：**不创建交换链、不 present**。
    ///
    /// 只创建与交换链同格式的离屏 COLOR_ATTACHMENT|TRANSFER_SRC 图像充当"交换链图像"：
    /// 主 pass 仍然渲进场景图、再 blit 到这些图像（record.rs 的既有路径逐字节不变），
    /// 最后截图读回 PNG。因为从不向 winit 窗口 attach buffer，窗口不会被映射 = **不上屏**。
    fn init_headless_target(&mut self) -> Result<(), String> {
        // 重建路径：先拆旧的
        for &view in &self.swapchain_image_views {
            unsafe { self.device.destroy_image_view(view, None) };
        }
        for &image in &self.swapchain_images {
            unsafe { self.device.destroy_image(image, None) };
        }
        for &memory in &self.headless_image_memory {
            unsafe { self.device.free_memory(memory, None) };
        }
        self.headless_image_memory.clear();
        self.swapchain_image_views.clear();
        self.swapchain_images.clear();
        // 无头模式没有呈现引擎：图像轮转由 `headless_image` 计数决定，这些信号量不参与。
        for sem in std::mem::take(&mut self.image_available_semaphores) {
            unsafe { self.device.destroy_semaphore(sem, None) };
        }
        for sem in std::mem::take(&mut self.render_finished_semaphores) {
            unsafe { self.device.destroy_semaphore(sem, None) };
        }
        self.swapchain = vk::SwapchainKHR::null();
        self.swapchain_format = vk::Format::B8G8R8A8_SRGB;
        let extent = crate::engine::renderer::helpers::headless_extent();
        self.swapchain_extent = extent;
        self.window_extent = extent;
        const HEADLESS_IMAGES: usize = 3;
        for _ in 0..HEADLESS_IMAGES {
            let image_info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(self.swapchain_format)
                .extent(vk::Extent3D { width: extent.width, height: extent.height, depth: 1 })
                .mip_levels(1)
                .array_layers(1)
                .samples(vk::SampleCountFlags::TYPE_1)
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC)
                .sharing_mode(vk::SharingMode::EXCLUSIVE)
                .initial_layout(vk::ImageLayout::UNDEFINED);
            let image = unsafe { self.device.create_image(&image_info, None) }
                .map_err(|e| format!("创建离屏图像失败: {}", e))?;
            let reqs = unsafe { self.device.get_image_memory_requirements(image) };
            let mt = self.pick_memory_type(reqs, true)?;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(reqs.size)
                .memory_type_index(mt);
            let memory = unsafe { self.device.allocate_memory(&alloc, None) }
                .map_err(|e| format!("分配离屏图像内存失败: {}", e))?;
            unsafe { self.device.bind_image_memory(image, memory, 0) }
                .map_err(|e| format!("绑定离屏图像内存失败: {}", e))?;
            let view_info = vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(self.swapchain_format)
                .subresource_range(
                    vk::ImageSubresourceRange::default()
                        .aspect_mask(vk::ImageAspectFlags::COLOR)
                        .base_mip_level(0)
                        .level_count(1)
                        .base_array_layer(0)
                        .layer_count(1),
                );
            let view = unsafe { self.device.create_image_view(&view_info, None) }
                .map_err(|e| format!("创建离屏图像视图失败: {}", e))?;
            self.swapchain_images.push(image);
            self.headless_image_memory.push(memory);
            self.swapchain_image_views.push(view);
        }
        self.headless_image = 0;
        log::info!(
            "RV3D_HEADLESS=1：离屏渲染 {}x{} ×{} 张（不创建交换链、不呈现、不会弹出窗口）",
            extent.width,
            extent.height,
            HEADLESS_IMAGES
        );
        Ok(())
    }

    pub(crate) fn init_swapchain(&mut self) -> Result<(), String> {
        if self.headless {
            return self.init_headless_target();
        }
        let surface_capabilities = unsafe {
            self.surface_loader
                .get_physical_device_surface_capabilities(self.physical_device, self.surface)
                .map_err(|e| format!("获取表面能力失败: {}", e))?
        };

        let surface_formats = unsafe {
            self.surface_loader
                .get_physical_device_surface_formats(self.physical_device, self.surface)
                .map_err(|e| format!("获取表面格式失败: {}", e))?
        };
        let format = surface_formats
            .iter()
            .find(|f| {
                f.format == vk::Format::B8G8R8A8_SRGB
                    && f.color_space == vk::ColorSpaceKHR::SRGB_NONLINEAR
            })
            .unwrap_or(&surface_formats[0]);

        let present_modes = unsafe {
            self.surface_loader
                .get_physical_device_surface_present_modes(self.physical_device, self.surface)
                .map_err(|e| format!("获取呈现模式失败: {}", e))?
        };
        // 呈现模式可被 RV3D_PRESENT_MODE 覆盖（immediate/mailbox/fifo），性能探针对比用。
        //
        // 🔴 2026-09-13：**补上 `mailbox`**。此前只有 immediate/fifo，而默认落在
        // IMMEDIATE —— 屏幕上是**持续撕裂**，在快速转视角时正好读成"残影/鬼影"
        // （用户 2026-09-13 报告"晃画面和跑动时枪有非常明显的残影"）。
        // 抓帧抓不到它：`PrintWindow` 拿的是已合成的完整帧，撕裂只发生在显示器上。
        //
        // 三种模式的取舍（原注释只记了前两条）：
        //   * FIFO   —— 独显直连下等不到 vblank 中断 ⇒ 主循环冻结（2026-08-23）
        //   * MAILBOX —— 不撕裂且不阻塞；原注释记的"笔记本混合切换时 device lost"
        //                是 MUX 切换场景，独显直连/手动模式下不触发
        //   * IMMEDIATE —— 最稳但撕裂
        // ⇒ 默认仍保持 IMMEDIATE（基准/压力测试要的是最稳 + 全速），
        //   **玩家路径由 `SteelFront.bat` 显式设成 mailbox**（见该文件）。
        let preferred = match self.present_mode_override {
            Some(m) => m,
            None => match crate::syscfg::cfg("RV3D_PRESENT_MODE").as_deref() {
                Some("immediate") => vk::PresentModeKHR::IMMEDIATE,
                Some("fifo") => vk::PresentModeKHR::FIFO,
                Some("mailbox") => vk::PresentModeKHR::MAILBOX,
                // 🔴 Android 默认改成 **MAILBOX**（2026-10-11 实机改）—— 原为 FIFO。
                //
                // 实测（<android-test-device> / Adreno 810，加了呈现模式诊断之后才看得见）：
                //   驱动支持: [MAILBOX, FIFO, SHARED_DEMAND_REFRESH, SHARED_CONTINUOUS_REFRESH]
                //   **IMMEDIATE 不在其中** ⇒ 请求它会被下面那句 `unwrap_or(FIFO)` 静默退回 FIFO，
                //   而 FIFO 同步 vsync ⇒ **渲染再快也 present 不出去**，被钉在屏幕刷新率上。
                //   性能档（1200×540）：FIFO 119.7 → **MAILBOX 148.5 fps（+24%）**。
                //
                // 为什么可以默认请求 MAILBOX：下面那句 `find(preferred).copied().unwrap_or(FIFO)`
                // 就是**运行时回退** —— 不支持 MAILBOX 的机型自动退回 FIFO，不会起不来；
                // 而且现在回退会打 WARN（见紧跟着的诊断），不会再静默。
                #[cfg(target_os = "android")]
                _ => vk::PresentModeKHR::MAILBOX,
                #[cfg(not(target_os = "android"))]
                _ => vk::PresentModeKHR::IMMEDIATE,
            },
        };
        let present_mode = present_modes
            .iter()
            .find(|&&m| m == preferred)
            .copied()
            .unwrap_or(vk::PresentModeKHR::FIFO);

        // 🔴 诊断补（2026-10-11）：**这个回退此前是静默的** —— 日志只打最终模式，
        // 看不出"我请求了什么、驱动到底支不支持"。排查"帧率封在屏幕刷新率"时
        // （用户实测 119.7 ≈ 120，而屏幕支持 120Hz），第一步就必须能回答这个问题：
        //   * 请求 IMMEDIATE 却回退到 FIFO ⇒ 呈现被 vsync 钉死，**渲染再快也present不出去**
        //   * 驱动支持 IMMEDIATE ⇒ 那是别的环节在限帧
        // 判据：这一行会打出驱动支持的**全集**，别再靠猜。
        if present_mode != preferred {
            log::warn!(
                "呈现模式回退：请求 {:?} 但驱动不支持 ⇒ 实得 {:?}（驱动支持: {:?}）",
                preferred,
                present_mode,
                present_modes
            );
        } else {
            log::info!("呈现模式：{:?}（驱动支持: {:?}）", present_mode, present_modes);
        }

        // 诊断（2026-10-09）：Android 上画面转了 90°，先把 surface 的真实能力打出来。
        log::info!(
            "surface: current_transform={:?} current_extent={}x{} window_extent={}x{} min={}x{} max={}x{}",
            surface_capabilities.current_transform,
            surface_capabilities.current_extent.width,
            surface_capabilities.current_extent.height,
            self.window_extent.width,
            self.window_extent.height,
            surface_capabilities.min_image_extent.width,
            surface_capabilities.min_image_extent.height,
            surface_capabilities.max_image_extent.width,
            surface_capabilities.max_image_extent.height
        );
        let extent = swapchain_extent_choice(
            surface_capabilities.current_extent,
            self.window_extent,
            surface_capabilities.min_image_extent,
            surface_capabilities.max_image_extent,
        );

        let image_count = {
            let mut count = surface_capabilities.min_image_count + 1;
            if surface_capabilities.max_image_count != 0 {
                count = count.min(surface_capabilities.max_image_count);
            }
            count
        };

        let mut queue_family_indices = vec![self.graphics_queue_family_index];
        if self.present_queue_family_index != self.graphics_queue_family_index {
            queue_family_indices.push(self.present_queue_family_index);
        }
        let sharing_mode = if queue_family_indices.len() > 1 {
            vk::SharingMode::CONCURRENT
        } else {
            vk::SharingMode::EXCLUSIVE
        };

        // COLOR_ATTACHMENT | TRANSFER_SRC：截图读回需要把 swapchain 图像作为
        // TRANSFER 源拷贝到 staging buffer（vkCmdCopyImageToBuffer 的 VUID 要求）。
        //
        // 🔴 **TRANSFER_DST（2026-09-15 补，未结案 #2 的直接证据）**：PT 实时通路把
        // `pt_img` blit 到 swapchain 图像（见本文件 PT present 段：先 barrier 到
        // `TRANSFER_DST_OPTIMAL`，再 `cmd_blit_image`），**那一步要求目标图像带 TRANSFER_DST**。
        // 缺它时开启验证层（`RV3D_VALIDATION=1`）当场报两条：
        //   * `VUID-vkCmdBlitImage-dstImage-00224`（dstImage 缺 TRANSFER_DST）
        //   * `VUID-VkImageMemoryBarrier-oldLayout-01213`（barrier 到 TRANSFER_DST_OPTIMAL）
        // 这正是"设 `pt_enable=true` 一启动就 `0xC0000005`"的来源：**非法用法驱动不报错，
        // 崩在别处**。PT 之前一直开不起来，所以这条从来没被验证层看见过。
        let mut swapchain_usage =
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC;
        if surface_capabilities
            .supported_usage_flags
            .contains(vk::ImageUsageFlags::TRANSFER_DST)
        {
            swapchain_usage |= vk::ImageUsageFlags::TRANSFER_DST;
        } else {
            log::warn!(
                "surface 不支持 TRANSFER_DST：PT 实时通路无法 blit 到交换链（PT 打开时画面会异常）"
            );
        }
        // 旋转（实机 2026-10-09）：Android 横屏时 `currentTransform` 是 ROTATE_90/270，
        // 而 `preTransform = currentTransform` 的语义是"我的图像内容**已经**转好了" ——
        // 引擎的投影并没有跟着转，于是画面整体转 90°（手机上实测）。
        // 桌面 `currentTransform` 恒为 IDENTITY，所以这条只在 Android 上生效。
        // 取 IDENTITY 让呈现引擎替我们转；它不在 supportedTransforms 里时退回原值。
        #[cfg(target_os = "android")]
        let pre_transform = if surface_capabilities
            .supported_transforms
            .contains(vk::SurfaceTransformFlagsKHR::IDENTITY)
        {
            vk::SurfaceTransformFlagsKHR::IDENTITY
        } else {
            surface_capabilities.current_transform
        };
        #[cfg(not(target_os = "android"))]
        let pre_transform = surface_capabilities.current_transform;
        let swapchain_create_info = vk::SwapchainCreateInfoKHR::default()
            .surface(self.surface)
            .min_image_count(image_count)
            .image_format(format.format)
            .image_color_space(format.color_space)
            .image_extent(extent)
            .image_array_layers(1)
            .image_usage(swapchain_usage)
            .image_sharing_mode(sharing_mode)
            .queue_family_indices(&queue_family_indices)
            .pre_transform(pre_transform)
            .composite_alpha(vk::CompositeAlphaFlagsKHR::OPAQUE)
            .present_mode(present_mode)
            .clipped(true);

        // 🔴 **传副本给驱动（2026-10-08 实测）**：NVIDIA 驱动会往这个"const"结构体里**回写**
        // `image_usage |= STORAGE`（关掉验证层后依然回写 ⇒ 不是验证层干的；见本节末尾注释），
        // 而验证层随后照被改过的结构体报 2 条 VUID（`02275` / `01778`，本机 10s 就能复现）。
        // 我们申请的用法本身合法（`COLOR_ATTACHMENT|TRANSFER_SRC[|TRANSFER_DST]`），
        // 用副本可以保证本函数下面读到的、以及日志里打印的，仍然是我们真正申请的那份。
        let create_info_for_driver = swapchain_create_info;
        self.swapchain = unsafe {
            self.swapchain_loader
                .create_swapchain(&create_info_for_driver, None)
                .map_err(|e| format!("创建交换链失败: {}", e))?
        };
        self.swapchain_images = unsafe {
            self.swapchain_loader
                .get_swapchain_images(self.swapchain)
                .map_err(|e| format!("获取交换链图像失败: {}", e))?
        };
        self.swapchain_format = format.format;
        self.swapchain_extent = extent;
        // 诊断（2026-08-15）：surface current_extent vs 最终 swapchain extent ——
        // 若 current_extent 是窗口逻辑尺寸而实际物理尺寸不同，画面会 1:1 错位
        // 🔴 这里打印 `swapchain_usage`（我们申请的），**不要**打印 create info 的字段：
        //    驱动回写后那个值会变成 `…|STORAGE`，日志就不准了（实测踩过）。
        log::info!(
            "swapchain diag: current_extent={}x{} final={}x{} flags={:?} min_images={} usage={:?}",
            surface_capabilities.current_extent.width,
            surface_capabilities.current_extent.height,
            extent.width,
            extent.height,
            create_info_for_driver.flags,
            create_info_for_driver.min_image_count,
            swapchain_usage
        );

        self.swapchain_image_views = self
            .swapchain_images
            .iter()
            .map(|&image| {
                let subresource_range = vk::ImageSubresourceRange::default()
                    .aspect_mask(vk::ImageAspectFlags::COLOR)
                    .base_mip_level(0)
                    .level_count(1)
                    .base_array_layer(0)
                    .layer_count(1);
                let view_create_info = vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(vk::ImageViewType::TYPE_2D)
                    .format(self.swapchain_format)
                    .subresource_range(subresource_range);
                unsafe {
                    self.device
                        .create_image_view(&view_create_info, None)
                        .map_err(|e| format!("创建图像视图失败: {e}"))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;

        log::info!(
            "交换链初始化完成: {}x{}, 格式: {:?}, 图像数: {}, present_mode: {:?}",
            extent.width,
            extent.height,
            format.format,
            image_count,
            present_mode
        );
        Ok(())
    }
    /// 创建并持久映射一个 HOST_VISIBLE | HOST_COHERENT 的 Uniform Buffer
    pub(crate) fn create_uniform_buffer(
        &self,
        size: u64,
    ) -> Result<(vk::Buffer, vk::DeviceMemory, *mut std::ffi::c_void), String> {
        let buffer_info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(vk::BufferUsageFlags::UNIFORM_BUFFER)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);

        let buffer = unsafe {
            self.device
                .create_buffer(&buffer_info, None)
                .map_err(|e| format!("创建 Uniform Buffer 失败: {}", e))?
        };

        let mem_requirements = unsafe {
            self.device.get_buffer_memory_requirements(buffer)
        };

        let mem_properties = unsafe {
            self.instance
                .get_physical_device_memory_properties(self.physical_device)
        };

        let memory_type = mem_properties
            .memory_types
            .iter()
            .enumerate()
            .find(|(i, mem_type)| {
                let type_mask = 1 << i;
                (mem_requirements.memory_type_bits & type_mask) != 0
                    && mem_type.property_flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE)
                    && mem_type.property_flags.contains(vk::MemoryPropertyFlags::HOST_COHERENT)
            })
            .map(|(i, _)| i as u32)
            .ok_or_else(|| "没有找到合适的内存类型（Uniform Buffer）".to_string())?;

        let alloc_info = vk::MemoryAllocateInfo::default()
            .allocation_size(mem_requirements.size)
            .memory_type_index(memory_type);

        let buffer_memory = unsafe {
            self.device
                .allocate_memory(&alloc_info, None)
                .map_err(|e| format!("分配 Uniform Buffer 内存失败: {}", e))?
        };

        unsafe {
            self.device
                .bind_buffer_memory(buffer, buffer_memory, 0)
                .map_err(|e| format!("绑定 Uniform Buffer 内存失败: {}", e))?;
        }

        let mapped = unsafe {
            self.device
                .map_memory(buffer_memory, 0, size, vk::MemoryMapFlags::empty())
                .map_err(|e| format!("映射 Uniform Buffer 内存失败: {}", e))?
        };

        Ok((buffer, buffer_memory, mapped))
    }
    pub(crate) fn init_command_pool(&mut self) -> Result<(), String> {
        let pool_create_info = vk::CommandPoolCreateInfo::default()
            .queue_family_index(self.graphics_queue_family_index)
            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);

        self.command_pool = unsafe {
            self.device
                .create_command_pool(&pool_create_info, None)
                .map_err(|e| format!("创建命令池失败: {}", e))?
        };
        Ok(())
    }
    pub(crate) fn init_command_buffers(&mut self) -> Result<(), String> {
        // 🔴 数量 = **在飞帧数**，不是交换链图像数：命令缓冲与 `in_flight_fences[slot]`
        // 一对一，`render()` 按 `current_frame` 取（判据见
        // `command_buffer_is_indexed_by_frame_slot_not_by_swapchain_image`）。
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(self.max_frames_in_flight as u32);

        self.command_buffers = unsafe {
            self.device
                .allocate_command_buffers(&alloc_info)
                .map_err(|e| format!("分配命令缓冲失败: {}", e))?
        };

        // 🔴 **删除"占位录制"**（2026-10-15，外部复核指出 A2，已对着代码确认）。
        //
        // 原来这里对每个在飞槽位录一遍：
        // ```text
        // for (i, &command_buffer) in self.command_buffers.iter().enumerate() {
        //     self.record_command_buffer(command_buffer, i % fbs, INSTANCE_COUNT, 0, ..)?;
        // }
        // ```
        // **这两条命令缓冲永远不会被 `vkQueueSubmit` 提交** —— `render()` 每帧都会重录
        // 当前槽位（见 `frame.rs` 里 `record_command_buffer` 的调用点），所以占位录制
        // 在"帧内容"上没有任何作用。
        //
        // 但它**有副作用**：`record_command_buffer` 在 PT 通路开着时通过 `Cell`
        // 直接改渲染器状态（`pt_view_sig` / `pt_reset` / `pt_frame`）——
        //   · `pt_reset.set(true)`（取景变化 ⇒ 要求清空累积）会被下一次占位录制**清成 false**；
        //   · `pt_frame` 会被**推进到"在飞槽位数"**。
        // ⇒ 真正第一帧提交时，着色器收到的已经是 `reset = false, frame = 2`，
        //   **首帧的累积清零被整个跳过** ⇒ 累积图里混进上一轮的残影或未初始化数据。
        // PT 默认关，所以只在开 PT 时表现；但那是"看着像拖影"的静默错误。
        //
        // ⚠️ 删掉是安全的：新分配的命令缓冲处于 initial 状态，**只有录过才能提交**，
        // 而唯一的提交路径（`frame.rs`）在提交前必然先录一次。
        Ok(())
    }
    pub(crate) fn init_sync_objects(&mut self) -> Result<(), String> {
        let semaphore_create_info = vk::SemaphoreCreateInfo::default();
        let fence_create_info =
            vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED);

        // image-available 与 fence **按在飞帧**分配：围栏在每帧开头就被等到，
        // 所以轮到同一个槽位时，上一次等待它的 submit 必然已经完成 ⇒ 复用合法。
        for _ in 0..self.max_frames_in_flight {
            let image_available = unsafe {
                self.device
                    .create_semaphore(&semaphore_create_info, None)
                    .map_err(|e| format!("创建信号量失败: {}", e))?
            };
            let fence = unsafe {
                self.device
                    .create_fence(&fence_create_info, None)
                    .map_err(|e| format!("创建围栏失败: {}", e))?
            };
            self.image_available_semaphores.push(image_available);
            self.in_flight_fences.push(fence);
        }
        // render-finished **按交换链图像**分配（理由见该函数文档）
        self.resize_render_finished_semaphores()?;
        Ok(())
    }
    /// 按**当前交换链图像数**重排 render-finished 信号量。
    ///
    /// ## 为什么不能按「在飞帧」分配（2026-09-15 由验证层抓出）
    ///
    /// 原来是 `render_finished_semaphores[current_frame]`（在飞帧 = 2），而交换链有 **3** 张图像。
    /// 打开验证层（`RV3D_VALIDATION=1`，本轮 mesh.spv 修好后才第一次真跑起来）立刻报：
    ///
    /// ```text
    /// vkQueueSubmit(): pSubmits[0].pSignalSemaphores[0] (VkSemaphore 0x910000000091) is being
    /// signaled by VkQueue ..., but it may still be in use by VkSwapchainKHR ...
    /// Most recently acquired image indices: [0], 1, 2.
    /// (Brackets mark the last use of VkSemaphore ... in a presentation operation.)
    /// VUID-vkQueueSubmit-pSignalSemaphores-00067
    /// ```
    ///
    /// 方括号标出那个信号量最后是被**图像 0** 的 present 用掉的 ——
    /// `vkQueuePresentKHR` **不保证**在 `vkQueueSubmit` 返回时就已经消费掉等待的信号量，
    /// 于是在飞帧轮回到同一槽位时会**重复 signal 一个仍被 present 持有的二值信号量**。
    ///
    /// 改成「每张交换链图像一个」之后契约才成立：`vkAcquireNextImageKHR` 返回图像 i
    /// **本身就保证**图像 i 不再被使用（那次 present 已执行完并释放它），
    /// 所以此刻重新 signal `render_finished[i]` 是合法的。
    ///
    /// ⚠ 调用前必须保证**设备已空闲**（`recreate_swapchain` 开头就 `wait_idle()`）：
    /// 销毁可能仍在被 pending present 等待的信号量同样是未定义行为。
    pub(crate) fn resize_render_finished_semaphores(&mut self) -> Result<(), String> {
        let want = self.swapchain_images.len();
        if self.render_finished_semaphores.len() == want {
            // 图像数没变：`recreate_swapchain` 已经 `wait_idle()`，旧信号量必然已无主，直接复用
            return Ok(());
        }
        let semaphore_create_info = vk::SemaphoreCreateInfo::default();
        for semaphore in std::mem::take(&mut self.render_finished_semaphores) {
            unsafe { self.device.destroy_semaphore(semaphore, None) };
        }
        for _ in 0..want {
            let semaphore = unsafe {
                self.device
                    .create_semaphore(&semaphore_create_info, None)
                    .map_err(|e| format!("创建 render-finished 信号量失败: {}", e))?
            };
            self.render_finished_semaphores.push(semaphore);
        }
        log::info!(
            "render-finished 信号量重排为 {} 个（= 交换链图像数，不再跟在飞帧数 {} 走）",
            self.render_finished_semaphores.len(),
            self.max_frames_in_flight
        );
        Ok(())
    }

    // ============================================================
    // 画质预设 / PNG 截图（公开 API）
    // ============================================================
    /// 重建交换链（窗口尺寸变化 / `交换链过期` / 5 秒尺寸自检三条路都调它）。
    /// 🔴 开头**必须** `wait_idle()`：销毁可能仍在被 pending present 等待的信号量与
    /// framebuffer 是未定义行为（见 `resize_render_finished_semaphores` 的文档）。
    ///
    /// 🔴 2026-09-25 复查补：这个函数**先销毁再重建**，中间有 8 个可能失败的步骤，而
    /// 调用方（`main.rs` 三处）以前都 `let _ =` 把错误丢掉 ⇒ 一旦中途失败，渲染器就带着
    /// **半销毁**的状态继续每帧 acquire/提交（拿空句柄调 Vulkan，日志里只有一串含义不明的报错）。
    /// 现在失败一律置 `swapchain_broken` 降级：不再提交帧，等下一次
    /// 重建**成功**时自动恢复。判据 = `frame_suppressed` 的单测。
    ///
    /// 🔴 2026-09-26 再加一层：失败原因若是**设备丢失**，那"下一次成功"永远不会来
    /// （本引擎没有重建设备的路径），置 `device_lost` 之后 `swapchain_recovery_allowed()`
    /// 恒假 ⇒ 调用方不再重试、不再刷日志。见该字段与 `is_device_lost_error` 的文档。
    /// 🔴 **重建 `VkSurfaceKHR`**（2026-10-13）—— Android 切后台再切回来黑屏的真正修法。
    ///
    /// 症状（真机实测，日志逐行）：
    /// ```text
    /// 生命周期：Suspended（surface 被系统收回），暂停渲染
    /// 生命周期：Resumed（surface 可用），恢复渲染
    /// E 重建交换链失败：获取表面能力失败: ERROR_SURFACE_LOST_KHR
    /// W Resumed 后重建交换链失败（等后续 Resized 重试）
    /// ⇒ 100% 黑屏（进程活着、输入有反应）
    /// ```
    ///
    /// 根因：Android 切后台时**系统回收原生窗口**，于是 `VkSurfaceKHR` 本身失效。
    /// `vkGetPhysicalDeviceSurfaceCapabilitiesKHR` 报 `ERROR_SURFACE_LOST_KHR`。
    /// **光重建交换链永远救不回来**（拿着死 surface 重试多少次都是同一个错）——
    /// 必须从**当前**窗口句柄重新创建 surface。此前全仓没有这条路径（只有退出时 destroy）。
    ///
    /// 顺序上的两个要点：
    /// 1. **先 `device_wait_idle`**：旧 surface 正被交换链与 framebuffer 引用着；
    /// 2. **新 surface 建成功之后才销毁旧的**（本仓"上传缓冲先建新的再拆旧的"同款约定）
    ///    —— 中途失败时原句柄保持有效，不会留下半销毁状态。
    ///
    /// 尾部直接复用 `try_recreate_swapchain()`：它已经含 swapchain + HUD framebuffer +
    /// 离屏场景图 + MSAA/深度/帧缓冲 + 命令缓冲 + 截图资源的完整重建序列（且经真机验证过），
    /// 这里再抄一份只会分叉。
    pub(crate) fn recreate_surface(&mut self, window: &winit::window::Window) -> Result<(), String> {
        log::warn!("重建 Vulkan 表面（旧 surface 已被系统回收，`ERROR_SURFACE_LOST_KHR`）");
        unsafe { self.device.device_wait_idle() }
            .map_err(|e| format!("重建表面前等待 GPU 空闲失败: {e}"))?;
        self.destroy_swapchain();

        let raw_handle = window
            .window_handle()
            .map_err(|e| format!("获取窗口句柄失败: {e:?}"))?
            .as_raw();
        let display_handle = window
            .display_handle()
            .map_err(|e| format!("获取显示句柄失败: {e:?}"))?
            .as_raw();
        let new_surface = unsafe {
            ash_window::create_surface(
                &self._entry,
                &self.instance,
                display_handle,
                raw_handle,
                None,
            )
            .map_err(|e| format!("重建 Vulkan 表面失败: {e:?}"))?
        };

        // 新 surface 已经拿到手 ⇒ 这时才换掉旧的（失败路径上面已经 return，旧句柄仍然有效）
        let old = self.surface;
        self.surface = new_surface;
        unsafe { self.surface_loader.destroy_surface(old, None) };

        // 🔴 **标志必须在这里维护**（2026-10-15，外部复核指出，已对着真机日志复核确认）。
        //
        // 原来的写法是：`recreate_surface` 全程不碰 `swapchain_broken`，
        // 而全仓唯一的写点在 `recreate_swapchain()` 里 —— 于是恢复了后台之后：
        //   ① `recreate_swapchain()` 先失败 ⇒ 置 true
        //   ② `recreate_surface()` 成功（表面与交换链都建好了）⇒ **标志仍是 true**
        //   ③ `frame_suppressed` 每帧早退 ⇒ 继续黑屏
        //   ④ **下一帧**每帧恢复块再调一次 `recreate_swapchain()`，这次成功 ⇒ 才置 false
        // ⇒ 多黑 `RECREATE_RETRY_MIN_SECS` 那么久，还白重建一次交换链。
        // 真机日志里"交换链初始化完成"出现**两次**就是这个多跑的回合
        // （2026-10-13 验证时看到了那两行，但把它当成了无关噪声 —— 是漏判）。
        //
        // 现在：拆掉旧交换链之后先置 true 保底（中途失败时保持帧抑制、
        // 不会拿已销毁的句柄去调 Vulkan），全部重建成功再置 false。
        self.swapchain_broken = true;
        if let Err(e) = self.try_recreate_swapchain() {
            // 失败 ⇒ 保持 true（帧继续被抑制，等下一次限流窗口重试）
            return Err(e);
        }
        self.swapchain_broken = false;
        log::info!("Vulkan 表面重建完成，渲染恢复");
        Ok(())
    }

    /// 交换链是否处于**降级**状态（重建中途失败 ⇒ `frame_suppressed` 会跳过每一帧）。
    ///
    /// 为什么需要这个访问器（2026-10-12）：调用方要在**每帧**判断"要不要给一次恢复机会"，
    /// 而原来只有 `swapchain_recovery_allowed()` —— 它只看"值不值得试"，**看不出当前是不是
    /// 正处于降级**。于是每帧调用它会变成"每帧都重建交换链"（即使一切正常）。
    /// 两个判据分工不同：本函数回答"现在坏没坏"，那个回答"现在该不该试"。
    pub(crate) fn swapchain_broken(&self) -> bool {
        self.swapchain_broken
    }

    /// 现在**值不值得**再试一次交换链重建（`main.rs` 三处重建入口的判据）。
    /// 语义与判据全在纯函数 `should_retry_swapchain` 里，这里只是把"距上次多久"喂进去。
    pub(crate) fn swapchain_recovery_allowed(&self) -> bool {
        should_retry_swapchain(
            self.device_lost,
            self.swapchain_broken,
            self.last_recreate_attempt.elapsed().as_secs_f32(),
        )
    }
    /// 更新「窗口物理尺寸」（`Window::inner_size()`）。**必须在 `recreate_swapchain()`
    /// 之前调用**，否则 Wayland 下重建出来的交换链还是上一次的尺寸（`currentExtent`
    /// 未定义 ⇒ 尺寸只能来自这里，见 `window_extent` 字段与 `swapchain_extent_choice`）。
    ///
    /// 为什么不让 `init_swapchain` 自己去问窗口：`init_swapchain` 只有 `&mut self`，
    /// 拿不到 `Window`，而 Vulkan 的 surface 创建与窗口生命周期是分开的两件事
    /// （见 `Renderer::new(window: &Window)`）—— 把窗口尺寸作为**显式输入**传进来，
    /// 比让渲染器持有窗口引用更不容易出借用冲突，也让这条依赖在类型上可见。
    pub(crate) fn set_window_extent(&mut self, width: u32, height: u32) {
        self.window_extent = vk::Extent2D { width, height };
    }
    pub(crate) fn recreate_swapchain(&mut self) -> Result<(), String> {
        self.last_recreate_attempt = Instant::now();
        let r = self.try_recreate_swapchain();
        self.swapchain_broken = r.is_err();
        if let Err(e) = &r {
            if is_device_lost_error(e) {
                // 不可恢复：把结论**讲明白一次**，然后彻底停下来
                self.device_lost = true;
                log::error!(
                    "设备已丢失（VK_ERROR_DEVICE_LOST，不可恢复）：停止提交与交换链重建，需要重启进程。原因：{}",
                    e
                );
            } else {
                log::error!(
                    "重建交换链失败：{} —— 进入降级（不再提交帧；下一次重建成功即恢复）",
                    e
                );
            }
        }
        r
    }
    pub(crate) fn try_recreate_swapchain(&mut self) -> Result<(), String> {
        self.wait_idle()?;
        self.destroy_swapchain();
        self.init_swapchain()?;
        // 交换链图像数可能变了 ⇒ render-finished 信号量的个数必须跟着变
        // （此处设备已空闲，销毁/重建都安全）
        self.resize_render_finished_semaphores()?;
        // 🔴 HUD overlay 的 framebuffer 绑的是**交换链 ImageView**，必须跟着重建 ——
        // 漏掉这一步就是未结案 #2：PT 通路随后用一组指向已销毁 ImageView 的 framebuffer
        // （见 `recreate_hud_framebuffers` 的文档）
        self.recreate_hud_framebuffers()?;
        // 交换链尺寸可能变了 ⇒ 内部渲染分辨率要重算、离屏场景图要重建
        self.init_scene_resources()?;
        self.init_msaa_resources()?;
        self.init_depth_resources()?;
        self.init_framebuffers()?;
        self.init_ssao()?;
        self.recreate_command_buffers()?;
        // 交换链尺寸/图像已变化：截图读回资源按旧 extent 创建，作废并清掉 pending 请求
        // （下次 capture_screenshot 时惰性重建）
        self.destroy_screenshot_resources();
        self.screenshot_request = None;
        Ok(())
    }
    pub(crate) fn recreate_command_buffers(&mut self) -> Result<(), String> {
        unsafe {
            self.device
                .free_command_buffers(self.command_pool, &self.command_buffers);
        }
        // 同 `init_command_buffers`：数量按**在飞帧数**（命令缓冲与围栏槽位一对一）
        let alloc_info = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.command_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(self.max_frames_in_flight as u32);
        self.command_buffers = unsafe {
            self.device
                .allocate_command_buffers(&alloc_info)
                .map_err(|e| format!("重新分配命令缓冲失败: {}", e))?
        };
        // 🔴 同 `init_command_buffers`：**不再做占位录制**（见那里的说明）。
        // 重建发生在窗口尺寸变化 / 切后台回来 —— 恰恰是 `pt_view_sig` 最可能变化的时刻，
        // 占位录制会把刚置上的 `pt_reset = true` 清掉、并把 `pt_frame` 推进若干帧
        // ⇒ 重建后的第一帧不清空累积图。
        Ok(())
    }
    pub(crate) fn destroy_swapchain(&mut self) {
        // SSAO 合成资源（framebuffer/view/image/sets）依赖旧尺寸与旧场景图句柄 ⇒ 先拆
        let _ = self.destroy_ssao_swapchain_dependent();
        // HUD overlay 的 framebuffer 引用 `swapchain_image_views`，**必须先于它们销毁**
        // （2026-09-15 补：此前这里漏了它，于是每次重建都留下一组悬空句柄）
        for &framebuffer in &self.hud_framebuffers {
            unsafe { self.device.destroy_framebuffer(framebuffer, None) };
        }
        self.hud_framebuffers.clear();
        for &framebuffer in &self.framebuffers {
            unsafe { self.device.destroy_framebuffer(framebuffer, None) };
        }
        self.framebuffers.clear();
        for &image_view in &self.swapchain_image_views {
            unsafe { self.device.destroy_image_view(image_view, None) };
        }
        self.swapchain_image_views.clear();
        // 无头离屏：交换链图像是**我们自己创建的**（不归 vkSwapchainKHR 所有）⇒ 必须显式回收；
        // 正常模式下这个列表由 swapchain 持有，不能在这里 destroy（会二次销毁）。
        if self.headless {
            for &image in &self.swapchain_images {
                unsafe { self.device.destroy_image(image, None) };
            }
            self.swapchain_images.clear();
            for &memory in &self.headless_image_memory {
                unsafe { self.device.free_memory(memory, None) };
            }
            self.headless_image_memory.clear();
        }
        // 深度资源
        for &view in &self.depth_image_views {
            unsafe { self.device.destroy_image_view(view, None) };
        }
        self.depth_image_views.clear();
        for (&image, &memory) in self
            .depth_images
            .iter()
            .zip(self.depth_images_memory.iter())
        {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
        }
        self.depth_images.clear();
        self.depth_images_memory.clear();
        // SSAO 前置：深度 resolve 目标（每交换链图像一张）
        for &view in &self.depth_resolve_views {
            unsafe { self.device.destroy_image_view(view, None) };
        }
        self.depth_resolve_views.clear();
        for (&image, &memory) in self
            .depth_resolve_images
            .iter()
            .zip(self.depth_resolve_memory.iter())
        {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
        }
        self.depth_resolve_images.clear();
        self.depth_resolve_memory.clear();
        // MSAA 颜色附件
        for &view in &self.msaa_image_views {
            unsafe { self.device.destroy_image_view(view, None) };
        }
        self.msaa_image_views.clear();
        for (&image, &memory) in self
            .msaa_images
            .iter()
            .zip(self.msaa_image_memory.iter())
        {
            unsafe {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
        }
        self.msaa_images.clear();
        self.msaa_image_memory.clear();
        if self.swapchain != vk::SwapchainKHR::null() {
            unsafe {
                self.swapchain_loader
                    .destroy_swapchain(self.swapchain, None);
            }
            self.swapchain = vk::SwapchainKHR::null();
        }
    }
}
