// 由 src/engine/renderer.rs 拆出（纯移动：块内容逐字节一致，判据 tools/refactor_move_check.py）。
// 本模块是 `renderer` 的后代 ⇒ 照旧看得见 Renderer 的私有字段、私有方法与文件作用域私有项；
// `use super::*;` 把上一层的名字（含它的 use 绑定）转发进来。
use super::*;

impl Renderer {
    /// HUD 是否**必须**走覆盖层 pass（即：不在主 pass 里画）。
    ///
    /// 两个独立理由，任一成立即可：
    /// 1. 🧊 **磨砂玻璃**：玻璃要采"面板背后的画面"，而主 pass 里不能采样自己的附件；
    /// 2. **内部渲染分辨率 < 交换链**（`RV3D_RENDER_SCALE`）：HUD 留主 pass 里画会被
    ///    随后的升采样 blit 一起放大 ⇒ 文字糊掉。官方（Snapdragon GSR 文档）明确要求
    ///    「2D UI 应在设备分辨率单独渲染叠加」。
    ///
    /// 把两个理由收在**一个**判据里，是为了不让"要不要走覆盖层"在代码里出现两份答案
    /// —— 两份答案迟早会分叉（本仓"同源违反"那一类 bug 的典型形态）。
    fn hud_needs_overlay(&self) -> bool {
        if self.hud_vertex_count == 0 {
            return false;
        }
        let scaled = self.render_extent.width != self.swapchain_extent.width
            || self.render_extent.height != self.swapchain_extent.height;
        self.hud_has_glass || scaled
    }

    pub(crate) fn record_command_buffer(
        &self,
        command_buffer: vk::CommandBuffer,
        image_index: usize,
        near_count: u32,
        far_count: u32,
        terrain_lod: usize,
    ) -> Result<(), String> {
        let begin_info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::empty());

        unsafe {
            self.device
                .begin_command_buffer(command_buffer, &begin_info)
                .map_err(|e| format!("开始命令缓冲失败: {}", e))?;
        }

        // ---- 阴影 pass：depth-only 渲光空间深度，供主 pass 3x3 PCF 采样 ----
        // （mesh 路径已冻结，shadow 只服务传统 VERTEX 几何；mesh 模式 near=INSTANCE_COUNT
        //   地面实例静态上传，marker/NPC/自发光照常上传，同一槽位布局可复用）
        //
        // 默认（拆分）：**两张图** —— 动态图每帧只画 NPC/士兵（便宜、影子实时），
        // 静态图每隔 `shadow_static_every` 帧画一次地形/地面场/marker/道具。
        // 旧行为（`RV3D_NO_SHADOW_SPLIT=1`）：单张静态图，两类一起画，按 `shadow_frame` 隔帧。
        if self.shadow_split {
            if self.shadow_frame {
                self.record_shadow_pass(
                    command_buffer,
                    near_count,
                    far_count,
                    terrain_lod,
                    self.shadow_dyn_image,
                    self.shadow_dyn_framebuffer,
                    false,
                    true,
                )?;
            }
            if self.shadow_static_frame {
                self.record_shadow_pass(
                    command_buffer,
                    near_count,
                    far_count,
                    terrain_lod,
                    self.shadow_image,
                    self.shadow_framebuffer,
                    true,
                    false,
                )?;
            }
        } else if self.shadow_frame {
            self.record_shadow_pass(
                command_buffer,
                near_count,
                far_count,
                terrain_lod,
                self.shadow_image,
                self.shadow_framebuffer,
                true,
                true,
            )?;
        }

        // clear values 按 attachment 索引寻址。**元素个数与顺序必须和 render pass 的附件表一致**：
        //  * MSAA 路径：0=MSAA 颜色(CLEAR)、1=resolve(值被忽略但**必须占位**)、2=深度(CLEAR)；
        //  * **MSAA 关闭(TYPE_1)**：0=场景颜色(CLEAR)、1=深度(CLEAR) —— **只有两个**。
        //
        // 🔴 历史两次同形事故都出在这里（第二次是我自己）：
        //   1. 旧实现只有 2 个元素而附件有 3 个 → 深度清除值越界读 → 深度缓冲垃圾
        //      → 深度测试随机失败 → 地面/障碍大面积消失；
        //   2. 2026-10-17 把 TYPE_1 改成 2 附件后**忘了同步这里** → 深度附件(索引 1)
        //      拿到那个"resolve 占位值" → 深度没清成 1.0 → **世界全被深度剔除、
        //      只有 `depth_test=OFF` 的枪模可见**（实测：画面只剩天空色 + HUD + 枪）。
        // ⇒ 判据：**附件表与 clear_values 的元素个数必须相等**（见 `clear_values_follow_attachment_count` 测试）。
        let sky = vk::ClearColorValue {
            float32: if self.void_mode {
                [1.0, 1.0, 1.0, 1.0] // 检视模式：白色背景，便于对比透视
            } else {
                // 白天天空（线性 RGB → sRGB 约浅蓝）；城市地图配套（2026-08-21）
                [0.24, 0.36, 0.60, 1.0]
            },
        };
        let depth_clear = vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 1.0,
                stencil: 0,
            },
        };
        let use_resolve = use_depth_resolve(self.depth_resolve_available, self.msaa_samples);
        let clear_values: Vec<vk::ClearValue> =
            if self.msaa_samples == vk::SampleCountFlags::TYPE_1 {
                // 2 附件：[场景颜色, 深度]
                vec![vk::ClearValue { color: sky }, depth_clear]
            } else {
                // 3 附件：[MSAA 颜色, resolve(占位), 深度]；SSAO 前置再多 1 个深度 resolve
                // 附件（load_op=DONT_CARE，清屏值只是占位）。
                let mut v = vec![
                    vk::ClearValue { color: sky },
                    vk::ClearValue {
                        color: vk::ClearColorValue {
                            float32: [0.0, 0.0, 0.0, 1.0],
                        },
                    },
                    depth_clear,
                ];
                if use_resolve {
                    v.push(vk::ClearValue { color: sky });
                }
                v
            };
        // 🔴 `clear_values` 按附件索引寻址 ⇒ **元素个数必须等于附件个数**（唯一真源见 helpers）
        debug_assert_eq!(
            clear_values.len(),
            main_pass_attachment_count(
                self.msaa_samples,
                use_depth_resolve(self.depth_resolve_available, self.msaa_samples),
            )
        );

        let render_pass_begin_info = vk::RenderPassBeginInfo::default()
            .render_pass(self.render_pass)
            .framebuffer(self.framebuffers[image_index])
            .render_area(vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                // 🔴 **必须是 `render_extent`**（2026-10-17 外部复核指出，已实测确认）：
                // `init_framebuffers` 给主 pass 的 framebuffer 用的是 `render_extent`
                // （`RV3D_RENDER_SCALE` 开启时小于 swapchain），而这里原来写的是
                // `swapchain_extent` ⇒ `render_area` 超出 framebuffer
                // ⇒ **VUID-VkRenderPassBeginInfo-pNext-02852**，每帧必触发。
                // 注意 `hud_render_pass` 的 framebuffer 确实是 swapchain 尺寸，
                // 它那两处 `render_area` 保持 `swapchain_extent` 不动。
                extent: self.render_extent,
            })
            .clear_values(&clear_values);

        unsafe {
            self.device.cmd_begin_render_pass(
                command_buffer,
                &render_pass_begin_info,
                vk::SubpassContents::INLINE,
            );
        }

        // 动态 viewport/scissor：每帧按当前 swapchain_extent 重设（resize 后自动适配，
        // 2026-08-15 修复全屏/窗口变化后画面卡左上角）
        // 🔴 用**内部渲染分辨率**（= 主 pass 帧缓冲的尺寸），不是交换链尺寸（2026-10-11 修）。
        //
        // 引入离屏场景图之后，主 pass 的帧缓冲变成 `render_extent`（缩放档下更小），
        // 而这里仍写 `swapchain_extent` ⇒ viewport 是帧缓冲的 2 倍：
        // NDC [-1,1] 被映到 [0, 2400]×[0, 1080]，而帧缓冲只有 [0,1200]×[0,540]
        // ⇒ 屏幕上只剩**左下四分之一**（缩放档下），且几何被整体放大一倍。
        // Vulkan 会把 viewport 夹到帧缓冲范围，所以**不报 VUID**，只是一直画错区域。
        let vp = vk::Viewport::default()
            .x(0.0)
            .y(0.0)
            .width(self.render_extent.width as f32)
            .height(self.render_extent.height as f32)
            .min_depth(0.0)
            .max_depth(1.0);
        let sc = vk::Rect2D::default()
            .offset(vk::Offset2D { x: 0, y: 0 })
            .extent(self.render_extent);
        unsafe {
            self.device.cmd_set_viewport(command_buffer, 0, &[vp]);
            self.device.cmd_set_scissor(command_buffer, 0, &[sc]);
        }

        // ---- 天空渐变 + 太阳光晕（2026-10-22，画质 M5 第一步）----
        // 全屏三角形最先画、不写深度；世界几何随后覆盖它。相机基向量从本帧 view 矩阵取
        // （行 0/1 = right/up，行 2 = -forward），太阳方向与场景方向光**同源**。
        // 检视模式（void）保留白底，不画天空。
        if self.sky_pipeline != vk::Pipeline::null() && !self.void_mode {
            let view = self.frame_view;
            let proj = self.frame_proj;
            let right = view.row(0).truncate();
            let up = view.row(1).truncate();
            let fwd = -view.row(2).truncate();
            let tan_half = 1.0 / proj.y_axis.y.max(1e-6);
            let aspect = proj.y_axis.y / proj.x_axis.x.max(1e-6);
            let sun_dir = self.light_data.directional.direction.truncate();
            let sky_push = SkyPush {
                fwd: [fwd.x, fwd.y, fwd.z, tan_half],
                right: [right.x, right.y, right.z, aspect],
                up: [up.x, up.y, up.z, self.light_data.directional.color_intensity.w],
                sun: [sun_dir.x, sun_dir.y, sun_dir.z, 0.0],
                screen: [
                    self.render_extent.width as f32,
                    self.render_extent.height as f32,
                    // z = 时间（秒）：高空漂移 + 低太阳暖色；w 保留
                    self.shader_time,
                      if self.rain { 1.0 } else { 0.0 },
                ],
                env_tint_exp: [
                    self.light_data.env_sky_tint.x,
                    self.light_data.env_sky_tint.y,
                    self.light_data.env_sky_tint.z,
                    self.light_data.env_params.y,
                ],
            };
            unsafe {
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.sky_pipeline,
                );
                self.device.cmd_push_constants(
                    command_buffer,
                    self.sky_pipeline_layout,
                    vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytemuck_bytes(&sky_push),
                );
                self.device.cmd_draw(command_buffer, 3, 1, 0, 0);
            }
        }

        unsafe {
            self.device.cmd_bind_pipeline(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline,
            );
        }

        // ---- 绑定 Descriptor Set ----
        // 本帧写入的 UBO 与 instance buffer 都是 current_frame 对应的 slot，
        // 因此必须绑定 descriptor_sets[current_frame]（image_index 与帧 slot 无关）。
        let descriptor_sets = [self.descriptor_sets[self.current_frame]];
        unsafe {
            self.device.cmd_bind_descriptor_sets(
                command_buffer,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline_layout,
                0,
                &descriptor_sets,
                &[],
            );
        }

        // 地形 draw call（非实例，instance_index = 65536 读保留 identity 实例；
        // 每帧按 LOD 选择绘制 3 级网格之一，mesh.index_count 随密度变化）
        // 虚空检视模式：不绘制地形（仅枪模）
        //
        // 🔴 2026-09-26 新增 `RV3D_NO_TERRAIN=1`（与 `RV3D_NO_PROPS` / `RV3D_NO_SHADOW` 同一套
        // 对照开关惯例）：**帧预算地图里"关掉一切可关的"仍有 5.4ms，而它只可能是地形网格 +
        // 枪模 + HUD**。没有这条开关就只能猜 —— 而"猜瓶颈"在本仓是明令禁止的（第 37 轮起）。
        if !self.void_mode && !crate::syscfg::is_set("RV3D_NO_TERRAIN") {
        if let Some(mesh) = self.terrain_lods.get(terrain_lod) {
            let terrain_vertex_buffers = [mesh.vertex_buffers[self.current_frame]];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &terrain_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    mesh.index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    mesh.index_count,
                    1,
                    0,
                    0,
                    INSTANCE_COUNT,
                );
            }
        }
        }

        if self.mesh_enabled {
            // ---- 网格着色器路径（VK_EXT_mesh_shader）：逐实例 GPU 视锥剔除 + 顶点变换 ----
            // 地面实例场静态一次性上传（槽位 0..INSTANCE_COUNT）；marker/NPC/自发光每帧
            // 顺序上传到各自 BASE 槽位（shader 按距离自选立方体 / 远档十字 quad 几何）。
            let mesh = self
                .mesh_shader
                .as_ref()
                .expect("mesh_enabled=true 但 vkCmdDrawMeshTasksEXT 加载器缺失");
            unsafe {
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.mesh_pipeline,
                );
                self.device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.mesh_pipeline_layout,
                    0,
                    &descriptor_sets,
                    &[],
                );
            }
            if !self.void_mode {
                // 🔴 **用 `near_count`，不是 `INSTANCE_COUNT`**（2026-10-15，外部复核指出，
                // 已确认）：`INSTANCE_COUNT`（65536）是 **slot 布局基准**，而地面实例场
                // 2026-10-13 改成内外双密度后只有 18011 个 ⇒ 按 65536 下发会**多跑
                // 46080 个工作组**，读的是未初始化显存。
                // `near_count` 在 mesh 路径下就是实例场实际长度（见 `frame.rs` 那处），
                // 非 mesh 路径下是剔除结果 —— 两种语义都是"要画多少个地面实例"，正合适。
                self.draw_mesh_range(command_buffer, mesh, 0, near_count);
            }
            self.draw_mesh_range(
                command_buffer,
                mesh,
                MARKER_SLOT_BASE,
                self.last_marker_near + self.last_marker_far,
            );
            self.draw_mesh_range(
                command_buffer,
                mesh,
                NPC_SLOT_BASE,
                self.last_npc_box_near + self.last_npc_box_far,
            );
            self.draw_mesh_range(
                command_buffer,
                mesh,
                NPC_CYL_SLOT_BASE,
                self.last_npc_cyl_near + self.last_npc_cyl_far,
            );
            self.draw_mesh_range(
                command_buffer,
                mesh,
                NPC_SPH_SLOT_BASE,
                self.last_npc_sph_near + self.last_npc_sph_far,
            );
            self.draw_mesh_range(
                command_buffer,
                mesh,
                EMISSIVE_SLOT_BASE,
                self.last_emissive_near + self.last_emissive_far,
            );
        } else {
        // 近档地面 draw call：平铺 quad 几何（无侧壁），实例区从 0 开始
        if near_count > 0 {
            let vertex_buffers = [self.ground_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.ground_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    GROUND_INDICES.len() as u32,
                    near_count,
                    0,
                    0,
                    0,
                );
            }
        }

        // 远档地面 draw call：同样平铺 quad 几何，实例区偏移 = near_count（[近档][远档] 连续排布）
        if far_count > 0 {
            let far_vertex_buffers = [self.ground_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &far_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.ground_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    GROUND_INDICES.len() as u32,
                    far_count,
                    0,
                    0,
                    near_count,
                );
            }
        }

        // ---- 世界障碍 marker draw（复用同一 pipeline 与几何，实例槽从 MARKER_SLOT_BASE 起）----
        if self.last_marker_near > 0 {
            let marker_vertex_buffers = [self.vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &marker_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    INDICES.len() as u32,
                    self.last_marker_near,
                    0,
                    0,
                    MARKER_SLOT_BASE,
                );
            }
        }
        if self.last_marker_far > 0 {
            let far_vertex_buffers = [self.far_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &far_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.far_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    FAR_INDICES.len() as u32,
                    self.last_marker_far,
                    0,
                    0,
                    MARKER_SLOT_BASE + self.last_marker_near,
                );
            }
        }

        // ---- NPC 士兵段 draw（人体三几何：盒体躯干/圆柱四肢/球体头，各自独立
        //      几何与实例槽区；每区按距离分近档（对应几何）+ 远档（十字 quad））----
        // 盒体区（躯干/脚/枪）
        if self.last_npc_box_near > 0 {
            let npc_vertex_buffers = [self.vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    INDICES.len() as u32,
                    self.last_npc_box_near,
                    0,
                    0,
                    NPC_SLOT_BASE,
                );
            }
        }
        if self.last_npc_box_far > 0 {
            let npc_vertex_buffers = [self.far_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.far_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    FAR_INDICES.len() as u32,
                    self.last_npc_box_far,
                    0,
                    0,
                    NPC_SLOT_BASE + self.last_npc_box_near,
                );
            }
        }
        // 圆柱区（四肢）
        if self.last_npc_cyl_near > 0 {
            let npc_vertex_buffers = [self.cylinder_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.cylinder_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    self.cylinder_index_count,
                    self.last_npc_cyl_near,
                    0,
                    0,
                    NPC_CYL_SLOT_BASE,
                );
            }
        }
        if self.last_npc_cyl_far > 0 {
            let npc_vertex_buffers = [self.far_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.far_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    FAR_INDICES.len() as u32,
                    self.last_npc_cyl_far,
                    0,
                    0,
                    NPC_CYL_SLOT_BASE + self.last_npc_cyl_near,
                );
            }
        }
        // 球体区（头）
        if self.last_npc_sph_near > 0 {
            let npc_vertex_buffers = [self.sphere_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.sphere_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    self.sphere_index_count,
                    self.last_npc_sph_near,
                    0,
                    0,
                    NPC_SPH_SLOT_BASE,
                );
            }
        }
        if self.last_npc_sph_far > 0 {
            let npc_vertex_buffers = [self.far_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &npc_vertex_buffers, &offsets);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.far_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    FAR_INDICES.len() as u32,
                    self.last_npc_sph_far,
                    0,
                    0,
                    NPC_SPH_SLOT_BASE + self.last_npc_sph_near,
                );
            }
        }

        // ---- 自发光实体 draw（爆炸闪光等；复用同一 pipeline，实例槽从 EMISSIVE_SLOT_BASE 起，
        //      shader 对槽位 >= EMISSIVE_INSTANCE_BASE 的实例走自发光直出）----
        // 2026-08-15：改用 UV 球体几何（爆炸球形扩散，不再是一整块立方体）
        if self.last_emissive_near > 0 {
            let emissive_vertex_buffers = [self.sphere_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &emissive_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.sphere_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    self.sphere_index_count,
                    self.last_emissive_near,
                    0,
                    0,
                    EMISSIVE_SLOT_BASE,
                );
            }
        }
        if self.last_emissive_far > 0 {
            let emissive_vertex_buffers = [self.far_vertex_buffer];
            let offsets = [0u64];
            unsafe {
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &emissive_vertex_buffers,
                    &offsets,
                );
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.far_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    FAR_INDICES.len() as u32,
                    self.last_emissive_far,
                    0,
                    0,
                    EMISSIVE_SLOT_BASE + self.last_emissive_near,
                );
            }
        }
        }

        // ---- GLB 道具：按空间分桶逐桶视锥剔除后绘制。
        //      走主管线（**已开深度测试**），所以道具之间、道具与地形之间遮挡正确。
        //      identity 实例取 PROP_INSTANCE_INDEX：位姿已在 CPU 烘进顶点，GPU 侧不需要
        //      逐实例矩阵；该槽 tint.w=Shape::Authored.tag() 让片元跳过程序化立面加工。
        //      分桶动机与实测收益见 `engine::props::merge_binned`（道具曾占整帧约 40%）。
        let stats_on = crate::syscfg::is_set("RV3D_PROP_STATS");
        let has_props = self.prop_index_count > 0 && self.prop_vertex_count > 0 && !self.prop_bins.is_empty();
        if has_props {
            unsafe {
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline,
                );
                self.device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline_layout,
                    0,
                    &descriptor_sets,
                    &[],
                );
                let pvb = [self.prop_vertex_buffer];
                let poff = [0u64];
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &pvb, &poff);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.prop_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                // 逐桶球-视锥测试，只发可见桶的那段索引。所有桶共用同一份 VBO/IBO 与
                // 同一个 identity 实例，所以这里只换 firstIndex/indexCount，
                // 不需要任何重新绑定或重传。
                // margin 2m：桶边界上的建筑不该在转视角时逐帧抖动进出。
                // RV3D_ONE_PROP_DRAW=1：A/B（第 43 轮）—— 不分桶，整份索引一次画完。
                // 用来二选一：**1 个 draw 也慢 ⇒ 顶点/片元着色本身贵**；
                // **1 个 draw 快很多 ⇒ 逐 draw 的 state 开销贵**（28 次切换）。
                // 前提：顶点数/三角形数/draw call 数/补充率四个维度都已排除对不上这 3.7ms。
                let one_draw = crate::syscfg::is_set("RV3D_ONE_PROP_DRAW");
                // 距离直方图只在 RV3D_PROP_STATS=1 时统计（默认零成本）：
                // 回答"按距离剔除还有多少可剔"——`noprops` 实测 +37%（2026-09-26 新尺子），
                // 道具仍是最大单项，但**剔除半径**该定在哪要靠这个分布说话。
                let mut dist_bins = [0u32; 3]; // <200m / 200..400m / >=400m（XZ 平面距离）
                let mut drawn_bins = 0u32;
                let mut far_bins: Vec<usize> = Vec::new();
                let mut mid_bins: Vec<usize> = Vec::new();
                let mut drawn_tris = 0u32;
                let mut drawn_vert_span = 0u64;
                if one_draw && self.prop_atlas_slots.is_empty() {
                    self.device.cmd_draw_indexed(
                        command_buffer,
                        self.prop_index_count,
                        1,
                        0,
                        0,
                        PROP_INSTANCE_INDEX,
                    );
                    drawn_bins = 1;
                    drawn_tris = self.prop_index_count / 3;
                    drawn_vert_span = self.prop_vertex_count as u64;
                } else {
                    // 🪜 **LOD1 分档**（2026-10-31）：近处桶用整模、远处桶换低模缓冲。
                    // 两套几何**逐桶一一对应**（同 cell、同迭代顺序），所以换绑之后
                    // first_index/index_count 直接可用，不需要任何索引换算 —— 这条前提由
                    // `lod_bins_align_with_full_bins` 判据钉住。
                    // 关掉：`RV3D_NO_PROP_LOD=1`（A/B 对照）；阈值：`RV3D_PROP_LOD_DIST`（米）。
                    // ✅ **默认开**（2026-10-31 修完"绿楼"之后）：根因是 LOD 顶点打包时
                    // `[f32;11]`（pos/nrm/uv/col）与 GPU `Vertex`（pos/col/uv/nrm）字段顺序不一致，
                    // 整段 memcpy 让颜色与法线对调 ⇒ 片元拿法线当颜色（(0,1,0)=纯绿）。
                    // 逐字段重排后画面正确，收益保持（同机位 205→275 fps）。
                    // A/B：`RV3D_NO_PROP_LOD=1` 关掉；阈值 `RV3D_PROP_LOD_DIST`（米，默认 90）。
                    // 三档（2026-10-31）：near = 整模；mid = LOD1；far = LOD2（缺则回退 LOD1）。
                    let lod_sets: Vec<usize> = self
                        .prop_lods
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.index_count > 0 && s.bins.len() == self.prop_bins.len())
                        .map(|(i, _)| i)
                        .collect();
                    let lod_on = !lod_sets.is_empty() && !crate::syscfg::flag("RV3D_NO_PROP_LOD");
                    let mid_dist = crate::syscfg::parse::<f32>("RV3D_PROP_LOD_DIST").unwrap_or(90.0);
                    let far_dist = crate::syscfg::parse::<f32>("RV3D_PROP_LOD_DIST2").unwrap_or(200.0);
                    for (bi, bin) in self.prop_bins.iter().enumerate() {
                        // `RV3D_NO_BIN_CULL=1` 关掉分桶剔除，用于排查"边缘整块消失/变白"。
                        // 🔴 余量 **2m → 30m**（2026-11-21，用户实机截图："画面边缘剔除过头"）。
                        //
                        // 取证（无头 A/B，`RV3D_NO_BIN_CULL=1` 当真值，三点机位 1280×800）：
                        // | 道具桶余量 | 与"无剔除"的总差异 | **右 15% 边缘** |
                        // |---|---|---|
                        // | 2 m | 1.99% | **12.27%** |
                        // | 6 m | 1.99% | 12.27% |
                        // | 12 m | 2.00% | 12.27% |
                        // | 30 m | 0.04% | **0.00%** |
                        // 另一个机位镜像出现（左 15% 8.08%）。
                        // ⇒ 差异**只出现在左右边缘**，且需要 >12m 的余量才消失 ——
                        // 说明被剔掉的桶，其**中心离侧平面有十几米**，而桶里仍有几何在画面内
                        // ⇒ 桶的剔除球半径**低估了实际绘制的几何范围**。
                        //
                        // 最可能的原因（**下一步要正面解决的那条**）：剔除用的是主 LOD 集的
                        // `prop_bins`，而远处桶实际是拿 `lod_sets[1]/[2]` 的缓冲画的；
                        // 两套 LOD 的 AABB 不一定相同（`tree_oak` 5.54 → `tree_oak_lod1` **5.65**，
                        // 代理反而更宽）。正确做法 = 按 bin 下标取**所有 LOD 集 AABB 的并集**当剔除球，
                        // 那样余量就能退回 2~10m。当前先按"正确性优先"取实测足够的 30m
                        // （桶是 40m 格，多画几块的代价远小于看得见的剔裂缝 —— 与 chunk 那条同理由）。
                        if !crate::syscfg::flag("RV3D_NO_BIN_CULL")
                            && !crate::engine::props::bin_visible(bin, &self.frame_frustum, 30.0)
                        {
                            continue;
                        }
                        // 远桶留给第二遍（换 LOD 缓冲后统一画），这里只累计近处。
                        if lod_on {
                            let dx = bin.center[0] - self.frame_cam_pos.x;
                            let dz = bin.center[2] - self.frame_cam_pos.z;
                            let d = (dx * dx + dz * dz).sqrt();
                            if d > far_dist && lod_sets.len() >= 2 {
                                far_bins.push(bi);
                                continue;
                            }
                            if d > mid_dist {
                                mid_bins.push(bi);
                                continue;
                            }
                        }
                        drawn_bins += 1;
                        drawn_tris += bin.index_count / 3;
                        drawn_vert_span += (bin.max_vertex - bin.min_vertex + 1) as u64;
                        if stats_on {
                            let dx = bin.center[0] - self.frame_cam_pos.x;
                            let dz = bin.center[2] - self.frame_cam_pos.z;
                            let d = (dx * dx + dz * dz).sqrt();
                            let slot = if d < 200.0 {
                                0
                            } else if d < 400.0 {
                                1
                            } else {
                                2
                            };
                            dist_bins[slot] += 1;
                        }
                        let prop_inst = self
                            .prop_bin_atlas_slots
                            .get(bi)
                            .and_then(|s| *s)
                            .map(|slot| PROP_ATLAS_SLOT_BASE + slot)
                            .unwrap_or(PROP_INSTANCE_INDEX);
                        self.device.cmd_draw_indexed(
                            command_buffer,
                            bin.index_count,
                            1,
                            bin.first_index,
                            0,
                            prop_inst,
                        );
                    // 第二/三遍：中距用 LOD1、远距用 LOD2（缺则回退 LOD1）。
                    // 🔴 每档都必须用**该档自己的** bins 取 first_index/index_count：三套几何
                    // 的桶序列一一对应，但顶点/索引偏移完全不同。
                    for (pass, (level, list)) in [
                        (lod_sets.first().copied(), &mid_bins),
                        (lod_sets.get(1).copied().or_else(|| lod_sets.first().copied()), &far_bins),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let (Some(level), list) = (level, list) else { continue };
                        if list.is_empty() {
                            continue;
                        }
                        let set = &self.prop_lods[level];
                        let lvb = [set.vertex_buffer];
                        let loff = [0u64];
                        self.device.cmd_bind_vertex_buffers(command_buffer, 0, &lvb, &loff);
                        self.device.cmd_bind_index_buffer(
                            command_buffer,
                            set.index_buffer,
                            0,
                            vk::IndexType::UINT32,
                        );
                        for &bi in list {
                            let lb = &set.bins[bi];
                            let prop_inst = self
                                .prop_bin_atlas_slots
                                .get(bi)
                                .and_then(|s| *s)
                                .map(|slot| PROP_ATLAS_SLOT_BASE + slot)
                                .unwrap_or(PROP_INSTANCE_INDEX);
                            drawn_bins += 1;
                            drawn_tris += lb.index_count / 3;
                            self.device.cmd_draw_indexed(
                                command_buffer,
                                lb.index_count,
                                1,
                                lb.first_index,
                                0,
                                prop_inst,
                            );
                        }
                        let _ = pass;
                    }
                    // 末尾把整模缓冲绑回去，后面的绘制沿用同一绑定也不会受影响。
                    if lod_on {
                        let pvb = [self.prop_vertex_buffer];
                        let poff = [0u64];
                        self.device.cmd_bind_vertex_buffers(command_buffer, 0, &pvb, &poff);
                        self.device.cmd_bind_index_buffer(
                            command_buffer,
                            self.prop_index_buffer,
                            0,
                            vk::IndexType::UINT32,
                        );
                    }
                    }
                }
                // 第②条判据（RV3D_PROP_STATS=1）：每帧实际提交了多少桶/三角形。
                // 存在的理由：道具是已知最大单项（关掉道具 fps 68.8→184.7），
                // 但机制一直靠猜。先回答"到底提交了多少"，再看是**剔除粒度**问题
                // （提交量远超屏幕能分辨的量）还是**逐 draw call 开销**（量不大但时间高）。
                {
                    use std::sync::atomic::{AtomicU32, Ordering};
                    static TICK: AtomicU32 = AtomicU32::new(0);
                    if stats_on && TICK.fetch_add(1, Ordering::Relaxed) % 120 == 0 {
                        let max_bin = self
                            .prop_bins
                            .iter()
                            .map(|b| b.index_count / 3)
                            .max()
                            .unwrap_or(0);
                        log::info!(
                            "propdraw: 桶 {drawn_bins}/{} 可见；提交三角形 {drawn_tris}；单桶最大 {max_bin}；顶点区间合计 {drawn_vert_span}（顶点总数 {}）；距离 <200m {} / 200-400m {} / >=400m {}",
                            self.prop_bins.len(),
                            self.prop_vertex_count,
                            dist_bins[0],
                            dist_bins[1],
                            dist_bins[2]
                        );
                    }
                }
            }
        }
        // 🏙 **整城 chunk** 与 🪖 **士兵 GLB** 独立于道具是否存在：自定义工程仅有角色无道具时，
        // 若挂在 `has_props` 内会整段跳过绘制；无道具路径上且前面若走过 `mesh_pipeline`，
        // 必须为 `pipeline_layout` 重新绑定 `descriptor_sets`（有道具时已绑定过，不重复）。
        let has_chunks = self.chunk_index_count > 0 && !self.chunk_bins.is_empty();
        let has_soldier = self.soldier_drawn > 0
            && self.soldier_index_count > 0
            && self.soldier_vertex_buffer != vk::Buffer::null();
        if has_chunks || has_soldier {
            unsafe {
                if !has_props {
                    self.device.cmd_bind_descriptor_sets(
                        command_buffer,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.pipeline_layout,
                        0,
                        &descriptor_sets,
                        &[],
                    );
                }
                // 🏙 **整城 chunk**（2026-11-04）：独立缓冲、独立分块剔除。
                // 与道具分开是为了让"多块合并"不再和道具共用顶点区间记录（那是悬空大板的来源）。
                if has_chunks {
                    if !has_props {
                        self.device.cmd_bind_pipeline(
                            command_buffer,
                            vk::PipelineBindPoint::GRAPHICS,
                            self.pipeline,
                        );
                    }
                    let cvb = [self.chunk_vertex_buffer];
                    let coff = [0u64];
                    self.device.cmd_bind_vertex_buffers(command_buffer, 0, &cvb, &coff);
                    self.device.cmd_bind_index_buffer(
                        command_buffer,
                        self.chunk_index_buffer,
                        0,
                        vk::IndexType::UINT32,
                    );
                    let mut chunk_bins_drawn = 0u32;
                    for bin in &self.chunk_bins {
                        // `RV3D_NO_BIN_CULL=1` 同道具：关掉分块剔除用于排查"整块消失"
                        // 余量 2m → **10m**（2026-11-06 玩家实测）：chunk 一块就是 40m 见方，
                        // 2m 余量下转视角时整块会在视野边缘"跳进跳出"。chunk 只有十来块，
                        // 多画几块的代价远小于看得见的剔裂缝。
                        if !crate::syscfg::flag("RV3D_NO_BIN_CULL")
                            && !crate::engine::props::bin_visible(bin, &self.frame_frustum, 10.0)
                        {
                            continue;
                        }
                        chunk_bins_drawn += 1;
                        // 走 **chunk 专用 identity 槽**（identity 矩阵 + marker 标签）：
                        // 与道具槽的唯一差别是 `tint.w`，而它决定 `flat_flag` 走哪条着色分支。
                        self.device.cmd_draw_indexed(
                            command_buffer,
                            bin.index_count,
                            1,
                            bin.first_index,
                            0,
                            CHUNK_INSTANCE_INDEX,
                        );
                    }
                    if stats_on && chunk_bins_drawn > 0 {
                        log::trace!("chunk: 本帧画 {} 块", chunk_bins_drawn);
                    }
                    // 🔴 **画完必须把绑定切回去**（2026-11-04 实测事故）：chunk 用的是自己的
                    // VB/IB，若不复原，后面的士兵/粒子等绘制会拿 chunk 的缓冲去解自己的索引
                    // ⇒ 屏幕上出现**与 chunk 数量无关、也与具体哪一块无关**的大块畸形几何
                    // （现场就是"天空里两块米色大板"，且留一法/单块加载都测不出来）。
                    if has_props {
                        let pvb2 = [self.prop_vertex_buffer];
                        let poff2 = [0u64];
                        self.device.cmd_bind_vertex_buffers(command_buffer, 0, &pvb2, &poff2);
                        self.device.cmd_bind_index_buffer(
                            command_buffer,
                            self.prop_index_buffer,
                            0,
                            vk::IndexType::UINT32,
                        );
                    }
                }
                // 🪖 士兵 GLB（2026-09-13）：**一次 draw 画完所有实例**。
                //
                // 与道具/箱体的关键差别：这里是**真正的实例化** —— 网格上传一次，
                // 每个 NPC 只占一个实例矩阵。`cmd_draw_indexed` 的实例数（第 2 个参数）
                // 就是为这个准备的，枪模已经在用同一条路（只是它固定传 1）。
                //
                // ⚠️ `soldier_drawn` 由 `upload_soldiers` 写；为 0 时整段跳过，
                // 于是"没上传网格"时行为与改动前**逐字节一致**（NPC 仍只有 18 段箱体）。
                if has_soldier {
                    let use_skin = self.gpu_skin_enabled
                        && self.soldier_has_skin
                        && self.soldier_skin_pipeline != vk::Pipeline::null()
                        && self.soldier_skin_buffer != vk::Buffer::null();
                    self.device.cmd_bind_pipeline(
                        command_buffer,
                        vk::PipelineBindPoint::GRAPHICS,
                        if use_skin {
                            self.soldier_skin_pipeline
                        } else {
                            self.pipeline
                        },
                    );
                    if use_skin {
                        let svb = [self.soldier_vertex_buffer, self.soldier_skin_buffer];
                        let soff = [0u64, 0u64];
                        self.device
                            .cmd_bind_vertex_buffers(command_buffer, 0, &svb, &soff);
                    } else {
                        let svb = [self.soldier_vertex_buffer];
                        let soff = [0u64];
                        self.device
                            .cmd_bind_vertex_buffers(command_buffer, 0, &svb, &soff);
                    }
                    self.device.cmd_bind_index_buffer(
                        command_buffer,
                        self.soldier_index_buffer,
                        0,
                        vk::IndexType::UINT32,
                    );
                    self.device.cmd_draw_indexed(
                        command_buffer,
                        self.soldier_index_count,
                        self.soldier_drawn,
                        0,
                        0,
                        SOLDIER_INSTANCE_BASE,
                    );
                }
            }
        }

        // ---- 第一人称枪模（程序化高模，2026-08-16）：identity 实例（GUN_INSTANCE_INDEX
        //      → inst.model = 单位阵，顶点即世界空间，main.rs 已烘焙 view⁻¹×锚点）。
        //      走 `gun_pipeline`（depth_test=OFF 且不写深度）→ 枪模恒可见、也不会挡住 HUD。
        //      2026-09-04：主管线开了深度测试，枪模若继续共用会被它前面的墙裁掉，
        //      所以这里必须切到独立管线，而不是继续靠主管线的宽松 depth 状态。
        if self.gun_index_count > 0 && self.gun_vertex_count > 0 {
            unsafe {
                // 检视模式用带深度测试的枪模管线（`gun_pipeline_depth` 的注释有完整理由）
                // 🔴 第一人称枪模也走**带深度**的管线：先把这个 pass 的深度清成 1.0 ⇒
                //   ① 自遮挡正确（此前无深度 ⇒ 内部结构按提交顺序盖在表面，
                //      用户报的"透视窗能看到枪械内部"就是这个）；
                //   ② 仍恒在场景之上（深度清空，近处的墙不会把枪裁掉）；
                //   ③ 玻璃等半透明面在枪之前绘制 ⇒ 枪盖住它们（枪在最前，正确）。
                // 代价：一次全屏深度清（`cmd_clear_attachments`），极便宜。
                let clear_depth = [vk::ClearAttachment::default()
                    .aspect_mask(vk::ImageAspectFlags::DEPTH)
                    .clear_value(vk::ClearValue {
                        depth_stencil: vk::ClearDepthStencilValue { depth: 1.0, stencil: 0 },
                    })];
                let clear_rect = [vk::ClearRect::default()
                    .rect(vk::Rect2D {
                        offset: vk::Offset2D { x: 0, y: 0 },
                        extent: self.render_extent,
                    })
                    .base_array_layer(0)
                    .layer_count(1)];
                self.device.cmd_clear_attachments(command_buffer, &clear_depth, &clear_rect);
                let gun_pipe = self.gun_pipeline_depth;
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    gun_pipe,
                );
                self.device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.pipeline_layout,
                    0,
                    &descriptor_sets,
                    &[],
                );
                let gun_vb = [self.gun_vertex_buffer];
                let gun_off = [0u64];
                self.device.cmd_bind_vertex_buffers(command_buffer, 0, &gun_vb, &gun_off);
                self.device.cmd_bind_index_buffer(
                    command_buffer,
                    self.gun_index_buffer,
                    0,
                    vk::IndexType::UINT32,
                );
                self.device.cmd_draw_indexed(
                    command_buffer,
                    self.gun_index_count,
                    1,
                    0,
                    0,
                    GUN_INSTANCE_INDEX,
                );
            }
        }

        // ---- HUD 覆盖层：自包含 pipeline 与顶点缓冲，追加在主 pass 末尾 ----
        // 全屏雨：主 pass 末尾、HUD 之前（HUD 保持清晰）。alpha 混合、不写深度。
        if self.rain && self.rain_pipeline != vk::Pipeline::null() {
            let push = [
                self.shader_time,
                1.0,
                self.render_extent.width as f32,
                self.render_extent.height as f32,
            ];
            unsafe {
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.rain_pipeline,
                );
                self.device.cmd_push_constants(
                    command_buffer,
                    self.rain_pipeline_layout,
                    vk::ShaderStageFlags::FRAGMENT,
                    0,
                    bytemuck_bytes(&push),
                );
                self.device.cmd_draw(command_buffer, 3, 1, 0, 0);
            }
        }


        // 🧊 有磨砂玻璃面板时**这一处不画**：玻璃要采"面板背后的画面"，而主 pass 里
        // 交换链是 MSAA 解析目标、根本不能采样自己 ⇒ 那种帧改走 overlay pass
        // （先 blit 出模糊图，再画 HUD，见 `record_command_buffer` 末尾）。
        if self.hud_vertex_count > 0
            && self.hud_pipeline != vk::Pipeline::null()
            && !self.hud_needs_overlay()
        {
            let hud_vertex_buffers = [self.hud_vertex_buffers[self.current_frame]];
            let hud_offsets = [0u64];
            let hud_sets = [self.hud_glass_set];
            unsafe {
                self.device.cmd_bind_pipeline(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.hud_pipeline,
                );
                // 着色器静态引用 binding 0/1（见 `hud_pipeline_layout`）⇒ 这一处也得绑。
                self.device.cmd_bind_descriptor_sets(
                    command_buffer,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.hud_pipeline_layout,
                    0,
                    &hud_sets,
                    &[],
                );
                self.device.cmd_bind_vertex_buffers(
                    command_buffer,
                    0,
                    &hud_vertex_buffers,
                    &hud_offsets,
                );
                self.device.cmd_draw(command_buffer, self.hud_vertex_count, 1, 0, 0);
            }
        }

        unsafe {
            self.device.cmd_end_render_pass(command_buffer);
        }

        // ---- SSAO 合成 pass（默认关，RV3D_SSAO=1）----
        // 主 pass 之后、升采样 blit 之前：读场景色 + resolved 深度，输出到 ssao_images，
        // 随后的 blit 改从它取源。未启用时下面不执行、blit 源仍是场景图 ⇒ 与旧版一致。
        if self.ssao_active() {
            self.record_ssao(command_buffer, image_index as usize);
        }

        // ===== 升采样：离屏场景图 → 交换链图像（2026-10-11，内部渲染分辨率）=====
        //
        // 主 pass 渲在 `render_extent`（见 `pipelines.rs::init_scene_resources`），这里用
        // **LINEAR blit** 放大到交换链。
        //
        // 全分辨率档（默认，`render_extent == swapchain_extent`）时两端同尺寸 ⇒ blit 退化成
        // 1:1 拷贝，结果与"主 pass 直接渲到交换链"一致 —— **这也是 A/B 的对照臂**。
        //
        // 布局链：
        //   场景图：主 pass resolve 的 `finalLayout` 已是 TRANSFER_SRC_OPTIMAL（见 init_render_pass）
        //   交换链：UNDEFINED → TRANSFER_DST → **PRESENT_SRC_KHR**
        //
        // 🔴 交换链必须留回**本帧终态布局**（`swapchain_final_layout(self.headless)`：
        //    窗口 PRESENT_SRC_KHR / 无头 TRANSFER_SRC_OPTIMAL）：下游磨砂玻璃那条路 ① 屏障、
        //    HUD 覆盖层与最终 present 都从同一个 helper 取（UR-10 收尾后不再各自写死）。
        //    PT 通路不关心（它自己的屏障用 `old_layout(UNDEFINED)`，因为 PT 覆盖整幅画面）。
        {
            let sw_img = self.swapchain_images[image_index as usize];
            // SSAO 开启时源图换成合成结果（布局同为 TRANSFER_SRC，出口一致）
            let scene_img = if self.ssao_active() {
                self.ssao_images[image_index as usize]
            } else {
                self.scene_images[image_index as usize]
            };
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            unsafe {
                // ① 交换链 UNDEFINED → TRANSFER_DST（本帧第一次碰它）
                let to_dst = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::empty())
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::UNDEFINED)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(range);
                // ①·b 🔴 **场景图的 COLOR_ATTACHMENT_OUTPUT → TRANSFER 依赖**（2026-10-18 外部复核指出）：
                // render pass **只声明了 `EXTERNAL → 0` 的入向依赖**（见 `init_render_pass`），
                // 省略了 `0 → EXTERNAL` 出向依赖 ⇒ 隐式出向依赖是
                // `dstStageMask = BOTTOM_OF_PIPE, dstAccessMask = NONE`
                // ⇒ **主 pass 对颜色附件的写入不保证对随后的 `cmd_blit_image` 可见**
                // （READ_AFTER_WRITE 竞态；移动端 Tile/异步 Transfer 架构上可能读到未刷回的内容）。
                // `finalLayout = TRANSFER_SRC_OPTIMAL` 只做布局转换，**不替代内存依赖**。
                // ⇒ 这里补一条 `oldLayout == newLayout == TRANSFER_SRC_OPTIMAL` 的屏障，
                // 把 `COLOR_ATTACHMENT_WRITE` 的可见性交给 `TRANSFER_READ`。
                // 同形先例：下方磨砂玻璃那条路的 ① 屏障（那里已经专门对齐了源阶段）。
                let scene_ready = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(scene_img)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    // 源阶段必须含 `COLOR_ATTACHMENT_OUTPUT`（场景图写入）与 `TRANSFER`（交换链那条）
                    vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                        | vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[to_dst, scene_ready],
                );
                // ② blit（LINEAR = 双线性升采样；全分辨率档下是 1:1 拷贝）
                let blit = vk::ImageBlit::default()
                    .src_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .src_offsets([
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: self.render_extent.width as i32,
                            y: self.render_extent.height as i32,
                            z: 1,
                        },
                    ])
                    .dst_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .dst_offsets([
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: self.swapchain_extent.width as i32,
                            y: self.swapchain_extent.height as i32,
                            z: 1,
                        },
                    ]);
                self.device.cmd_blit_image(
                    command_buffer,
                    scene_img,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    sw_img,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[blit],
                    vk::Filter::LINEAR,
                );
                // ③ 交换链 TRANSFER_DST → 最终布局
                // 正常 = PRESENT_SRC_KHR；无头离屏 = TRANSFER_SRC_OPTIMAL（离屏图像不能是
                // PRESENT_SRC —— Vulkan 只允许换链图像用那个布局，且截图读回正好从它拷）。
                let to_present = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::empty())
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(crate::engine::renderer::helpers::swapchain_final_layout(self.headless))
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[to_present],
                );
            }
        }

        // ===== 🧊 磨砂玻璃（未结案 #19）：主 pass 之后、PT 之前，把交换链降采样成模糊图 =====
        //
        // 为什么必须在这里、而且必须换 pass 画 HUD：主 pass 的 HUD 是画在 **MSAA 解析目标**
        // 上的，而"面板背后的画面"要么是它自己（同一 pass 内不能采样）、要么是那张 MSAA 图
        // （普通 sampler 不能采多采样图）。⇒ 唯一干净的做法 = 主 pass 结束（此时交换链已是
        // 单采样、终态布局 = `swapchain_final_layout(self.headless)`）→ blit 出模糊图 → 用 **overlay HUD pass**
        // 把 HUD 画在模糊图之上。overlay pass 与它的 barrier 顺序**照抄 PT 通路**
        // （那条路已经跑了很久、VUID=0），raster 路径只是第一次走它。
        // ⚠️ 这一段**只负责产出模糊图**（供玻璃面板采样）。HUD 本身改由下面那段覆盖层画 ——
        // 因为"HUD 要不要走覆盖层"现在有两个独立的理由（见 `hud_needs_overlay`）。
        if self.hud_has_glass && self.hud_vertex_count > 0 {
            let sw_img = self.swapchain_images[image_index as usize];
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            unsafe {
                // ① 交换链 PRESENT_SRC → TRANSFER_SRC
                // 🔴 2026-10-11：交换链的内容**不再由主 pass 的颜色附件写入**，而是由上面那条
                // 「离屏场景图 → 交换链」的 blit（TRANSFER）写入 ⇒ 本屏障的源阶段/源访问掩码
                // 必须从 `COLOR_ATTACHMENT_OUTPUT / MEMORY_READ` 改成 `TRANSFER / TRANSFER_WRITE`，
                // 否则同步范围对不上（原来那个组合是"主 pass 直接渲到交换链"时代的）。
                // 🔴 UR-10 收尾（2026-12-19）：old_layout 取 `swapchain_final_layout(self.headless)`
                // （窗口态 PRESENT_SRC_KHR；无头离屏 TRANSFER_SRC_OPTIMAL）—— 之前写死 PRESENT_SRC，
                // 而无头下 StartMenu 的玻璃遮罩就触发这条屏障 ⇒ oldLayout 不匹配。
                let sw_now = crate::engine::renderer::helpers::swapchain_final_layout(self.headless);
                let to_src = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(sw_now)
                    .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[to_src],
                );
                // ② 模糊图 SHADER_READ_ONLY → TRANSFER_DST（它上一帧被采过，所以不是 UNDEFINED）
                let blur_to_dst = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_READ)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(self.menu_blur_image)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::FRAGMENT_SHADER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[blur_to_dst],
                );
                // ③ blit（LINEAR = 8×8 盒式平均，这**就是**模糊本身）
                let blit = vk::ImageBlit::default()
                    .src_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .src_offsets([
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: self.swapchain_extent.width as i32,
                            y: self.swapchain_extent.height as i32,
                            z: 1,
                        },
                    ])
                    .dst_subresource(vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    })
                    .dst_offsets([
                        vk::Offset3D { x: 0, y: 0, z: 0 },
                        vk::Offset3D {
                            x: MENU_BLUR_W as i32,
                            y: MENU_BLUR_H as i32,
                            z: 1,
                        },
                    ]);
                self.device.cmd_blit_image(
                    command_buffer,
                    sw_img,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    self.menu_blur_image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[blit],
                    vk::Filter::LINEAR,
                );
                // ④ 模糊图 → SHADER_READ_ONLY（HUD 片元要采它）
                let blur_to_read = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::SHADER_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(self.menu_blur_image)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[blur_to_read],
                );
            }
        }

        // ===== HUD 覆盖层（2026-10-11 起有两个理由走这里）=====
        //
        // ① 🧊 磨砂玻璃：玻璃要采"面板背后的画面"，而主 pass 里不能采样自己的附件；
        // ② **内部渲染分辨率 < 交换链**：HUD 若留主 pass 里画，会被随后那条升采样 blit
        //    一起放大 ⇒ 文字边缘糊掉。官方（Snapdragon GSR 文档）明确要求
        //    「**2D UI 应在设备分辨率单独渲染叠加**」。
        //
        // 本仓 HUD 本来就有这条覆盖层通路（`hud_render_pass` = device 尺寸 / 1 采样 /
        // 无深度 / 独立 framebuffer）⇒ **架构上早就满足**，这里只是把第二个理由并进同一个条件。
        if self.hud_needs_overlay() {
            let sw_img = self.swapchain_images[image_index as usize];
            let range = vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            };
            // 交换链此刻的布局取决于**上面那段跑没跑**：
            //   跑了（玻璃）⇒ 它停在 TRANSFER_SRC_OPTIMAL，上一次写是那次 blit 读
            //   没跑        ⇒ 它是本帧终态布局 `swapchain_final_layout(self.headless)`
            //                 （窗口 PRESENT_SRC_KHR / 无头 TRANSFER_SRC_OPTIMAL，UR-10 收尾），
            //                 上一次写是本帧的升采样 blit
            let (from_layout, from_access) = if self.hud_has_glass && self.hud_vertex_count > 0 {
                (
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    vk::AccessFlags::TRANSFER_READ,
                )
            } else {
                (
                    crate::engine::renderer::helpers::swapchain_final_layout(self.headless),
                    vk::AccessFlags::TRANSFER_WRITE,
                )
            };
            unsafe {
                // ⑤ 交换链 → COLOR_ATTACHMENT（overlay HUD pass 的 initialLayout）
                let to_color = vk::ImageMemoryBarrier::default()
                    .src_access_mask(from_access)
                    .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .old_layout(from_layout)
                    .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(range);
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[to_color],
                );
                // ⑥ overlay HUD pass（load=LOAD 保住场景 + 模糊图之上的 HUD）
                if self.hud_render_pass != vk::RenderPass::null() {
                    self.device.cmd_begin_render_pass(
                        command_buffer,
                        &vk::RenderPassBeginInfo::default()
                            .render_pass(self.hud_render_pass)
                            .framebuffer(self.hud_framebuffers[image_index as usize])
                            .render_area(vk::Rect2D {
                                offset: vk::Offset2D { x: 0, y: 0 },
                                extent: self.swapchain_extent,
                            })
                            .clear_values(&[]),
                        vk::SubpassContents::INLINE,
                    );
                    // 🔴 overlay pass 渲到**交换链**（设备分辨率），而主 pass 刚把 viewport 设成
                    // `render_extent` ⇒ 这里必须**自己再设一次**。viewport/scissor 是命令缓冲的
                    // 动态状态，会跨 render pass 保留 —— 不设就等于用主 pass 的小 viewport 画 HUD，
                    // 缩放档下 HUD 会缩到左下角一小块（且不报任何错）。
                    // （本段已经在 `unsafe` 块内）
                    let hud_vp = vk::Viewport::default()
                        .x(0.0)
                        .y(0.0)
                        .width(self.swapchain_extent.width as f32)
                        .height(self.swapchain_extent.height as f32)
                        .min_depth(0.0)
                        .max_depth(1.0);
                    let hud_sc = vk::Rect2D::default()
                        .offset(vk::Offset2D { x: 0, y: 0 })
                        .extent(self.swapchain_extent);
                    self.device.cmd_set_viewport(command_buffer, 0, &[hud_vp]);
                    self.device.cmd_set_scissor(command_buffer, 0, &[hud_sc]);
            let hud_vb = [self.hud_vertex_buffers[self.current_frame]];
                    let hud_off = [0u64];
                    let hud_sets = [self.hud_glass_set];
                    self.device.cmd_bind_pipeline(
                        command_buffer,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.hud_overlay_pipeline,
                    );
                    self.device.cmd_bind_descriptor_sets(
                        command_buffer,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.hud_pipeline_layout,
                        0,
                        &hud_sets,
                        &[],
                    );
                    self.device.cmd_bind_vertex_buffers(command_buffer, 0, &hud_vb, &hud_off);
                    self.device
                        .cmd_draw(command_buffer, self.hud_vertex_count, 1, 0, 0);
                    self.device.cmd_end_render_pass(command_buffer);
                }
            }
        }
        // 🥞 PT 分屏对比（RV3D_PT_SPLIT=<0..1>）：PT 只盖屏幕左侧 frac，右侧保留本帧光栅画面。
        // 缺省 1.0 = 整帧 PT（旧行为）；0 = 完全跳过 PT（只有光栅）。
        let pt_split = crate::syscfg::parse::<f32>("RV3D_PT_SPLIT").unwrap_or(1.0);
        let (pt_src_x1, pt_dst_x1) = crate::engine::renderer::helpers::pt_split_rect(
            self.pt_size.0,
            self.swapchain_extent.width,
            pt_split,
        );
        if self.pt_live_enabled && self.pt_resident.is_some() && pt_dst_x1 > 0 {
            let sw_img = self.swapchain_images[image_index as usize];
            // 与 init_pt_resident 创建的图像同尺寸（硬编码会与新分辨率错配）
            let (pw, ph) = self.pt_size;
            unsafe {
                // 取景/光照变化 => 清空重开累积（不同视角样本混在一起会拖影）
                let sig = self.pt_params.signature();
                // 2026-09-01：sig 已量化 0.5m 位移——只有大于该步幅才重置（指数平均吸收细微移动）
                if sig != self.pt_view_sig.get() {
                    self.pt_view_sig.set(sig);
                    self.pt_reset.set(true);
                    self.pt_frame.set(0);
                }
                let accumulating = self.pt_frame.get() < self.pt_spp_target;
                if accumulating {
                    // 主图像每帧整体重写 => 允许 UNDEFINED 丢弃；累积图像必须 GENERAL->GENERAL 保内容
                    let pt_bar = vk::ImageMemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::NONE).dst_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .old_layout(vk::ImageLayout::UNDEFINED).new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(self.pt_img)
                        .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                    let acc_bar = vk::ImageMemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)
                        .old_layout(vk::ImageLayout::GENERAL).new_layout(vk::ImageLayout::GENERAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(self.pt_acc)
                        .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                    self.device.cmd_pipeline_barrier(command_buffer, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER, vk::DependencyFlags::empty(), &[], &[], &[pt_bar, acc_bar]);
                    self.device.cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::COMPUTE, self.pt_pipeline);
                    self.device.cmd_bind_descriptor_sets(command_buffer, vk::PipelineBindPoint::COMPUTE, self.pt_layout, 0, &[self.pt_dset], &[]);
                    let pc = self.pt_params.pack(
                        pw, ph,
                        self.pt_frame.get(),
                        self.pt_reset.get(),
                        self.pt_spp_target,
                        // 运动量：相机位移与朝向变化速度 → 0..1（移动/跳跃 → 高 spp + 短时域）
                        {
                            let c0 = self.pt_move_base_cam.get();
                            let f0 = self.pt_move_base_fwd.get();
                            let c1 = self.pt_params.cam.to_array();
                            let f1 = self.pt_params.fwd.to_array();
                            let mut d = 0.0f32;
                            for k in 0..3 { let dc = c1[k] - c0[k]; d += dc * dc; let df = f1[k] - f0[k]; d += df * df * 36.0; }
                            d = d.sqrt();
                            self.pt_move_base_cam.set(c1);
                            self.pt_move_base_fwd.set(f1);
                            (d * 20.0).min(1.0)
                        },
                        // 🏢 盒体三角形边界（道具路径分流判据，见 pt_panorama.glsl 的 pc.g）
                        (self.pt_box_count * 12) as u32,
                    );
                    self.pt_reset.set(false);
                    self.device.cmd_push_constants(
                        command_buffer,
                        self.pt_layout,
                        vk::ShaderStageFlags::COMPUTE,
                        0,
                        bytemuck_bytes(&pc),
                    );
                    self.device.cmd_dispatch(command_buffer, (pw + 7) / 8, (ph + 7) / 8, 1);
                    self.pt_frame.set(self.pt_frame.get() + 1);
                }
                // PT 写完成 -> Transfer 读
                let pt_bar2 = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(vk::AccessFlags::TRANSFER_READ)
                    .old_layout(vk::ImageLayout::GENERAL).new_layout(vk::ImageLayout::GENERAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(self.pt_img)
                    .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                self.device.cmd_pipeline_barrier(command_buffer, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[pt_bar2]);
                // swapchain -> TRANSFER_DST
                // 布局唯一真源：窗口态 = PRESENT_SRC_KHR；无头离屏 = TRANSFER_SRC_OPTIMAL（UR-10 的 PT 半边）。
                // 分屏要**保住**本帧光栅画面 ⇒ 不能用 UNDEFINED 丢弃，必须从当前真实布局转过去。
                let sw_layout = crate::engine::renderer::helpers::swapchain_final_layout(self.headless);
                let sw_bar = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE | vk::AccessFlags::TRANSFER_WRITE)
                    .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                    .old_layout(sw_layout).new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                self.device.cmd_pipeline_barrier(
                    command_buffer,
                    vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT | vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(),
                    &[],
                    &[],
                    &[sw_bar],
                );
                // blit PT -> swapchain
                // 🔴 目标范围必须取**活的**交换链尺寸。这里曾写死 2560x1600，于是
                // "默认窗口尺寸能跑、别的尺寸越界" —— 而默认尺寸正是平时跑验证用的那一个，
                // 所以它躲过了此前每一轮验证。真机复现 = `scripts\run_resize_probe.ps1 -PT`
                // （窗口改到 1280x720 等尺寸后立刻 `VUID-vkCmdBlitImage-dstOffsets-00203`）。
                // 判据 = 源码检查 `blit_regions_never_hardcode_pixel_extents`。
                // ⚠️ PT 图像是 init 时定尺寸的（`pt_size`，不随交换链重建变化）⇒ 缩放在这里发生：
                // 换个宽高比的窗口只会把 PT 参照画面拉伸，不会错位。
                let blit = vk::ImageBlit::default()
                    .src_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
                    .src_offsets([vk::Offset3D { x: 0, y: 0, z: 0 }, vk::Offset3D { x: pt_src_x1, y: ph as i32, z: 1 }])
                    .dst_subresource(vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 })
                    .dst_offsets([vk::Offset3D { x: 0, y: 0, z: 0 }, vk::Offset3D { x: pt_dst_x1, y: self.swapchain_extent.height as i32, z: 1 }]);
                self.device.cmd_blit_image(command_buffer, self.pt_img, vk::ImageLayout::GENERAL, sw_img, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[blit], vk::Filter::NEAREST);
                // swapchain -> 本帧终态布局（窗口 PRESENT_SRC_KHR / 无头 TRANSFER_SRC_OPTIMAL）
                let sw_back = vk::ImageMemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::TRANSFER_WRITE).dst_access_mask(vk::AccessFlags::MEMORY_READ)
                    .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL).new_layout(sw_layout)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(sw_img)
                    .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                self.device.cmd_pipeline_barrier(command_buffer, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::TRANSFER, vk::DependencyFlags::empty(), &[], &[], &[sw_back]);
                // 2026-09-01：HUD/UI 重绘在 PT 之上（load=LOAD 保留 PT 画面！）
                if self.hud_render_pass != vk::RenderPass::null() && self.hud_vertex_count > 0 {
                    let hud_bar = vk::ImageMemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::MEMORY_READ).dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                        .old_layout(sw_layout).new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(sw_img)
                        .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 });
                    self.device.cmd_pipeline_barrier(command_buffer, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT, vk::DependencyFlags::empty(), &[], &[], &[hud_bar]);
                    self.device.cmd_begin_render_pass(command_buffer, &vk::RenderPassBeginInfo::default()
                        .render_pass(self.hud_render_pass)
                        .framebuffer(self.hud_framebuffers[image_index as usize])
                        .render_area(vk::Rect2D { offset: vk::Offset2D { x: 0, y: 0 }, extent: self.swapchain_extent }),
                        vk::SubpassContents::INLINE);
                    // ⚠ 必须绑 **overlay 专用**管线：overlay pass 是 1 采样、无深度，
                    // 而 `hud_pipeline` 是给主 pass（MSAA + 深度）建的 —— 绑错就是
                    // `VUID-vkCmdDraw-renderPass-02684`（管线与 render pass 不兼容 = UB）
                    self.device.cmd_bind_pipeline(command_buffer, vk::PipelineBindPoint::GRAPHICS, self.hud_overlay_pipeline);
                    // 🧊 `hud_pipeline_layout` 现在还带一套 HUD 玻璃 set（着色器静态引用
                    // binding 0/1）⇒ **PT 这条 HUD 绘制也必须绑它**，否则就是
                    // "描述符集未绑定"类 VUID。PT 模式下不会走玻璃分支（见 `set_hud_quads`
                    // 里的 `glass_on`：PT 时把标志位写成 0），所以采到的内容不会被用到。
                    let hud_sets = [self.hud_glass_set];
                    self.device.cmd_bind_descriptor_sets(
                        command_buffer,
                        vk::PipelineBindPoint::GRAPHICS,
                        self.hud_pipeline_layout,
                        0,
                        &hud_sets,
                        &[],
                    );
            let vb = [self.hud_vertex_buffers[self.current_frame]];
                    let offs = [0u64];
                    self.device.cmd_bind_vertex_buffers(command_buffer, 0, &vb, &offs);
                    self.device.cmd_draw(command_buffer, self.hud_vertex_count, 1, 0, 0);
                    self.device.cmd_end_render_pass(command_buffer);
                    // ⚠ 这里**不再**补 `COLOR_ATTACHMENT_OPTIMAL → PRESENT_SRC_KHR` 的 barrier：
                    // render pass 的 `finalLayout` 已经做了那次转换，再补一条就是"从已经变成
                    // PRESENT_SRC 的图再转一次 COLOR_ATTACHMENT_OPTIMAL" ⇒
                    // `VUID-VkImageMemoryBarrier-oldLayout-01197`（2026-09-15 删掉的就是它）。
                }
            }
        }

        unsafe {
            self.device
                .end_command_buffer(command_buffer)
                .map_err(|e| format!("结束命令缓冲失败: {}", e))?;
        }
        Ok(())
    }
}
