//! 场景存盘 / 读回（引擎化 P3，见 `docs/ENGINE-PLAN.md`）。
//!
//! **为什么先做存盘再做界面**：编辑器的价值 = 改完能留下来；AI 接口的价值 = 它改的东西
//! 人能接着改。两者都要求同一件事：**场景能写成文件、再原样读回来**。
//! 没有这一步，"编辑器"只是一个不存盘的查看器，"AI 控制"只是一个不可复现的脚本。
//!
//! 格式用 TOML（本仓零依赖，解析器在 `engine::map` 里已有先例），**只写稳定字段**：
//!
//! ```toml
//! [[entity]]
//! id = 0
//! parent = -1
//! t = [1.0, 2.0, 3.0]
//! r = [0.0, 0.0, 0.0, 1.0]   # 四元数 xyzw
//! s = [1.0, 1.0, 1.0]
//! ```
//!
//! 设计取舍：
//! - **id 显式写在文件里**：读回时要重建层级，靠"数组顺序"隐式推上一级节点会在中间删过实体后错位；
//! - **四元数用 xyzw 数组**：与 `glam::Quat::from_xyzw` 一致，不引入欧拉角约定问题；
//! - **浮点用 `{}` 默认格式**：`f32` 的默认 Display 是"能还原的最短表示"（Rust 保证 round-trip），
//!   所以写出去再读回来**逐位相等**，判据才做得成"字段逐一相等"而不是"差不多"。

use crate::engine::scene::{Scene, Transform};
use glam::{Quat, Vec3};

/// 当前工程文件版本号（`project.save` / `project.load`）。
pub const PROJECT_VERSION: u32 = 1;

/// 存盘失败的原因。**不吞错误** —— 编辑器要弹提示、AI 接口要把原因回给调用方。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// 场景里有悬空引用（上一级句柄失效）。存盘必须拒，否则文件本身就是坏的。
    DanglingParent,
    /// 读回时 `parent` 指向一个还没定义或已越界的 id。
    BadParent(String),
    /// 读回时某行缺字段或数值解析失败。
    BadField(String),
    /// 读回时 `r` 不是四元数长度（零四元数无法归一化）。
    BadRotation(String),
    /// 工程版本号不匹配。
    BadVersion(u32),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::DanglingParent => write!(f, "场景里有悬空上一级引用，拒绝存盘"),
            SaveError::BadParent(s) => write!(f, "parent 非法：{s}"),
            SaveError::BadField(s) => write!(f, "字段解析失败：{s}"),
            SaveError::BadRotation(s) => write!(f, "旋转四元数非法：{s}"),
            SaveError::BadVersion(v) => {
                write!(f, "工程版本不符：期望 version={PROJECT_VERSION}，实际 version={v}")
            }
        }
    }
}

/// 把场景写成 TOML 文本。
///
/// 顺序 = 槽位顺序（`Scene::len` 只数存活的，但这里按"所有存活实体"遍历并写出真实 id），
/// 这样读回时上下关系能按 id 重建，与数组顺序无关。
pub fn to_toml(scene: &Scene) -> Result<String, SaveError> {
    let mut out = String::from("# steel-front 场景导出（引擎化 P3）\n");
    out.push_str("# [[entity]] id/parent/t/r/s；parent = -1 表示世界根\n");
    if let Some(name) = scene.project_name() {
        out.push_str(&format!("name = \"{name}\"\n"));
    }
    if let Some((azim, elev)) = scene.sun() {
        out.push_str(&format!("sun = [{azim}, {elev}]\n"));
    }
    if let Some(env) = scene.env() {
        out.push_str(&format!("env_fog = {}\n", env.fog_density));
        out.push_str(&format!("env_exposure = {}\n", env.exposure));
        out.push_str(&format!(
            "env_sky_tint = [{}, {}, {}]\n",
            env.sky_tint[0], env.sky_tint[1], env.sky_tint[2]
        ));
    }
    for (id, local) in scene.iter_alive() {
        // 🔴 **镜像实体不写**：它们是每帧由玩法层重写的只读数据，
        // 写进关卡等于"存一次档就凭空多出 255 个 NPC"。
        if scene.is_readonly(id) {
            continue;
        }
        let parent = scene.parent(id).map_err(|_| SaveError::DanglingParent)?;
        out.push_str("\n[[entity]]\n");
        out.push_str(&format!("id = {}\n", scene.index_of(id)));
        out.push_str(&format!(
            "parent = {}\n",
            parent.map(|p| scene.index_of(p) as i64).unwrap_or(-1)
        ));
        let t = local.translation;
        out.push_str(&format!("t = [{}, {}, {}]\n", t.x, t.y, t.z));
        let r = local.rotation;
        out.push_str(&format!("r = [{}, {}, {}, {}]\n", r.x, r.y, r.z, r.w));
        let s = local.scale;
        out.push_str(&format!("s = [{}, {}, {}]\n", s.x, s.y, s.z));
        // 可见性只在 false 时写：默认 true ⇒ 绝大多数实体省一行，文件更好读。
        // 🔴 **必须持久化**：不写的话 `apply_to` 读回后世界根与玩家会变成可见，
        // 场景里凭空多出两个盒子（实测就是这么发现的）。
        if !scene.is_visible(id) {
            out.push_str("visible = false\n");
        }
        // 网格引用也要持久化：否则"实例化一个模型 → 存盘 → 读回"会变回方块
        if let Some(mesh) = scene.mesh_of(id) {
            out.push_str(&format!("mesh = \"{mesh}\"\n"));
        }
        // 材质属性（颜色调制与自发光强度）：用默认 `{}` 格式确保最短可逆表示（逐位往返）。
        let default_tint = if scene.mesh_of(id).is_some() {
            crate::engine::scene::DEFAULT_PROP_TINT
        } else {
            crate::engine::scene::DEFAULT_TINT
        };
        let tint = scene.tint_of(id).unwrap_or(default_tint);
        if tint != default_tint {
            out.push_str(&format!("tint = [{}, {}, {}]\n", tint[0], tint[1], tint[2]));
        }
        let emissive = scene.emissive_of(id).unwrap_or(0.0);
        if emissive != 0.0 {
            out.push_str(&format!("emissive = {emissive}\n"));
        }
        let atlas_cell = scene.atlas_cell_of(id).ok().flatten();
        let uv_scale = scene.uv_scale_of(id).unwrap_or(1.0);
        if let Some((col, row)) = atlas_cell {
            out.push_str(&format!("atlas_cell = [{col}, {row}]\n"));
        }
        if atlas_cell.is_some() || uv_scale.to_bits() != 1.0f32.to_bits() {
            out.push_str(&format!("uv_scale = {uv_scale}\n"));
        }
        if let Ok(Some(anim)) = scene.anim_of(id) {
            out.push_str(&format!("anim_clip = \"{}\"\n", anim.clip));
            out.push_str(&format!("anim_time = {}\n", anim.time));
            out.push_str(&format!("anim_speed = {}\n", anim.speed));
        }
        if let Ok(Some(beh)) = scene.behavior_of(id) {
            let rate = scene.behavior_rate_of(id).unwrap_or(1.0);
            let btime = scene.behavior_time_of(id).unwrap_or(0.0);
            out.push_str(&format!("behavior = \"{beh}\"\n"));
            out.push_str(&format!("behavior_rate = {rate}\n"));
            if btime != 0.0 {
                out.push_str(&format!("behavior_time = {btime}\n"));
            }
        }
    }
    Ok(out)
}

/// 从 TOML 文本重建场景。**先建实体、再连上下级**（上一级可能写在下一级后面）。
pub fn from_toml(text: &str) -> Result<(Scene, Vec<(usize, crate::engine::scene::EntityId)>), SaveError> {
    // 逐行解析：只认 `[[entity]]` 段与 5 个键，够用且零依赖。
    fn parse_vec2(s: &str, key: &str) -> Result<(f32, f32), SaveError> {
        let inner = s
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|x| x.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| SaveError::BadField(format!("{key} = {s}")))?;
        if inner.len() != 2 || !inner[0].is_finite() || !inner[1].is_finite() {
            return Err(SaveError::BadField(format!("{key} = {s}")));
        }
        Ok((inner[0], inner[1]))
    }
    fn parse_vec3(s: &str, key: &str) -> Result<Vec3, SaveError> {
        let inner = s
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|x| x.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| SaveError::BadField(format!("{key} = {s}")))?;
        if inner.len() != 3 {
            return Err(SaveError::BadField(format!("{key} 需要 3 个分量：{s}")));
        }
        Ok(Vec3::new(inner[0], inner[1], inner[2]))
    }
    let mut blocks: Vec<Vec<(String, String)>> = Vec::new();
    let mut cur: Option<Vec<(String, String)>> = None;
    let mut sun: Option<(f32, f32)> = None;
    let mut env_fog: Option<f32> = None;
    let mut env_exposure: Option<f32> = None;
    let mut env_sky_tint: Option<[f32; 3]> = None;
    let mut project_name: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[entity]]" {
            if let Some(b) = cur.take() {
                blocks.push(b);
            }
            cur = Some(Vec::new());
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if let Some(b) = cur.as_mut() {
                b.push((k.trim().to_string(), v.trim().to_string()));
            } else if k.trim() == "sun" {
                sun = Some(parse_vec2(v.trim(), "sun")?);
            } else if k.trim() == "env_fog" {
                let d: f32 = v
                    .trim()
                    .parse()
                    .map_err(|_| SaveError::BadField(format!("env_fog = {}", v.trim())))?;
                if !d.is_finite() || d < 0.0 {
                    return Err(SaveError::BadField(format!("env_fog 非法：{}", v.trim())));
                }
                env_fog = Some(d);
            } else if k.trim() == "env_exposure" {
                let ex: f32 = v
                    .trim()
                    .parse()
                    .map_err(|_| SaveError::BadField(format!("env_exposure = {}", v.trim())))?;
                if !ex.is_finite() || ex <= 0.0 {
                    return Err(SaveError::BadField(format!("env_exposure 非法：{}", v.trim())));
                }
                env_exposure = Some(ex);
            } else if k.trim() == "env_sky_tint" {
                let tv = parse_vec3(v.trim(), "env_sky_tint")?;
                if !tv.x.is_finite()
                    || !tv.y.is_finite()
                    || !tv.z.is_finite()
                    || tv.x < 0.0
                    || tv.y < 0.0
                    || tv.z < 0.0
                {
                    return Err(SaveError::BadField(format!("env_sky_tint 非法：{}", v.trim())));
                }
                env_sky_tint = Some([tv.x, tv.y, tv.z]);
            } else if k.trim() == "name" {
                let raw_name = v.trim();
                let cleaned = raw_name
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .unwrap_or(raw_name);
                if cleaned.is_empty() || cleaned.contains('\n') || cleaned.contains('\r') {
                    return Err(SaveError::BadField(format!("name = {raw_name}")));
                }
                project_name = Some(cleaned.to_string());
            }
        }
    }
    if let Some(b) = cur.take() {
        blocks.push(b);
    }
    fn parse_vec4(s: &str, key: &str) -> Result<Quat, SaveError> {
        let inner = s
            .trim_start_matches('[')
            .trim_end_matches(']')
            .split(',')
            .map(|x| x.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| SaveError::BadField(format!("{key} = {s}")))?;
        if inner.len() != 4 {
            return Err(SaveError::BadField(format!("{key} 需要 4 个分量：{s}")));
        }
        let q = Quat::from_xyzw(inner[0], inner[1], inner[2], inner[3]);
        if q.length_squared() < 1e-12 {
            return Err(SaveError::BadRotation(s.to_string()));
        }
        // 已是单位四元数时不重复 normalize，保证逐位 `.to_bits()` 往返一致。
        if (q.length_squared() - 1.0).abs() <= 1e-5 {
            Ok(q)
        } else {
            Ok(q.normalize())
        }
    }

    struct Rec {
        file_id: i64,
        parent: i64,
        t: Transform,
        visible: bool,
        mesh: Option<String>,
        tint: [f32; 3],
        emissive: f32,
        atlas_cell: Option<(u8, u8)>,
        uv_scale: f32,
        anim: Option<crate::engine::scene::AnimState>,
        behavior: Option<String>,
        behavior_rate: f32,
        behavior_time: f32,
    }
    let mut recs: Vec<Rec> = Vec::new();
    for b in &blocks {
        let get = |k: &str| -> Option<&String> { b.iter().find(|(kk, _)| kk == k).map(|(_, v)| v) };
        let id: i64 = get("id")
            .ok_or_else(|| SaveError::BadField("缺 id".to_string()))?
            .parse()
            .map_err(|_| SaveError::BadField("id 不是整数".to_string()))?;
        let parent: i64 = get("parent")
            .ok_or_else(|| SaveError::BadField("缺 parent".to_string()))?
            .parse()
            .map_err(|_| SaveError::BadField("parent 不是整数".to_string()))?;
        let t = parse_vec3(
            get("t").ok_or_else(|| SaveError::BadField("缺 t".to_string()))?,
            "t",
        )?;
        let r = parse_vec4(
            get("r").ok_or_else(|| SaveError::BadField("缺 r".to_string()))?,
            "r",
        )?;
        let s = parse_vec3(
            get("s").ok_or_else(|| SaveError::BadField("缺 s".to_string()))?,
            "s",
        )?;
        let visible = get("visible")
            .map(|v| v.trim() != "false")
            .unwrap_or(true);
        // 网格路径：去掉两端引号（字符串值在 TOML 里是 `mesh = "…"`）
        let mesh = get("mesh").map(|v| v.trim().trim_matches('"').to_string());
        let tint = if let Some(raw) = get("tint") {
            let v = parse_vec3(raw, "tint")?;
            if !v.x.is_finite()
                || !v.y.is_finite()
                || !v.z.is_finite()
                || v.x < 0.0
                || v.x > 1.0
                || v.y < 0.0
                || v.y > 1.0
                || v.z < 0.0
                || v.z > 1.0
            {
                return Err(SaveError::BadField(format!("tint 超界或非有限数：{raw}")));
            }
            [v.x, v.y, v.z]
        } else if mesh.is_some() {
            crate::engine::scene::DEFAULT_PROP_TINT
        } else {
            crate::engine::scene::DEFAULT_TINT
        };
        let emissive = if let Some(raw) = get("emissive") {
            let v: f32 = raw
                .trim()
                .parse()
                .map_err(|_| SaveError::BadField(format!("emissive = {raw}")))?;
            if !v.is_finite() || v < 0.0 {
                return Err(SaveError::BadField(format!("emissive 非法：{raw}")));
            }
            v
        } else {
            0.0
        };
        let anim = if let Some(raw_inline) = get("anim") {
            let inner = raw_inline.trim().trim_start_matches('{').trim_end_matches('}');
            let mut clip: Option<String> = None;
            let mut time: f32 = 0.0;
            let mut speed: f32 = 1.0;
            for part in inner.split(',') {
                let Some((k, v)) = part.split_once('=') else {
                    continue;
                };
                match k.trim() {
                    "clip" => clip = Some(v.trim().trim_matches('"').to_string()),
                    "time" => {
                        time = v
                            .trim()
                            .parse()
                            .map_err(|_| SaveError::BadField(format!("anim.time = {v}")))?;
                    }
                    "speed" => {
                        speed = v
                            .trim()
                            .parse()
                            .map_err(|_| SaveError::BadField(format!("anim.speed = {v}")))?;
                    }
                    _ => {}
                }
            }
            let clip = clip.ok_or_else(|| SaveError::BadField(format!("anim 缺 clip：{raw_inline}")))?;
            if !time.is_finite() || !speed.is_finite() {
                return Err(SaveError::BadField(format!("anim 时间/速度非法：{raw_inline}")));
            }
            Some(crate::engine::scene::AnimState { clip, time, speed })
        } else if let Some(raw_clip) = get("anim_clip") {
            let clip = raw_clip.trim().trim_matches('"').to_string();
            let time: f32 = get("anim_time")
                .map(|v| {
                    v.trim()
                        .parse()
                        .map_err(|_| SaveError::BadField(format!("anim_time = {v}")))
                })
                .transpose()?
                .unwrap_or(0.0);
            let speed: f32 = get("anim_speed")
                .map(|v| {
                    v.trim()
                        .parse()
                        .map_err(|_| SaveError::BadField(format!("anim_speed = {v}")))
                })
                .transpose()?
                .unwrap_or(1.0);
            if !time.is_finite() || !speed.is_finite() {
                return Err(SaveError::BadField("anim_time / anim_speed 必须有限".to_string()));
            }
            Some(crate::engine::scene::AnimState { clip, time, speed })
        } else {
            None
        };
        let atlas_cell = if let Some(raw) = get("atlas_cell") {
            let inner: Vec<u8> = raw
                .trim()
                .trim_start_matches('[')
                .trim_end_matches(']')
                .split(',')
                .map(|x| x.trim().parse::<u8>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| SaveError::BadField(format!("atlas_cell = {raw}")))?;
            if inner.len() != 2 || inner[0] >= 4 || inner[1] >= 4 {
                return Err(SaveError::BadField(format!("atlas_cell 越界：{raw}")));
            }
            Some((inner[0], inner[1]))
        } else {
            None
        };
        let uv_scale = if let Some(raw) = get("uv_scale") {
            let v: f32 = raw
                .trim()
                .parse()
                .map_err(|_| SaveError::BadField(format!("uv_scale = {raw}")))?;
            if !v.is_finite() || v <= 0.0 {
                return Err(SaveError::BadField(format!("uv_scale 必须为正有限数：{raw}")));
            }
            v
        } else {
            1.0
        };
        let behavior = if let Some(raw) = get("behavior") {
            let name = raw.trim().trim_matches('"').to_string();
            if !crate::engine::scene::is_valid_behavior(&name) {
                return Err(SaveError::BadField(format!("未知 behavior：{raw}")));
            }
            Some(name)
        } else {
            None
        };
        let behavior_rate = if let Some(raw) = get("behavior_rate") {
            let v: f32 = raw
                .trim()
                .parse()
                .map_err(|_| SaveError::BadField(format!("behavior_rate = {raw}")))?;
            if !v.is_finite() || v <= 0.0 {
                return Err(SaveError::BadField(format!(
                    "behavior_rate 必须为正有限数：{raw}"
                )));
            }
            v
        } else {
            1.0
        };
        let behavior_time = if let Some(raw) = get("behavior_time") {
            let v: f32 = raw
                .trim()
                .parse()
                .map_err(|_| SaveError::BadField(format!("behavior_time = {raw}")))?;
            if !v.is_finite() || v < 0.0 {
                return Err(SaveError::BadField(format!("behavior_time 非法：{raw}")));
            }
            v
        } else {
            0.0
        };
        recs.push(Rec {
            file_id: id,
            parent,
            t: Transform {
                translation: t,
                rotation: r,
                scale: s,
            },
            visible,
            mesh,
            tint,
            emissive,
            atlas_cell,
            uv_scale,
            anim,
            behavior,
            behavior_rate,
            behavior_time,
        });
    }

    // 建实体：`Scene::spawn` 会按空槽复用，所以这里按**文件里出现的顺序**建，
    // 再记录"文件 id → 场景句柄"的映射；上下级必须靠这张映射连，不能靠位置。
    let mut scene = Scene::new();
    scene.set_sun(sun);
    if env_fog.is_some() || env_exposure.is_some() || env_sky_tint.is_some() {
        let def = crate::engine::scene::EnvSettings::default();
        scene.set_env(Some(crate::engine::scene::EnvSettings {
            fog_density: env_fog.unwrap_or(def.fog_density),
            exposure: env_exposure.unwrap_or(def.exposure),
            sky_tint: env_sky_tint.unwrap_or(def.sky_tint),
        }));
    }
    scene.set_project_name(project_name);
    let mut map: Vec<(usize, crate::engine::scene::EntityId)> = Vec::new();
    for rec in &recs {
        let handle = scene.spawn(None, rec.t);
        // 可见性在**建实体时**就写进去，与存盘对称
        scene.set_visible(handle, rec.visible).ok();
        if let Some(m) = rec.mesh.clone() {
            scene.set_mesh(handle, Some(m)).ok();
        }
        scene.set_tint(handle, rec.tint).ok();
        scene.set_emissive(handle, rec.emissive).ok();
        scene
            .set_atlas_cell(handle, rec.atlas_cell, rec.uv_scale)
            .ok();
        scene.set_anim(handle, rec.anim.clone()).ok();
        scene
            .set_behavior(handle, rec.behavior.clone(), rec.behavior_rate)
            .ok();
        scene.restore_behavior_time(handle, rec.behavior_time);
        map.push((rec.file_id as usize, handle));
    }
    // 连上下级（二次遍历：上一级可能写在下一级后面）
    for rec in &recs {
        if rec.parent < 0 {
            continue;
        }
        let child = map
            .iter()
            .find(|(fid, _)| *fid == rec.file_id as usize)
            .map(|(_, h)| *h)
            .ok_or_else(|| SaveError::BadParent(format!("子 {} 找不到", rec.file_id)))?;
        let parent = map
            .iter()
            .find(|(fid, _)| *fid == rec.parent as usize)
            .map(|(_, h)| *h)
            .ok_or_else(|| {
                SaveError::BadParent(format!(
                    "id={} 的 parent={} 在文件里不存在",
                    rec.file_id, rec.parent
                ))
            })?;
        scene
            .set_parent(child, Some(parent))
            .map_err(|e| SaveError::BadParent(format!("{} 挂到 {} 失败：{e:?}", rec.file_id, rec.parent)))?;
    }
    Ok((scene, map))
}


fn replace_scene_from(scene: &mut Scene, fresh: &Scene) -> Result<usize, SaveError> {
    let (prev_grid, prev_angle) = (scene.snap_grid(), scene.snap_angle());
    let prev_base_dir = scene.project_base_dir().map(std::path::Path::to_path_buf);
    scene.clear();
    scene.set_sun(fresh.sun());
    scene.set_env(fresh.env());
    scene.set_snap_grid(prev_grid);
    scene.set_snap_angle(prev_angle);
    scene.set_project_name(fresh.project_name().map(str::to_string));
    scene.set_project_base_dir(
        fresh
            .project_base_dir()
            .map(std::path::Path::to_path_buf)
            .or(prev_base_dir),
    );
    // 按文件顺序重建：`from_toml` 已经解好了上一层子关系，这里把结构与变换一起搬过来。
    let mut map: Vec<(crate::engine::scene::EntityId, crate::engine::scene::EntityId)> = Vec::new();
    for (id, local) in fresh.iter_alive() {
        let new_id = scene.spawn(None, local);
        map.push((id, new_id));
    }
    for &(old, new) in map.iter() {
        if let Ok(Some(old_parent)) = fresh.parent(old) {
            if let Some((_, new_parent)) = map.iter().find(|(o, _)| *o == old_parent) {
                scene
                    .set_parent(new, Some(*new_parent))
                    .map_err(|e| SaveError::BadParent(format!("重建层级失败：{e:?}")))?;
            }
        }
        // 可见性也要搬：否则读回的实体全部可见（世界根与玩家会多画两个盒子）
        let vis = fresh.is_visible(old);
        scene.set_visible(new, vis).ok();
        // 🔴 网格引用**也要搬**。判据 `scene_toml_roundtrips_the_mesh_reference` 抓的就是这条：
        // 只搬变换/层级/可见性的话，"实例化 → 存盘 → 读回"会悄悄退回方块。
        // 这是同一个形态的第三次（可见性一次、网格一次）：**每加一个逐实体字段，
        // 就要同时改 `to_toml` / `from_toml` / `apply_to` 三处**。
        if let Some(m) = fresh.mesh_of(old) {
            scene.set_mesh(new, Some(m)).ok();
        }
        if let Ok(tint) = fresh.tint_of(old) {
            scene.set_tint(new, tint).ok();
        }
        if let Ok(em) = fresh.emissive_of(old) {
            scene.set_emissive(new, em).ok();
        }
        let ac = fresh.atlas_cell_of(old).ok().flatten();
        let uvs = fresh.uv_scale_of(old).unwrap_or(1.0);
        scene.set_atlas_cell(new, ac, uvs).ok();
        if let Ok(anim) = fresh.anim_of(old) {
            scene.set_anim(new, anim).ok();
        }
        if let Ok(beh) = fresh.behavior_of(old) {
            let rate = fresh.behavior_rate_of(old).unwrap_or(1.0);
            scene.set_behavior(new, beh, rate).ok();
            scene.restore_behavior_time(new, fresh.behavior_time_of(old).unwrap_or(0.0));
        }
    }
    Ok(scene.len())
}

/// 把文件内容**应用到现有场景**（先清空再重建）。返回读回的实体数。
///
/// 与 `from_toml` 的区别：那个返回一个**新** `Scene`，调用方拿到的是另一份世界；
/// 编辑器要的是"换掉当前世界的全部内容" —— 调用方（`Game`/`App`）持有的是同一个
/// `Scene` 引用，换对象就等于要求所有持有者一起换引用，那是不现实的。
pub fn apply_to(scene: &mut Scene, text: &str) -> Result<usize, SaveError> {
    let (fresh, _map) = from_toml(text)?;
    replace_scene_from(scene, &fresh)
}

/// 把当前场景序列化为带版本号的工程 TOML 文本（`project.save` 使用）。
pub fn project_to_toml(scene: &Scene) -> Result<String, SaveError> {
    let body = to_toml(scene)?;
    Ok(format!("version = {PROJECT_VERSION}\n{body}"))
}

/// 严格校验并解析工程 TOML 文本：坏格式 / 缺版本号 / 版本不符一律报 Err。
pub fn project_from_toml(
    text: &str,
) -> Result<(Scene, Vec<(usize, crate::engine::scene::EntityId)>), SaveError> {
    let mut seen_version: Option<u32> = None;
    let mut seen_sun = false;
    let mut seen_env_fog = false;
    let mut seen_env_exp = false;
    let mut seen_env_tint = false;
    let mut seen_name = false;
    let mut in_entity = false;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[entity]]" {
            in_entity = true;
            continue;
        }
        if !in_entity {
            let Some((k, v)) = line.split_once('=') else {
                return Err(SaveError::BadField(format!("工程头非法行：{line}")));
            };
            match k.trim() {
                "version" => {
                    if seen_version.is_some() {
                        return Err(SaveError::BadField("工程头重复 version".to_string()));
                    }
                    let ver: u32 = v
                        .trim()
                        .parse()
                        .map_err(|_| SaveError::BadField(format!("version 不是整数：{}", v.trim())))?;
                    seen_version = Some(ver);
                }
                "sun" => {
                    if seen_sun {
                        return Err(SaveError::BadField("工程头重复 sun".to_string()));
                    }
                    seen_sun = true;
                }
                "env_fog" => {
                    if seen_env_fog {
                        return Err(SaveError::BadField("工程头重复 env_fog".to_string()));
                    }
                    seen_env_fog = true;
                }
                "env_exposure" => {
                    if seen_env_exp {
                        return Err(SaveError::BadField("工程头重复 env_exposure".to_string()));
                    }
                    seen_env_exp = true;
                }
                "env_sky_tint" => {
                    if seen_env_tint {
                        return Err(SaveError::BadField("工程头重复 env_sky_tint".to_string()));
                    }
                    seen_env_tint = true;
                }
                "name" => {
                    if seen_name {
                        return Err(SaveError::BadField("工程头重复 name".to_string()));
                    }
                    seen_name = true;
                }
                other => {
                    return Err(SaveError::BadField(format!("工程头未知字段：{other}")));
                }
            }
        } else if !line.contains('=') {
            return Err(SaveError::BadField(format!("实体段非法行：{line}")));
        }
    }
    match seen_version {
        None => return Err(SaveError::BadField("缺工程版本号 version".to_string())),
        Some(v) if v != PROJECT_VERSION => return Err(SaveError::BadVersion(v)),
        Some(_) => {}
    }
    from_toml(text)
}

/// 从工程 TOML 文本替换当前场景（纯 TOML 版，供测试与失败注入 `injections.txt#177` 校验）：
/// **必须先校验并解析完再动 `scene`**（fail-closed）。
#[cfg(test)]
pub fn apply_project_to(scene: &mut Scene, text: &str) -> Result<usize, SaveError> {
    let (fresh, _map) = project_from_toml(text)?;
    replace_scene_from(scene, &fresh)
}

/// 从磁盘文件加载工程并替换当前场景（纯 TOML 版，测试用）。
#[cfg(test)]
pub fn load_project_file(scene: &mut Scene, path: &str) -> Result<usize, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("读工程文件失败（{path}）：{e}"))?;
    apply_project_to(scene, &text).map_err(|e| format!("加载工程失败（{path}）：{e}"))
}

/// 工程资产校验报告：记录成功实体数、被拒绝的坏资产实体数与逐条原因。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectLoadReport {
    pub loaded: usize,
    pub rejected_assets: usize,
    pub errors: Vec<String>,
}

/// 逐实体校验工程资产：TOML/版本坏掉 ⇒ 整体报错且不改原场景；
/// 某实体引用的 GLB 缺失或不可解析 ⇒ 记错+计数，只跳过坏实体，好实体照常加载。
pub fn apply_project_validated<F>(
    scene: &mut Scene,
    text: &str,
    mut validate_asset: F,
) -> Result<ProjectLoadReport, SaveError>
where
    F: FnMut(&str) -> Result<(), String>,
{
    let (mut fresh, _map) = project_from_toml(text)?;
    let ids: Vec<_> = fresh.iter_alive().map(|(id, _)| id).collect();
    let mut report = ProjectLoadReport::default();
    for id in ids {
        if !fresh.is_alive(id) {
            continue;
        }
        let Some(mesh) = fresh.mesh_of(id) else {
            continue;
        };
        if let Err(reason) = validate_asset(&mesh) {
            let msg = format!("工程资产拒绝 #{}: {mesh}（{reason}）", fresh.index_of(id));
            log::error!("{msg}");
            report.rejected_assets += 1;
            report.errors.push(msg);
            fresh.despawn(id).ok();
        }
    }
    report.loaded = replace_scene_from(scene, &fresh)?;
    if report.rejected_assets > 0 {
        log::error!(
            "工程加载汇总：拒绝 {} 个坏资产实体（已保留 {} 个有效实体）",
            report.rejected_assets,
            report.loaded
        );
    }
    Ok(report)
}

/// 单个导入 GLB 资产的顶点与索引上限（防止畸形文件撑爆合并缓冲）。
pub const MAX_IMPORT_VERTS: usize = 524_288;
pub const MAX_IMPORT_INDICES: usize = 1_572_864;

/// GLB 导入前校验与几何探针输出（顶点数 / 索引数 / 面数 / 包围盒 / 相对路径）。
#[derive(Debug, Clone, PartialEq)]
pub struct GlbInspectReport {
    pub rel_path: String,
    pub vertices: usize,
    pub indices: usize,
    pub faces: usize,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

/// 将资产路径相对化为仓库内 `/` 分隔相对路径；越出仓库根目录或跨盘符绝对路径一律报错。
pub fn normalize_repo_asset_path_with_root(
    raw: &str,
    repo_root: &std::path::Path,
) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("资产路径不能为空".to_string());
    }
    let slash_norm = trimmed.replace('\\', "/");
    let p = std::path::Path::new(&slash_norm);
    let has_win_drive = slash_norm.as_bytes().get(1) == Some(&b':');
    let mut rel_parts: Vec<String> = Vec::new();
    if p.is_absolute() || has_win_drive {
        let root_canon = std::fs::canonicalize(repo_root).unwrap_or_else(|_| repo_root.to_path_buf());
        let file_canon = std::fs::canonicalize(std::path::Path::new(trimmed))
            .map_err(|e| format!("读取资产路径失败 '{trimmed}': {e}"))?;
        let stripped = file_canon
            .strip_prefix(&root_canon)
            .map_err(|_| format!("资产路径必须在仓库内：{trimmed}"))?;
        for comp in stripped.components() {
            if let std::path::Component::Normal(s) = comp {
                rel_parts.push(s.to_string_lossy().into_owned());
            }
        }
    } else {
        for seg in slash_norm.split('/') {
            match seg {
                "" | "." => {}
                ".." => {
                    if rel_parts.pop().is_none() {
                        return Err(format!("资产路径不能越出仓库根目录：{trimmed}"));
                    }
                }
                other => rel_parts.push(other.to_string()),
            }
        }
    }
    if rel_parts.is_empty() {
        return Err(format!("资产路径无效：{trimmed}"));
    }
    Ok(rel_parts.join("/"))
}

/// 按当前工作目录（回退清单目录）将资产路径相对化为仓库内相对路径。
pub fn normalize_repo_asset_path(raw: &str) -> Result<String, String> {
    let root = std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    normalize_repo_asset_path_with_root(raw, &root)
}

/// 校验已解析的网格体（顶点数上限、非零三角面数、包围盒）。
pub fn validate_imported_mesh(
    rel_path: &str,
    mesh: &crate::engine::assets::ImportedMesh,
) -> Result<GlbInspectReport, String> {
    if mesh.verts.is_empty() {
        return Err(format!("{rel_path}: 网格没有顶点"));
    }
    if mesh.verts.len() > MAX_IMPORT_VERTS {
        return Err(format!(
            "{rel_path}: 顶点数 {} 超过上限 {MAX_IMPORT_VERTS}",
            mesh.verts.len()
        ));
    }
    let faces = mesh.indices.len() / 3;
    if faces == 0 {
        return Err(format!("{rel_path}: 网格三角面数为 0"));
    }
    if mesh.indices.len() > MAX_IMPORT_INDICES {
        return Err(format!(
            "{rel_path}: 索引数 {} 超过上限 {MAX_IMPORT_INDICES}",
            mesh.indices.len()
        ));
    }
    let (bounds_min, bounds_max) = crate::engine::assets::mesh_bounds(mesh)
        .ok_or_else(|| format!("{rel_path}: 网格包围盒非法"))?;
    Ok(GlbInspectReport {
        rel_path: rel_path.to_string(),
        vertices: mesh.verts.len(),
        indices: mesh.indices.len(),
        faces,
        bounds_min,
        bounds_max,
    })
}

/// 校验任意已存在的仓库内 GLB：存在性、GLB 头、顶点数上限、非零三角面数与包围盒。
pub fn validate_and_inspect_glb_bytes(
    rel_path: String,
    bytes: &[u8],
) -> Result<GlbInspectReport, String> {
    let mesh = crate::engine::assets::parse_glb(bytes)?;
    validate_imported_mesh(&rel_path, &mesh)
}

/// 校验磁盘/工程内或全局仓库中的 GLB 资产并返回几何统计与相对路径。
pub fn validate_and_inspect_glb_with_base(
    base_dir: Option<&std::path::Path>,
    raw: &str,
) -> Result<GlbInspectReport, String> {
    let (rel_path, bytes) = resolve_project_asset_bytes(base_dir, raw)?;
    validate_and_inspect_glb_bytes(rel_path, &bytes)
}

/// 校验仓库内 GLB 资产并返回几何统计与相对路径。
#[cfg(test)]
pub fn validate_and_inspect_glb_asset(raw: &str) -> Result<GlbInspectReport, String> {
    validate_and_inspect_glb_with_base(None, raw)
}

/// 优先从工程目录读取相对资产字节，找不到再回退全局资产来源。
pub fn resolve_project_asset_bytes(
    base_dir: Option<&std::path::Path>,
    raw: &str,
) -> Result<(String, Vec<u8>), String> {
    let rel_path = if let Some(dir) = base_dir.filter(|d| !d.as_os_str().is_empty()) {
        normalize_repo_asset_path_with_root(raw, dir)
            .or_else(|_| normalize_repo_asset_path(raw))?
    } else {
        normalize_repo_asset_path(raw)?
    };
    let bytes = crate::engine::asset_source::read_with_project_base(base_dir, &rel_path)?;
    Ok((rel_path, bytes))
}

/// 校验磁盘/资源包内的真实 GLB 资产是否存在且可解析出顶点与面片（自包含包内严禁静默回退全局资产）。
pub fn validate_glb_asset_with_base(
    base_dir: Option<&std::path::Path>,
    path: &str,
) -> Result<(), String> {
    let rel_path = if let Some(dir) = base_dir.filter(|d| !d.as_os_str().is_empty()) {
        normalize_repo_asset_path_with_root(path, dir)
            .or_else(|_| normalize_repo_asset_path(path))?
    } else {
        normalize_repo_asset_path(path)?
    };
    let bytes = if true { // delivery_asset_fail_closed
        crate::engine::asset_source::read_with_strict_project_base(base_dir, &rel_path)?
    } else {
        crate::engine::asset_source::read_with_project_base(base_dir, &rel_path)?
    };
    validate_and_inspect_glb_bytes(rel_path, &bytes).map(|_| ())
}

/// 校验磁盘/资源包内的真实 GLB 资产是否存在且可解析出顶点与面片。
#[cfg(test)]
pub fn validate_glb_asset(path: &str) -> Result<(), String> {
    validate_and_inspect_glb_asset(path).map(|_| ())
}

/// 从工程文件加载并逐实体校验 GLB 资产（自包含工程优先从工程目录解析资产）。
pub fn load_project_validated(
    scene: &mut Scene,
    path: &str,
) -> Result<ProjectLoadReport, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("读工程文件失败（{path}）：{e}"))?;
    let base_dir = std::path::Path::new(path)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf);
    let rep = apply_project_validated(scene, &text, |mesh| {
        validate_glb_asset_with_base(base_dir.as_deref(), mesh)
    })
    .map_err(|e| format!("加载工程失败（{path}）：{e}"))?;
    scene.set_project_base_dir(base_dir);
    Ok(rep)
}

/// 零依赖 FIPS 180-4 SHA-256 摘要（64 位小写十六进制）。
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(delta);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(out, "{word:08x}");
    }
    out
}

/// 单个导出资产清单项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedAssetEntry {
    pub rel_path: String,
    pub kind: String,
    pub source: String,
    pub bytes: usize,
    pub sha256: String,
}

/// 工程导出配置（是否一并打入最小游戏运行资产包）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportOptions {
    pub with_game: bool,
    pub active_map: Option<String>,
}

/// 工程导出报告。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectExportReport {
    pub dest_dir: String,
    pub project_sha256: String,
    pub manifest_sha256: String,
    pub with_game: bool,
    pub assets: Vec<ExportedAssetEntry>,
    pub total_bytes: usize,
    pub command_count: usize,
}

struct ExportStageGuard {
    path: std::path::PathBuf,
    armed: bool,
}

impl Drop for ExportStageGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

fn dir_has_entries(dir: &std::path::Path) -> Result<bool, String> {
    let mut rd =
        std::fs::read_dir(dir).map_err(|e| format!("读取导出目录失败 '{}'：{e}", dir.display()))?;
    match rd.next() {
        None => Ok(false),
        Some(Ok(_)) => Ok(true),
        Some(Err(e)) => Err(format!("枚举导出目录失败 '{}'：{e}", dir.display())),
    }
}

/// 仅收集场景当前实际引用的 GLB 资产相对路径，自动去重并拒绝同名资产冲突。
pub fn collect_exported_asset_paths(scene: &Scene) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen_lower: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut seen_base: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for (id, _) in scene.iter_alive() {
        if scene.is_readonly(id) {
            continue;
        }
        let Some(raw) = scene.mesh_of(id) else {
            continue;
        };
        let rel = if let Some(base) = scene.project_base_dir() {
            normalize_repo_asset_path_with_root(&raw, base)
                .or_else(|_| normalize_repo_asset_path(&raw))?
        } else {
            normalize_repo_asset_path(&raw)?
        };
        let lower_rel = rel.to_ascii_lowercase();
        if let Some(prev) = seen_lower.get(&lower_rel) {
            if prev != &rel {
                return Err(format!("导出资产路径大小写冲突：'{prev}' 与 '{rel}'"));
            }
            continue;
        }
        let base_name = std::path::Path::new(&rel)
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("导出资产缺少文件名：'{rel}'"))?
            .to_ascii_lowercase();
        if let Some(prev) = seen_base.get(&base_name) {
            return Err(format!("导出资产同名冲突：'{prev}' 与 '{rel}'"));
        }
        seen_lower.insert(lower_rel, rel.clone());
        seen_base.insert(base_name, rel.clone());
        out.push(rel);
    }
    out.sort();
    Ok(out)
}

fn unique_sibling_path(parent: &std::path::Path, tag: &str) -> std::path::PathBuf {
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for seq in 0u32..10_000 {
        let cand = parent.join(format!(".{tag}_{pid}_{nanos}_{seq}"));
        if !cand.exists() {
            return cand;
        }
    }
    parent.join(format!(".{tag}_{pid}_{nanos}_fallback"))
}

/// **原子写文件**（第 28 批）：先写同目录临时文件，成功后 rename 覆盖目标；任何一步失败都清理临时文件，
/// 目标文件保持原样。
///
/// 旧实现（`scene.save` / `project.save` / `asset.list --csv`）直接 `std::fs::write(path, …)` ——
/// 磁盘满、进程中途被杀或写入错误都会把**已存在的工程/场景文件**覆成半截内容，旧版本就没了
/// （存盘是编辑器里最不能丢状态的一步；`config.rs`、`prefab.save` 早已是 tmp+rename，这三处漏了）。
pub fn write_file_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let tmp = unique_sibling_path(parent, "atomic_tmp");
    std::fs::write(&tmp, bytes).map_err(|e| format!("写入临时文件失败：{e}"))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        if true { // atomic_tmp_cleanup
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(format!("提交文件失败 '{}'：{e}", path.display()));
    }
    Ok(())
}

/// 解析并校验的预制体实体记录（含严格必填与行号错误报告）。
#[derive(Debug, Clone)]
pub struct PrefabRec {
    pub file_id: i64,
    pub parent: i64,
    pub t: Transform,
    pub visible: bool,
    pub mesh: Option<String>,
    pub tint: [f32; 3],
    pub emissive: f32,
    pub atlas_cell: Option<(u8, u8)>,
    pub uv_scale: f32,
    pub anim: Option<crate::engine::scene::AnimState>,
    pub behavior: Option<String>,
    pub behavior_rate: f32,
    pub behavior_time: f32,
}

/// 校验预制体名：仅允许安全单文件名（字母/数字/`_`/`-`，禁止路径穿越）。
pub fn validate_prefab_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!("预制体名称非法（仅允许 ASCII 字母/数字/_/-）：{raw}"));
    }
    Ok(trimmed.to_string())
}

/// 解析 `<工程目录>/prefabs/<name>.toml`（无 `project_base_dir` 时回退当前工作目录 `.`）。
pub fn prefab_file_path(scene: &Scene, name: &str) -> Result<std::path::PathBuf, String> {
    let clean = validate_prefab_name(name)?;
    let base = scene
        .project_base_dir()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    Ok(base.join("prefabs").join(format!("{clean}.toml")))
}

/// 序列化以 `root` 为根的可编辑子树为预制体 TOML 文本，返回 `(文本, 实体数)`。
pub fn prefab_to_toml(
    scene: &Scene,
    root: crate::engine::scene::EntityId,
) -> Result<(String, usize), String> {
    if !scene.is_alive(root) {
        return Err("预制体根实体不存在".to_string());
    }
    if scene.is_readonly(root) {
        return Err("只读镜像实体不能保存为预制体".to_string());
    }
    let ids = scene
        .collect_subtree_preorder(root)
        .map_err(|e| format!("收集预制体子树失败：{e:?}"))?;
    let mut id_map: Vec<(crate::engine::scene::EntityId, usize)> = Vec::with_capacity(ids.len());
    for (idx, &id) in ids.iter().enumerate() {
        id_map.push((id, idx));
    }
    let mut out = format!("version = {PROJECT_VERSION}\n# steel-front prefab\n");
    for (idx, &id) in ids.iter().enumerate() {
        let local = scene
            .local(id)
            .map_err(|e| format!("读取实体变换失败：{e:?}"))?;
        let parent_i64: i64 = if idx == 0 {
            -1
        } else {
            let p = scene
                .parent(id)
                .ok()
                .flatten()
                .ok_or_else(|| "预制体非根节点缺少上层".to_string())?;
            let mapped = id_map
                .iter()
                .find(|(oid, _)| *oid == p)
                .map(|(_, lidx)| *lidx as i64)
                .ok_or_else(|| "预制体内部上层句柄缺失".to_string())?;
            mapped
        };
        out.push_str("\n[[entity]]\n");
        out.push_str(&format!("id = {idx}\n"));
        out.push_str(&format!("parent = {parent_i64}\n"));
        out.push_str(&format!(
            "t = [{}, {}, {}]\n",
            local.translation.x, local.translation.y, local.translation.z
        ));
        out.push_str(&format!(
            "r = [{}, {}, {}, {}]\n",
            local.rotation.x, local.rotation.y, local.rotation.z, local.rotation.w
        ));
        out.push_str(&format!(
            "s = [{}, {}, {}]\n",
            local.scale.x, local.scale.y, local.scale.z
        ));
        if !scene.is_visible(id) {
            out.push_str("visible = false\n");
        }
        if let Some(mesh) = scene.mesh_of(id) {
            out.push_str(&format!("mesh = \"{mesh}\"\n"));
        }
        let default_tint = if scene.mesh_of(id).is_some() {
            crate::engine::scene::DEFAULT_PROP_TINT
        } else {
            crate::engine::scene::DEFAULT_TINT
        };
        let tint = scene.tint_of(id).unwrap_or(default_tint);
        if tint != default_tint {
            out.push_str(&format!("tint = [{}, {}, {}]\n", tint[0], tint[1], tint[2]));
        }
        let emissive = scene.emissive_of(id).unwrap_or(0.0);
        if emissive != 0.0 {
            out.push_str(&format!("emissive = {emissive}\n"));
        }
        let atlas_cell = scene.atlas_cell_of(id).ok().flatten();
        let uv_scale = scene.uv_scale_of(id).unwrap_or(1.0);
        if let Some((col, row)) = atlas_cell {
            out.push_str(&format!("atlas_cell = [{col}, {row}]\n"));
        }
        if atlas_cell.is_some() || uv_scale.to_bits() != 1.0f32.to_bits() {
            out.push_str(&format!("uv_scale = {uv_scale}\n"));
        }
        if let Ok(Some(anim)) = scene.anim_of(id) {
            out.push_str(&format!("anim_clip = \"{}\"\n", anim.clip));
            out.push_str(&format!("anim_time = {}\n", anim.time));
            out.push_str(&format!("anim_speed = {}\n", anim.speed));
        }
        if let Ok(Some(beh)) = scene.behavior_of(id) {
            let rate = scene.behavior_rate_of(id).unwrap_or(1.0);
            let btime = scene.behavior_time_of(id).unwrap_or(0.0);
            out.push_str(&format!("behavior = \"{beh}\"\n"));
            out.push_str(&format!("behavior_rate = {rate}\n"));
            if btime != 0.0 {
                out.push_str(&format!("behavior_time = {btime}\n"));
            }
        }
    }
    Ok((out, ids.len()))
}

/// 严格校验并解析预制体 TOML：坏格式 / 截断 / 缺字段一律 fail-closed 并打印带行号错误日志。
pub fn parse_prefab_toml(text: &str) -> Result<Vec<PrefabRec>, String> {
    fn fail(line_no: usize, msg: impl std::fmt::Display) -> String {
        let out = format!("第 {line_no} 行：{msg}");
        log::error!("prefab 解析失败：{out}");
        out
    }
    fn parse_f32_arr<const N: usize>(line_no: usize, raw: &str, key: &str) -> Result<[f32; N], String> {
        let t = raw.trim();
        let inner = t
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or_else(|| fail(line_no, format!("{key} 缺少闭合方括号：{raw}")))?;
        let vals: Vec<f32> = inner
            .split(',')
            .map(|x| x.trim().parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| fail(line_no, format!("{key} 含非数值：{raw}")))?;
        if vals.len() != N || vals.iter().any(|v| !v.is_finite()) {
            return Err(fail(line_no, format!("{key} 长度或数值非法：{raw}")));
        }
        let mut out = [0.0f32; N];
        out.copy_from_slice(&vals);
        Ok(out)
    }
    fn parse_quoted(line_no: usize, raw: &str, key: &str) -> Result<String, String> {
        let t = raw.trim();
        let inner = t
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or_else(|| fail(line_no, format!("{key} 字符串未闭合：{raw}")))?;
        Ok(inner.to_string())
    }

    let mut seen_version = false;
    let mut blocks: Vec<(usize, Vec<(usize, String, String)>)> = Vec::new();
    let mut current: Option<(usize, Vec<(usize, String, String)>)> = None;
    let mut total_lines = 1usize;

    for (idx, raw) in text.lines().enumerate() {
        let line_no = idx + 1;
        total_lines = line_no;
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[entity]]" {
            if !seen_version {
                return Err(fail(line_no, "预制体头缺少 version = 1"));
            }
            if let Some(prev) = current.take() {
                blocks.push(prev);
            }
            current = Some((line_no, Vec::new()));
            continue;
        }
        if line.starts_with('[') {
            return Err(fail(line_no, format!("预制体遇到非法表头：{line}")));
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(fail(line_no, format!("非法行（缺少 '='）：{line}")));
        };
        let key = k.trim();
        let val = v.trim();
        if val.is_empty() {
            return Err(fail(line_no, format!("字段 '{key}' 缺少值（可能被截断）")));
        }
        if let Some((_, ref mut list)) = current {
            list.push((line_no, key.to_string(), val.to_string()));
        } else {
            match key {
                "version" => {
                    let ver: u32 = val
                        .parse()
                        .map_err(|_| fail(line_no, format!("version 不是整数：{val}")))?;
                    if ver != PROJECT_VERSION {
                        return Err(fail(
                            line_no,
                            format!("不支持的预制体版本 v{ver}（期望 v{PROJECT_VERSION}）"),
                        ));
                    }
                    if seen_version {
                        return Err(fail(line_no, "重复声明 version"));
                    }
                    seen_version = true;
                }
                _ => return Err(fail(line_no, format!("预制体头出现未知字段 '{key}'"))),
            }
        }
    }
    if !seen_version {
        return Err(fail(1, "预制体缺少 version = 1"));
    }
    if let Some(last) = current.take() {
        blocks.push(last);
    }
    if blocks.is_empty() {
        return Err(fail(total_lines, "预制体没有任何 [[entity]]"));
    }

    let mut recs: Vec<PrefabRec> = Vec::with_capacity(blocks.len());
    let mut seen_ids = Vec::with_capacity(blocks.len());
    for (start_line, fields) in blocks {
        let mut id: Option<(usize, i64)> = None;
        let mut parent: Option<(usize, i64)> = None;
        let mut trans: Option<Vec3> = None;
        let mut rot: Option<Quat> = None;
        let mut scale: Option<Vec3> = None;
        let mut visible = true;
        let mut mesh: Option<String> = None;
        let mut tint_explicit: Option<[f32; 3]> = None;
        let mut emissive = 0.0f32;
        let mut atlas_cell: Option<(u8, u8)> = None;
        let mut uv_scale = 1.0f32;
        let mut anim_clip: Option<String> = None;
        let mut anim_time: Option<(usize, f32)> = None;
        let mut anim_speed: Option<(usize, f32)> = None;
        let mut behavior: Option<String> = None;
        let mut behavior_rate: Option<(usize, f32)> = None;
        let mut behavior_time: Option<(usize, f32)> = None;
        let last_line = fields.last().map(|(ln, _, _)| *ln).unwrap_or(start_line);

        for (ln, key, val) in fields {
            match key.as_str() {
                "id" => {
                    let parsed: i64 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("id 不是整数：{val}")))?;
                    if parsed < 0 {
                        return Err(fail(ln, format!("id 不能为负：{val}")));
                    }
                    id = Some((ln, parsed));
                }
                "parent" => {
                    let parsed: i64 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("parent 不是整数：{val}")))?;
                    parent = Some((ln, parsed));
                }
                "t" => trans = Some(Vec3::from_array(parse_f32_arr::<3>(ln, &val, "t")?)),
                "r" => {
                    let a = parse_f32_arr::<4>(ln, &val, "r")?;
                    let q = Quat::from_xyzw(a[0], a[1], a[2], a[3]);
                    if q.length_squared() < 1e-12 {
                        return Err(fail(ln, format!("旋转四元数为零：{val}")));
                    }
                    rot = Some(if (q.length_squared() - 1.0).abs() <= 1e-5 {
                        q
                    } else {
                        q.normalize()
                    });
                }
                "s" => scale = Some(Vec3::from_array(parse_f32_arr::<3>(ln, &val, "s")?)),
                "visible" => {
                    visible = match val.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => return Err(fail(ln, format!("visible 非布尔值：{val}"))),
                    };
                }
                "mesh" => mesh = Some(parse_quoted(ln, &val, "mesh")?),
                "tint" => {
                    let a = parse_f32_arr::<3>(ln, &val, "tint")?;
                    if a.iter().any(|c| *c < 0.0 || *c > 1.0) {
                        return Err(fail(ln, format!("tint 超出 [0,1]：{val}")));
                    }
                    tint_explicit = Some(a);
                }
                "emissive" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("emissive 非法：{val}")))?;
                    if !v.is_finite() || v < 0.0 {
                        return Err(fail(ln, format!("emissive 必须非负有限：{val}")));
                    }
                    emissive = v;
                }
                "atlas_cell" => {
                    let inner = val
                        .trim()
                        .strip_prefix('[')
                        .and_then(|s| s.strip_suffix(']'))
                        .ok_or_else(|| fail(ln, format!("atlas_cell 缺少闭合方括号：{val}")))?;
                    let parts: Vec<u8> = inner
                        .split(',')
                        .map(|x| x.trim().parse::<u8>())
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|_| fail(ln, format!("atlas_cell 含非整数：{val}")))?;
                    if parts.len() != 2 || parts[0] >= 4 || parts[1] >= 4 {
                        return Err(fail(ln, format!("atlas_cell 越界：{val}")));
                    }
                    atlas_cell = Some((parts[0], parts[1]));
                }
                "uv_scale" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("uv_scale 非法：{val}")))?;
                    if !v.is_finite() || v <= 0.0 {
                        return Err(fail(ln, format!("uv_scale 必须正有限：{val}")));
                    }
                    uv_scale = v;
                }
                "anim_clip" => anim_clip = Some(parse_quoted(ln, &val, "anim_clip")?),
                "anim_time" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("anim_time 非法：{val}")))?;
                    if !v.is_finite() {
                        return Err(fail(ln, format!("anim_time 必须有限：{val}")));
                    }
                    anim_time = Some((ln, v));
                }
                "anim_speed" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("anim_speed 非法：{val}")))?;
                    if !v.is_finite() {
                        return Err(fail(ln, format!("anim_speed 必须有限：{val}")));
                    }
                    anim_speed = Some((ln, v));
                }
                "behavior" => {
                    let name = parse_quoted(ln, &val, "behavior")?;
                    if !crate::engine::scene::is_valid_behavior(&name) {
                        return Err(fail(ln, format!("未知 behavior：{name}")));
                    }
                    behavior = Some(name);
                }
                "behavior_rate" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("behavior_rate 非法：{val}")))?;
                    if !v.is_finite() || v <= 0.0 {
                        return Err(fail(ln, format!("behavior_rate 必须正有限：{val}")));
                    }
                    behavior_rate = Some((ln, v));
                }
                "behavior_time" => {
                    let v: f32 = val
                        .parse()
                        .map_err(|_| fail(ln, format!("behavior_time 非法：{val}")))?;
                    if !v.is_finite() || v < 0.0 {
                        return Err(fail(ln, format!("behavior_time 非法：{val}")));
                    }
                    behavior_time = Some((ln, v));
                }
                other => return Err(fail(ln, format!("实体出现未知字段 '{other}'"))),
            }
        }

        let (id_ln, file_id) = id.ok_or_else(|| fail(last_line, "实体缺少必填字段 id"))?;
        let (_, parent_id) = parent.ok_or_else(|| fail(last_line, "实体缺少必填字段 parent"))?;
        let translation = trans.ok_or_else(|| fail(last_line, "实体缺少必填字段 t"))?;
        let rotation = rot.ok_or_else(|| fail(last_line, "实体缺少必填字段 r"))?;
        let scale_v = scale.ok_or_else(|| fail(last_line, "实体缺少必填字段 s"))?;
        if seen_ids.contains(&file_id) {
            return Err(fail(id_ln, format!("重复实体 id={file_id}")));
        }
        seen_ids.push(file_id);
        let anim = match anim_clip {
            Some(clip) => Some(crate::engine::scene::AnimState {
                clip,
                time: anim_time.map(|(_, v)| v).unwrap_or(0.0),
                speed: anim_speed.map(|(_, v)| v).unwrap_or(1.0),
            }),
            None => {
                if let Some((ln, _)) = anim_time.or(anim_speed) {
                    return Err(fail(ln, "存在 anim_time/anim_speed 但缺少 anim_clip"));
                }
                None
            }
        };
        if behavior.is_none() {
            if let Some((ln, _)) = behavior_rate.or(behavior_time) {
                return Err(fail(ln, "存在 behavior_rate/behavior_time 但缺少 behavior"));
            }
        }
        let tint = tint_explicit.unwrap_or_else(|| {
            if mesh.is_some() {
                crate::engine::scene::DEFAULT_PROP_TINT
            } else {
                crate::engine::scene::DEFAULT_TINT
            }
        });
        recs.push(PrefabRec {
            file_id,
            parent: parent_id,
            t: Transform {
                translation,
                rotation,
                scale: scale_v,
            },
            visible,
            mesh,
            tint,
            emissive,
            atlas_cell,
            uv_scale,
            anim,
            behavior,
            behavior_rate: behavior_rate.map(|(_, v)| v).unwrap_or(1.0),
            behavior_time: behavior_time.map(|(_, v)| v).unwrap_or(0.0),
        });
    }

    // 检查所有非根 parent 引用必须真实存在于同一预制体内部，且不得成环
    for r in &recs {
        if r.parent >= 0 && !seen_ids.contains(&r.parent) {
            return Err(fail(
                total_lines,
                format!("实体 id={} 引用了不存在的 parent={}", r.file_id, r.parent),
            ));
        }
    }
    Ok(recs)
}

/// 将以 `root` 为根的可编辑子树原子写入 `<工程目录>/prefabs/<name>.toml`。
pub fn save_prefab_file(
    scene: &Scene,
    name: &str,
    root: crate::engine::scene::EntityId,
) -> Result<(std::path::PathBuf, usize), String> {
    let dest = prefab_file_path(scene, name)?;
    let (toml, count) = prefab_to_toml(scene, root)?;
    let parent = dest
        .parent()
        .ok_or_else(|| "预制体目标目录无效".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("创建 prefabs 目录失败 '{}'：{e}", parent.display()))?;
    let tmp = unique_sibling_path(parent, "prefab_tmp");
    std::fs::write(&tmp, toml.as_bytes())
        .map_err(|e| format!("写入预制体临时文件失败：{e}"))?;
    if let Err(e) = std::fs::rename(&tmp, &dest) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("提交预制体文件失败 '{}'：{e}", dest.display()));
    }
    Ok((dest, count))
}

/// 从 `<工程目录>/prefabs/<name>.toml` 读取、严格校验并整体实例化到场景（含偏移 `offset`）。
/// 解析或连线失败时 fail-closed，不留下半成品实体。
pub fn instantiate_prefab_file(
    scene: &mut Scene,
    name: &str,
    offset: Vec3,
) -> Result<(crate::engine::scene::EntityId, Vec<crate::engine::scene::EntityId>), String> {
    if !offset.is_finite() {
        return Err("预制体偏移坐标必须为有限数".to_string());
    }
    let path = prefab_file_path(scene, name)?;
    let text = std::fs::read_to_string(&path).map_err(|e| {
        let msg = format!("读取预制体失败 '{}'：{e}", path.display());
        log::error!("{msg}");
        msg
    })?;
    let recs = parse_prefab_toml(&text)?;

    let mut id_map: Vec<(i64, crate::engine::scene::EntityId)> = Vec::with_capacity(recs.len());
    let mut created: Vec<crate::engine::scene::EntityId> = Vec::with_capacity(recs.len());
    for rec in &recs {
        let mut local = rec.t;
        if rec.parent < 0 {
            local.translation += offset;
        }
        let nid = scene.spawn(None, local);
        let _ = scene.set_visible(nid, rec.visible);
        if let Some(ref m) = rec.mesh {
            let _ = scene.set_mesh(nid, Some(m.clone()));
        }
        let _ = scene.set_tint(nid, rec.tint);
        let _ = scene.set_emissive(nid, rec.emissive);
        let _ = scene.set_atlas_cell(nid, rec.atlas_cell, rec.uv_scale);
        let _ = scene.set_anim(nid, rec.anim.clone());
        let _ = scene.set_behavior(nid, rec.behavior.clone(), rec.behavior_rate);
        scene.restore_behavior_time(nid, rec.behavior_time);
        id_map.push((rec.file_id, nid));
        created.push(nid);
    }

    let mut root_id = None;
    for (rec, &(_, nid)) in recs.iter().zip(id_map.iter()) {
        if rec.parent < 0 {
            if root_id.is_none() {
                root_id = Some(nid);
            }
            continue;
        }
        let mapped_parent = id_map
            .iter()
            .find(|(fid, _)| *fid == rec.parent)
            .map(|(_, h)| *h);
        if let Some(np) = mapped_parent.filter(|_| true) { // prefab_parent_remap
            if let Err(e) = scene.set_parent(nid, Some(np)) {
                for &cid in &created {
                    let _ = scene.despawn(cid);
                }
                return Err(format!("预制体建立层级失败：{e:?}"));
            }
        }
    }
    let root = root_id.unwrap_or(created[0]);
    Ok((root, created))
}

/// 解析 `--with-game` 需要随包附带的单张关卡地图相对路径（默认 `assets/maps/street_fight.toml`）。
pub fn resolve_game_map_asset_path(raw: Option<&str>) -> Result<String, String> {
    let trimmed = raw.map(str::trim).unwrap_or("");
    if trimmed.is_empty() {
        return Ok("assets/maps/street_fight.toml".to_string());
    }
    let norm = trimmed.replace('\\', "/");
    if norm.contains("..") {
        return Err(format!("地图路径不能包含 '..'：{trimmed}"));
    }
    let rel = if norm.starts_with("assets/maps/") {
        if !norm.ends_with(".toml") {
            return Err(format!("关卡地图必须是 .toml：{trimmed}"));
        }
        norm
    } else if !norm.contains('/') {
        let stem = norm.strip_suffix(".toml").unwrap_or(&norm);
        if stem.is_empty() {
            return Err(format!("地图名不能为空：{trimmed}"));
        }
        format!("assets/maps/{stem}.toml")
    } else {
        return Err(format!("地图路径必须位于 assets/maps/：{trimmed}"));
    };
    Ok(rel)
}

/// 导出自包含工程目录：`project.toml` + 去重后的被引用 GLB + `manifest.toml`（含 SHA-256 校验值）。
/// 目标目录非空且未指定 `--force` 时拒绝覆盖并保持原目录不动；全程先写入同级暂存目录再原子切换。
#[cfg(test)]
pub fn export_project(
    scene: &Scene,
    dest_dir: &str,
    force: bool,
    command_count: usize,
) -> Result<ProjectExportReport, String> {
    export_project_with_options(
        scene,
        dest_dir,
        force,
        command_count,
        &ExportOptions::default(),
    )
}

/// 带可选参数的工程导出（支持 `--with-game` 打入运行期最小游戏资产集与启动说明脚本）。
pub fn export_project_with_options(
    scene: &Scene,
    dest_dir: &str,
    force: bool,
    command_count: usize,
    options: &ExportOptions,
) -> Result<ProjectExportReport, String> {
    let trimmed = dest_dir.trim();
    if trimmed.is_empty() {
        return Err("导出目录不能为空".to_string());
    }
    let dest = std::path::Path::new(trimmed);
    if dest.file_name().is_none() {
        return Err(format!("导出目录路径无效：{trimmed}"));
    }
    if dest.exists() {
        if !dest.is_dir() {
            return Err(format!("导出目标已存在且不是目录：{trimmed}"));
        }
        if !force && dir_has_entries(dest)? {
            return Err(format!("导出目录非空（{trimmed}），需加 --force 才能覆盖"));
        }
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| format!("创建导出上级目录失败：{e}"))?;
    let stage_dir = unique_sibling_path(parent, "rv3d_export_stage");
    std::fs::create_dir(&stage_dir)
        .map_err(|e| format!("创建导出暂存目录失败 '{}'：{e}", stage_dir.display()))?;
    let mut guard = ExportStageGuard {
        path: stage_dir.clone(),
        armed: true,
    };

    let proj_toml =
        project_to_toml(scene).map_err(|e| format!("序列化工程失败：{e}"))?;
    let proj_sha256 = sha256_hex(proj_toml.as_bytes());
    let assets = collect_exported_asset_paths(scene)?;

    let mut prefab_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut prefab_meshes: Vec<String> = Vec::new();
    if let Some(base) = scene.project_base_dir() {
        let pdir = base.join("prefabs");
        if pdir.is_dir() {
            let mut names: Vec<String> = std::fs::read_dir(&pdir)
                .map_err(|e| format!("读取 prefabs 目录失败 '{}'：{e}", pdir.display()))?
                .flatten()
                .filter_map(|ent| {
                    let p = ent.path();
                    if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("toml") {
                        p.file_name().and_then(|n| n.to_str()).map(|s| s.to_string())
                    } else {
                        None
                    }
                })
                .collect();
            names.sort();
            for fname in names {
                let fpath = pdir.join(&fname);
                let text = std::fs::read_to_string(&fpath)
                    .map_err(|e| format!("读取预制体失败 '{}'：{e}", fpath.display()))?;
                let precs = parse_prefab_toml(&text)?;
                for pr in &precs {
                    if let Some(ref raw_mesh) = pr.mesh {
                        let rel = normalize_repo_asset_path_with_root(raw_mesh, base)
                            .or_else(|_| normalize_repo_asset_path(raw_mesh))?;
                        if !assets.contains(&rel) && !prefab_meshes.contains(&rel) {
                            prefab_meshes.push(rel);
                        }
                    }
                }
                prefab_files.push((format!("prefabs/{fname}"), text.into_bytes()));
            }
        }
    }

    let mut entries = Vec::with_capacity(assets.len() + prefab_meshes.len() + prefab_files.len());
    let mut total_bytes = proj_toml.len();
    for raw_rel in assets.iter().chain(prefab_meshes.iter()) {
        let (rel_path, bytes) = resolve_project_asset_bytes(scene.project_base_dir(), raw_rel)?;
        validate_and_inspect_glb_bytes(rel_path.clone(), &bytes)?;
        let out_file = stage_dir.join(&rel_path);
        if let Some(p) = out_file.parent() {
            std::fs::create_dir_all(p)
                .map_err(|e| format!("创建资产目录失败 '{}'：{e}", p.display()))?;
        }
        std::fs::write(&out_file, &bytes)
            .map_err(|e| format!("写入导出资产失败 '{}'：{e}", out_file.display()))?;
        let sha256 = sha256_hex(&bytes);
        total_bytes += bytes.len();
        entries.push(ExportedAssetEntry {
            kind: "project".to_string(),
            source: rel_path.clone(),
            rel_path,
            bytes: bytes.len(),
            sha256,
        });
    }
    for (rel_path, pbytes) in prefab_files {
        let out_file = stage_dir.join(&rel_path);
        if let Some(p) = out_file.parent() {
            std::fs::create_dir_all(p)
                .map_err(|e| format!("创建 prefabs 导出目录失败 '{}'：{e}", p.display()))?;
        }
        std::fs::write(&out_file, &pbytes)
            .map_err(|e| format!("写入导出预制体失败 '{}'：{e}", out_file.display()))?;
        let sha256 = sha256_hex(&pbytes);
        total_bytes += pbytes.len();
        entries.push(ExportedAssetEntry {
            kind: "prefab".to_string(),
            source: rel_path.clone(),
            rel_path,
            bytes: pbytes.len(),
            sha256,
        });
    }

    if options.with_game {
        let env_map = crate::syscfg::cfg("RV3D_MAP");
        let active_map = options
            .active_map
            .as_deref()
            .or(env_map.as_deref());
        let map_rel = resolve_game_map_asset_path(active_map)?;
        let mut game_specs: Vec<(&'static str, String)> = vec![
            ("game_map", map_rel),
            ("game_gun", "assets/guns/ak12.glb".to_string()),
            ("game_soldier", "assets/soldier/soldier.glb".to_string()),
        ];
        if true { // export_with_game_atlas
            game_specs.push(("game_atlas", "assets/textures/prop_atlas.png".to_string()));
        }
        for (kind, raw_rel) in game_specs {
            let (rel_path, bytes) = resolve_project_asset_bytes(scene.project_base_dir(), &raw_rel)?;
            if bytes.is_empty() {
                return Err(format!("最小游戏资产为空：{rel_path}"));
            }
            match kind {
                "game_map" => {
                    let s = std::str::from_utf8(&bytes)
                        .map_err(|_| format!("地图文件不是 UTF-8：{rel_path}"))?;
                    if !s.contains("[map]") {
                        return Err(format!("地图文件缺少 [map] 段：{rel_path}"));
                    }
                }
                "game_gun" | "game_soldier" => {
                    crate::engine::assets::parse_glb(&bytes)
                        .map_err(|e| format!("游戏 GLB 资产损坏 '{rel_path}'：{e}"))?;
                }
                "game_atlas" => {
                    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                        return Err(format!("图集资产不是有效 PNG：{rel_path}"));
                    }
                }
                _ => {}
            }
            if entries.iter().any(|e| e.rel_path == rel_path) {
                continue;
            }
            let out_file = stage_dir.join(&rel_path);
            if let Some(p) = out_file.parent() {
                std::fs::create_dir_all(p)
                    .map_err(|e| format!("创建游戏资产目录失败 '{}'：{e}", p.display()))?;
            }
            std::fs::write(&out_file, &bytes)
                .map_err(|e| format!("写入游戏资产失败 '{}'：{e}", out_file.display()))?;
            let sha256 = sha256_hex(&bytes);
            total_bytes += bytes.len();
            entries.push(ExportedAssetEntry {
                kind: kind.to_string(),
                source: raw_rel,
                rel_path,
                bytes: bytes.len(),
                sha256,
            });
        }
        let run_sh = "#!/usr/bin/env sh\n# 将本机的 target/release/steel-front 拷贝到此目录（或加入 PATH）后执行：\ncd \"$(dirname \"$0\")\" || exit 1\nRV3D_PROJECT=project.toml ./steel-front \"$@\"\n";
        let run_bat = "@echo off\r\nREM Copy target\\release\\steel-front.exe next to this script, then run:\r\ncd /d \"%~dp0\"\r\nset RV3D_PROJECT=project.toml\r\nsteel-front.exe %*\r\n";
        let run_sh_path = stage_dir.join("run.sh");
        let run_bat_path = stage_dir.join("run.bat");
        std::fs::write(&run_sh_path, run_sh.as_bytes())
            .map_err(|e| format!("写入 run.sh 失败：{e}"))?;
        std::fs::write(&run_bat_path, run_bat.as_bytes())
            .map_err(|e| format!("写入 run.bat 失败：{e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perm = std::fs::metadata(&run_sh_path)
                .map_err(|e| format!("读取 run.sh 权限失败：{e}"))?
                .permissions();
            perm.set_mode(0o755);
            let _ = std::fs::set_permissions(&run_sh_path, perm);
        }
        total_bytes += run_sh.len() + run_bat.len();
    }

    std::fs::write(stage_dir.join("project.toml"), proj_toml.as_bytes())
        .map_err(|e| format!("写入 project.toml 失败：{e}"))?;

    let mut manifest = String::new();
    use std::fmt::Write;
    let _ = writeln!(manifest, "engine_version = \"{}\"", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(manifest, "project_version = {PROJECT_VERSION}");
    let _ = writeln!(manifest, "command_count = {command_count}");
    let _ = writeln!(manifest, "with_game = {}", options.with_game);
    let _ = writeln!(manifest, "asset_count = {}", entries.len());
    let _ = writeln!(manifest, "project_sha256 = \"{proj_sha256}\"");
    for entry in &entries {
        let escaped = entry.rel_path.replace('\\', "\\\\").replace('"', "\\\"");
        let esc_src = entry.source.replace('\\', "\\\\").replace('"', "\\\"");
        let _ = writeln!(manifest, "\n[[asset]]");
        let _ = writeln!(manifest, "path = \"{escaped}\"");
        let _ = writeln!(manifest, "kind = \"{}\"", entry.kind);
        let _ = writeln!(manifest, "source = \"{esc_src}\"");
        let _ = writeln!(manifest, "bytes = {}", entry.bytes);
        let _ = writeln!(manifest, "sha256 = \"{}\"", entry.sha256);
    }
    total_bytes += manifest.len();
    let manifest_sha256 = sha256_hex(manifest.as_bytes());
    std::fs::write(stage_dir.join("manifest.toml"), manifest.as_bytes())
        .map_err(|e| format!("写入 manifest.toml 失败：{e}"))?;

    if dest.exists() {
        if !dest.is_dir() {
            return Err(format!("导出目标已存在且不是目录：{trimmed}"));
        }
        if !force && dir_has_entries(dest)? {
            return Err(format!("导出目录非空（{trimmed}），需加 --force 才能覆盖"));
        }
        let backup = unique_sibling_path(parent, "rv3d_export_bak");
        std::fs::rename(dest, &backup)
            .map_err(|e| format!("替换导出目录前移出旧目录失败：{e}"))?;
        match std::fs::rename(&stage_dir, dest) {
            Ok(()) => {
                guard.armed = false;
                let _ = std::fs::remove_dir_all(&backup);
            }
            Err(e) => {
                let _ = std::fs::rename(&backup, dest);
                return Err(format!("提交导出目录失败：{e}"));
            }
        }
    } else {
        std::fs::rename(&stage_dir, dest)
            .map_err(|e| format!("提交导出目录失败：{e}"))?;
        guard.armed = false;
    }

    Ok(ProjectExportReport {
        dest_dir: trimmed.to_string(),
        project_sha256: proj_sha256,
        manifest_sha256,
        with_game: options.with_game,
        assets: entries,
        total_bytes,
        command_count,
    })
}

/// 内置工程模板（代码构造场景结构，不读外部文件，且启动前强制校验全部所需资产）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTemplate {
    Empty,
    Studio,
    Street,
}

impl ProjectTemplate {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "empty" => Ok(Self::Empty),
            "studio" => Ok(Self::Studio),
            "street" => Ok(Self::Street),
            other => Err(format!("未知工程模板 '{other}'（可选：empty / studio / street）")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Empty => "empty",
            Self::Studio => "studio",
            Self::Street => "street",
        }
    }

    pub fn required_assets(self) -> &'static [&'static str] {
        match self {
            Self::Empty => &[],
            Self::Studio => &[
                "assets/props/crate_military.glb",
                "assets/props/barrel_metal.glb",
            ],
            Self::Street => &[
                "assets/props/wall_brick.glb",
                "assets/props/street_lamp.glb",
                "assets/props/crate_wood.glb",
            ],
        }
    }
}

fn resolve_template_or_dep_bytes(
    base_dir: Option<&std::path::Path>,
    rel_path: &str,
) -> Result<Vec<u8>, String> {
    crate::engine::asset_source::read_with_strict_project_base(base_dir, rel_path)
}

/// 校验模板声明的全部所需资产是否可读取且格式有效（未通过返回 `Err`，绝不留下半成品场景）。
pub fn verify_template_assets(
    base_dir: Option<&std::path::Path>,
    template: ProjectTemplate,
) -> Result<(), String> {
    if true { // template_asset_validation
        for rel in template.required_assets() {
            let bytes = resolve_template_or_dep_bytes(base_dir, rel)
                .map_err(|e| format!("模板 '{}' 缺少所需资产 '{rel}'：{e}", template.name()))?;
            if rel.ends_with(".glb") {
                validate_and_inspect_glb_bytes((*rel).to_string(), &bytes)
                    .map_err(|e| format!("模板 '{}' 资产损坏 '{rel}'：{e}", template.name()))?;
            }
        }
    }
    Ok(())
}

/// 用代码清空并按指定模板构建工程（先验资产，校验失败时原场景保持完全不变）。
pub fn apply_project_template(
    scene: &mut Scene,
    proj_name: &str,
    template: ProjectTemplate,
) -> Result<(), String> {
    if proj_name.contains('"') || proj_name.chars().any(|c| c.is_control()) {
        return Err(format!("工程名称含非法字符：{proj_name}"));
    }
    let prev_base = scene.project_base_dir().map(std::path::Path::to_path_buf);
    verify_template_assets(prev_base.as_deref(), template)?;

    scene.clear();
    scene.set_project_base_dir(prev_base);
    scene.set_project_name(Some(proj_name.to_string()));
    scene.set_sun(Some(crate::engine::scene::DEFAULT_PROJECT_SUN));

    match template {
        ProjectTemplate::Empty => {}
        ProjectTemplate::Studio => {
            // #0：展示地面平台
            let floor = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(0.0, -0.1, 0.0),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(14.0, 0.2, 14.0),
                },
            );
            let _ = scene.set_tint(floor, [0.24, 0.26, 0.30]);

            // #1..=#3：三点光源代理（主光 / 补光 / 轮廓光，带自发光计入 lights 统计）
            for (pos, tint, em) in [
                (Vec3::new(-3.2, 2.6, 2.8), [1.0, 0.92, 0.78], 2.5f32),
                (Vec3::new(3.4, 2.1, 2.4), [0.68, 0.84, 1.0], 2.0f32),
                (Vec3::new(0.0, 3.0, -3.5), [1.0, 0.76, 0.52], 2.2f32),
            ] {
                let l = scene.spawn(
                    None,
                    Transform {
                        translation: pos,
                        rotation: Quat::IDENTITY,
                        scale: Vec3::splat(0.28),
                    },
                );
                let _ = scene.set_tint(l, tint);
                let _ = scene.set_emissive(l, em);
            }

            // #4：旋转转台（spin）+ #5：转台上的展示道具
            let turntable = scene.spawn(
                None,
                Transform {
                    translation: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(1.1, 1.0, 1.1),
                },
            );
            let _ = scene.set_mesh(turntable, Some("assets/props/crate_military.glb".to_string()));
            let _ = scene.set_tint(turntable, [0.42, 0.46, 0.52]);
            let _ = scene.set_behavior(turntable, Some("spin".to_string()), 0.2);

            let subject = scene.spawn(
                Some(turntable),
                Transform {
                    translation: Vec3::new(0.0, 0.32, 0.0),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            );
            let _ = scene.set_mesh(subject, Some("assets/props/barrel_metal.glb".to_string()));
            let _ = scene.set_tint(subject, [0.85, 0.52, 0.28]);
        }
        ProjectTemplate::Street => {
            use std::f32::consts::FRAC_PI_2;
            // #0：一小段街道路面
            let road = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(0.0, -0.1, -2.0),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::new(10.0, 0.2, 22.0),
                },
            );
            let _ = scene.set_tint(road, [0.16, 0.17, 0.19]);

            // #1..=#2：两侧砖墙
            let wall_l = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(-4.5, 0.0, -2.0),
                    rotation: Quat::from_rotation_y(FRAC_PI_2),
                    scale: Vec3::ONE,
                },
            );
            let _ = scene.set_mesh(wall_l, Some("assets/props/wall_brick.glb".to_string()));
            let _ = scene.set_tint(wall_l, [0.78, 0.44, 0.36]);

            let wall_r = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(4.5, 0.0, -2.0),
                    rotation: Quat::from_rotation_y(-FRAC_PI_2),
                    scale: Vec3::ONE,
                },
            );
            let _ = scene.set_mesh(wall_r, Some("assets/props/wall_brick.glb".to_string()));
            let _ = scene.set_tint(wall_r, [0.78, 0.44, 0.36]);

            // #3：路灯（含自发光）
            let lamp = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(-3.6, 0.0, 1.8),
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                },
            );
            let _ = scene.set_mesh(lamp, Some("assets/props/street_lamp.glb".to_string()));
            let _ = scene.set_tint(lamp, [0.95, 0.90, 0.70]);
            let _ = scene.set_emissive(lamp, 1.8);

            // #4：可交互箱子（bob 提示交互）
            let crate_box = scene.spawn(
                None,
                Transform {
                    translation: Vec3::new(1.2, 0.0, -0.8),
                    rotation: Quat::from_rotation_y(0.35),
                    scale: Vec3::ONE,
                },
            );
            let _ = scene.set_mesh(crate_box, Some("assets/props/crate_wood.glb".to_string()));
            let _ = scene.set_tint(crate_box, [0.88, 0.68, 0.40]);
            let _ = scene.set_behavior(crate_box, Some("bob".to_string()), 0.25);
        }
    }
    Ok(())
}

/// 工程资产依赖视图单行记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetDepEntry {
    pub kind: String,
    pub path: String,
    pub bytes: Option<usize>,
    pub refs: usize,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssetDepReport {
    pub entries: Vec<AssetDepEntry>,
    pub missing_count: usize,
}

fn classify_asset_kind(rel: &str) -> &'static str {
    let lower = rel.to_ascii_lowercase();
    if lower.starts_with("assets/guns/") {
        "gun"
    } else if lower.starts_with("assets/soldier/") {
        "soldier"
    } else if lower.starts_with("assets/textures/") || lower.ends_with(".png") || lower.ends_with(".jpg") {
        "atlas"
    } else if lower.starts_with("assets/maps/") || lower.ends_with(".toml") {
        "map"
    } else {
        "prop"
    }
}

fn classify_asset_origin(rel: &str) -> &'static str {
    let norm = rel.replace('\\', "/");
    if norm == "assets/guns/ak12.glb"
        || norm == "assets/soldier/soldier.glb"
        || norm == "assets/textures/prop_atlas.png"
        || norm.starts_with("assets/maps/")
    {
        return "builtin";
    }
    if let Some(rest) = norm.strip_prefix("assets/props/") {
        if let Some(stem) = rest.strip_suffix(".glb").or_else(|| rest.strip_suffix(".GLB")) {
            let base_stem = stem
                .strip_suffix("_lod1")
                .or_else(|| stem.strip_suffix("_lod2"))
                .unwrap_or(stem);
            if crate::engine::props::CONTRACT_SIZES
                .iter()
                .any(|(known, ..)| *known == base_stem)
            {
                return "builtin";
            }
        }
    }
    "imported"
}

fn normalize_dep_ref_path(scene: &Scene, raw: &str) -> String {
    if let Some(base) = scene.project_base_dir() {
        if let Ok(rel) = normalize_repo_asset_path_with_root(raw, base) {
            return rel;
        }
    }
    normalize_repo_asset_path(raw).unwrap_or_else(|_| raw.trim().replace('\\', "/"))
}

/// 第 84 批（E3 资产管线）：公开的场景引用路径规范化（`scene.mesh` 等写入口用）——
/// 能解析到仓库/工程内就归一成相对路径，解析不了（缺失引用）只统一斜杠、保留原样。
pub fn normalize_ref_path(scene: &Scene, raw: &str) -> String {
    normalize_dep_ref_path(scene, raw)
}

/// 收集场景当前引用的全部资产依赖，保留缺失引用并标为 `MISSING`，按 `kind` 升序、`refs` 降序排序。
pub fn collect_asset_dependencies(scene: &Scene, active_map: Option<&str>) -> AssetDepReport {
    let mut ref_counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (id, _) in scene.iter_alive() {
        if scene.is_readonly(id) {
            continue;
        }
        if let Some(raw_mesh) = scene.mesh_of(id) {
            let rel = normalize_dep_ref_path(scene, &raw_mesh);
            if !rel.is_empty() {
                *ref_counts.entry(rel).or_insert(0) += 1;
            }
        }
        if scene.atlas_cell_of(id).ok().flatten().is_some() {
            *ref_counts
                .entry("assets/textures/prop_atlas.png".to_string())
                .or_insert(0) += 1;
        }
    }
    if let Some(raw_map) = active_map.map(str::trim).filter(|s| !s.is_empty()) {
        let map_rel = resolve_game_map_asset_path(Some(raw_map))
            .unwrap_or_else(|_| raw_map.replace('\\', "/"));
        *ref_counts.entry(map_rel).or_insert(0) += 1;
    }

    let mut entries = Vec::with_capacity(ref_counts.len());
    let mut missing_count = 0usize;
    let keep_missing = true; // asset_list_keep_missing
    for (rel, refs) in ref_counts {
        let bytes = resolve_template_or_dep_bytes(scene.project_base_dir(), &rel)
            .ok()
            .map(|b| b.len());
        if bytes.is_none() && !keep_missing {
            continue;
        }
        if bytes.is_none() {
            missing_count += 1;
        }
        entries.push(AssetDepEntry {
            kind: classify_asset_kind(&rel).to_string(),
            origin: classify_asset_origin(&rel).to_string(),
            path: rel,
            bytes,
            refs,
        });
    }
    entries.sort_by(|a, b| {
        a.kind
            .cmp(&b.kind)
            .then_with(|| b.refs.cmp(&a.refs))
            .then_with(|| a.path.cmp(&b.path))
    });
    AssetDepReport {
        entries,
        missing_count,
    }
}

pub fn format_asset_dep_pipe_line(entry: &AssetDepEntry) -> String {
    let bytes_s = entry
        .bytes
        .map(|n| n.to_string())
        .unwrap_or_else(|| "MISSING".to_string());
    format!(
        "{}|{}|{}|{}|{}",
        entry.kind, entry.path, bytes_s, entry.refs, entry.origin
    )
}

fn escape_csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn asset_dependencies_to_csv(report: &AssetDepReport) -> String {
    let mut out = String::from("kind,path,bytes,refs,origin\n");
    for entry in &report.entries {
        let bytes_s = entry
            .bytes
            .map(|n| n.to_string())
            .unwrap_or_else(|| "MISSING".to_string());
        out.push_str(&format!(
            "{},{},{},{},{}\n",
            escape_csv_field(&entry.kind),
            escape_csv_field(&entry.path),
            bytes_s,
            entry.refs,
            escape_csv_field(&entry.origin)
        ));
    }
    out
}

/// GLB 内单个动画剪辑的只读摘要（供 `anim.list` 与编辑器 `ANIM+` 共用）。
#[derive(Debug, Clone, PartialEq)]
pub struct GlbClipSummary {
    pub name: String,
    pub duration: f32,
    pub channels: usize,
}

/// 读取并校验 GLB 内的动画剪辑列表（缺失或损坏严格返回 `Err`，不污染任何状态）。
pub fn list_glb_clips_with_base(
    base_dir: Option<&std::path::Path>,
    raw: &str,
) -> Result<(String, Vec<GlbClipSummary>), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("用法：anim.list <path|asset>".to_string());
    }
    let candidates: Vec<String> =
        if trimmed.contains('/') || trimmed.contains('\\') || trimmed.ends_with(".glb") {
            vec![trimmed.to_string()]
        } else {
            vec![
                format!("assets/soldier/{trimmed}.glb"),
                format!("assets/props/{trimmed}.glb"),
                format!("assets/guns/{trimmed}.glb"),
                format!("tools/fixtures/{trimmed}.glb"),
            ]
        };
    let mut last_err = format!("找不到 GLB 资产：{trimmed}");
    for cand in candidates {
        let rel = if let Some(dir) = base_dir.filter(|d| !d.as_os_str().is_empty()) {
            normalize_repo_asset_path_with_root(&cand, dir)
                .or_else(|_| normalize_repo_asset_path(&cand))
        } else {
            normalize_repo_asset_path(&cand)
        };
        let rel_path = match rel {
            Ok(p) => p,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        match crate::engine::asset_source::read_with_strict_project_base(base_dir, &rel_path) {
            Ok(bytes) => {
                crate::engine::assets::parse_glb(&bytes)?;
                let clips = crate::engine::anim::parse_glb_clips(&bytes)?;
                let out = clips
                    .into_iter()
                    .map(|c| GlbClipSummary {
                        name: c.name,
                        duration: c.duration,
                        channels: c.channels.len(),
                    })
                    .collect();
                return Ok((rel_path, out));
            }
            Err(e) => {
                last_err = e;
            }
        }
    }
    Err(last_err)
}


/// **结构化转储**（给 AI / 外部工具读，也给编辑器面板用）。
///
/// 与 `to_toml` 的区别：那个是**存盘格式**（可读、可手改、要能往返）；
/// 这个是**报告格式**（一行一个实体、字段顺序固定、便于逐行解析与 diff）。
///
/// 行格式（固定顺序，缺值用 `-`）：
/// ```text
/// #<idx> p=<parent|-> t=<x>,<y>,<z> r=<x>,<y>,<z>,<w> s=<x>,<y>,<z> v=<0|1> ro=<0|1> m=<mesh|->
/// ```
/// 为什么要有它：AI 侧现在只能拿到 `entities=N` 这种计数，看不到"谁在哪"。
/// 结构化转储让外部程序能**定位具体实体**，而不是只能凭猜发命令。
fn format_dump_line(
    scene: &Scene,
    id: crate::engine::scene::EntityId,
    local: Transform,
) -> String {
    let parent = scene
        .parent(id)
        .ok()
        .flatten()
        .map(|p| format!("#{}", scene.index_of(p)))
        .unwrap_or_else(|| "-".to_string());
    let t = local.translation;
    let r = local.rotation;
    let s = local.scale;
    let tint = scene.tint_of(id).unwrap_or(crate::engine::scene::DEFAULT_TINT);
    let em = scene.emissive_of(id).unwrap_or(0.0);
    let w = scene
        .world_matrix(id)
        .map(|m| m.w_axis.truncate())
        .unwrap_or(t);
    let atlas_suffix = match scene.atlas_cell_of(id) {
        Ok(Some((c, r))) => {
            let uvs = scene.uv_scale_of(id).unwrap_or(1.0);
            format!(" atlas={c},{r}@{uvs}")
        }
        _ => String::new(),
    };
    let anim_suffix = match scene.anim_of(id) {
        Ok(Some(a)) => format!(" anim={}@{}x{}", a.clip, a.time, a.speed),
        _ => String::new(),
    };
    let beh_suffix = match scene.behavior_of(id) {
        Ok(Some(b)) => {
            let rate = scene.behavior_rate_of(id).unwrap_or(1.0);
            format!(" beh={b}@{rate}")
        }
        _ => String::new(),
    };
    format!(
        "#{} p={parent} t={:.6},{:.6},{:.6} r={:.6},{:.6},{:.6},{:.6} s={:.6},{:.6},{:.6} v={} ro={} m={} tint={},{},{} em={} w={:.6},{:.6},{:.6}{atlas_suffix}{anim_suffix}{beh_suffix}",
        scene.index_of(id),
        t.x,
        t.y,
        t.z,
        r.x,
        r.y,
        r.z,
        r.w,
        s.x,
        s.y,
        s.z,
        if scene.is_visible(id) { 1 } else { 0 },
        if scene.is_readonly(id) { 1 } else { 0 },
        scene.mesh_of(id).unwrap_or_else(|| "-".to_string()),
        tint[0],
        tint[1],
        tint[2],
        em,
        w.x,
        w.y,
        w.z,
    )
}

pub fn dump_lines(scene: &Scene) -> Vec<String> {
    let mut out = Vec::with_capacity(scene.len() + 2);
    if let Some(name) = scene.project_name() {
        out.push(format!("#global project=v{PROJECT_VERSION} name={name}"));
    }
    if let Some((azim, elev)) = scene.sun() {
        out.push(format!("#global sun={azim},{elev}"));
    }
    if let Some(env) = scene.env().filter(|_| true) { // dump_env_global
        out.push(format!(
            "#global env=fog:{},exp:{},sky:{},{},{}",
            env.fog_density, env.exposure, env.sky_tint[0], env.sky_tint[1], env.sky_tint[2]
        ));
    }
    if scene.snap_grid() > 0.0 || scene.snap_angle() > 0.0 {
        out.push(format!(
            "#global snap=grid:{},angle:{}",
            scene.snap_grid(),
            scene.snap_angle()
        ));
    }
    for (id, local) in scene.iter_alive() {
        out.push(format_dump_line(scene, id, local));
    }
    out
}

/// 按选中节点（含其可编辑子树）生成内存剪贴板所需的 `dump` 行，绝不落盘。
pub fn copy_dump_lines(scene: &Scene, roots: &[crate::engine::scene::EntityId]) -> Vec<String> {
    let mut collected = Vec::new();
    for &root in roots {
        if let Ok(sub) = scene.collect_subtree_preorder(root) {
            for id in sub {
                if !scene.is_readonly(id) && !collected.contains(&id) {
                    collected.push(id);
                }
            }
        }
    }
    collected
        .into_iter()
        .filter_map(|id| scene.local(id).ok().map(|l| format_dump_line(scene, id, l)))
        .collect()
}

/// 从内存剪贴板里的 `dump` 行解析并生成新实体/子树（重映射内部 `parent`），返回 `(新根列表, 全新实体列表)`。
pub fn paste_dump_lines(
    scene: &mut Scene,
    lines: &[String],
) -> Result<(Vec<crate::engine::scene::EntityId>, Vec<crate::engine::scene::EntityId>), String> {
    struct ParsedRec {
        orig_idx: usize,
        orig_parent: Option<usize>,
        local: Transform,
        visible: bool,
        mesh: Option<String>,
        tint: [f32; 3],
        emissive: f32,
        atlas_cell: Option<(u8, u8)>,
        uv_scale: f32,
        anim: Option<crate::engine::scene::AnimState>,
        behavior: Option<String>,
        behavior_rate: f32,
    }
    fn parse_f32_list<const N: usize>(raw: &str, name: &str) -> Result<[f32; N], String> {
        let parts: Vec<f32> = raw
            .split(',')
            .map(|s| s.parse::<f32>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| format!("剪贴板字段 {name} 解析失败：{raw}"))?;
        if parts.len() != N || parts.iter().any(|x| !x.is_finite()) {
            return Err(format!("剪贴板字段 {name} 分量数量或数值非法：{raw}"));
        }
        let mut arr = [0.0f32; N];
        arr.copy_from_slice(&parts);
        Ok(arr)
    }

    let mut recs = Vec::new();
    for raw_line in lines {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("#global ") {
            continue;
        }
        let mut tokens = line.split_whitespace();
        let id_tok = tokens
            .next()
            .ok_or_else(|| "剪贴板行缺少实体 id".to_string())?;
        let orig_idx: usize = id_tok
            .strip_prefix('#')
            .ok_or_else(|| format!("剪贴板实体 id 格式非法：{id_tok}"))?
            .parse()
            .map_err(|_| format!("剪贴板实体 id 不是整数：{id_tok}"))?;
        let mut orig_parent: Option<usize> = None;
        let mut trans = Vec3::ZERO;
        let mut rot = Quat::IDENTITY;
        let mut scale = Vec3::ONE;
        let mut visible = true;
        let mut mesh: Option<String> = None;
        let mut tint = crate::engine::scene::DEFAULT_TINT;
        let mut emissive = 0.0f32;
        let mut atlas_cell: Option<(u8, u8)> = None;
        let mut uv_scale = 1.0f32;
        let mut anim: Option<crate::engine::scene::AnimState> = None;
        let mut behavior: Option<String> = None;
        let mut behavior_rate = 1.0f32;

        for tok in tokens {
            let Some((k, v)) = tok.split_once('=') else {
                continue;
            };
            match k {
                "p" => {
                    if v != "-" {
                        let pid: usize = v
                            .strip_prefix('#')
                            .unwrap_or(v)
                            .parse()
                            .map_err(|_| format!("剪贴板 p= 非法：{v}"))?;
                        orig_parent = Some(pid);
                    }
                }
                "t" => {
                    let a = parse_f32_list::<3>(v, "t")?;
                    trans = Vec3::from_array(a);
                }
                "r" => {
                    let a = parse_f32_list::<4>(v, "r")?;
                    let q = Quat::from_xyzw(a[0], a[1], a[2], a[3]);
                    if q.length_squared() < 1e-12 {
                        return Err(format!("剪贴板旋转四元数非法：{v}"));
                    }
                    rot = if (q.length_squared() - 1.0).abs() <= 1e-5 {
                        q
                    } else {
                        q.normalize()
                    };
                }
                "s" => {
                    let a = parse_f32_list::<3>(v, "s")?;
                    scale = Vec3::from_array(a);
                }
                "v" => visible = v != "0",
                "m" => mesh = if v == "-" { None } else { Some(v.to_string()) },
                "tint" => tint = parse_f32_list::<3>(v, "tint")?,
                "em" => {
                    emissive = v
                        .parse::<f32>()
                        .map_err(|_| format!("剪贴板 em= 非法：{v}"))?;
                }
                "atlas" => {
                    let (cr, sc) = v
                        .split_once('@')
                        .ok_or_else(|| format!("剪贴板 atlas= 缺少 @：{v}"))?;
                    let (c_s, r_s) = cr
                        .split_once(',')
                        .ok_or_else(|| format!("剪贴板 atlas= 缺少行列：{v}"))?;
                    let col: u8 = c_s.parse().map_err(|_| format!("atlas col 非法：{v}"))?;
                    let row: u8 = r_s.parse().map_err(|_| format!("atlas row 非法：{v}"))?;
                    let uvs: f32 = sc.parse().map_err(|_| format!("atlas uv_scale 非法：{v}"))?;
                    if col >= 4 || row >= 4 || !uvs.is_finite() || uvs <= 0.0 {
                        return Err(format!("剪贴板 atlas= 参数越界：{v}"));
                    }
                    atlas_cell = Some((col, row));
                    uv_scale = uvs;
                }
                "anim" => {
                    let (clip, ts) = v
                        .rsplit_once('@')
                        .ok_or_else(|| format!("剪贴板 anim= 缺少 @：{v}"))?;
                    let (t_s, spd_s) = ts
                        .rsplit_once('x')
                        .ok_or_else(|| format!("剪贴板 anim= 缺少 x：{v}"))?;
                    let time: f32 = t_s.parse().map_err(|_| format!("anim time 非法：{v}"))?;
                    let speed: f32 = spd_s.parse().map_err(|_| format!("anim speed 非法：{v}"))?;
                    anim = Some(crate::engine::scene::AnimState {
                        clip: clip.to_string(),
                        time,
                        speed,
                    });
                }
                "beh" => {
                    let (bname, brate) = v
                        .split_once('@')
                        .ok_or_else(|| format!("剪贴板 beh= 缺少 @：{v}"))?;
                    if !crate::engine::scene::is_valid_behavior(bname) {
                        return Err(format!("剪贴板 beh= 未知行为：{bname}"));
                    }
                    let rate: f32 = brate
                        .parse()
                        .map_err(|_| format!("剪贴板 beh= rate 非法：{v}"))?;
                    if !rate.is_finite() || rate <= 0.0 {
                        return Err(format!("剪贴板 beh= rate 越界：{v}"));
                    }
                    behavior = Some(bname.to_string());
                    behavior_rate = rate;
                }
                _ => {}
            }
        }
        recs.push(ParsedRec {
            orig_idx,
            orig_parent,
            local: Transform {
                translation: trans,
                rotation: rot,
                scale,
            },
            visible,
            mesh,
            tint,
            emissive,
            atlas_cell,
            uv_scale,
            anim,
            behavior,
            behavior_rate,
        });
    }
    if recs.is_empty() {
        return Err("剪贴板为空".to_string());
    }
    let mut id_map: Vec<(usize, crate::engine::scene::EntityId)> = Vec::with_capacity(recs.len());
    let mut created = Vec::with_capacity(recs.len());
    for rec in &recs {
        let nid = scene.spawn(None, rec.local);
        let _ = scene.set_visible(nid, rec.visible);
        if let Some(m) = &rec.mesh {
            let _ = scene.set_mesh(nid, Some(m.clone()));
        }
        let _ = scene.set_tint(nid, rec.tint);
        let _ = scene.set_emissive(nid, rec.emissive);
        let _ = scene.set_atlas_cell(nid, rec.atlas_cell, rec.uv_scale);
        let _ = scene.set_anim(nid, rec.anim.clone());
        let _ = scene.set_behavior(nid, rec.behavior.clone(), rec.behavior_rate);
        id_map.push((rec.orig_idx, nid));
        created.push(nid);
    }
    let mut roots = Vec::new();
    for (rec, &(_, nid)) in recs.iter().zip(id_map.iter()) {
        let internal_parent = rec
            .orig_parent
            .and_then(|op| id_map.iter().find(|(oi, _)| *oi == op).map(|(_, ni)| *ni));
        if let Some(np) = internal_parent {
            scene
                .set_parent(nid, Some(np))
                .map_err(|e| format!("粘贴建立层级失败：{e:?}"))?;
        } else {
            if let Some(op) = rec.orig_parent {
                if let Some(ext) = scene.entity_at_index(op).filter(|p| !scene.is_readonly(*p)) {
                    let _ = scene.set_parent(nid, Some(ext));
                }
            }
            roots.push(nid);
        }
    }
    Ok((roots, created))
}


#[cfg(test)]
mod tests {
    use super::*;

    /// 🔴 **往返判据：存盘 → 读回，字段逐一相等**（不是"差不多"）。
    ///
    /// 用极端值（负零、极小值、非单位四元数、非等比缩放）来打：只要格式化/解析有一处
    /// 用 `{:.2}` 之类的截断，这条立刻红。
    #[test]
    fn scene_toml_roundtrip_preserves_transforms() {
        let mut s = Scene::new();
        let root = s.spawn(
            None,
            Transform {
                translation: Vec3::new(-0.0, 1.0e-7, 3.5),
                rotation: Quat::from_xyzw(0.0, 0.0, 0.0, 1.0),
                scale: Vec3::new(1.0, 2.5, 1.0e-6),
            },
        );
        let child = s.spawn(
            Some(root),
            Transform {
                translation: Vec3::new(-12.25, 0.0, 1.0e6),
                rotation: Quat::from_xyzw(0.5, 0.5, 0.5, 0.5),
                scale: Vec3::new(-1.0, 1.0, 0.5),
            },
        );
        let text = to_toml(&s).expect("存盘");
        let (back, _map) = from_toml(&text).expect("读回");
        assert_eq!(back.len(), 2, "实体数必须一致");
        // 逐字段比对：按文件 id 顺序（0 = 第一次 spawn）
        let ids: Vec<_> = back.iter_alive().map(|(id, t)| (id, t)).collect();
        let orig: Vec<_> = s.iter_alive().map(|(id, t)| (id, t)).collect();
        for ((_, a), (_, b)) in orig.iter().zip(ids.iter()) {
            assert_eq!(a.translation.to_array(), b.translation.to_array(), "平移必须逐位相等");
            assert_eq!(a.scale.to_array(), b.scale.to_array(), "缩放必须逐位相等");
            // 四元数会被归一化，所以比"归一化之后"的值
            let qa = a.rotation.normalize();
            let qb = b.rotation.normalize();
            for (x, y) in [(qa.x, qb.x), (qa.y, qb.y), (qa.z, qb.z), (qa.w, qb.w)] {
                assert!((x - y).abs() < 1e-6, "四元数分量必须一致：{qa:?} vs {qb:?}");
            }
        }
        // 层级也必须保住
        let child_back = ids[1].0;
        let parent_back = back.parent(child_back).unwrap().expect("下层必须有上级");
        assert_eq!(Some(parent_back), back.parent(child_back).unwrap());
        assert_eq!(back.children(parent_back).unwrap().len(), 1);
        let _ = child;
    }


    /// 🔴 **存盘 → 读回（替换场景）→ 再存盘：两次文本必须逐字节相同**。
    ///
    /// 这是比"字段相等"更强的判据：只要重建时任何一处（层级、可见性、槽位顺序）走样，
    /// 第二次的文本就会变。而且它顺带证明了 `apply_to` 没有"越读越多"或漏掉实体。
    ///
    /// 反向验证：把 `apply_to` 里搬可见性那两行删掉 ⇒ 世界根/玩家读回后变成可见，
    /// 第二次存盘文本不同（visibility 不进 TOML，但实体数会变？）—— 见下一条说明。
    #[test]
    fn apply_to_roundtrips_byte_identically() {
        let mut s = Scene::new();
        let root = s.spawn(None, Transform::IDENTITY);
        let a = s.spawn(Some(root), Transform::from_translation(Vec3::new(1.5, 0.0, -2.25)));
        let b = s.spawn(None, Transform::from_translation(Vec3::new(0.0, 3.0, 0.0)));
        s.set_visible(root, false).ok();
        let first = to_toml(&s).expect("存盘");

        let mut target = Scene::new();
        // 先塞一个无关实体：证明 apply_to 是"换掉"而不是"追加"
        target.spawn(None, Transform::IDENTITY);
        let n = apply_to(&mut target, &first).expect("读回");
        assert_eq!(n, 3, "应读回 3 个实体（原有的那个被清掉）");

        let second = to_toml(&target).expect("再存盘");
        assert_eq!(first, second, "两次存盘必须逐字节相同");
        // 🔴 **可见性必须显式查**：它不进 TOML，所以"两次文本相同"根本测不到它。
        // 我第一版就在注释里声称这条会抓到"忘搬可见性"，注入验证时才发现那是错的。
        // 漏搬的后果很具体：世界根与玩家读回后变成可见 ⇒ 场景里凭空多出两个盒子。
        let vis: Vec<bool> = target.iter_alive().map(|(id, _)| target.is_visible(id)).collect();
        assert_eq!(
            vis,
            vec![false, true, true],
            "世界根必须仍然不可见（它是结构，不是要画的东西）：{vis:?}"
        );
        let _ = (a, b);
    }

    /// `apply_to` 必须**保住层级**（否则子实体会被打回根节点）。
    #[test]
    fn apply_to_preserves_the_hierarchy() {
        let mut s = Scene::new();
        let root = s.spawn(None, Transform::IDENTITY);
        let child = s.spawn(Some(root), Transform::from_translation(Vec3::new(0.0, 1.0, 0.0)));
        let text = to_toml(&s).unwrap();
        let mut target = Scene::new();
        apply_to(&mut target, &text).unwrap();
        let ids: Vec<_> = target.iter_alive().map(|(id, _)| id).collect();
        assert_eq!(ids.len(), 2);
        let parent = target.parent(ids[1]).unwrap();
        assert_eq!(parent, Some(ids[0]), "第二个实体的上一层必须是第一个");
        assert_eq!(target.children(ids[0]).unwrap().len(), 1);
        let _ = child;
    }


    /// 🔴 **网格引用必须随场景存盘往返**：否则"实例化一个模型 → 存盘 → 读回"会退回方块。
    /// 反向验证：删掉 `to_toml` 里写 mesh 那两行 ⇒ 读回后 `mesh_of` 是 None，红。
    #[test]
    fn scene_toml_roundtrips_the_mesh_reference() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(None, Transform::IDENTITY);
        s.set_mesh(a, Some("assets/props/barrel_metal.glb".to_string()))
            .unwrap();
        let text = to_toml(&s).expect("存盘");
        assert!(text.contains("mesh = \"assets/props/barrel_metal.glb\""), "文件里要有网格路径");

        let mut target = Scene::new();
        apply_to(&mut target, &text).unwrap();
        let ids: Vec<_> = target.iter_alive().map(|(id, _)| id).collect();
        assert_eq!(
            target.mesh_of(ids[0]),
            Some("assets/props/barrel_metal.glb".to_string()),
            "读回后网格引用必须还在"
        );
        assert_eq!(target.mesh_of(ids[1]), None, "没绑网格的实体不许凭空有网格");
        let _ = b;
    }

    #[test]
    fn apply_to_keeps_mesh_on_the_third_entity() {
        let mut s = Scene::new();
        let root = s.spawn(None, Transform::IDENTITY);
        let player = s.spawn(Some(root), Transform::IDENTITY);
        let mesh_e = s.spawn(None, Transform::from_translation(Vec3::new(0.0, 0.0, -1e-5)));
        s.set_visible(root, false).unwrap();
        s.set_visible(player, false).unwrap();
        s.set_mesh(mesh_e, Some("assets/props/barrel_metal.glb".into())).unwrap();
        let first = to_toml(&s).unwrap();
        let mut target = Scene::new();
        apply_to(&mut target, &first).unwrap();
        let second = to_toml(&target).unwrap();
        assert!(second.contains("mesh ="), "第二次存盘丢了网格：\n{second}");
        assert_eq!(first, second, "两次存盘必须逐字节相同");
    }

    /// 🔴 **结构化转储的字段必须齐全且顺序固定**（外部程序靠逐行解析）。
    ///
    /// 反向验证：把 `ro=` 那一段删掉 ⇒ 第一条断言红。
    #[test]
    fn dump_lines_has_stable_fields_in_fixed_order() {
        let mut s = Scene::new();
        let root = s.spawn(None, Transform::IDENTITY);
        let e = s.spawn(
            Some(root),
            Transform {
                translation: Vec3::new(1.0, 2.0, 3.0),
                rotation: glam::Quat::IDENTITY,
                scale: Vec3::splat(2.0),
            },
        );
        s.set_visible(root, false).unwrap();
        s.set_readonly(e, true).unwrap();
        s.set_mesh(e, Some("assets/props/barrel_metal.glb".to_string()))
            .unwrap();
        let lines = dump_lines(&s);
        assert_eq!(lines.len(), 2, "一行一个实体");
        // 字段顺序与数量固定
        for (i, line) in lines.iter().enumerate() {
            for key in [" p=", " t=", " r=", " s=", " v=", " ro=", " m="] {
                assert!(line.contains(key), "第 {i} 行缺字段 {key}：{line}");
            }
            let pos: Vec<usize> = [" p=", " t=", " r=", " s=", " v=", " ro=", " m="]
                .iter()
                .map(|k| line.find(k).unwrap())
                .collect();
            let mut sorted = pos.clone();
            sorted.sort_unstable();
            assert_eq!(pos, sorted, "字段顺序必须固定：{line}");
        }
        // 值也要对得上（抽几条）
        assert!(lines[0].starts_with("#0 p=- "), "{}", lines[0]);
        assert!(lines[0].contains(" v=0 ro=0 m=-"), "{}", lines[0]);
        assert!(lines[1].starts_with("#1 p=#0 "), "{}", lines[1]);
        assert!(lines[1].contains(" t=1.000000,2.000000,3.000000"), "{}", lines[1]);
        assert!(lines[1].contains(" s=2.000000,2.000000,2.000000"), "{}", lines[1]);
        assert!(lines[1].contains(" ro=1 m=assets/props/barrel_metal.glb"), "{}", lines[1]);
    }

    /// 🔴 **`to_toml` 与 `dump_lines` 的差别必须钉死**：
    /// `to_toml` 跳过只读镜像（存盘不许写 NPC），`dump_lines` **要包含**它们（报告要看全部）。
    ///
    /// 为什么这条值钱：编辑态自证（`RV3D_EDIT_PROOF`）用 `dump_lines` 算哈希 ——
    /// 它一旦改成 `to_toml`，就**看不到 NPC 了**，而"播放态每帧变"正是它的正对照。
    /// 实测过一次：P6c 让 `to_toml` 跳过只读之后，这条自证悄悄失效，
    /// 播放态又变回"帧帧相同"，而我当时还以为正对照有效。
    ///
    /// 反向验证：把 `dump_lines` 也跳过只读 ⇒ 第一条断言红。
    #[test]
    fn dump_includes_readonly_while_save_skips_them() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        s.set_readonly(a, true).unwrap();
        assert_eq!(dump_lines(&s).len(), 1, "报告要包含只读实体");
        let text = to_toml(&s).expect("存盘");
        assert_eq!(
            text.lines().filter(|l| l.starts_with("[[entity]]")).count(),
            0,
            "存盘不许写只读实体"
        );
        // 移动只读实体：报告要变，存盘不变
        let before_dump = dump_lines(&s);
        let before_save = to_toml(&s).unwrap();
        s.set_local(a, Transform::from_translation(Vec3::new(1.0, 2.0, 3.0)))
            .unwrap();
        assert_ne!(dump_lines(&s), before_dump, "只读实体移动后报告必须变");
        assert_eq!(to_toml(&s).unwrap(), before_save, "存盘不受只读实体移动影响");
    }

    /// 读回时 parent 指向不存在的 id 必须报错，而不是静默把它当根节点。
    ///
    /// 反向验证：把 `BadParent` 分支改成 `continue` ⇒ 这条红（测试会读到"没有上级"而失败）。
    #[test]
    fn scene_toml_rejects_dangling_parent() {
        let bad = "[[entity]]\nid = 0\nparent = 7\nt = [0, 0, 0]\nr = [0, 0, 0, 1]\ns = [1, 1, 1]\n";
        let err = match from_toml(bad) {
            Err(e) => e,
            Ok(_) => panic!("悬空 parent 必须被拒，但读回成功了"),
        };
        assert!(
            matches!(err, SaveError::BadParent(_)),
            "应报 BadParent，实际 {err:?}"
        );
        assert!(err.to_string().contains("不存在"), "错误信息要能读：{err}");
    }

    /// 零四元数必须拒绝（无法归一化），不能悄悄变成单位四元数。
    #[test]
    fn scene_toml_rejects_zero_rotation() {
        let bad = "[[entity]]\nid = 0\nparent = -1\nt = [0, 0, 0]\nr = [0, 0, 0, 0]\ns = [1, 1, 1]\n";
        match from_toml(bad) {
            Err(SaveError::BadRotation(_)) => {}
            Err(e) => panic!("应是 BadRotation，实际 {e:?}"),
            Ok(_) => panic!("零四元数必须被拒，但读回成功了"),
        }
    }

    /// 🔴 任务 1 单测 B：材质 tint 与自发光存盘读回必须**逐位相等**（`to_bits()` 完全一致）。
    #[test]
    fn material_tint_and_emissive_roundtrip_bitwise_exact() {
        let mut s = Scene::new();
        let e = s.spawn(None, Transform::from_translation(Vec3::new(1.25, 2.5, -3.75)));
        let tint_in = [0.12345679f32, 0.45678902f32, 0.8765432f32];
        let em_in = 3.1415927f32;
        s.set_tint(e, tint_in).unwrap();
        s.set_emissive(e, em_in).unwrap();

        let text = project_to_toml(&s).expect("导出工程");
        let mut loaded = Scene::new();
        apply_project_to(&mut loaded, &text).expect("读回工程");
        assert_eq!(loaded.len(), 1);
        let (back_id, _) = loaded.iter_alive().next().unwrap();
        let tint_out = loaded.tint_of(back_id).unwrap();
        let em_out = loaded.emissive_of(back_id).unwrap();

        for ch in 0..3 {
            assert_eq!(
                tint_out[ch].to_bits(),
                tint_in[ch].to_bits(),
                "通道 {ch} 必须逐位相等：got={:?} want={:?}",
                tint_out[ch],
                tint_in[ch]
            );
        }
        assert_eq!(
            em_out.to_bits(),
            em_in.to_bits(),
            "自发光强度必须逐位相等：got={em_out} want={em_in}"
        );

        let view = crate::engine::scene_view::SceneView::extract(&loaded);
        assert_eq!(view.len(), 1);
        let gain = 1.0 + em_in;
        assert_eq!(
            view.items[0].tint[0].to_bits(),
            (tint_in[0] * gain).to_bits()
        );
    }

    fn dump_hash(scene: &Scene) -> u64 {
        let joined = dump_lines(scene).join("\n");
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in joined.as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    /// 🔴 任务 2 失败守卫：缺失路径 / 坏 TOML / 版本不符必须报错，且**当前场景保持不变**。
    ///
    /// 反向验证：在 `apply_project_to` 里把 `let (fresh, _map) = project_from_toml(text)?;` 改成 `scene.clear(); let (fresh, _map) = project_from_toml(text)?;` ⇒ 失败后场景被清空，哈希断言红。
    #[test]
    fn project_load_is_fail_closed_and_preserves_scene_on_error() {
        let mut scene = Scene::new();
        let a = scene.spawn(None, Transform::from_translation(Vec3::new(2.0, 0.5, -1.0)));
        scene.set_tint(a, [0.9, 0.3, 0.1]).unwrap();
        scene.set_emissive(a, 2.5).unwrap();
        let before_hash = dump_hash(&scene);
        let before_len = scene.len();

        // 1) 路径不存在
        let err_missing = load_project_file(&mut scene, "/tmp/steel_front_nonexistent_proj_999.toml");
        assert!(err_missing.is_err(), "不存在的路径必须报错");
        assert_eq!(dump_hash(&scene), before_hash, "缺文件不能破坏原场景");
        assert_eq!(scene.len(), before_len);

        // 2) TOML 坏格式
        let err_bad = apply_project_to(&mut scene, "version = 1\n坏行没有等号\n");
        assert!(err_bad.is_err(), "坏 TOML 必须报错");
        assert_eq!(dump_hash(&scene), before_hash, "坏 TOML 不能破坏原场景");
        assert_eq!(scene.len(), before_len);

        // 3) 版本不符
        let wrong_ver = format!(
            "version = 2\n{}",
            to_toml(&scene).unwrap()
        );
        let err_ver = apply_project_to(&mut scene, &wrong_ver);
        assert!(
            matches!(err_ver, Err(SaveError::BadVersion(2))),
            "版本不符应报 BadVersion(2)，实际 {err_ver:?}"
        );
        assert_eq!(dump_hash(&scene), before_hash, "版本不符不能破坏原场景");

        // 4) 缺少版本号（把裸场景当工程加载也必须拒）
        let raw_scene = to_toml(&scene).unwrap();
        assert!(
            apply_project_to(&mut scene, &raw_scene).is_err(),
            "缺 version 的 TOML 必须报错"
        );
        assert_eq!(dump_hash(&scene), before_hash, "缺 version 不能破坏原场景");
    }

    /// 🔴 任务 1 太阳与变换往返：`sun` 与实体的位置/四元数经工程存盘读回**逐位相等**，
    /// 且改太阳角必须改变 `dump_lines` 哈希（即使场景内无实体）。
    ///
    /// 反向验证：在 `replace_scene_from` 里删掉 `scene.set_sun(fresh.sun());` ⇒ 读回后太阳角丢失，断言红。
    #[test]
    fn sun_and_transform_roundtrip_bitwise_exact_and_change_dump_hash() {
        let mut s = Scene::new();
        let h_empty_default = dump_hash(&s);
        let az_in = 45.67891f32;
        let el_in = 12.345679f32;
        s.set_sun(Some((az_in, el_in)));
        assert_ne!(
            dump_hash(&s),
            h_empty_default,
            "空场景改太阳角也必须改变 dump_lines 哈希（防编辑态自证失效）"
        );

        let yaw_in = 1.2345679f32;
        let tr_in = Transform {
            translation: Vec3::new(-12.375, 0.625, 34.125),
            rotation: glam::Quat::from_rotation_y(yaw_in),
            scale: Vec3::splat(1.5),
        };
        s.spawn(None, tr_in);
        let h_with_entity = dump_hash(&s);

        let toml = project_to_toml(&s).expect("导出含太阳角的工程");
        let mut loaded = Scene::new();
        apply_project_to(&mut loaded, &toml).expect("读回含太阳角的工程");

        let (az_out, el_out) = loaded.sun().expect("读回后应恢复场景级太阳角");
        assert_eq!(az_out.to_bits(), az_in.to_bits(), "方位角必须逐位相等");
        assert_eq!(el_out.to_bits(), el_in.to_bits(), "高度角必须逐位相等");
        assert_eq!(dump_hash(&loaded), h_with_entity, "读回后 dump_lines 哈希必须一致");

        let (_, tr_out) = loaded.iter_alive().next().expect("应读回 1 个实体");
        for i in 0..3 {
            assert_eq!(
                tr_out.translation[i].to_bits(),
                tr_in.translation[i].to_bits(),
                "平移分量 {i} 必须逐位相等"
            );
        }
        for i in 0..4 {
            assert_eq!(
                tr_out.rotation.to_array()[i].to_bits(),
                tr_in.rotation.to_array()[i].to_bits(),
                "旋转四元数分量 {i} 必须逐位相等"
            );
        }
    }

    /// 🔴 任务 2 多资产工程往返：同时摆 3 个不同 GLB 资产、各带位置/yaw/tint → 清场 → 读回，
    /// 实体数、资产路径、位置、yaw、tint 必须逐位恢复。
    #[test]
    fn custom_project_preserves_multi_asset_path_pos_yaw_and_tint_exact() {
        let mut s = Scene::new();
        let specs = [
            ("assets/props/building_tall.glb", Vec3::new(-8.0, 0.0, 12.0), 0.7853982f32, [0.9, 0.8, 0.7]),
            ("assets/props/building_block.glb", Vec3::new(10.0, 0.0, -6.0), 1.5707964f32, [0.6, 0.75, 0.9]),
            ("assets/props/barrel_metal.glb", Vec3::new(0.0, 0.0, 2.5), 0.35f32, [0.95, 0.25, 0.15]),
        ];
        for (mesh, pos, yaw, tint) in specs {
            let id = s.spawn(
                None,
                Transform {
                    translation: pos,
                    rotation: glam::Quat::from_rotation_y(yaw),
                    scale: Vec3::ONE,
                },
            );
            s.set_mesh(id, Some(mesh.to_string())).unwrap();
            s.set_tint(id, tint).unwrap();
        }
        let saved = project_to_toml(&s).unwrap();
        s.clear();
        assert_eq!(s.len(), 0);

        let report = apply_project_validated(&mut s, &saved, validate_glb_asset).unwrap();
        assert_eq!(report.loaded, 3);
        assert_eq!(report.rejected_assets, 0);

        let got: Vec<_> = s.iter_alive().collect();
        assert_eq!(got.len(), 3);
        for (idx, (want_mesh, want_pos, want_yaw, want_tint)) in specs.iter().enumerate() {
            let (id, tr) = got[idx];
            assert_eq!(s.mesh_of(id).as_deref(), Some(*want_mesh));
            assert_eq!(tr.translation, *want_pos);
            assert_eq!(
                tr.rotation.to_array().map(f32::to_bits),
                glam::Quat::from_rotation_y(*want_yaw).to_array().map(f32::to_bits)
            );
            assert_eq!(
                s.tint_of(id).unwrap().map(f32::to_bits),
                want_tint.map(f32::to_bits)
            );
        }
    }

    /// 🔴 任务 2 坏资产 fail-closed：缺失/不可读 GLB 只跳过该实体并明确报错+计数，好实体照常加载。
    ///
    /// 反向验证：在 `apply_project_validated` 里把 `report.rejected_assets += 1;` 与 `report.errors.push(...)` 删掉（变成静默丢弃） ⇒ rejected_assets==1 与 errors 非空断言红。
    #[test]
    fn bad_asset_in_project_reports_explicit_error_and_skips_only_broken_entity() {
        let mut s = Scene::new();
        let good = s.spawn(None, Transform::from_translation(Vec3::new(1.0, 0.0, 2.0)));
        s.set_mesh(good, Some("assets/props/barrel_metal.glb".to_string()))
            .unwrap();
        let bad = s.spawn(None, Transform::from_translation(Vec3::new(5.0, 0.0, 6.0)));
        s.set_mesh(bad, Some("assets/props/not_exist_999.glb".to_string()))
            .unwrap();
        let toml = project_to_toml(&s).unwrap();

        let mut target = Scene::new();
        let report = apply_project_validated(&mut target, &toml, validate_glb_asset).unwrap();
        assert_eq!(report.loaded, 1, "有效资产实体应正常加载");
        assert_eq!(report.rejected_assets, 1, "必须显式计数拒绝的坏资产");
        assert!(
            !report.errors.is_empty() && report.errors[0].contains("not_exist_999"),
            "必须保留包含坏资产路径的明确错误：{:?}",
            report.errors
        );
        let remaining: Vec<_> = target.iter_alive().map(|(id, _)| target.mesh_of(id)).collect();
        assert_eq!(remaining, vec![Some("assets/props/barrel_metal.glb".to_string())]);
    }

    #[test]
    fn minimal_project_fixture_loads_all_four_real_assets_cleanly() {
        let mut s = Scene::new();
        let rep = load_project_validated(&mut s, "tools/fixtures/minimal_project.toml")
            .expect("最小工程固件必须能加载并校验通过");
        assert_eq!(rep.loaded, 4);
        assert_eq!(rep.rejected_assets, 0, "错误：{:?}", rep.errors);
        assert_eq!(s.sun(), Some((55.0, 22.0)));
    }

    #[test]
    fn asset_import_validation_rejects_zero_faces_oversized_verts_and_outside_paths() {
        let cwd = std::env::current_dir().unwrap();
        assert!(
            normalize_repo_asset_path_with_root("../escape.glb", &cwd).is_err(),
            "越出仓库的相对路径必须拒绝"
        );
        let rel = normalize_repo_asset_path_with_root(
            &cwd.join("assets/props/barrel_metal.glb").to_string_lossy(),
            &cwd,
        )
        .unwrap();
        assert_eq!(rel, "assets/props/barrel_metal.glb");

        // 0 面片（< 3 索引）必须被拒绝
        let bytes = std::fs::read("assets/props/barrel_metal.glb").unwrap();
        let report = validate_and_inspect_glb_bytes("assets/props/barrel_metal.glb".into(), &bytes)
            .expect("barrel_metal.glb 必须校验通过");
        assert_eq!(report.vertices, 654);
        assert_eq!(report.faces * 3, report.indices);

        // 构造一个 0 索引 GLB 与一个非 GLB 字节流，确保都会明确返回 Err
        assert!(validate_and_inspect_glb_bytes("bad.glb".into(), b"not-a-glb").is_err());
        let json = r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36},{"buffer":0,"byteOffset":0,"byteLength":0}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]},{"bufferView":1,"componentType":5123,"count":0,"type":"SCALAR"}],"meshes":[{"primitives":[{"attributes":{"POSITION":0},"indices":1}]}]}"#;
        let mut j = json.as_bytes().to_vec();
        while j.len() % 4 != 0 {
            j.push(b' ');
        }
        let bin = vec![0u8; 36];
        let total = 12 + 8 + j.len() + 8 + bin.len();
        let mut glb_zero_faces = Vec::new();
        glb_zero_faces.extend_from_slice(b"glTF");
        glb_zero_faces.extend_from_slice(&2u32.to_le_bytes());
        glb_zero_faces.extend_from_slice(&(total as u32).to_le_bytes());
        glb_zero_faces.extend_from_slice(&(j.len() as u32).to_le_bytes());
        glb_zero_faces.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
        glb_zero_faces.extend_from_slice(&j);
        glb_zero_faces.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb_zero_faces.extend_from_slice(&0x004E4942u32.to_le_bytes());
        glb_zero_faces.extend_from_slice(&bin);
        assert!(
            validate_and_inspect_glb_bytes("zero_faces.glb".into(), &glb_zero_faces).is_err(),
            "无三角面片的 GLB 必须被拒绝"
        );
        let too_many = crate::engine::assets::ImportedMesh {
            verts: vec![[0.0; 11]; MAX_IMPORT_VERTS + 1],
            indices: vec![0, 1, 2],
            base_color: [1.0, 1.0, 1.0],
        };
        assert!(
            validate_imported_mesh("oversized.glb", &too_many).is_err(),
            "超过顶点上限的网格必须被拒绝"
        );
    }

    #[test]
    fn sha256_hex_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn export_project_rejects_basename_conflict_without_leaving_staging_files() {
        let base = std::env::temp_dir().join(format!(
            "rv3d_b9_conflict_parent_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let dest = base.join("bundle_out");

        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(None, Transform::from_translation(Vec3::X));
        s.set_mesh(a, Some("assets/dir_a/crate.glb".to_string())).unwrap();
        s.set_mesh(b, Some("assets/dir_b/crate.glb".to_string())).unwrap();

        let err = export_project(&s, &dest.to_string_lossy(), false, 55)
            .expect_err("不同目录同名资产必须报错拒绝");
        assert!(err.contains("同名冲突"), "错误信息应点明同名冲突：{err}");
        assert!(!dest.exists(), "失败后绝不能留下半成品目标目录");
        let leftovers: Vec<_> = std::fs::read_dir(&base)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(leftovers.is_empty(), "失败后不能残留暂存目录：{leftovers:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 🔴 第 28 批（E3 工具化：存盘原子性）：`write_file_atomic` 走「临时文件 + rename」，
    /// 失败要清理临时文件且**不动旧文件**；`scene.save` / `project.save` / `asset.list --csv`
    /// 三处存盘命令都必须接到它（不许再直接 `std::fs::write` 覆盖旧工程）。
    ///
    /// 反向验证：把 `scene_io.rs` 里 `if true { // atomic_tmp_cleanup` 改成 `if false {`
    /// ⇒ rename 失败后临时文件残留，本判据红。
    #[test]
    fn atomic_save_helper_writes_via_tmp_cleans_up_and_preserves_old_file() {
        let dir = std::env::temp_dir().join(format!("rv3d_b28_atomic_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("scene.toml");
        let names = || -> Vec<String> {
            let mut v: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        // 1) 首次写：内容落地，不留临时文件
        write_file_atomic(&target, b"first").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"first");
        assert_eq!(names(), vec!["scene.toml".to_string()], "原子写不得留下临时文件");
        // 2) 覆盖：内容替换，仍无残留
        write_file_atomic(&target, b"second").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert_eq!(names(), vec!["scene.toml".to_string()]);
        // 3) rename 失败（目标是目录）⇒ Err 且临时文件被清理
        let blocker = dir.join("blocked");
        std::fs::create_dir_all(&blocker).unwrap();
        assert!(write_file_atomic(&blocker, b"x").is_err(), "目标是目录必须失败");
        assert_eq!(
            names(),
            vec!["blocked".to_string(), "scene.toml".to_string()],
            "失败路径必须清理临时文件"
        );
        // 4) 只读目录：写失败、旧文件原样、无残留（root 下 chmod 不生效则自动跳过这一段）
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro = dir.join("ro");
            std::fs::create_dir_all(&ro).unwrap();
            let keep = ro.join("keep.toml");
            std::fs::write(&keep, b"old").unwrap();
            let mut perm = std::fs::metadata(&ro).unwrap().permissions();
            perm.set_mode(0o555);
            std::fs::set_permissions(&ro, perm).unwrap();
            // 自检：环境真的拦住了写（root 绕过权限 ⇒ 这段跳过，不把环境差异当结论）
            if std::fs::write(ro.join(".probe"), b"x").is_err() {
                assert!(write_file_atomic(&keep, b"new").is_err(), "只读目录里的原子写必须失败");
                assert_eq!(std::fs::read(&keep).unwrap(), b"old", "失败时旧文件必须原样保留");
                let mut left: Vec<String> = std::fs::read_dir(&ro)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                left.sort();
                assert_eq!(left, vec!["keep.toml".to_string()], "失败不得留下临时文件：{left:?}");
            }
            let mut perm = std::fs::metadata(&ro).unwrap().permissions();
            perm.set_mode(0o755);
            std::fs::set_permissions(&ro, perm).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);

        // 5) 三条存盘命令都接线到原子写（结构扫描）
        let plugin = include_str!("plugin.rs");
        for cmd in ["\"scene.save\"", "\"project.save\"", "\"asset.list\""] {
            let at = plugin
                .find(cmd)
                .unwrap_or_else(|| panic!("plugin.rs 里找不到 {cmd} 的定义"));
            let seg = &plugin[at..at + 2600.min(plugin.len() - at)];
            let next = seg[8..].find("reg.add_command(").map(|i| i + 8).unwrap_or(seg.len());
            let body = &seg[..next];
            assert!(
                body.contains("write_file_atomic("),
                "{cmd} 必须走 write_file_atomic（不许直接 std::fs::write 覆盖旧文件）"
            );
            assert!(
                !body.contains("std::fs::write(") || cmd == "\"asset.list\"",
                "{cmd} 里出现了直接 std::fs::write（原子写已被绕过）"
            );
        }
    }

}
