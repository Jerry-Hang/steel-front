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

    pub(crate) fn posed_vertices_with_mats(
        &self,
        base_verts: &[[f32; 11]],
        mats: &[glam::Mat4],
    ) -> Vec<[f32; 11]> {
        let mut out = base_verts.to_vec();
        for (i, v) in out.iter_mut().enumerate() {
            let p = self.base_positions[i];
            let nw = self.normalized_weights[i];
            let j = self.skin.joints[i];
            let wsum = nw[0] + nw[1] + nw[2] + nw[3];
            if wsum > 1e-6 {
                let q = crate::engine::skin::shader_reference_skin(p, j, nw, mats);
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

    pub(crate) fn posed_vertices_at_clip(
        &self,
        base_verts: &[[f32; 11]],
        _indices: &[u32],
        clip: &str,
        t: f32,
    ) -> Vec<[f32; 11]> {
        let mats = self.pose_matrices_for(clip, t);
        self.posed_vertices_with_mats(base_verts, &mats)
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

/// 默认带骨骼动画士兵资产路径；缺失时自动回退静态 `SOLDIER_STATIC_PATH`。
pub(crate) const SOLDIER_RIG_PATH: &str = "assets/soldier/soldier_rig.glb";
/// 静态士兵资产路径（向后兼容及缺省回退）。
pub(crate) const SOLDIER_STATIC_PATH: &str = "assets/soldier/soldier.glb";
/// NPC AI 状态切换骨骼动画时的交叉淡入时长（秒）。
pub(crate) const NPC_CLIP_CROSSFADE_SECS: f32 = 0.15;

pub(crate) fn soldier_rig_exists_for_base(base_dir: Option<&std::path::Path>) -> bool {
    if let Some(dir) = base_dir.filter(|d| !d.as_os_str().is_empty()) {
        if dir.join("assets").is_dir() {
            return dir.join(SOLDIER_RIG_PATH).is_file();
        }
    }
    crate::engine::asset_source::exists_with_project_base(base_dir, SOLDIER_RIG_PATH)
}

pub(crate) fn log_soldier_rig_fallback_once() {
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        log::info!(
            "soldier: 未发现 {SOLDIER_RIG_PATH}，回退静态 {SOLDIER_STATIC_PATH}"
        );
    });
}

pub(crate) fn resolve_soldier_path_with(
    env_override: Option<String>,
    rig_available: bool,
) -> String {
    if let Some(p) = env_override {
        return p;
    }
    let prefer_rig = if true { // prefer_soldier_rig
        true
    } else {
        false
    };
    if prefer_rig && rig_available {
        return SOLDIER_RIG_PATH.to_string();
    }
    if !rig_available {
        log_soldier_rig_fallback_once();
    }
    SOLDIER_STATIC_PATH.to_string()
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
        let path = Self::resolve_default_soldier_path_with_base(base_dir);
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

    pub(crate) fn resolve_default_soldier_path_with_base(
        base_dir: Option<&std::path::Path>,
    ) -> String {
        let rig_ok = soldier_rig_exists_for_base(base_dir);
        resolve_soldier_path_with(crate::syscfg::cfg("RV3D_SOLDIER_GLB"), rig_ok)
    }

    pub(crate) fn default_soldier_path() -> String {
        Self::resolve_default_soldier_path_with_base(None)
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

/// 默认单帧骨骼矩阵规范化交叉混合权重：`w0 + w1 == 1.0`。
///
/// 反向验证：把 `if true { // crossfade_weight_norm` 改成 `if false` ⇒ 权重缩水一半、不再归一且末帧残留失真，判据红。
pub(crate) fn normalized_crossfade_weights(raw_alpha: f32) -> (f32, f32) {
    let alpha = raw_alpha.clamp(0.0, 1.0);
    let (w0_raw, w1_raw) = (1.0 - alpha, alpha);
    if true { // crossfade_weight_norm
        let sum = w0_raw + w1_raw;
        if sum > 1e-6 {
            (w0_raw / sum, w1_raw / sum)
        } else {
            (0.0, 1.0)
        }
    } else {
        (w0_raw * 0.5, w1_raw * 0.5)
    }
}

/// 在骨骼矩阵层线性混合上一姿态与目标姿态（纯 CPU 侧计算，不改渲染管线）。
pub(crate) fn blend_joint_matrices(
    from: &[glam::Mat4],
    to: &[glam::Mat4],
    raw_alpha: f32,
) -> Vec<glam::Mat4> {
    let (w0, w1) = normalized_crossfade_weights(raw_alpha);
    let n = from.len().max(to.len());
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = from.get(i).copied().unwrap_or(glam::Mat4::IDENTITY);
        let b = to.get(i).copied().unwrap_or(glam::Mat4::IDENTITY);
        out.push(a * w0 + b * w1);
    }
    out
}

fn hash_blend_key(prev: &str, prev_t: u32, cur: &str, cur_t: u32, alpha_bits: u32) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in prev.as_bytes() {
        h = (h ^ (*b as u64)).wrapping_mul(0x100000001b3);
    }
    h = (h ^ 0xff).wrapping_mul(0x100000001b3);
    for b in cur.as_bytes() {
        h = (h ^ (*b as u64)).wrapping_mul(0x100000001b3);
    }
    for v in [prev_t, cur_t, alpha_bits] {
        h = (h ^ (v as u64)).wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Clone, Debug)]
struct NpcAnimEntry {
    cur_state: crate::engine::ai::NpcState,
    cur_clip: String,
    cur_time: f32,
    prev_clip: String,
    prev_time: f32,
    blend_elapsed: f32,
    blending: bool,
}

/// 逐 NPC 骨骼动画追踪器：状态变化时在 `NPC_CLIP_CROSSFADE_SECS`（0.15s）内做线性交叉淡入，
/// 其余稳态走 per-state 缓存（单帧 FK 求值保持有界），并严格随 `sim.pause` / `sim.step` 时钟推进。
#[derive(Clone, Debug)]
pub(crate) struct NpcAnimTracker {
    pub(crate) crossfade_secs: f32,
    last_clock: Option<f32>,
    entries: std::collections::HashMap<usize, NpcAnimEntry>,
}

impl Default for NpcAnimTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl NpcAnimTracker {
    pub(crate) fn new() -> Self {
        Self {
            crossfade_secs: NPC_CLIP_CROSSFADE_SECS,
            last_clock: None,
            entries: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn reset(&mut self) {
        self.last_clock = None;
        self.entries.clear();
    }

    pub(crate) fn evaluate_poses(
        &mut self,
        skin: &SoldierSkinData,
        npcs: &[(usize, crate::engine::ai::NpcState)],
        anim_clock: f32,
        play: bool,
        override_t: Option<f32>,
    ) -> (Vec<Vec<glam::Mat4>>, NpcPoseEvalStats) {
        let cap = (crate::engine::renderer::MAX_SOLDIER_INSTANCES as usize).min(npcs.len());
        let clip_names = skin.clip_names();
        let dt = if !play || override_t.is_some() {
            0.0
        } else {
            match self.last_clock {
                Some(prev) if anim_clock >= prev => anim_clock - prev,
                _ => 0.0,
            }
        };
        if play && override_t.is_none() {
            self.last_clock = Some(anim_clock);
        }

        let crossfade_enabled = self.crossfade_secs > 1e-6 && play && override_t.is_none();
        let fade_secs = self.crossfade_secs;

        let mut steady_cached: [Option<Vec<glam::Mat4>>; MAX_NPC_POSE_EVALS_PER_FRAME] =
            [None, None, None, None];
        let mut clip_pose_cache: Vec<(String, u32, Vec<glam::Mat4>)> = Vec::new();
        let mut blend_cache: Vec<(u64, Vec<glam::Mat4>)> = Vec::new();
        let mut fk_evals = 0usize;

        let mut sample_clip_cached = |clip: &str, eval_t: f32| -> Vec<glam::Mat4> {
            let t_bits = eval_t.to_bits();
            if let Some((_, _, hit)) = clip_pose_cache
                .iter()
                .find(|(c, tb, _)| c == clip && *tb == t_bits)
            {
                return hit.clone();
            }
            let mats = skin.pose_matrices_for(clip, eval_t);
            fk_evals += 1;
            clip_pose_cache.push((clip.to_string(), t_bits, mats.clone()));
            mats
        };

        let mut poses = Vec::with_capacity(cap);
        for &(id, st) in npcs.iter().take(cap) {
            let (target_clip, fallback) =
                crate::engine::anim::select_npc_clip_for_state(st, &clip_names);
            if fallback && !skin.clips.is_empty() {
                crate::engine::anim::log_npc_clip_fallback_once(st, target_clip);
            }
            let entry = self.entries.entry(id).or_insert_with(|| NpcAnimEntry {
                cur_state: st,
                cur_clip: target_clip.to_string(),
                cur_time: anim_clock,
                prev_clip: String::new(),
                prev_time: 0.0,
                blend_elapsed: 0.0,
                blending: false,
            });
            if entry.cur_state != st {
                let prev_clip = entry.cur_clip.clone();
                let prev_time = entry.cur_time;
                entry.cur_state = st;
                if prev_clip != target_clip && crossfade_enabled {
                    entry.prev_clip = prev_clip;
                    entry.prev_time = prev_time;
                    entry.cur_clip = target_clip.to_string();
                    entry.blend_elapsed = 0.0;
                    entry.blending = true;
                } else if prev_clip != target_clip {
                    entry.cur_clip = target_clip.to_string();
                    entry.blending = false;
                }
            } else if entry.cur_clip != target_clip {
                entry.cur_clip = target_clip.to_string();
                entry.blending = false;
            }
            entry.cur_time = anim_clock;

            if entry.blending && crossfade_enabled {
                entry.blend_elapsed += dt;
                entry.prev_time += dt;
                if entry.blend_elapsed + 1e-6 >= fade_secs {
                    entry.blending = false;
                    entry.prev_clip.clear();
                } else {
                    let alpha = (entry.blend_elapsed / fade_secs).clamp(0.0, 1.0);
                    let (_, dur_prev) = skin.clip_channels(&entry.prev_clip);
                    let (_, dur_cur) = skin.clip_channels(&entry.cur_clip);
                    let t_prev = SoldierSkinData::eval_time(entry.prev_time, 1.0, dur_prev);
                    let t_cur = SoldierSkinData::eval_time(anim_clock, 1.0, dur_cur);
                    let key = hash_blend_key(
                        &entry.prev_clip,
                        t_prev.to_bits(),
                        &entry.cur_clip,
                        t_cur.to_bits(),
                        alpha.to_bits(),
                    );
                    let mats = if let Some((_, hit)) = blend_cache.iter().find(|(k, _)| *k == key) {
                        hit.clone()
                    } else {
                        let from_mats = sample_clip_cached(&entry.prev_clip, t_prev);
                        let to_mats = sample_clip_cached(&entry.cur_clip, t_cur);
                        let blended = blend_joint_matrices(&from_mats, &to_mats, alpha);
                        blend_cache.push((key, blended.clone()));
                        blended
                    };
                    poses.push(mats);
                    continue;
                }
            }

            let slot = (st as usize).min(MAX_NPC_POSE_EVALS_PER_FRAME - 1);
            let mats = if let Some(ref hit) = steady_cached[slot] {
                hit.clone()
            } else {
                let (_, dur) = skin.clip_channels(target_clip);
                let eval_t = override_t.unwrap_or_else(|| {
                    if !play {
                        0.0
                    } else {
                        SoldierSkinData::eval_time(anim_clock, 1.0, dur)
                    }
                });
                let computed = sample_clip_cached(target_clip, eval_t);
                steady_cached[slot] = Some(computed.clone());
                computed
            };
            poses.push(mats);
        }

        if self.entries.len() > crate::engine::renderer::MAX_SOLDIER_INSTANCES as usize * 2 {
            let active: std::collections::HashSet<usize> =
                npcs.iter().take(cap).map(|(id, _)| *id).collect();
            self.entries.retain(|id, _| active.contains(id));
        }

        let active_joints = skin
            .skin
            .joint_count()
            .min(crate::engine::renderer::MAX_SOLDIER_JOINTS as usize);
        let stats = NpcPoseEvalStats {
            fk_evals,
            uploaded_instances: poses.len(),
            used_joint_bytes: poses.len()
                * active_joints
                * crate::engine::renderer::SOLDIER_JOINT_MAT_BYTES,
        };
        (poses, stats)
    }
}

/// 有界求值：每帧至多对当前出现的不同 `NpcState` 做 `<= 4` 次 FK 采样，并截断至 `MAX_SOLDIER_INSTANCES`。
#[cfg(test)]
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
        let static_asset = GameApp::load_soldier_asset_from_path_with_base(SOLDIER_STATIC_PATH, None)
            .expect("assets/soldier/soldier.glb 应存在且可解析");
        assert!(static_asset.skin_data.is_none(), "静态 soldier.glb 无骨骼");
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

    /// 🔴 第 16 批任务 1（默认载入带骨骼动画士兵 `soldier_rig.glb` + 缺失回退 `soldier.glb` + GPU 槽位字节一致）：
    /// 1) 默认路径解析优先返回 `assets/soldier/soldier_rig.glb`，缺失时回退 `assets/soldier/soldier.glb`；
    /// 2) `soldier_rig.glb` 解析出 7 根骨骼、bind_err < 1e-5、3 个循环 clip (`idle`=1.0s, `walk`=1.0s, `aim`=0.8s)；
    /// 3) `walk` 在 `t=0` 与 `t=0.5` 关节矩阵显著变化，写入 `write_soldier_joints_frame` 后读回误差 `< 1e-6`。
    ///
    /// 反向验证：在 `src/app_assets.rs` 的 `resolve_soldier_path_with` 把 `if true { // prefer_soldier_rig`
    /// 改成 `if false { // prefer_soldier_rig` ⇒ 默认仍载入旧静态 `soldier.glb`，本判据红。
    #[test]
    fn default_soldier_rig_prefers_rig_falls_back_and_varies_clips() {
        use crate::engine::renderer::Renderer;
        assert_eq!(GameApp::default_soldier_path(), SOLDIER_RIG_PATH);
        assert_eq!(resolve_soldier_path_with(None, false), SOLDIER_STATIC_PATH);
        assert_eq!(
            resolve_soldier_path_with(Some("custom/s.glb".into()), true),
            "custom/s.glb"
        );

        let asset = GameApp::load_soldier_asset()
            .expect("soldier_rig.glb 必须存在且可解析");
        // v2 网格（bmesh 基本体 + Bevel）：1368 顶点 / 2544 三角 / 7632 索引；上限见 SOLDIER_MESH_*。
        assert!(asset.verts.len() < crate::engine::renderer::SOLDIER_MESH_VERTS as usize);
        assert!(asset.indices.len() > 4000 && asset.indices.len() <= 8192);
        let sd = asset.skin_data.expect("soldier_rig 必须带骨骼皮肤数据");
        assert_eq!(sd.skin.joint_count(), 7);
        assert!(sd.bind_pose_error() < 1e-5, "bind_err={}", sd.bind_pose_error());

        let names = sd.clip_names();
        assert_eq!(names, vec!["idle", "walk", "run", "aim"]);
        assert!((sd.clip_channels("idle").1 - 1.0).abs() < 1e-4);
        assert!((sd.clip_channels("walk").1 - 1.0).abs() < 1e-4);
        assert!((sd.clip_channels("run").1 - 0.6).abs() < 1e-4);
        assert!((sd.clip_channels("aim").1 - 0.8).abs() < 1e-4);

        let walk_t0 = sd.pose_matrices_for("walk", 0.0);
        let walk_t05 = sd.pose_matrices_for("walk", 0.5);
        let aim_t0 = sd.pose_matrices_for("aim", 0.0);
        let idle_t0 = sd.pose_matrices_for("idle", 0.0);
        let max_diff = |a: &[glam::Mat4], b: &[glam::Mat4]| -> f32 {
            a.iter()
                .zip(b.iter())
                .flat_map(|(ma, mb)| {
                    ma.to_cols_array()
                        .into_iter()
                        .zip(mb.to_cols_array())
                        .map(|(x, y)| (x - y).abs())
                })
                .fold(0.0f32, f32::max)
        };
        assert!(max_diff(&walk_t0, &walk_t05) > 0.25, "walk t=0 vs t=0.5 摆腿差异不足");
        let run_t0 = sd.pose_matrices_for("run", 0.0);
        let run_t03 = sd.pose_matrices_for("run", 0.3);
        assert!(max_diff(&run_t0, &run_t03) > 0.25, "run t=0 vs t=0.3 摆腿差异不足");
        assert!(max_diff(&run_t0, &walk_t0) > 0.05, "run 与 walk 的 t=0 姿态应不同");
        assert!(max_diff(&aim_t0, &idle_t0) > 0.2, "aim vs idle 抬枪差异不足");

        let mut buf = vec![0u8; crate::engine::renderer::SOLDIER_JOINT_BUF_BYTES as usize];
        Renderer::init_joint_buffer_identity(&mut buf);
        let refs = [walk_t05.as_slice()];
        Renderer::write_soldier_joints_frame(&mut buf, &refs, 0);
        for (ji, expected) in walk_t05.iter().enumerate() {
            let off = ji * crate::engine::renderer::SOLDIER_JOINT_MAT_BYTES;
            let mut got = [0.0f32; 16];
            for (k, slot) in got.iter_mut().enumerate() {
                let s = off + k * 4;
                *slot = f32::from_le_bytes([buf[s], buf[s + 1], buf[s + 2], buf[s + 3]]);
            }
            let max_e = expected
                .to_cols_array()
                .into_iter()
                .zip(got)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(max_e < 1e-6, "joint {ji} GPU 槽位与 CPU 预期偏差 {max_e}");
        }
    }

    /// 🔴 第 16 批任务 2（AI 状态切换 clip 在 0.15s 内平滑交叉淡入 + 权重归一 + 满 0.15s 无残留）：
    /// 1) 交叉混合权重和必须恒等于 1.0；
    /// 2) `Idle -> Chase` 同序列单步推进：开启 0.15s 淡入比硬切相邻帧最大关节矩阵位移显著更小；
    /// 3) `sim.pause` 冻结混合进度；满 `>= 0.15s` 后与单独目标 clip（Chase→`run`）求值差异 `< 1e-6`。
    ///
    /// 反向验证：在 `src/app_assets.rs` 的 `normalized_crossfade_weights` 把 `if true { // crossfade_weight_norm`
    /// 改成 `if false { // crossfade_weight_norm` ⇒ 权重不再归一（和=0.5），混合结果缩小一半，本判据红。
    #[test]
    fn npc_state_crossfade_smooths_transition_and_converges_to_target() {
        use crate::engine::ai::NpcState;
        for alpha in [0.0f32, 0.25, 0.5, 0.75, 1.0] {
            let (w0, w1) = normalized_crossfade_weights(alpha);
            assert!(
                (w0 + w1 - 1.0).abs() < 1e-6,
                "交叉淡入权重未归一 alpha={alpha}: w0={w0} w1={w1}"
            );
        }

        let asset = GameApp::load_soldier_asset_from_path_with_base(SOLDIER_RIG_PATH, None)
            .expect("soldier_rig.glb");
        let sd = asset.skin_data.expect("skin_data");

        let max_pose_delta = |a: &[glam::Mat4], b: &[glam::Mat4]| -> f32 {
            a.iter()
                .zip(b.iter())
                .flat_map(|(ma, mb)| {
                    ma.to_cols_array()
                        .into_iter()
                        .zip(mb.to_cols_array())
                        .map(|(x, y)| (x - y).abs())
                })
                .fold(0.0f32, f32::max)
        };

        let dt = crate::engine::mode::FIXED_STEP_DT;
        let mut tracker_hard = NpcAnimTracker::new();
        tracker_hard.crossfade_secs = 0.0;
        let mut tracker_blend = NpcAnimTracker::new();

        let mut clock = 0.0f32;
        let (h0, _) = tracker_hard.evaluate_poses(&sd, &[(1, NpcState::Idle)], clock, true, None);
        let (b0, _) = tracker_blend.evaluate_poses(&sd, &[(1, NpcState::Idle)], clock, true, None);
        let mut prev_h = h0[0].clone();
        let mut prev_b = b0[0].clone();
        let mut max_jump_hard = 0.0f32;
        let mut max_jump_blend = 0.0f32;

        for step in 1..=10 {
            clock += dt;
            let (ph, _) =
                tracker_hard.evaluate_poses(&sd, &[(1, NpcState::Chase)], clock, true, None);
            let (pb, _) =
                tracker_blend.evaluate_poses(&sd, &[(1, NpcState::Chase)], clock, true, None);
            max_jump_hard = max_jump_hard.max(max_pose_delta(&prev_h, &ph[0]));
            max_jump_blend = max_jump_blend.max(max_pose_delta(&prev_b, &pb[0]));

            // 暂停期间连续取样必须保持完全冻结
            if step == 3 {
                let (paused_again, _) =
                    tracker_blend.evaluate_poses(&sd, &[(1, NpcState::Chase)], clock, true, None);
                assert_eq!(
                    max_pose_delta(&pb[0], &paused_again[0]),
                    0.0,
                    "sim.pause 下交叉淡入进度不得推进"
                );
            }
            prev_h = ph[0].clone();
            prev_b = pb[0].clone();
        }

        assert!(
            max_jump_blend < max_jump_hard * 0.4,
            "0.15s 交叉淡入相邻帧跳变必须显著低于硬跳: blend={max_jump_blend:.4} vs hard={max_jump_hard:.4}"
        );

        // 第 17 批起 `Chase -> "run"`（四 clip 齐备时），所以收敛目标取 run。
        let (_, dur_run) = sd.clip_channels("run");
        let standalone_run =
            sd.pose_matrices_for("run", SoldierSkinData::eval_time(clock, 1.0, dur_run));
        let residual = max_pose_delta(&prev_b, &standalone_run);
        assert!(
            residual < 1e-6,
            "满 0.15s 交叉淡入后必须无残留混合（期望 <1e-6，实际 {residual:.8}）"
        );
    }
}
