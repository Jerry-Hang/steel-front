// 由 src/engine/renderer.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            self.wait_idle_checked();

            // 2026-08-29 显存纪律：PT 常驻资源（AS/管线/图像）显式销毁——退出后驱动立刻回收！
            self.destroy_pt_resident();

            // 释放截图读回资源（staging buffer + fence）
            self.destroy_screenshot_resources();

            // 无头离屏：这些 Image 不归交换链所有，必须显式销毁（正常模式列表为空）
            // 释放同步对象
            for &fence in &self.in_flight_fences {
                self.device.destroy_fence(fence, None);
            }
            for &semaphore in &self.render_finished_semaphores {
                self.device.destroy_semaphore(semaphore, None);
            }
            for &semaphore in &self.image_available_semaphores {
                self.device.destroy_semaphore(semaphore, None);
            }

            // 释放命令池
            self.device.destroy_command_pool(self.command_pool, None);

            // 释放帧缓冲
            for &framebuffer in &self.framebuffers {
                self.device.destroy_framebuffer(framebuffer, None);
            }
            // HUD overlay 的 framebuffer（只被 PT 通路消费，见 recreate_hud_framebuffers）
            for &framebuffer in &self.hud_framebuffers {
                self.device.destroy_framebuffer(framebuffer, None);
            }

            // 无头离屏：交换链图像是**我们自己创建的**，必须显式回收。
            // 🔴 顺序：**必须在 framebuffer 之后**（framebuffer 引用这些 ImageView；
            //    先销毁 view 再销毁 framebuffer = 未定义行为，实测退出时段错误）。
            if self.headless {
                for &view in &self.swapchain_image_views {
                    self.device.destroy_image_view(view, None);
                }
                self.swapchain_image_views.clear();
                for &image in &self.swapchain_images {
                    self.device.destroy_image(image, None);
                }
                self.swapchain_images.clear();
                for &memory in &self.headless_image_memory {
                    self.device.free_memory(memory, None);
                }
                self.headless_image_memory.clear();
            }

            // 释放管线
            if self.soldier_skin_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.soldier_skin_pipeline, None);
            }
            if self.pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.pipeline, None);
            }
            for (b, m) in [
                (self.soldier_vertex_buffer, self.soldier_vertex_buffer_memory),
                (self.soldier_skin_buffer, self.soldier_skin_buffer_memory),
                (self.soldier_index_buffer, self.soldier_index_buffer_memory),
            ] {
                if b != vk::Buffer::null() { self.device.destroy_buffer(b, None); }
                if m != vk::DeviceMemory::null() { self.device.free_memory(m, None); }
            }
            if self.gun_pipeline_depth != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.gun_pipeline_depth, None);
            }
            if self.gun_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.gun_pipeline, None);
            }
            if self.rain_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.rain_pipeline, None);
            }
            if self.rain_pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.rain_pipeline_layout, None);
            }
            if self.sky_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.sky_pipeline, None);
            }
            if self.sky_pipeline_layout != vk::PipelineLayout::null() {
                self.device
                    .destroy_pipeline_layout(self.sky_pipeline_layout, None);
            }
            if self.pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.pipeline_layout, None);
            }
            // 释放可选网格着色器管线（mesh_enabled=false 时为 null，直接跳过）
            if self.mesh_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.mesh_pipeline, None);
            }
            if self.mesh_pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.mesh_pipeline_layout, None);
            }
            // 释放 HUD 覆盖层（独立 pipeline / 顶点缓冲）
            if self.hud_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.hud_pipeline, None);
            }
            if self.hud_overlay_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.hud_overlay_pipeline, None);
            }
            if self.hud_pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.hud_pipeline_layout, None);
            }
            // HUD 顶点缓冲按在飞帧槽位各一份（2026-12-15 复核 UR-03）
            for &buffer in &self.hud_vertex_buffers {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
            }
            for &memory in &self.hud_vertex_buffers_memory {
                if memory != vk::DeviceMemory::null() {
                    self.device.free_memory(memory, None);
                }
            }
            // 🧊 释放 HUD 磨砂玻璃的那套资源（2026-09-26 补）：图像 / 内存 / 视图 / 采样器 /
            // 描述符池 + set layout。**这五样是当天新加的，当时没进释放清单** ——
            // 是 `tools/audit_vk_resources.py` 在它自己上线两小时后抓出来的
            // （"no release call found: 5"，全部指向这几个字段）。
            // 顺序：先释放依赖资源的池/layout，再拆 view/sampler，最后 image + memory。
            if self.hud_glass_pool != vk::DescriptorPool::null() {
                self.device.destroy_descriptor_pool(self.hud_glass_pool, None);
                self.hud_glass_pool = vk::DescriptorPool::null();
                self.hud_glass_set = vk::DescriptorSet::null();
            }
            if self.hud_glass_set_layout != vk::DescriptorSetLayout::null() {
                self.device
                    .destroy_descriptor_set_layout(self.hud_glass_set_layout, None);
                self.hud_glass_set_layout = vk::DescriptorSetLayout::null();
            }
            if self.menu_blur_view != vk::ImageView::null() {
                self.device.destroy_image_view(self.menu_blur_view, None);
                self.menu_blur_view = vk::ImageView::null();
            }
            if self.menu_blur_sampler != vk::Sampler::null() {
                self.device.destroy_sampler(self.menu_blur_sampler, None);
                self.menu_blur_sampler = vk::Sampler::null();
            }
            if self.menu_blur_image != vk::Image::null() {
                self.device.destroy_image(self.menu_blur_image, None);
                self.menu_blur_image = vk::Image::null();
            }
            if self.menu_blur_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.menu_blur_memory, None);
                self.menu_blur_memory = vk::DeviceMemory::null();
            }
            // 释放第一人称枪模缓冲
            if self.gun_vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.gun_vertex_buffer, None);
            }
            if self.gun_vertex_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.gun_vertex_buffer_memory, None);
            }
            if self.gun_index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.gun_index_buffer, None);
            }
            if self.gun_index_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.gun_index_buffer_memory, None);
            }
            // 道具合并网格缓冲（先解映射再释放内存，顺序不能反）
            if self.prop_mapped != std::ptr::null_mut() {
                self.device.unmap_memory(self.prop_vertex_memory);
                self.prop_mapped = std::ptr::null_mut();
            }
            if self.prop_vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.prop_vertex_buffer, None);
            }
            if self.prop_vertex_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.prop_vertex_memory, None);
            }
            if self.prop_index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.prop_index_buffer, None);
            }
            if self.prop_index_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.prop_index_memory, None);
            }
            if self.prop_sh_vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.prop_sh_vertex_buffer, None);
            }
            if self.prop_sh_vertex_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.prop_sh_vertex_memory, None);
            }
            if self.prop_sh_index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.prop_sh_index_buffer, None);
            }
            if self.prop_sh_index_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.prop_sh_index_memory, None);
            }
            // 🏢 PT 道具逐三角属性表（道具进 BLAS 专项）：渲染器自有的 device-local
            //   缓冲，teardown 必须销毁，否则验证层在设备销毁时报泄漏
            if self.prop_attr_buf != vk::Buffer::null() {
                self.device.destroy_buffer(self.prop_attr_buf, None);
            }
            if self.prop_attr_mem != vk::DeviceMemory::null() {
                self.device.free_memory(self.prop_attr_mem, None);
            }
            if self.render_pass != vk::RenderPass::null() {
                self.device.destroy_render_pass(self.render_pass, None);
            }

            // ---- 新增：释放 Descriptor 和 Uniform Buffer ----
            if self.descriptor_pool != vk::DescriptorPool::null() {
                self.device.destroy_descriptor_pool(self.descriptor_pool, None);
            }
            if self.descriptor_set_layout != vk::DescriptorSetLayout::null() {
                self.device.destroy_descriptor_set_layout(self.descriptor_set_layout, None);
            }
            for &mapped in &self.uniform_mapped {
                // unmap 不需要判断 null，ash 会处理
                if !mapped.is_null() {
                    // 注意：ash 的 unmap 需要 DeviceMemory，我们逐个处理
                }
            }
            for (i, &buffer) in self.uniform_buffers.iter().enumerate() {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
                if let Some(&mem) = self.uniform_buffers_memory.get(i) {
                    if mem != vk::DeviceMemory::null() {
                        self.device.free_memory(mem, None);
                    }
                }
            }

            // 释放光照 Uniform Buffer
            for (i, &buffer) in self.light_uniform_buffers.iter().enumerate() {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
                if let Some(&mem) = self.light_uniform_buffers_memory.get(i) {
                    if mem != vk::DeviceMemory::null() {
                        self.device.free_memory(mem, None);
                    }
                }
            }

            // 释放阴影贴图资源（framebuffer 先于 render pass；descriptor sets 随 pool 释放）
            if self.shadow_framebuffer != vk::Framebuffer::null() {
                self.device.destroy_framebuffer(self.shadow_framebuffer, None);
            }
            // 动态阴影图的 framebuffer 同样引用 `shadow_render_pass`，必须与静态那张一起
            // 先于 render pass 销毁（2026-12-15 复核 UR-04：原来它在 :296 才销毁，晚于 :253 的
            // `destroy_render_pass`，与上一条注释自相矛盾）。
            if self.shadow_dyn_framebuffer != vk::Framebuffer::null() {
                self.device.destroy_framebuffer(self.shadow_dyn_framebuffer, None);
            }
            if self.shadow_skin_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.shadow_skin_pipeline, None);
            }
            if self.shadow_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.shadow_pipeline, None);
            }
            if self.shadow_pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.shadow_pipeline_layout, None);
            }
            if self.shadow_render_pass != vk::RenderPass::null() {
                self.device.destroy_render_pass(self.shadow_render_pass, None);
            }
            // 🔴 `hud_render_pass` 原来一直漏在这里（2026-10-15，外部复核指出 A4，已确认）：
            // 本文件只销毁了 `render_pass` 与 `shadow_render_pass`，而 HUD **overlay pass**
            // 用的是**独立**的 `hud_render_pass`（见 `renderer.rs` 的字段文档）。
            // 它只在进程退出时漏一次，影响面小；但既然上面两个都销毁了，它没有理由例外。
            // ⚠️ 顺序同另外两个：**render pass 必须在它对应的 framebuffer 之后销毁** ——
            // 上面销毁 `hud_framebuffers` 的时机早于这里，顺序是对的。
            if self.hud_render_pass != vk::RenderPass::null() {
                self.device.destroy_render_pass(self.hud_render_pass, None);
            }
            if self.shadow_descriptor_set_layout != vk::DescriptorSetLayout::null() {
                self.device
                    .destroy_descriptor_set_layout(self.shadow_descriptor_set_layout, None);
            }
            for (i, &buffer) in self.shadow_ubo_buffers.iter().enumerate() {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
                if let Some(&mem) = self.shadow_ubo_memory.get(i) {
                    if mem != vk::DeviceMemory::null() {
                        self.device.free_memory(mem, None);
                    }
                }
            }
            if self.shadow_cmp_sampler != vk::Sampler::null() {
                self.device.destroy_sampler(self.shadow_cmp_sampler, None);
                self.shadow_cmp_sampler = vk::Sampler::null();
            }
            if self.shadow_sampler != vk::Sampler::null() {
                self.device.destroy_sampler(self.shadow_sampler, None);
            }
            if self.shadow_image_view != vk::ImageView::null() {
                self.device.destroy_image_view(self.shadow_image_view, None);
            }
            if self.shadow_image != vk::Image::null() {
                self.device.destroy_image(self.shadow_image, None);
            }
            if self.shadow_image_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.shadow_image_memory, None);
            }
            // 动态阴影图（第二张）：framebuffer 已在上面随静态图先拆；这里拆 view → image → memory
            if self.shadow_dyn_image_view != vk::ImageView::null() {
                self.device.destroy_image_view(self.shadow_dyn_image_view, None);
            }
            if self.shadow_dyn_image != vk::Image::null() {
                self.device.destroy_image(self.shadow_dyn_image, None);
            }
            if self.shadow_dyn_image_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.shadow_dyn_image_memory, None);
            }

            // 释放图像视图
            for &image_view in &self.swapchain_image_views {
                self.device.destroy_image_view(image_view, None);
            }

            // 释放深度资源
            for &view in &self.depth_image_views {
                self.device.destroy_image_view(view, None);
            }
            for (&image, &memory) in self
                .depth_images
                .iter()
                .zip(self.depth_images_memory.iter())
            {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }

            // 🔴 **这里是手抄的 `destroy_swapchain` 副本，抄漏了三样**（2026-10-15，
            // 外部复核指出 A4，已对着代码确认）：
            //   ① `msaa_*` 三件套（`destroy_swapchain` 里有，这里没有）；
            //   ② `scene_*` 三件套（`2026-10-11` 新增的离屏场景图，**两处都没有** ——
            //      重建路径靠 `init_scene_resources` 自己"先拆旧的"兜住，退出时没人管）；
            //   ③ `hud_render_pass`（只有 `render_pass` / `shadow_render_pass` 被销毁）。
            //
            // ⇒ 进程退出时漏释放一批图像/显存与一个 render pass。
            // **影响面比"每次重建都泄漏"小得多**（Vulkan 对象在进程退出时由驱动回收），
            // 所以这条排在最后修；但它说明了一个更值钱的问题：
            // **手抄一份销毁清单 ⇒ 两边静默分叉**（仓库教训 15 的同一形态）。
            // ⚠️ 本轮只**补齐漏项**，不做"改成调用 `destroy_swapchain()`"的重构 ——
            // 那要连带删掉上面 5 段重复代码，属独立改动，不该和本修复混在一个提交里。
            for &view in &self.msaa_image_views {
                self.device.destroy_image_view(view, None);
            }
            for (&image, &memory) in self
                .msaa_images
                .iter()
                .zip(self.msaa_image_memory.iter())
            {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }
            // 离屏场景图（内部渲染分辨率）—— 顺序与 `init_scene_resources` 的"先拆旧的"一致
            for &view in &self.scene_image_views {
                self.device.destroy_image_view(view, None);
            }
            for (&image, &memory) in self
                .scene_images
                .iter()
                .zip(self.scene_image_memory.iter())
            {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }

            // ---- SSAO 资源（2026-12-15 复核 UR-05 补）----------------------------
            // ① 按交换链尺寸分配的（framebuffer / view / image / descriptor set）：走统一拆卸函数
            //    （原先只有 `destroy_swapchain` 调它，Drop 没调 ⇒ 默认桌面 SSAO 开+MSAA4 每局退出都漏）；
            // ② 一次性对象（pool / set_layout / pipeline / pipeline_layout / render_pass）从没被销毁过。
            let _ = self.destroy_ssao_swapchain_dependent();
            if self.ssao_pool != vk::DescriptorPool::null() {
                self.device.destroy_descriptor_pool(self.ssao_pool, None);
            }
            if self.ssao_set_layout != vk::DescriptorSetLayout::null() {
                self.device.destroy_descriptor_set_layout(self.ssao_set_layout, None);
            }
            if self.ssao_pipeline != vk::Pipeline::null() {
                self.device.destroy_pipeline(self.ssao_pipeline, None);
            }
            if self.ssao_pipeline_layout != vk::PipelineLayout::null() {
                self.device.destroy_pipeline_layout(self.ssao_pipeline_layout, None);
            }
            if self.ssao_render_pass != vk::RenderPass::null() {
                self.device.destroy_render_pass(self.ssao_render_pass, None);
            }
            // 深度 resolve 目标（SSAO 前置）：与 `swapchain.rs::destroy_swapchain` 同一套顺序
            for &view in &self.depth_resolve_views {
                self.device.destroy_image_view(view, None);
            }
            for (&image, &memory) in self
                .depth_resolve_images
                .iter()
                .zip(self.depth_resolve_memory.iter())
            {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            }

            // 释放交换链
            if self.swapchain != vk::SwapchainKHR::null() {
                self.swapchain_loader.destroy_swapchain(self.swapchain, None);
            }

            // 释放顶点缓冲
            if self.vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.vertex_buffer, None);
            }
            if self.vertex_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.vertex_buffer_memory, None);
            }
            if self.index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.index_buffer, None);
            }
            if self.index_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.index_buffer_memory, None);
            }
            if self.far_vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.far_vertex_buffer, None);
            }
            if self.far_vertex_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.far_vertex_buffer_memory, None);
            }
            if self.far_index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.far_index_buffer, None);
            }
            if self.far_index_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.far_index_buffer_memory, None);
            }
            if self.ground_vertex_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.ground_vertex_buffer, None);
            }
            if self.ground_vertex_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.ground_vertex_buffer_memory, None);
            }
            if self.ground_index_buffer != vk::Buffer::null() {
                self.device.destroy_buffer(self.ground_index_buffer, None);
            }
            if self.ground_index_buffer_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.ground_index_buffer_memory, None);
            }
            // NPC 近似几何：球（头）与圆柱（四肢）。这两对缓冲由 `create_sphere_geometry` /
            // `create_cylinder_geometry` 在 init 时各建一次，**此前不在任何释放表里**
            // （2026-09-26 用 tools/audit_vk_resources.py 扫出来的）：一次性小泄漏，但退出路径
            // 不完整就会被后来照抄这段的人继续放大。
            for (b, m) in [
                (self.sphere_vertex_buffer, self.sphere_vertex_buffer_memory),
                (self.sphere_index_buffer, self.sphere_index_buffer_memory),
                (self.cylinder_vertex_buffer, self.cylinder_vertex_buffer_memory),
                (self.cylinder_index_buffer, self.cylinder_index_buffer_memory),
            ] {
                if b != vk::Buffer::null() {
                    self.device.destroy_buffer(b, None);
                }
                if m != vk::DeviceMemory::null() {
                    self.device.free_memory(m, None);
                }
            }
            // 释放地形 LOD 网格（顶点/索引缓冲）
            for mesh in &self.terrain_lods {
                for &buffer in &mesh.vertex_buffers {
                    if buffer != vk::Buffer::null() {
                        self.device.destroy_buffer(buffer, None);
                    }
                }
                for &memory in &mesh.vertex_buffers_memory {
                    if memory != vk::DeviceMemory::null() {
                        self.device.free_memory(memory, None);
                    }
                }
                if mesh.index_buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(mesh.index_buffer, None);
                }
                if mesh.index_memory != vk::DeviceMemory::null() {
                    self.device.free_memory(mesh.index_memory, None);
                }
            }
            // 道具分块（chunk）与道具 LOD 缓冲（2026-12-15 复核 UR-05 补；此前从未销毁）
            for (b, m) in [
                (self.chunk_vertex_buffer, self.chunk_vertex_memory),
                (self.chunk_index_buffer, self.chunk_index_memory),
            ] {
                if b != vk::Buffer::null() {
                    self.device.destroy_buffer(b, None);
                }
                if m != vk::DeviceMemory::null() {
                    self.device.free_memory(m, None);
                }
            }
            for set in &self.prop_lods {
                if set.vertex_buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(set.vertex_buffer, None);
                }
                if set.vertex_memory != vk::DeviceMemory::null() {
                    self.device.free_memory(set.vertex_memory, None);
                }
                if set.index_buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(set.index_buffer, None);
                }
                if set.index_memory != vk::DeviceMemory::null() {
                    self.device.free_memory(set.index_memory, None);
                }
            }
            for &buffer in &self.instance_buffers {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
            }
            for &memory in &self.instance_buffers_memory {
                if memory != vk::DeviceMemory::null() {
                    self.device.free_memory(memory, None);
                }
            }
            // GPU 骨骼变换第 2 步：固定上限关节矩阵存储缓冲（先解映射再销毁，随后置空）
            for (i, &mapped) in self.soldier_joint_mapped.iter().enumerate() {
                if !mapped.is_null() {
                    if let Some(&memory) = self.soldier_joint_buffers_memory.get(i) {
                        if memory != vk::DeviceMemory::null() {
                            self.device.unmap_memory(memory);
                        }
                    }
                }
            }
            self.soldier_joint_mapped.clear();
            for &buffer in &self.soldier_joint_buffers {
                if buffer != vk::Buffer::null() {
                    self.device.destroy_buffer(buffer, None);
                }
            }
            self.soldier_joint_buffers.clear();
            for &memory in &self.soldier_joint_buffers_memory {
                if memory != vk::DeviceMemory::null() {
                    self.device.free_memory(memory, None);
                }
            }
            self.soldier_joint_buffers_memory.clear();

            // 释放纹理资源
            if self.texture_sampler != vk::Sampler::null() {
                self.device.destroy_sampler(self.texture_sampler, None);
            }
            if self.texture_image_view != vk::ImageView::null() {
                self.device.destroy_image_view(self.texture_image_view, None);
            }
            if self.texture_image != vk::Image::null() {
                self.device.destroy_image(self.texture_image, None);
            }
            if self.texture_image_memory != vk::DeviceMemory::null() {
                self.device.free_memory(self.texture_image_memory, None);
            }
            // 释放 marker/NPC 程序化皮肤纹理 + 地面微细节层 + 建筑立面贴图
            // 🔴 wall_* 三项是 2026-12-15 由 `tools/audit_vk_resources.py` 抓到的遗漏：
            //    textures.rs 里创建并赋值，但这张表当时只列了四组，退出/Drop 时没销毁。
            for (img, mem, view) in [
                (
                    self.skin_marker_image,
                    self.skin_marker_memory,
                    self.skin_marker_image_view,
                ),
                (
                    self.skin_npc_image,
                    self.skin_npc_memory,
                    self.skin_npc_image_view,
                ),
                (
                    self.ground_detail_image,
                    self.ground_detail_memory,
                    self.ground_detail_image_view,
                ),
                (
                    self.prop_atlas_image,
                    self.prop_atlas_memory,
                    self.prop_atlas_image_view,
                ),
                (
                    self.wall_image,
                    self.wall_memory,
                    self.wall_image_view,
                ),
            ] {
                if view != vk::ImageView::null() {
                    self.device.destroy_image_view(view, None);
                }
                if img != vk::Image::null() {
                    self.device.destroy_image(img, None);
                }
                if mem != vk::DeviceMemory::null() {
                    self.device.free_memory(mem, None);
                }
            }

            // 释放逻辑设备
            self.device.destroy_device(None);

            // 释放表面
            self.surface_loader.destroy_surface(self.surface, None);

            // 释放调试回调
            if let (Some(ref debug_utils), Some(messenger)) =
                (&self.debug_utils, self.debug_messenger)
            {
                debug_utils.destroy_debug_utils_messenger(messenger, None);
            }

            // 释放实例
            self.instance.destroy_instance(None);
        }
    }
}
