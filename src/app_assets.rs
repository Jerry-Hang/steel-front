// 由 src/lib.rs 拆出（2026-11-11，纯移动 + 仅加 pub(crate)）：角色/世界资产的装载入口。
//
// 目前放**士兵 GLB 的加载与缓存**（`load_soldier_asset` 只查缓存，未命中才走
// `_uncached`）。GPU 骨骼变换 Step 1（`docs/PLAN-gpu-skin.md`）在此接通 CPU 骨骼、动画通道与内嵌贴图解析。
use crate::GameApp;

/// CPU 侧士兵骨骼、动画通道与归一化权重包（GPU 骨骼变换第 1 步，无骨骼资产时为 `None`）。
#[derive(Clone, Debug)]
pub(crate) struct SoldierSkinData {
    pub(crate) skin: crate::engine::skin::Skin,
    pub(crate) joint_nodes: Vec<usize>,
    pub(crate) node_parents: Vec<Option<usize>>,
    pub(crate) base_locals: Vec<glam::Mat4>,
    pub(crate) clips: Vec<crate::engine::anim::AnimationClip>,
    pub(crate) channels: Vec<crate::engine::anim::Channel>,
    pub(crate) base_positions: Vec<glam::Vec3>,
    pub(crate) normalized_weights: Vec<[f32; 4]>,
}

impl SoldierSkinData {
    pub(crate) fn anim_duration(&self) -> f32 {
        self.channels
            .iter()
            .filter_map(|c| c.times.last().copied())
            .fold(0.0f32, f32::max)
    }

    pub(crate) fn clip_names(&self) -> Vec<&str> {
        self.clips.iter().map(|c| c.name.as_str()).collect()
    }

    pub(crate) fn default_clip_name(&self) -> &str {
        self.clips
            .first()
            .map(|c| c.name.as_str())
            .unwrap_or("default")
    }

    pub(crate) fn clip_channels(&self, clip: &str) -> (&[crate::engine::anim::Channel], f32) {
        if clip.is_empty() || clip == "default" || clip == "*" {
            if let Some(c) = self.clips.first() {
                return (&c.channels, c.duration);
            }
            return (&self.channels, self.anim_duration());
        }
        if let Some(c) = self.clips.iter().find(|c| c.name == clip) {
            return (&c.channels, c.duration);
        }
        if let Some(c) = self.clips.first() {
            return (&c.channels, c.duration);
        }
        (&self.channels, self.anim_duration())
    }

    pub(crate) fn eval_time(time: f32, speed: f32, dur: f32) -> f32 {
        if dur <= 1e-6 || !time.is_finite() {
            return 0.0;
        }
        if speed.abs() > 1e-6 {
            time.rem_euclid(dur)
        } else {
            time.clamp(0.0, dur)
        }
    }

    pub(crate) fn bind_pose_error(&self) -> f32 {
        crate::engine::skin::bind_pose_error(&self.skin, &self.base_positions)
    }

    pub(crate) fn skin_attrs(&self) -> Vec<crate::engine::renderer::SoldierSkinAttr> {
        self.skin
            .joints
            .iter()
            .zip(&self.normalized_weights)
            .map(|(&joints, &weights)| crate::engine::renderer::SoldierSkinAttr { joints, weights })
            .collect()
    }

    pub(crate) fn pose_matrices_for(&self, clip: &str, t: f32) -> Vec<glam::Mat4> {
        let (chs, _) = self.clip_channels(clip);
        if chs.is_empty() {
            return self.skin.matrices();
        }
        let worlds = crate::engine::anim::sample_pose_worlds_cached(
            &self.node_parents,
            &self.base_locals,
            chs,
            t,
        );
        self.joint_nodes
            .iter()
            .enumerate()
            .map(|(k, node)| {
                let w = worlds.get(*node).copied().unwrap_or(glam::Mat4::IDENTITY);
                let ib = self
                    .skin
                    .inverse_bind
                    .get(k)
                    .copied()
                    .unwrap_or(glam::Mat4::IDENTITY);
                w * ib
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn pose_matrices_at(&self, t: f32) -> Vec<glam::Mat4> {
        self.pose_matrices_for("default", t)
    }

    pub(crate) fn posed_vertices_at_clip(
        &self,
        base_verts: &[[f32; 11]],
        _indices: &[u32],
        clip: &str,
        t: f32,
    ) -> Vec<[f32; 11]> {
        let mut out = base_verts.to_vec();
        let mats = self.pose_matrices_for(clip, t);
        for (i, v) in out.iter_mut().enumerate() {
            let p = self.base_positions[i];
            let nw = self.normalized_weights[i];
            let j = self.skin.joints[i];
            let wsum = nw[0] + nw[1] + nw[2] + nw[3];
            if wsum > 1e-6 {
                let q = crate::engine::skin::shader_reference_skin(p, j, nw, &mats);
                v[0] = q.x;
                v[1] = q.y;
                v[2] = q.z;
                let n = glam::Vec3::new(v[3], v[4], v[5]);
                let mut sn = glam::Vec3::ZERO;
                for k in 0..4 {
                    if nw[k] > 0.0 {
                        let m = mats.get(j[k] as usize).copied().unwrap_or(glam::Mat4::IDENTITY);
                        sn += m.transform_vector3(n) * nw[k];
                    }
                }
                let n_out = if sn.length() > 1e-6 {
                    sn.normalize()
                } else {
                    glam::Vec3::ZERO
                };
                v[3] = n_out.x;
                v[4] = n_out.y;
                v[5] = n_out.z;
            } else {
                v[0] = p.x;
                v[1] = p.y;
                v[2] = p.z;
            }
        }
        out
    }

    pub(crate) fn posed_vertices_at(
        &self,
        base_verts: &[[f32; 11]],
        indices: &[u32],
        t: f32,
    ) -> Vec<[f32; 11]> {
        self.posed_vertices_at_clip(base_verts, indices, "default", t)
    }
}

/// 士兵 GLB 完整 CPU 解析结果：几何 + 可选骨骼动画数据 + 可选内嵌反照率贴图。
#[derive(Clone, Debug)]
pub(crate) struct LoadedSoldierAsset {
    pub(crate) verts: Vec<[f32; 11]>,
    pub(crate) indices: Vec<u32>,
    pub(crate) skin_data: Option<SoldierSkinData>,
    pub(crate) albedo_tex: Option<crate::engine::asset_texture::ImportedTexture>,
}

/// 解析士兵 GLB 字节流：几何始终保持原有 `[f32; 11]` + 平滑法线；有骨骼时校验绑定姿势并归一化权重。
pub(crate) fn parse_soldier_glb_bytes(bytes: &[u8]) -> Result<LoadedSoldierAsset, String> {
    let mesh = crate::engine::assets::parse_glb(bytes)?;
    if mesh.verts.is_empty() || mesh.indices.is_empty() {
        return Err("空网格".into());
    }
    let mut verts = mesh.verts;
    crate::engine::props::ensure_smooth_normals(&mut verts, &mesh.indices);

    let skin_data = if let Some((skin, base_positions)) = crate::engine::skin::parse_glb_skin(bytes)? {
        if skin.vertex_count() != verts.len() {
            return Err(format!(
                "骨骼顶点数 {} 与网格顶点数 {} 不一致",
                skin.vertex_count(),
                verts.len()
            ));
        }
        let (json, _) = crate::engine::skin::split_glb(bytes)?;
        let joint_nodes = crate::engine::skin::skin_joint_nodes(&json);
        if joint_nodes.len() != skin.joint_count() {
            return Err(format!(
                "骨骼节点数 {} 与矩阵数 {} 不一致",
                joint_nodes.len(),
                skin.joint_count()
            ));
        }
        let bind_err = crate::engine::skin::bind_pose_error(&skin, &base_positions);
        if !bind_err.is_finite() || bind_err > 1e-2 {
            return Err(format!("绑定姿势误差过大: {bind_err:.6}"));
        }
        let normalized_weights = crate::engine::skin::normalized_weights(&skin);
        let node_parents = crate::engine::skin::node_parents(&json);
        let base_locals = (0..node_parents.len())
            .map(|i| crate::engine::skin::node_local(&json, i))
            .collect();
        let clips = crate::engine::anim::parse_glb_clips(bytes)?;
        let channels: Vec<crate::engine::anim::Channel> = clips
            .iter()
            .flat_map(|c| c.channels.iter().cloned())
            .collect();
        Some(SoldierSkinData {
            skin,
            joint_nodes,
            node_parents,
            base_locals,
            clips,
            channels,
            base_positions,
            normalized_weights,
        })
    } else {
        None
    };

    let albedo_tex = match crate::engine::asset_texture::parse_glb_textures(bytes) {
        Ok(texs) => texs.into_iter().next(),
        Err(e) => {
            log::warn!("soldier: 内嵌贴图解析跳过（{e}）");
            None
        }
    };

    Ok(LoadedSoldierAsset {
        verts,
        indices: mesh.indices,
        skin_data,
        albedo_tex,
    })
}

impl GameApp {
    #[cfg(test)]
    pub(crate) fn load_soldier_asset() -> Option<LoadedSoldierAsset> {
        Self::load_soldier_asset_with_base(None)
    }

    pub(crate) fn load_soldier_asset_with_base(
        base_dir: Option<&std::path::Path>,
    ) -> Option<LoadedSoldierAsset> {
        static CACHE: std::sync::OnceLock<Option<LoadedSoldierAsset>> =
            std::sync::OnceLock::new();
        if let Some(cached) = CACHE.get() {
            return cached.clone();
        }
        let path = Self::default_soldier_path();
        let loaded = Self::load_soldier_asset_from_path_with_base(&path, base_dir);
        let _ = CACHE.set(loaded.clone());
        loaded
    }

    pub(crate) fn load_soldier_asset_from_path_with_base(
        path: &str,
        base_dir: Option<&std::path::Path>,
    ) -> Option<LoadedSoldierAsset> {
        let bytes = match crate::engine::asset_source::read_with_project_base(base_dir, path) {
            Ok(b) => b,
            Err(e) => {
                log::info!("soldier: 未发现 {path}（{e}），NPC 继续用 18 段箱体");
                return None;
            }
        };
        match parse_soldier_glb_bytes(&bytes) {
            Ok(asset) => {
                log::info!(
                    "soldier: 载入 {path}（{} 顶点 / {} 索引，原始尺度与朝向，未归一化）",
                    asset.verts.len(),
                    asset.indices.len()
                );
                Some(asset)
            }
            Err(e) => {
                log::warn!("soldier: {path} 解析失败（{e}），NPC 继续用 18 段箱体");
                None
            }
        }
    }

    pub(crate) fn default_soldier_path() -> String {
        crate::syscfg::cfg("RV3D_SOLDIER_GLB")
            .unwrap_or_else(|| "assets/soldier/soldier.glb".to_string())
    }

    pub(crate) fn cached_skinned_asset(&mut self, path: &str) -> Option<&LoadedSoldierAsset> {
        if !self.skinned_assets.contains_key(path) {
            let base = self.game.scene.project_base_dir().map(std::path::Path::to_path_buf);
            let loaded = Self::load_soldier_asset_from_path_with_base(path, base.as_deref())
                .filter(|a| a.skin_data.is_some());
            self.skinned_assets.insert(path.to_string(), loaded);
        }
        self.skinned_assets.get(path).and_then(|opt| opt.as_ref())
    }
}

/// 单帧 AI 状态骨骼求值上限：最多 4 种状态（Idle / Patrol / Chase / Attack），不随 NPC 数增长。
pub(crate) const MAX_NPC_POSE_EVALS_PER_FRAME: usize = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct NpcPoseEvalStats {
    pub(crate) fk_evals: usize,
    pub(crate) uploaded_instances: usize,
    pub(crate) used_joint_bytes: usize,
}

/// 有界求值：每帧至多对当前出现的不同 `NpcState` 做 `<= 4` 次 FK 采样，并截断至 `MAX_SOLDIER_INSTANCES`。
pub(crate) fn evaluate_npc_state_poses(
    skin: &SoldierSkinData,
    states: &[crate::engine::ai::NpcState],
    anim_clock: f32,
    play: bool,
    override_t: Option<f32>,
) -> (Vec<Vec<glam::Mat4>>, NpcPoseEvalStats) {
    let cap = (crate::engine::renderer::MAX_SOLDIER_INSTANCES as usize).min(states.len());
    let clip_names = skin.clip_names();
    let mut cached: [Option<Vec<glam::Mat4>>; MAX_NPC_POSE_EVALS_PER_FRAME] =
        [None, None, None, None];
    let mut poses = Vec::with_capacity(cap);
    let mut fk_evals = 0usize;
    for &st in states.iter().take(cap) {
        let slot = (st as usize).min(MAX_NPC_POSE_EVALS_PER_FRAME - 1);
        let mats = if let Some(ref hit) = cached[slot] {
            hit.clone()
        } else {
            let (clip, fallback) = crate::engine::anim::select_npc_clip_for_state(st, &clip_names);
            if fallback && !skin.clips.is_empty() {
                crate::engine::anim::log_npc_clip_fallback_once(st, clip);
            }
            let (_, dur) = skin.clip_channels(clip);
            let eval_t = override_t
                .unwrap_or_else(|| if !play { 0.0 } else { SoldierSkinData::eval_time(anim_clock, 1.0, dur) });
            let computed = skin.pose_matrices_for(clip, eval_t);
            fk_evals += 1;
            cached[slot] = Some(computed.clone());
            computed
        };
        poses.push(mats);
    }
    let active_joints = skin.skin.joint_count().min(crate::engine::renderer::MAX_SOLDIER_JOINTS as usize);
    let stats = NpcPoseEvalStats {
        fk_evals,
        uploaded_instances: poses.len(),
        used_joint_bytes: poses.len() * active_joints * crate::engine::renderer::SOLDIER_JOINT_MAT_BYTES,
    };
    (poses, stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack_glb(json: &str, bin: &[u8]) -> Vec<u8> {
        let mut j = json.as_bytes().to_vec();
        while j.len() % 4 != 0 {
            j.push(b' ');
        }
        let mut b = bin.to_vec();
        while b.len() % 4 != 0 {
            b.push(0);
        }
        let total = 12 + 8 + j.len() + 8 + b.len();
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(b"glTF");
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(j.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        out.extend_from_slice(&j);
        out.extend_from_slice(&(b.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x004E4942u32.to_le_bytes());
        out.extend_from_slice(&b);
        out
    }

    fn push_f32s(buf: &mut Vec<u8>, vals: &[f32]) -> (usize, usize) {
        while buf.len() % 4 != 0 {
            buf.push(0);
        }
        let off = buf.len();
        for &v in vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        (off, buf.len() - off)
    }

    fn push_bytes(buf: &mut Vec<u8>, data: &[u8]) -> (usize, usize) {
        while buf.len() % 4 != 0 {
            buf.push(0);
        }
        let off = buf.len();
        buf.extend_from_slice(data);
        (off, data.len())
    }

    fn encode_tiny_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([120, 180, 90, 255]));
        let mut cursor = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut cursor, image::ImageFormat::Png)
            .expect("encode png");
        cursor.into_inner()
    }

    fn build_skinned_animated_glb(ib0_shift_x: f32) -> Vec<u8> {
        let mut bin = Vec::new();
        // 0: POSITION (3 verts)
        let (p_off, p_len) = push_f32s(
            &mut bin,
            &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        );
        // 1: indices (u16 x 3)
        let (i_off, i_len) = push_bytes(
            &mut bin,
            &[0u16, 1, 2]
                .into_iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        // 2: JOINTS_0 (UNSIGNED_BYTE VEC4 x 3)
        let (j_off, j_len) = push_bytes(
            &mut bin,
            &[0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0],
        );
        // 3: WEIGHTS_0 (FLOAT VEC4 x 3) — 故意不归一（和为 0.5 / 0.5 / 0.4）
        let (w_off, w_len) = push_f32s(
            &mut bin,
            &[
                0.5, 0.0, 0.0, 0.0,
                0.5, 0.0, 0.0, 0.0,
                0.4, 0.0, 0.0, 0.0,
            ],
        );
        // 4: inverseBindMatrices (2 mat4): joint 0 at origin, joint 1 rotated/shifted via ib0_shift_x
        let mut ibm = glam::Mat4::IDENTITY.to_cols_array().to_vec();
        ibm.extend_from_slice(
            &glam::Mat4::from_translation(glam::Vec3::new(ib0_shift_x, 0.0, 0.0)).to_cols_array(),
        );
        let (ib_off, ib_len) = push_f32s(&mut bin, &ibm);
        // 5: anim times [0.0, 1.0]
        let (t_off, t_len) = push_f32s(&mut bin, &[0.0, 1.0]);
        // 6: anim rotations on node 2 (joint 1): identity -> +90deg around +Y
        let q0 = glam::Quat::IDENTITY;
        let q1 = glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        let (r_off, r_len) = push_f32s(&mut bin, &[q0.x, q0.y, q0.z, q0.w, q1.x, q1.y, q1.z, q1.w]);
        // 7: embedded PNG
        let png = encode_tiny_png();
        let (png_off, png_len) = push_bytes(&mut bin, &png);

        let json = format!(
            r#"{{
  "asset": {{"version":"2.0"}},
  "buffers": [{{"byteLength": {}}}],
  "bufferViews": [
    {{"buffer":0,"byteOffset":{p_off},"byteLength":{p_len}}},
    {{"buffer":0,"byteOffset":{i_off},"byteLength":{i_len}}},
    {{"buffer":0,"byteOffset":{j_off},"byteLength":{j_len}}},
    {{"buffer":0,"byteOffset":{w_off},"byteLength":{w_len}}},
    {{"buffer":0,"byteOffset":{ib_off},"byteLength":{ib_len}}},
    {{"buffer":0,"byteOffset":{t_off},"byteLength":{t_len}}},
    {{"buffer":0,"byteOffset":{r_off},"byteLength":{r_len}}},
    {{"buffer":0,"byteOffset":{png_off},"byteLength":{png_len}}}
  ],
  "accessors": [
    {{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}},
    {{"bufferView":1,"componentType":5123,"count":3,"type":"SCALAR"}},
    {{"bufferView":2,"componentType":5121,"count":3,"type":"VEC4"}},
    {{"bufferView":3,"componentType":5126,"count":3,"type":"VEC4"}},
    {{"bufferView":4,"componentType":5126,"count":2,"type":"MAT4"}},
    {{"bufferView":5,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]}},
    {{"bufferView":6,"componentType":5126,"count":2,"type":"VEC4"}}
  ],
  "images": [{{"name":"camo","bufferView":7,"mimeType":"image/png"}}],
  "nodes": [
    {{"mesh":0,"skin":0}},
    {{"name":"b0","children":[2]}},
    {{"name":"b1"}}
  ],
  "skins": [{{"joints":[1,2],"inverseBindMatrices":4}}],
  "meshes": [{{"primitives":[{{"attributes":{{"POSITION":0,"JOINTS_0":2,"WEIGHTS_0":3}},"indices":1}}]}}],
  "animations": [{{
    "samplers": [{{"input":5,"output":6,"interpolation":"LINEAR"}}],
    "channels": [{{"sampler":0,"target":{{"node":2,"path":"rotation"}}}}]
  }}]
}}"#,
            bin.len()
        );
        pack_glb(&json, &bin)
    }

    /// GPU 骨骼变换第 1 步判据：士兵资产解析管线必须同时正确接通静态 `soldier.glb`（回退无骨骼）与
    /// 带骨骼/动画/内嵌贴图的 GLB（归一化权重、绑定误差 < 1e-5、关节节点动画求值一致）。
    ///
    /// 反向验证：把 `app_assets.rs` 里 `skin::normalized_weights(&skin)` 改成 `skin.weights.clone()` ⇒ 非归一权重样本的 `shader_reference_skin` 少走 50% 位移，红。
    #[test]
    fn soldier_asset_parses_skin_animation_and_embedded_texture() {
        // 1. 静态士兵资产基线：skins=0 时不强造骨骼，保持刚体网格兼容
        let static_asset = GameApp::load_soldier_asset().expect("assets/soldier/soldier.glb 应存在且可解析");
        assert!(static_asset.skin_data.is_none(), "当前 soldier.glb 尚无骨骼");
        assert!(!static_asset.verts.is_empty() && !static_asset.indices.is_empty());

        // 2. 带骨骼 + 非归一权重 + 旋转动画 + 内嵌 PNG 的 GLB
        let glb = build_skinned_animated_glb(0.0);
        let parsed = parse_soldier_glb_bytes(&glb).expect("带骨骼 GLB 解析不应失败");
        let sd = parsed.skin_data.expect("应产出 SoldierSkinData");
        assert_eq!(sd.skin.joint_count(), 2);
        assert_eq!(sd.joint_nodes, vec![1, 2]);
        assert!(sd.bind_pose_error() < 1e-5, "绑定姿势误差 {}", sd.bind_pose_error());
        assert!((sd.anim_duration() - 1.0).abs() < 1e-5);
        assert_eq!(sd.normalized_weights.len(), 3);
        assert!(
            (sd.normalized_weights[1][0] - 1.0).abs() < 1e-5,
            "未归一化权重 [0.5,0,0,0] 必须被归一化成 [1,0,0,0]，实际 {:?}",
            sd.normalized_weights[1]
        );

        let (json, _) = crate::engine::skin::split_glb(&glb).unwrap();
        let worlds = crate::engine::anim::sample_pose_worlds(&json, 0, &sd.channels, 1.0);
        let mats: Vec<glam::Mat4> = sd
            .joint_nodes
            .iter()
            .enumerate()
            .map(|(k, node)| worlds[*node] * sd.skin.inverse_bind[k])
            .collect();
        // v1=(1,0,0) 绑到 joint 1，t=1s 绕 +Y 转 +90° 后应落到 (0,0,-1)
        let moved = crate::engine::skin::shader_reference_skin(
            sd.base_positions[1],
            sd.skin.joints[1],
            sd.normalized_weights[1],
            &mats,
        );
        assert!(
            (moved - glam::Vec3::new(0.0, 0.0, -1.0)).length() < 1e-4,
            "t=1s v1 期望 (0,0,-1)，实际 {moved:?}"
        );

        let tex = parsed.albedo_tex.expect("应解出内嵌 PNG 贴图");
        assert_eq!((tex.width, tex.height), (2, 2));
        assert_eq!(tex.pixel(0, 0), Some([120, 180, 90, 255]));
    }

    /// 绑定姿势误差门禁：坏的 `inverseBindMatrices`（> 1cm 误差）必须被 `parse_soldier_glb_bytes` 拒绝，
    /// 避免把错乱骨骼矩阵静默带入后续 GPU 骨骼变换路径。
    ///
    /// 反向验证：把 `app_assets.rs` 里 `if !bind_err.is_finite() || bind_err > 1e-2` 改成 `if false` ⇒ 坏骨骼静默通过，红。
    #[test]
    fn soldier_asset_rejects_broken_bind_pose_matrices() {
        let bad_glb = build_skinned_animated_glb(0.8);
        let err = parse_soldier_glb_bytes(&bad_glb)
            .expect_err("错位的 inverseBindMatrices 必须被绑定误差守卫拒绝");
        assert!(err.contains("绑定姿势误差过大"), "实际错误: {err}");
    }

    #[test]
    fn evaluate_npc_state_poses_is_bounded_and_matches_pause_step() {
        use crate::engine::ai::NpcState;
        use crate::engine::renderer::Renderer;
        let bytes = std::fs::read("tools/fixtures/skinned_bar.glb").expect("fixture exists");
        let parsed = parse_soldier_glb_bytes(&bytes).expect("parse fixture");
        let sd = parsed.skin_data.expect("skinned_bar has skin");

        // 50 个混杂状态的 NPC，单帧 FK 求值必须严格封顶在 4 种状态以内，实例亦不得越过上限
        let states: Vec<NpcState> = (0..50)
            .map(|i| match i % 4 {
                0 => NpcState::Idle,
                1 => NpcState::Patrol,
                2 => NpcState::Chase,
                _ => NpcState::Attack,
            })
            .collect();
        let (poses, stats) = evaluate_npc_state_poses(&sd, &states, 0.25, true, None);
        assert!(
            stats.fk_evals <= MAX_NPC_POSE_EVALS_PER_FRAME,
            "单帧 FK 求值不可随 NPC 数膨胀：{}",
            stats.fk_evals
        );
        assert_eq!(stats.uploaded_instances, 50);
        assert!(
            stats.used_joint_bytes <= crate::engine::renderer::SOLDIER_JOINT_BUF_BYTES as usize
        );

        let over_cap = vec![NpcState::Chase; 900];
        let (over_poses, over_stats) = evaluate_npc_state_poses(&sd, &over_cap, 0.25, true, None);
        assert_eq!(
            over_poses.len(),
            crate::engine::renderer::MAX_SOLDIER_INSTANCES as usize
        );
        assert_eq!(over_stats.fk_evals, 1);

        // sim.pause 连续两帧关节缓冲逐字节完全不变；sim.step 精确前进 1/60s 后缓冲变化
        let mut buf_a = vec![0u8; crate::engine::renderer::SOLDIER_JOINT_BUF_BYTES as usize];
        let mut buf_b = vec![0u8; crate::engine::renderer::SOLDIER_JOINT_BUF_BYTES as usize];
        Renderer::init_joint_buffer_identity(&mut buf_a);
        Renderer::init_joint_buffer_identity(&mut buf_b);

        let mut sim = crate::engine::mode::SimControl::new();
        sim.paused = true;
        let mut anim_clock = 0.20f32;
        let (adv1, dt1) = sim.next_step(crate::engine::mode::Mode::Play, 0.05);
        assert!(!adv1 && dt1 == 0.0);
        let one_chase = [NpcState::Chase];
        let (p1, _) = evaluate_npc_state_poses(&sd, &one_chase, anim_clock, true, None);
        let r1: Vec<&[glam::Mat4]> = p1.iter().map(Vec::as_slice).collect();
        Renderer::write_soldier_joints_frame(&mut buf_a, &r1, 0);

        let (adv2, dt2) = sim.next_step(crate::engine::mode::Mode::Play, 0.05);
        assert!(!adv2 && dt2 == 0.0);
        let (p2, _) = evaluate_npc_state_poses(&sd, &one_chase, anim_clock, true, None);
        let r2: Vec<&[glam::Mat4]> = p2.iter().map(Vec::as_slice).collect();
        Renderer::write_soldier_joints_frame(&mut buf_b, &r2, 1);
        assert_eq!(buf_a, buf_b, "sim.pause 下连续两帧骨骼缓冲必须逐字节一致");

        sim.pending_steps = 1;
        let (adv3, dt3) = sim.next_step(crate::engine::mode::Mode::Play, 0.5);
        assert!(adv3);
        assert!((dt3 - crate::engine::mode::FIXED_STEP_DT).abs() < 1e-6);
        anim_clock += dt3;
        let (p3, _) = evaluate_npc_state_poses(&sd, &one_chase, anim_clock, true, None);
        let r3: Vec<&[glam::Mat4]> = p3.iter().map(Vec::as_slice).collect();
        Renderer::write_soldier_joints_frame(&mut buf_b, &r3, 1);
        assert_ne!(buf_a, buf_b, "sim.step 前进 1/60s 后骨骼缓冲必须变化");
        let _ = poses;
    }
}
