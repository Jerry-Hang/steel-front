//! GLB 世界道具：命名网格集合 + 由网格实测包围盒推导的碰撞足迹。
//!
//! ## 为什么不再有 props.toml 清单
//! `assets.rs` 的模块头原本写着「摆放：assets/props.toml」。这里刻意不做清单：
//! 清单要重复记一遍尺寸和碰撞盒，而这两样**从已加载的网格本身就能量出来**。多写一份
//! 数据就多一条会脱同步的路——资产在 `tools/blender/gen_props.py` 里改个高度，清单就会
//! 悄悄说谎，而没人会去核对它。所以尺寸、底面原点、足迹一律实测。
//!
//! ## 摆放数据从哪来
//! 由 `engine::city` 的街区生成器产出 [`PropPlacement`] 列表（位置/朝向/缩放），
//! 与地图布局同源，不落盘。
//!
//! ## 碰撞
//! 物理与导航只认 AABB（见 `game::MapObstacle`）。旋转盒的轴对齐包围盒有精确闭式解
//! （半宽 = |cosθ|·hw + |sinθ|·hd），所以任意朝向都能给出**准确**而非保守的碰撞盒，
//! 不需要把 yaw 强行量化到 90°。

use crate::engine::assets::ImportedMesh;

/// 单个道具网格 + 实测包围盒（米，Y 向上，原点在底面中心）。
#[derive(Debug, Clone)]
pub struct PropMesh {
    pub name: String,
    pub verts: Vec<[f32; 11]>,
    pub indices: Vec<u32>,
    /// 包围盒最小角 (x, y, z)
    pub min: [f32; 3],
    /// 包围盒最大角 (x, y, z)
    pub max: [f32; 3],
}

/// 道具 GLB **没有 NORMAL 属性**（`weld_props.py` 的合并流程把它们丢了，2026-10-21 实测：
/// 全部 assets/props/*.glb 只有 POSITION/COLOR_0/TEXCOORD_0）。没有顶点法线时，片元只能
/// 用屏幕导数面法线 ⇒ **每个三角面一个法线**，曲面（树冠/车壳）看起来全是棱角。
///
/// 这里按**位置平均**生成平滑法线：把共享顶点的所有面法线（面积加权）累加后归一化。
/// 对凸曲面（树冠 ico、车壳）这是正确的平滑；对 90° 硬边（箱子/楼体）会在棱上形成
/// 45° 法线 → 视觉上是轻微的"倒角"，比整面死平更接近真实建筑（真实混凝土也有小倒角）。
/// **已有法线的资产（枪/士兵若带 NORMAL）原样保留**，不覆盖。
pub(crate) fn ensure_smooth_normals(verts: &mut [[f32; 11]], indices: &[u32]) {
    // 🧪 2026-11-07 实验：**忽略资产自带法线，一律按位置重算**。
    // 起因：路灯杆/楼体上有"上深下浅"的水平硬分界，且 base-only 时消失 ⇒ 问题在法线。
    // GLB 自带的法线在 UV/材质接缝处是**分裂**的（同一位置两三份、朝向各不相同），
    // 于是接缝那一圈光照突变。按位置合并后重算就能抹平。
    if indices.len() < 3 {
        return;
    }
    let mut acc = vec![[0.0f32; 3]; verts.len()];
    for tri in indices.chunks_exact(3) {
        let (a, b, c) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        if a >= verts.len() || b >= verts.len() || c >= verts.len() {
            return; // 坏索引：不生成，交给既有判据报错
        }
        let p = |i: usize| [verts[i][0], verts[i][1], verts[i][2]];
        let (pa, pb, pc) = (p(a), p(b), p(c));
        let u = [pb[0] - pa[0], pb[1] - pa[1], pb[2] - pa[2]];
        let v = [pc[0] - pa[0], pc[1] - pa[1], pc[2] - pa[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        // 面积加权（叉积模长 ∝ 三角形面积的两倍）⇒ 大面主导，小碎面不污染
        for i in [a, b, c] {
            acc[i][0] += n[0];
            acc[i][1] += n[1];
            acc[i][2] += n[2];
        }
    }
    // 🔴 **按位置合并接缝两侧的顶点**（2026-11-07 定位到的大问题）：
    // GLB 导出器会在 UV/材质接缝处**复制顶点**（同一个位置出现两三个顶点下标）。
    // 只按下标累积法线 ⇒ 接缝两侧各算各的，法线在那一圈**突然翻向** ⇒ 光照出现一条
    // **水平的硬分界**。玩家看到的就是"上半截深、下半截浅，分界随视角移动"——
    // 其实那条线固定在**世界高度**上（同一件资产同一圈），只是转视角时它在屏幕上跑。
    // 修法：把"位置量化到 1mm 后相同"的顶点法线取平均，再写回每一个副本。
    {
        use std::collections::HashMap;
        let mut key_of: Vec<(i64, i64, i64)> = Vec::with_capacity(verts.len());
        let mut group: HashMap<(i64, i64, i64), [f32; 3]> = HashMap::new();
        for (i, v) in verts.iter().enumerate() {
            let k = (
                (v[0] as f64 * 1000.0).round() as i64,
                (v[1] as f64 * 1000.0).round() as i64,
                (v[2] as f64 * 1000.0).round() as i64,
            );
            key_of.push(k);
            let e = group.entry(k).or_insert([0.0; 3]);
            e[0] += acc[i][0];
            e[1] += acc[i][1];
            e[2] += acc[i][2];
        }
        // 🔴 **只合并"朝向接近"的那些**（2026-11-07 补）：单纯按位置平均会把立方体的硬边
        // 也磨圆（楼角变圆角）。判据：待并法线与该位置"主法线"夹角 < 50° 才合并；
        // 超过就保留自己的法线 ⇒ 硬边保持锐利，UV/材质接缝（朝向几乎一致）被抹平。
        const COS_LIMIT: f32 = 0.643; // cos(50°)
        let mut mains: HashMap<(i64, i64, i64), [f32; 3]> = HashMap::new();
        for (i, k) in key_of.iter().enumerate() {
            let n = acc[i];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len <= 1e-12 {
                continue;
            }
            let u = [n[0] / len, n[1] / len, n[2] / len];
            mains
                .entry(*k)
                .and_modify(|m| {
                    // 与已有主法线夹角过大 ⇒ 视为另一侧的硬边，不参与合并
                    if m[0] * u[0] + m[1] * u[1] + m[2] * u[2] > COS_LIMIT {
                        m[0] += u[0];
                        m[1] += u[1];
                        m[2] += u[2];
                    }
                })
                .or_insert(u);
        }
        for (i, k) in key_of.iter().enumerate() {
            let n = acc[i];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            if len <= 1e-12 {
                continue;
            }
            let u = [n[0] / len, n[1] / len, n[2] / len];
            if let Some(m) = mains.get(k) {
                if m[0] * u[0] + m[1] * u[1] + m[2] * u[2] > COS_LIMIT {
                    acc[i] = *m;
                }
            }
        }
    }
    for (v, n) in verts.iter_mut().zip(acc.iter()) {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len > 1e-12 {
            v[3] = n[0] / len;
            v[4] = n[1] / len;
            v[5] = n[2] / len;
        } else {
            v[3] = 0.0;
            v[4] = 1.0;
            v[5] = 0.0;
        }
    }
}

impl PropMesh {
    fn from_imported(name: &str, m: &ImportedMesh) -> Self {
        let mut mesh = PropMesh {
            name: name.to_string(),
            verts: m.verts.clone(),
            indices: m.indices.clone(),
            min: [0.0; 3],
            max: [0.0; 3],
        };
        if m.verts.is_empty() {
            return mesh;
        }
        mesh.min = m.verts[0][..3].try_into().unwrap();
        mesh.max = mesh.min;
        for v in &m.verts {
            for k in 0..3 {
                mesh.min[k] = mesh.min[k].min(v[k]);
                mesh.max[k] = mesh.max[k].max(v[k]);
            }
        }
        mesh
    }

    /// 未旋转时的水平半足迹 (half_x, half_z)。
    pub fn half_footprint(&self) -> (f32, f32) {
        (
            (self.max[0] - self.min[0]) * 0.5,
            (self.max[2] - self.min[2]) * 0.5,
        )
    }

    /// 网格竖直总高（米，未缩放）。
    ///
    /// `#[cfg(test)]`：生产几何不读它（烘焙直接用逐顶点 y）。它守着的是
    /// `prop_meshes_follow_the_meter_and_base_origin_rules`——资产要是没按米制建模、
    /// 或原点不在底面，靠这条测试而不是靠肉眼看截图发现。
    #[cfg(test)]
    pub fn height(&self) -> f32 {
        self.max[1] - self.min[1]
    }
}

/// 一套道具网格，按名字排序加载，保证多次运行顺序一致（实例槽位依赖下标）。
#[derive(Debug, Default, Clone)]
pub struct PropSet {
    pub meshes: Vec<PropMesh>,
    /// **LOD1（低模）网格**（2026-10-31）：文件名约定 `<base>_lod1.glb`，`name` 存去掉后缀的基名。
    /// 它们**不进 `CONTRACT_SIZES`**（尺寸契约只约束可见那一档；低模只是同一件东西的简化版，
    /// 占地应与整模一致 —— 目前**无自动化守卫**；`lod_bins_align_with_full_bins` 只验分桶顺序）。
    pub lod1: Vec<PropMesh>,
    /// **LOD2（更远一档）**：约定 `<base>_lod2.glb`。没有就回退 `lod1`，再没有回退整模 ——
    /// 于是"只有两档资产"的件在三档管线下行为与两档一致。
    pub lod2: Vec<PropMesh>,
}

impl PropSet {
    /// 扫描目录加载全部 `.glb`。名字取文件名（去扩展名）。排序后返回，使下标稳定。
    pub fn load_dir(dir: &str) -> Result<Self, String> {
        Self::load_from(crate::engine::asset_source::global(), dir)
    }

    /// **从指定来源加载**（2026-11-10，架构改造）：与 `load_dir` 的唯一差别是不再依赖全局单例。
    ///
    /// 为什么值得单独开一个入口：
    /// 1. **可测**：测试可以塞一个 `MemSource`（= Android 那条路径的替身）跑完整加载流程，
    ///    而不需要往全局 `OnceLock` 里装东西（那个只能装一次，测试之间会互相污染）；
    /// 2. **可替换**：将来接 `AAssetManager`/网络包/加密包时，调用方直接传实现，不用改这里；
    /// 3. 依赖方向变清晰：这个函数只认 `AssetSource`，不再碰 `global()`。
    pub fn load_from(
        src: &dyn crate::engine::asset_source::AssetSource,
        dir: &str,
    ) -> Result<Self, String> {
        let mut found: Vec<(String, ImportedMesh)> = Vec::new();
        let mut found_lod: Vec<(String, ImportedMesh)> = Vec::new();
        let mut found_lod2: Vec<(String, ImportedMesh)> = Vec::new();
        // 🔴 **这个函数在 Android 上仍然不可用，而且只修一半没有意义**（2026-10-15）：
        // 外部复核指出第 3 条「资产加载漏走 `asset_source`」，这里**确实**没走；
        // 但 `AssetSource` 这个 trait **只有 `read` / `read_to_string` / `exists`，
        // 没有目录列举** ⇒ 就算把下面的 `std::fs::read` 换成抽象层，
        // **这一句 `read_dir` 在 Android 上照样先失败**（`AAssetManager` 要用
        // `AAssetDir`），`load_dir` 还是整体 Err ⇒ `prop_set = None` ⇒ 道具全无。
        // ⇒ 只改读取是**治标**，所以这里**如实标注为已知缺口**、不假装修好了。
        // 要真修需要给 trait 加一个目录列举方法（`FsSource` 用 `read_dir`、
        // `MemSource` 按前缀筛、Android 用 `AAssetDir`）—— 那是独立的一件事。
        // 🔴 走 `AssetSource`（2026-11-10）：原来这里直接 `std::fs::read_dir` + `std::fs::read`，
        // 于是 **Android 上必然失败**（`AAssetManager` 不走 std::fs）⇒ 道具全无。
        // 现在列举与读取都经过抽象层：桌面 = FsSource，内存 = MemSource，Android 见该模块注释。
        let entries = src.list_dir(dir)?;
        for path in entries {
            if std::path::Path::new(&path).extension().and_then(|s| s.to_str()) != Some("glb") {
                continue;
            }
            let stem = std::path::Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unnamed")
                .to_string();
            let bytes = src.read(&path)?;
            let mut m = crate::engine::assets::parse_glb(&bytes)
                .map_err(|err| format!("{path} 解析失败: {err}"))?;
            if m.verts.is_empty() || m.indices.is_empty() {
                return Err(format!("{path} 是空网格"));
            }
              // 贴图图集（2026-11-26）：模型带内嵌贴图时，把 UV 落进它在图集里的那一格。
              //
              // 🔴 默认不动（RV3D_PROP_ATLAS_PACKED 未设 ⇒ 行为与上一版逐字节一致）：
              // 图集 PNG 只有跑过 asset.atlas_pack 之后才有内容；否则它是纯白图，
              // 而"有 UV 就采样"会让这些件被整体提亮 1.765 倍 —— 那是可见的颜色回归。
              if crate::syscfg::flag("RV3D_PROP_ATLAS_PACKED") {
                  if let Ok(texs) = crate::engine::asset_texture::parse_glb_textures(&bytes) {
                      let has_tex = !texs.is_empty();
                      let has_uv = crate::engine::tex_atlas::glb_has_texcoord(&bytes);
                      if let Some(cell) = crate::engine::tex_atlas::apply_prop_atlas_uvs(
                          &stem, has_uv, has_tex, &mut m.verts,
                      ) {
                          log::info!("props: {stem} 贴图落到图集第 {cell} 格");
                      }
                  }
              }
            // `_lod1` 后缀的件进 LOD 表（基名去掉后缀），其余照旧进主表。
            if let Some(base) = stem.strip_suffix("_lod2") {
                found_lod2.push((base.to_string(), m));
            } else if let Some(base) = stem.strip_suffix("_lod1") {
                found_lod.push((base.to_string(), m));
            } else {
                found.push((stem, m));
            }
        }
        // 稳定顺序：同名文件在不同文件系统上的枚举顺序不保证一致，而实例下标要用它
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let meshes = found
            .iter()
            .map(|(n, m)| {
                let mut m = m.clone();
                ensure_smooth_normals(&mut m.verts, &m.indices);
                PropMesh::from_imported(n, &m)
            })
            .collect();
        found_lod.sort_by(|a, b| a.0.cmp(&b.0));
        let lod1 = found_lod
            .iter()
            .map(|(n, m)| {
                let mut m = m.clone();
                ensure_smooth_normals(&mut m.verts, &m.indices);
                PropMesh::from_imported(n, &m)
            })
            .collect();
        found_lod2.sort_by(|a, b| a.0.cmp(&b.0));
        let lod2 = found_lod2
            .iter()
            .map(|(n, m)| {
                let mut m = m.clone();
                ensure_smooth_normals(&mut m.verts, &m.indices);
                PropMesh::from_imported(n, &m)
            })
            .collect();
        Ok(PropSet { meshes, lod1, lod2 })
    }

    pub fn len(&self) -> usize {
        self.meshes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// 解析并校验热重载用 GLB 字节流（失败不触碰现有套件）。
    fn parse_and_validate_reload_mesh(
        key_or_path: &str,
        bytes: &[u8],
    ) -> Result<ImportedMesh, String> {
        let mut m = crate::engine::assets::parse_glb(bytes)?;
        crate::engine::scene_io::validate_imported_mesh(key_or_path, &m)?;
        ensure_smooth_normals(&mut m.verts, &m.indices);
        Self::sanitize_mesh_degenerate_uv(&mut m.verts);
        Ok(m)
    }

    /// 热重载单个网格的 GLB 字节流；校验成功才原位替换并保留原下标，失败保持旧网格完整不变。
    pub fn reload_mesh_from_bytes(
        &mut self,
        key_or_path: &str,
        bytes: &[u8],
    ) -> Result<(usize, usize), String> {
        let m = match Self::parse_and_validate_reload_mesh(key_or_path, bytes) {
            Ok(m) => m,
            Err(e) => return Err(format!("热重载校验失败：{e}")),
        };
        let mut new_mesh = PropMesh::from_imported(key_or_path, &m);
        let verts_len = new_mesh.verts.len();
        let indices_len = new_mesh.indices.len();
        let stem = Self::asset_stem(key_or_path);
        if let Some(idx) = self.index_of(key_or_path).or_else(|| self.index_of(stem)) {
            new_mesh.name = self.meshes[idx].name.clone();
            self.meshes[idx] = new_mesh;
        } else {
            self.meshes.push(new_mesh);
        }
        // 热重载生效后清掉同 stem 旧版低模缓存，确保远近距离统一显示新版几何
        self.lod1.retain(|lm| lm.name != stem);
        self.lod2.retain(|lm| lm.name != stem);
        Ok((verts_len, indices_len))
    }

    /// 按路径与工程基准目录读取磁盘 GLB 并安全热重载，失败保持旧网格不变。
    pub fn reload_mesh_with_base(
        &mut self,
        path: &str,
        base_dir: Option<&std::path::Path>,
    ) -> Result<(usize, usize), String> {
        let bytes = crate::engine::asset_source::read_with_project_base(base_dir, path)?;
        self.reload_mesh_from_bytes(path, &bytes)
    }

    /// 按路径或基准目录补充导入非骨骼 GLB（仅按精确路径名注册一次）。
    pub(crate) fn ensure_imported_mesh_with_base(
        &mut self,
        path: &str,
        base_dir: Option<&std::path::Path>,
    ) -> bool {
        if self.index_of(path).is_some() {
            return true;
        }
        let stem = Self::asset_stem(path);
        if self.index_of(stem).is_some() {
            return true;
        }
        let Some(bytes) = crate::engine::asset_source::read_with_project_base(base_dir, path).ok() else {
            return false;
        };
        let Ok(mut m) = crate::engine::assets::parse_glb(&bytes) else {
            return false;
        };
        if m.verts.is_empty() || m.indices.is_empty() {
            return false;
        }
        ensure_smooth_normals(&mut m.verts, &m.indices);
        Self::sanitize_mesh_degenerate_uv(&mut m.verts);
        self.meshes.push(PropMesh::from_imported(path, &m));
        true
    }

    fn sanitize_mesh_degenerate_uv(verts: &mut [[f32; 11]]) -> bool {
        if verts.is_empty() {
            return false;
        }
        let mut u0 = f32::MAX;
        let mut u1 = f32::MIN;
        let mut v0 = f32::MAX;
        let mut v1 = f32::MIN;
        for v in verts.iter() {
            u0 = u0.min(v[6]);
            u1 = u1.max(v[6]);
            v0 = v0.min(v[7]);
            v1 = v1.max(v[7]);
        }
        if (u1 - u0) > 1e-3 || (v1 - v0) > 1e-3 {
            return false;
        }
        for v in verts.iter_mut() {
            v[6] = 0.0;
            v[7] = 0.0;
        }
        true
    }

    pub fn get(&self, i: usize) -> Option<&PropMesh> {
        self.meshes.get(i)
    }

    /// **退化 UV 处置**（2026-11-01 玩家实测）：UV 包围盒退化成一点（全部顶点同一个
    /// `(u,v)`）时，该件整片都采样图集里**同一格** —— 实测 `utility_pole.glb` 的 UV 是常数
    /// `(0.50, 0.50)`（= 隔离墩那一格），于是 3.4×0.61×8.0 m 的杆子被涂成混凝土色，
    /// 玩家看到的是"来路不明的圆柱或柱子"。
    ///
    /// 处置：把这类 UV **清零**。片元里 `length(input.uv) > 1e-4` 的校验会因此跳过图集采样，
    /// 退回顶点色（顶点色本来就是烘好的正确颜色）；有正常 UV 的件完全不受影响。
    ///
    /// 返回被处置的件数（供调用方打一行日志，免得"悄悄改行为"）。
    pub fn sanitize_degenerate_uv(&mut self) -> usize {
        let mut cleaned = 0;
        for m in &mut self.meshes {
            if Self::sanitize_mesh_degenerate_uv(&mut m.verts) {
                cleaned += 1;
            }
        }
        cleaned
    }

    /// 取某件的低模（没有返回 `None`，调用方回退整模）。
    pub fn lod1_of(&self, base: &str) -> Option<&PropMesh> {
        self.lod1.iter().find(|m| m.name == base)
    }

    /// 取更远一档（`_lod2`），没有则回退 `_lod1`，再没有回退 `None`（调用方用整模）。
    pub fn lod2_of(&self, base: &str) -> Option<&PropMesh> {
        self.lod2
            .iter()
            .find(|m| m.name == base)
            .or_else(|| self.lod1_of(base))
    }

    /// 从资产路径取"网格名"：去掉目录与扩展名。
    ///
    /// `PropSet` 的 `PropMesh::name` 是**裸文件名去扩展名**（`barrel_metal`），
    /// 而场景里存的是 `assets/props/barrel_metal.glb`。这两者必须能对上，
    /// 否则实例化出来的模型永远找不到网格（会静默画成方块）。
    pub fn asset_stem(path: &str) -> &str {
        let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
        file.strip_suffix(".glb")
            .or_else(|| file.strip_suffix(".GLB"))
            .unwrap_or(file)
    }

    pub fn index_of(&self, name: &str) -> Option<usize> {
        self.meshes.iter().position(|m| m.name == name)
    }
}

/// 🔴 **编译期资产尺寸契约**（2026-10-20，第 13 批复核第 7 条）：
/// `(名字, 宽, 深, 高)`，单位米，**顺序 = `load_dir` 的稳定排序（按名字）**。
///
/// ## 为什么要有这张表
/// `city.rs` 的碰撞几何原来**依赖"资产是否加载成功"**：桌面端用资产实测包围盒算碰撞，
/// 而 Android/缺资产环境走程序化回退、生成完全不同的 `LevelMap::obstacles`
/// ⇒ 同一张地图在两个平台上的物理/A*/出生点全不一样（模块文档却写着
/// 「缺资产的后果必须是'画面旧一点'」）。
///
/// 现在：城市生成**一律用本表做尺寸决策**（[`PropSet::contract`]），
/// 有资产时只决定"画 GLB 还是画程序化盒"。
///
/// ## 维护
/// `contract_matches_loaded_assets` 会在有资产时逐件比对（1mm 容差）；
/// 资产改了尺寸而这里没跟 ⇒ 测试当场红。
pub const CONTRACT_SIZES: &[(&str, f32, f32, f32)] = &[
    ("barrel_metal", 0.599, 0.604, 0.881),
    ("barrier", 1.506, 0.623, 0.811),
    ("barrier2", 1.139, 0.320, 0.809),
    ("barrier_hesco", 1.100, 1.100, 1.100),
    ("barrier_jersey", 3.020, 0.600, 0.840),
    ("bench", 1.247, 0.539, 0.953),
    ("building_block", 14.140, 11.065, 10.390),
    ("building_corner", 11.140, 11.065, 10.390),
    ("building_shed", 13.140, 9.065, 6.990),
    ("building_tall", 12.140, 10.065, 13.790),
    ("building_wide", 18.140, 10.065, 10.390),
    ("bush_real", 0.929, 1.005, 1.200),
    ("capture_flag", 1.550, 0.260, 1.400),
    ("capture_point", 5.913, 5.913, 6.640),
    ("car_wreck", 4.697, 1.927, 1.516),
    ("container_20ft", 6.148, 2.538, 2.634),
    ("container_green", 6.148, 2.538, 2.634),
    ("container_navy", 6.148, 2.538, 2.634),
    ("crate_military", 1.816, 0.976, 0.300),
    // 带内嵌贴图的活样本（2026-11-26）：贴图链路要有一件真资产才看得见效果。
    ("crate_textured", 0.800, 0.800, 0.808),
    ("crate_wood", 0.665, 0.665, 0.640),
    ("downtown_large", 20.644, 16.645, 28.000),
    ("downtown_medium", 15.056, 13.056, 25.009),
    ("downtown_small", 12.460, 14.536, 17.026),
    ("fence_chainlink", 3.090, 1.646, 2.552),
    ("fence_wire", 4.132, 2.330, 1.753),
    ("panel_block", 20.640, 12.640, 17.325),
    ("rubble_pile", 2.715, 2.352, 0.939),
    ("sandbag_wall", 2.400, 0.700, 0.900),
    ("street_lamp", 0.905, 0.496, 4.977),
    ("tent", 2.968, 2.966, 2.600),
    ("trash_can", 1.864, 0.583, 0.950),
    ("tree_oak", 5.540, 5.365, 7.708),
    ("utility_box", 0.627, 0.521, 1.350),
    ("utility_pole", 3.400, 0.610, 8.000),
    ("wall_brick", 4.120, 0.400, 1.810),
    ("watchtower", 1.570, 1.854, 4.200),
];

impl PropSet {
    /// 由编译期契约表构造的"决策集"：**只有名字与包围盒**，没有顶点。
    ///
    /// `city.rs` 用它决定"会摆哪件、缩放多少、碰撞多大"——与资产是否加载无关，
    /// 因此有/无资产两条路径的碰撞表逐字节一致。
    pub fn contract() -> Self {
        let meshes = CONTRACT_SIZES
            .iter()
            .map(|&(name, w, d, h)| PropMesh {
                name: name.to_string(),
                verts: Vec::new(),
                indices: Vec::new(),
                // 与 `PropMesh::from_imported` 同口径：原点在底面中心
                min: [-w * 0.5, 0.0, -d * 0.5],
                max: [w * 0.5, h, d * 0.5],
            })
            .collect();
        PropSet { meshes, lod1: Vec::new(), lod2: Vec::new() }
    }
}

/// 一次道具摆放。`mesh` 是 [`PropSet`] 下标。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropPlacement {
    pub mesh: usize,
    pub x: f32,
    /// 抬升量（米，相对地形表面）。落地件为 0；堆叠件（第二层集装箱）与需要沿坡
    /// 面抬高的件用它。建模约定原点在底面，所以这里就是"底面离地多高"。
    pub y: f32,
    pub z: f32,
    /// 绕竖直轴旋转（弧度）
    pub yaw: f32,
    /// 等比缩放（1.0 = 建模时的真实米制尺寸）
    pub scale: f32,
    /// 是否进刚体表/导航网格。false = 只画不挡（装饰件），沿用 city.rs 的结构/装饰分表纪律。
    ///
    /// ⚠ **目前是个空转字段**：`city.rs` 的 `prop()` / `prop_y()` 一律传 `false`，
    /// 而且没有任何读取方。GLB 建筑的碰撞不走它——建筑另外压了一个
    /// `Shape::None` 的隐形盒核（见 `city.rs::building`）。2026-09-08 删掉了与此配套
    /// 却从未接上的 `is_solid_prop()` 及其测试；真要按件分刚体时，接缝在这里。
    pub solid: bool,
    /// 可选显式颜色调制；`None` 时走程序化变化 `placement_tint`。
    pub tint: Option<[f32; 3]>,
    /// 可选 4×4 `prop_atlas` 槽位 `(col, row)`（`0..4`）；`None` 时保持原路径逐像素不变。
    pub atlas_cell: Option<(u8, u8)>,
    /// 启用 `atlas_cell` 时的 UV 平铺倍数（默认 `1.0`）。
    pub uv_scale: f32,
}

impl PropPlacement {
    pub fn new(mesh: usize, x: f32, z: f32, yaw: f32, scale: f32, solid: bool) -> Self {
        PropPlacement {
            mesh,
            x,
            y: 0.0,
            z,
            yaw,
            scale,
            solid,
            tint: None,
            atlas_cell: None,
            uv_scale: 1.0,
        }
    }

    /// 带抬升量的摆放（堆叠、坡地）。
    pub fn at(mesh: usize, x: f32, y: f32, z: f32, yaw: f32, scale: f32, solid: bool) -> Self {
        PropPlacement {
            mesh,
            x,
            y,
            z,
            yaw,
            scale,
            solid,
            tint: None,
            atlas_cell: None,
            uv_scale: 1.0,
        }
    }

    /// 为该摆放指定材质颜色调制（编辑器实例用）。
    pub fn with_tint(mut self, rgb: [f32; 3]) -> Self {
        self.tint = Some(rgb);
        self
    }

    /// 为该摆放指定 4×4 `prop_atlas` 槽位与 UV 平铺倍数。
    pub fn with_atlas(mut self, cell: Option<(u8, u8)>, uv_scale: f32) -> Self {
        self.atlas_cell = cell.map(|(c, r)| (c.min(3), r.min(3)));
        self.uv_scale = if self.atlas_cell.is_some() && uv_scale.is_finite() && uv_scale > 0.0 {
            uv_scale
        } else {
            1.0
        };
        self
    }

    /// 旋转后的精确轴对齐足迹半尺寸。闭式解，非保守放大。
    ///
    /// `#[cfg(test)]`：生产路径不读它——建筑的隐形碰撞核是按**目标** footprint
    /// （`city.rs::pick_building` 的 w/d）建的，不是按网格实际 AABB 建的。它现在是
    /// `invisible_cores_must_be_covered_by_a_prop` 那条测试的判据：拿实际旋转足迹去
    /// 核对每个碰撞核有没有被 GLB 真正盖住，防的就是"一面看不见的墙"。
    #[cfg(test)]
    pub fn rotated_footprint(&self, set: &PropSet) -> Option<(f32, f32)> {
        let m = set.get(self.mesh)?;
        let (hx, hz) = m.half_footprint();
        let (hx, hz) = (hx * self.scale, hz * self.scale);
        let (s, c) = (self.yaw.sin().abs(), self.yaw.cos().abs());
        Some((c * hx + s * hz, s * hx + c * hz))
    }

    /// 该道具的 AABB 参数：(x, z, half_w, half_d, y_center, half_h)。
    ///
    /// `#[cfg(test)]`：同 [`Self::rotated_footprint`]，是"旋转后的盒子到底多大"这件事的
    /// 唯一一份闭式实现，被 `footprint_*` 那三条测试当被测对象本身用
    /// （0° 不交换轴、90° 必须交换、45° 必须是精确旋转 AABB 而非保守放大）。
    /// 生产路径的碰撞核来自 `city.rs` 的目标尺寸，不经过这里。
    #[cfg(test)]
    pub fn aabb(&self, set: &PropSet) -> Option<(f32, f32, f32, f32, f32, f32)> {
        let m = set.get(self.mesh)?;
        let (hw, hd) = self.rotated_footprint(set)?;
        let half_h = m.height() * self.scale * 0.5;
        // 建模约定是原点在底面，所以底面标高 = 抬升量 + min.y·scale：
        // 允许刻意把件埋进地里一点（min.y<0）来避免与地形平面共面。
        let base = self.y + m.min[1] * self.scale;
        Some((self.x, self.z, hw, hd, base + half_h, half_h))
    }
}

/// 一个空间桶：合并几何里连续的一段索引，加一个用于视锥测试的包围球。
///
/// 索引重基到**全局合并顶点空间**，所以所有桶共用同一个 VBO/IBO——剔除只决定发不发
/// 这一段索引，不需要重新上传任何顶点数据。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PropBin {
    pub first_index: u32,
    pub index_count: u32,
    pub center: [f32; 3],
    pub radius: f32,
    /// 本桶索引里出现的**最小顶点下标**（第 42 轮加入）
    pub min_vertex: u32,
    /// 本桶索引里出现的**最大顶点下标**（第 42 轮加入）
    ///
    /// 用途：`max_vertex - min_vertex + 1` 是该桶 draw call **可能触碰的顶点区间**。
    /// 若这个区间接近整份顶点缓冲的长度，说明桶在**索引空间**连续、但在**顶点空间**是散的 ——
    /// 每个桶的 draw 都要扫过几乎全部顶点，这正是"24.3 万三角形却要 3.7ms"的候选机制
    /// （见 docs/PROGRESS.md 第 41 轮）。
    pub max_vertex: u32,
    /// 该桶共用的 `prop_atlas` 槽位（`None` 走原有默认路径）。
    pub atlas_cell: Option<(u8, u8)>,
    /// 该桶启用 `atlas_cell` 时的 UV 平铺倍数。
    pub uv_scale: f32,
}

/// 分桶后的合并几何。
#[derive(Debug, Default, Clone)]
pub struct BinnedGeometry {
    pub verts: Vec<[f32; 11]>,
    pub indices: Vec<u32>,
    pub bins: Vec<PropBin>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// **整城 chunk 的独立几何**（2026-11-04）。
///
/// 为什么不再并进 `PropSet`：chunk 是**世界坐标**的大块几何，与道具共用一份合并缓冲区时，
/// 8 块一起走同一条合并路径会产出错位的三角形（实测：单独加载任一块都正常，8 块全加载才出现
/// 两块悬空大板）。把它拆成独立集合后：每块一个 bin、各自 first_index，各自剔除，
/// 不再与 37 件道具的顶点区间记录互相牵连。
pub struct ChunkSet {
    pub meshes: Vec<PropMesh>,
}

impl ChunkSet {
    /// 扫描目录加载全部 `.glb`（世界坐标，不需要摆放变换）。目录不存在返回 `None`。
    pub fn load_dir(dir: &str) -> Option<Self> {
        Self::load_from(crate::engine::asset_source::global(), dir)
    }

    /// 从指定来源加载（与 [`ChunkSet::load_dir`] 的唯一差别：不依赖全局单例，理由同
    /// [`PropSet::load_from`]）。
    pub fn load_from(
        src: &dyn crate::engine::asset_source::AssetSource,
        dir: &str,
    ) -> Option<Self> {
        let entries = src.list_dir(dir).ok()?;
        let mut found: Vec<(String, ImportedMesh)> = Vec::new();
        for path in entries {
            if std::path::Path::new(&path).extension().and_then(|s| s.to_str()) != Some("glb") {
                continue;
            }
            let stem = std::path::Path::new(&path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("chunk");
            let bytes = src.read(&path).ok()?;
            let m = crate::engine::assets::parse_glb(&bytes).ok()?;
            if m.verts.is_empty() || m.indices.is_empty() {
                continue;
            }
            found.push((stem.to_string(), m));
        }
        if found.is_empty() {
            return None;
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        let meshes = found
            .into_iter()
            .map(|(stem, mut m)| {
                ensure_smooth_normals(&mut m.verts, &m.indices);
                PropMesh::from_imported(&format!("chunk_{stem}"), &m)
            })
            .collect();
        Some(ChunkSet { meshes })
    }

    pub fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }
}

/// 把 chunk 集合烘成**每块一个 bin** 的几何（不做色调抖动、不做地面抬升）。
pub fn merge_chunks(set: &ChunkSet) -> BinnedGeometry {
    let mut out = BinnedGeometry {
        verts: Vec::new(),
        indices: Vec::new(),
        bins: Vec::new(),
        min: [f32::MAX; 3],
        max: [f32::MIN; 3],
    };
    for m in &set.meshes {
        let first_index = out.indices.len() as u32;
        let base = out.verts.len() as u32;
        for v in &m.verts {
            out.verts.push(*v);
            for k in 0..3 {
                out.min[k] = out.min[k].min(v[k]);
                out.max[k] = out.max[k].max(v[k]);
            }
        }
        for i in &m.indices {
            out.indices.push(i + base);
        }
        let (cx, cy, cz) = (
            (m.min[0] + m.max[0]) * 0.5,
            (m.min[1] + m.max[1]) * 0.5,
            (m.min[2] + m.max[2]) * 0.5,
        );
        let dx = (m.max[0] - m.min[0]) * 0.5;
        let dy = (m.max[1] - m.min[1]) * 0.5;
        let dz = (m.max[2] - m.min[2]) * 0.5;
        out.bins.push(PropBin {
            first_index,
            index_count: m.indices.len() as u32,
            center: [cx, cy, cz],
            radius: (dx * dx + dy * dy + dz * dz).sqrt(),
            min_vertex: base,
            max_vertex: base + m.verts.len() as u32 - 1,
            atlas_cell: None,
            uv_scale: 1.0,
        });
    }
    out
}

/// 每个摆放的确定性色调抖动。
///
/// 分桶合并会把**同一个网格的所有摆放烘成完全相同的顶点色**，于是同型号的楼在街边排成
/// 一列时就是彻底的"克隆军团"——旧生成器的注释自己警告过这一点，但靠调参数解决不了：
/// 缺的不是更多型号，而是**同一型号内部的差异**。
///
/// 这里按摆放位置与网格下标算一个纯函数色调（亮度 ±12%、冷暖 ±4%）：不改网格、不加
/// draw call、不动剔除，也不破坏 `merge_binned_is_deterministic`——同一个摆放永远得到
/// 同一个值。位置先量化到 0.25m 再散列，避免相邻的楼落进两个不同色号。
fn placement_tint(p: &PropPlacement) -> [f32; 3] {
    let qx = (p.x * 4.0).round() as i64 as u64;
    let qz = (p.z * 4.0).round() as i64 as u64;
    let mut h = qx.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ qz.wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ (p.mesh as u64).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    let a = (h & 0xFFFF) as f32 / 65535.0;
    let b = ((h >> 16) & 0xFFFF) as f32 / 65535.0;
    let k = 0.88 + 0.24 * a; // [0.88, 1.12]
    let warm = (b - 0.5) * 0.08;
    [k * (1.0 + warm), k, k * (1.0 - warm)]
}

/// 按格点分桶的合并，为"逐桶视锥剔除"准备数据。**这是道具进 GPU 的唯一几何路径**
/// （2026-09-08：不分桶的 `merge()` 已删——它没有一条理由是独有的，留着只是多一份
/// 要同步第二遍的绕序/顶点变换代码）。
///
/// ## 为什么在 CPU 上烘死，而不是走实例化
/// 实例化要新增一套实例 buffer、描述符集与管线分支；而道具总量只有几十万三角，
/// 一张静态 VBO + 一次 draw call 就能画完，复用现成的 pos/color/uv 管线即可。
///
/// ## 地形跟随
/// 位姿只在**摆放点**采样一次地高，不对顶点逐点抬升：逐点采样会把建筑的山墙
/// 和窗台剪成斜面，比"四脚略有悬空"难看得多。中央 60×60 本来就压平到 y=0，
/// 绝大多数楼与树因此完全贴地。
///
/// ## 为什么要分桶
/// `RV3D_NO_PROPS` 的 A/B 实测显示 80 万顶点 / 36 万三角一次全量提交
/// 吃掉约 40% 帧时间（fps 187 → 112），而 `cull_us` 只有 10µs、`wait_fence_us` 高达
/// 5.9ms —— 是 GPU 受限。唯一解法是**少提交三角形**，即分桶后只画视锥内那几桶。
///
/// `cell` 是权衡旋钮：桶大则 draw call 少但剔除粗，桶小反之。全城约 ±175m，取 40m
/// 得到约 9×9 格。
///
/// 分桶键用**摆放点**而非逐顶点：一件道具可能跨格，跨格道具整体归入摆放点所在桶即可
/// （包围球覆盖其真实范围），这样每件只进一个桶、索引保持连续。
pub fn merge_binned(
    set: &PropSet,
    placements: &[PropPlacement],
    cell: f32,
    ground: impl Fn(f32, f32) -> f32,
) -> BinnedGeometry {
    merge_binned_impl(set, placements, cell, ground, false, 0)
}

/// **LOD1（低模）合并**（2026-10-31）：与 [`merge_binned`] 同一条分桶/排序路径，
/// 唯一区别是"有 `_lod1` 的件用低模、没有的仍用整模"。
///
/// 🔴 两套必须产生**逐桶一一对应**的分桶序列（同 cell、同迭代顺序），否则远处换模会把
/// 索引配到别的件上 —— 判据 `lod_bins_align_with_full_bins` 钉住这件事。
pub fn merge_binned_lod(
    set: &PropSet,
    placements: &[PropPlacement],
    cell: f32,
    ground: impl Fn(f32, f32) -> f32,
) -> BinnedGeometry {
    merge_binned_impl(set, placements, cell, ground, false, 1)
}

/// **LOD2 合并**（2026-10-31 三档）：`_lod2` 优先、缺则 `_lod1`、再缺用整模。
pub fn merge_binned_lod2(
    set: &PropSet,
    placements: &[PropPlacement],
    cell: f32,
    ground: impl Fn(f32, f32) -> f32,
) -> BinnedGeometry {
    merge_binned_impl(set, placements, cell, ground, false, 2)
}

/// 阴影专用几何（2026-09-19 建筑 LOD 专项，PROGRESS §13）：与 [`merge_binned`]
/// 同一条分桶/变换/翻面路径，唯一区别是 [`is_shadow_boxed`] 名单里的网格烘成
/// **AABB 盒壳**（8 顶点/12 三角，替代 ~2.2k 三角的窗洞 recess）。阴影是单张
/// 2048² 深度图、建筑剪影只由外轮廓决定——+56 栋分段楼把阴影 pass 推过拐点
/// （同机位 fps 82→47，NO_SHADOW 对照回 106）后，这是剔无可剔之下的正解。
/// 主 pass 不用这份几何，外观零影响。
pub fn merge_shadow_binned(
    set: &PropSet,
    placements: &[PropPlacement],
    cell: f32,
    ground: impl Fn(f32, f32) -> f32,
) -> BinnedGeometry {
    merge_binned_impl(set, placements, cell, ground, true, 0)
}

/// 2026-09-19 阴影建筑 LOD：名单内的网格在**阴影几何**里被替换为 AABB 盒壳。
/// 判据 = "凸盒轮廓即剪影"：楼壳体（窗洞凹进、檐口凸 0.7m 都远小于盒误差）。
/// 树/路灯/残骸车/沙袋不入选——它们的剪影本身就是阴影内容。
/// 名单按资产名精确匹配，新增建筑类资产要显式加进来。
pub fn is_shadow_boxed(name: &str) -> bool {
    matches!(
        name,
        "building_shed"
            | "building_block"
            | "building_wide"
            | "building_corner"
            | "building_tall"
            | "panel_block"
    )
}

/// 盒壳索引：8 角点、12 三角，**按 GLB 资产约定（从外面看 CCW）编写**，
/// 与真网格走同一条 `tri[0],tri[2],tri[1]` 翻面路径 ⇒ 落盘后与建筑实体的
/// 正面约定逐面一致（教训 40：顶面从上方可见 ⇔ (x,z) 面积 > 0）。
/// 角点编号：0-3 底面逆时针（俯视），4-7 顶面对应上移。
const BOX_INDICES: [u32; 36] = [
    0, 1, 2, 0, 2, 3, // 底（资产约定翻面后从下方可见）
    4, 6, 5, 4, 7, 6, // 顶
    0, 4, 1, 4, 5, 1, // -Z
    3, 2, 7, 2, 6, 7, // +Z
    0, 3, 4, 3, 7, 4, // -X
    1, 5, 2, 5, 6, 2, // +X
];

/// 生成 `min..max` 的 8 角点盒壳顶点（`[f32;11]` 布局 pos/nrm/uv/col）。
/// 法线/uv/色在阴影管线里全部不读（shadow VS 只读 location 0），填常量即可。
fn box_verts(min: [f32; 3], max: [f32; 3]) -> Vec<[f32; 11]> {
    let (x0, y0, z0) = (min[0], min[1], min[2]);
    let (x1, y1, z1) = (max[0], max[1], max[2]);
    let corners = [
        [x0, y0, z0],
        [x1, y0, z0],
        [x1, y0, z1],
        [x0, y0, z1],
        [x0, y1, z0],
        [x1, y1, z0],
        [x1, y1, z1],
        [x0, y1, z1],
    ];
    corners
        .iter()
        .map(|p| [p[0], p[1], p[2], 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0])
        .collect()
}

fn merge_binned_impl(
    set: &PropSet,
    placements: &[PropPlacement],
    cell: f32,
    ground: impl Fn(f32, f32) -> f32,
    shadow_lod: bool,
    lod: u8,
) -> BinnedGeometry {
    let mut out = BinnedGeometry::default();
    // 🔴 **全局包围盒必须从极值起步，不能沿用 `Default` 的 `[0.0; 3]`**
    // （2026-10-15，外部复核指出第 7 条前半，已对着代码确认）。
    // 桶内的 `bin_min` / `bin_max` 一直是对的（`f32::MAX` / `f32::MIN`），
    // 而这里从 `0.0` 起步 ⇒ 只要所有顶点在某轴上全正（或全负），
    // `out.min`（或 `out.max`）就被**钉死在 0.0**。
    //
    // ⚠️ **影响面比复核说的小**：全仓 `BinnedGeometry.min/max` 的消费者只有
    // `parts.rs` 里**一行 `log::info!`**（"包围盒 x∈[..]"）和一条测试
    // ⇒ 是**诊断信息失真**，不是渲染错位。但本仓把日志当排障的唯一线索，
    // 一个恒为 0 的包围盒下限会让人把"道具没摆对"误判成"摆到原点了"。
    out.min = [f32::MAX; 3];
    out.max = [f32::MIN; 3];
    if cell <= 0.0 || placements.is_empty() {
        return out;
    }
    // BTreeMap 保证桶的遍历顺序确定：同一输入必须产出同一份几何，否则每次重载地图
    // 二进制都在变，缓存与截图对比都会失效。
    let mut groups: std::collections::BTreeMap<(i64, i64, u8, u32), Vec<usize>> = Default::default();
    for (i, p) in placements.iter().enumerate() {
        if set.get(p.mesh).is_none() {
            continue; // 下标越界：跳过而不是 panic，缺资产只该让画面少一件东西
        }
        let (atlas_tag, scale_bits) = match p.atlas_cell {
            Some((c, r)) => (
                r.min(3) * 4 + c.min(3),
                if p.uv_scale.is_finite() && p.uv_scale > 0.0 {
                    p.uv_scale.to_bits()
                } else {
                    1.0f32.to_bits()
                },
            ),
            None => (u8::MAX, 1.0f32.to_bits()),
        };
        groups
            .entry(((p.x / cell).floor() as i64, (p.z / cell).floor() as i64, atlas_tag, scale_bits))
            .or_default()
            .push(i);
    }

    for (key, members) in &groups {
        let bin_atlas_cell = if key.2 == u8::MAX {
            None
        } else {
            Some((key.2 % 4, key.2 / 4))
        };
        let bin_uv_scale = if bin_atlas_cell.is_some() {
            f32::from_bits(key.3)
        } else {
            1.0
        };
        let first_index = out.indices.len() as u32;
        let mut bin_min = [f32::MAX; 3];
        let mut bin_max = [f32::MIN; 3];
        for &mi in members {
            let p = placements[mi];
            let full = match set.get(p.mesh) {
                Some(m) => m,
                None => continue,
            };
            // LOD：有低模用低模，没有用整模；桶序列与整模完全一致（同一 p.mesh、同一顺序）。
            // 诊断开关（2026-10-31）：`RV3D_LOD_FORCE_FULL=1` 让 LOD 路径照走但**用整模几何**。
            // 用来分辨"绿楼"是低模资产本身的问题，还是第二套缓冲/绘制路径的问题。
            let force_full = crate::syscfg::flag("RV3D_LOD_FORCE_FULL");
            let mesh = match lod {
                2 if !force_full => set.lod2_of(&full.name).unwrap_or(full),
                1 if !force_full => set.lod1_of(&full.name).unwrap_or(full),
                _ => full,
            };
            // 阴影 LOD：建筑网格换成 AABB 盒壳，走同一条变换+翻面路径，
            // 绕序与实体逐面一致（BOX_INDICES 按资产约定编写）。
            let boxed: Option<Vec<[f32; 11]>> =
                if shadow_lod && is_shadow_boxed(&mesh.name) {
                    Some(box_verts(mesh.min, mesh.max))
                } else {
                    None
                };
            let (vsrc, isrc): (&Vec<[f32; 11]>, &[u32]) = match &boxed {
                Some(v) => (v, &BOX_INDICES),
                None => (&mesh.verts, &mesh.indices),
            };
            let base = out.verts.len() as u32;
            let (sy, cy) = (p.yaw.sin(), p.yaw.cos());
            let gy = ground(p.x, p.z) + p.y;
            // 同型号内部的差异：见 placement_tint。
            // 🔴 chunk 是**世界坐标**几何，不许随机染色（十二块之间会出现明显色差）：
            //    `mesh.name.starts_with("chunk_")` 时 tint 固定 [1,1,1]（目前**无自动化守卫**）。
            let tint = if mesh.name.starts_with("chunk_") {
                [1.0, 1.0, 1.0]
            } else {
                p.tint.unwrap_or_else(|| placement_tint(&p))
            };
            for v in vsrc {
                // 绕 +Y 旋转：(x, z) → (x·cosθ + z·sinθ, -x·sinθ + z·cosθ)
                let vx = v[0] * p.scale;
                let vy = v[1] * p.scale;
                let vz = v[2] * p.scale;
                let px = p.x + vx * cy + vz * sy;
                let pz = p.z - vx * sy + vz * cy;
                let py = gy + vy;
                let nx = v[3] * cy + v[5] * sy;
                let nz = -v[3] * sy + v[5] * cy;
                // 🔴 通道修复（2026-09-19 阴影 LOD 专项读码抓到）：`[f32;11]` 布局是
                //   pos(3) nrm(3) uv(2) col(3)（assets.rs 导入器），tint 必须乘在
                //   v[8..11] 上。旧代码乘在 v[6..9] —— 把 uv 缩放了两轴、只给 color.r
                //   染色，"克隆军团"对策自出生起就没生效（相邻楼同色）。
                let baked = [
                    px,
                    py,
                    pz,
                    nx,
                    v[4],
                    nz,
                    v[6],
                    v[7],
                    (v[8] * tint[0]).min(1.0),
                    (v[9] * tint[1]).min(1.0),
                    (v[10] * tint[2]).min(1.0),
                ];
                for k in 0..3 {
                    bin_min[k] = bin_min[k].min(baked[k]);
                    bin_max[k] = bin_max[k].max(baked[k]);
                    out.min[k] = out.min[k].min(baked[k]);
                    out.max[k] = out.max[k].max(baked[k]);
                }
                out.verts.push(baked);
            }
            // 与 merge() 同一条绕序约定：外部建模进来要换一次面
            for tri in isrc.chunks_exact(3) {
                out.indices.push(tri[0] + base);
                out.indices.push(tri[2] + base);
                out.indices.push(tri[1] + base);
            }
            for i in isrc.chunks_exact(3).remainder() {
                out.indices.push(*i + base);
            }
        }
        let count = out.indices.len() as u32 - first_index;
        if count == 0 {
            continue;
        }
        let center = [
            (bin_min[0] + bin_max[0]) * 0.5,
            (bin_min[1] + bin_max[1]) * 0.5,
            (bin_min[2] + bin_max[2]) * 0.5,
        ];
        let radius = bin_max
            .iter()
            .zip(bin_min.iter())
            .map(|(a, b)| (a - b) * 0.5)
            .fold(0.0f32, |acc, c| acc + c * c)
            .sqrt();
        // 本桶索引实际触及的顶点区间（第 42 轮）：用来量化"桶在顶点空间是否局部"。
        let slice = &out.indices[first_index as usize..(first_index + count) as usize];
        let min_vertex = slice.iter().copied().min().unwrap_or(0);
        let max_vertex = slice.iter().copied().max().unwrap_or(0);
        out.bins.push(PropBin {
            first_index,
            index_count: count,
            center,
            radius,
            min_vertex,
            max_vertex,
            atlas_cell: bin_atlas_cell,
            uv_scale: bin_uv_scale,
        });
    }
    out
}

/// 桶是否可能在视锥内（球-平面测试）。
///
/// 平面法线朝外（与 `renderer.rs::extract_frustum_planes` 同约定），故中心到某平面的
/// 有符号距离小于 `-(radius + margin)` 时整桶在该平面背面，可安全跳过。`margin` 留
/// 余量，避免桶在边界上逐帧抖动导致剔除集合不稳定。
pub fn bin_visible(bin: &PropBin, planes: &[[f32; 4]; 6], margin: f32) -> bool {
    planes.iter().all(|pl| {
        let d = pl[0] * bin.center[0] + pl[1] * bin.center[1] + pl[2] * bin.center[2] + pl[3];
        d + bin.radius + margin >= 0.0
    })
}

#[cfg(test)]
mod tests {
    /// 🔴 资产路径 → 网格名：**目录要去掉、扩展名要去掉**，否则实例化的模型找不到网格。
    ///
    /// 反向验证：只做 `strip_suffix` 不切目录 ⇒ 第一个断言红（会得到带目录的串）。
    #[test]
    fn asset_stem_strips_dir_and_extension() {
        assert_eq!(
            PropSet::asset_stem("assets/props/barrel_metal.glb"),
            "barrel_metal"
        );
        assert_eq!(PropSet::asset_stem("barrel_metal.glb"), "barrel_metal");
        assert_eq!(PropSet::asset_stem("assets/props/x.GLB"), "x");
        assert_eq!(PropSet::asset_stem("assets/props/x"), "x");
    }


    use super::*;

    /// 让 `merge_binned` 退化成"不分桶"的桶宽：任何有限坐标除以 ∞ 都是 0，
    /// 于是全部摆放落进同一个桶键、按摆放序追加。用它就能在没有独立 `merge()`
    /// 实现的前提下，单独验到绕序交换 / 顶点变换 / 地高+抬升这些与分桶无关的性质。
    const SINGLE_BIN: f32 = f32::INFINITY;
    use std::f32::consts::FRAC_PI_2;

    fn kit() -> Option<PropSet> {
        PropSet::load_dir("assets/props").ok()
    }

    /// 造一个只含单格三角形的小套件，位置可控，便于精确核对分桶。
    fn one_tri_set() -> PropSet {
        PropSet {
            lod1: Vec::new(),
            lod2: Vec::new(),
            meshes: vec![PropMesh {
                name: "tri".into(),
                verts: vec![
                    [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                    [0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                    [0.0, 3.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                ],
                indices: vec![0, 1, 2],
                min: [0.0, 0.0, 0.0],
                max: [1.0, 3.0, 2.0],
            }],
        }
    }

    #[test]
    fn merge_binned_covers_every_index_exactly_once() {
        let set = one_tri_set();
        let ps: Vec<PropPlacement> = (0..7)
            .map(|i| PropPlacement::new(0, i as f32 * 55.0 - 110.0, 0.0, 0.0, 1.0, false))
            .collect();
        let g = merge_binned(&set, &ps, 40.0, |_, _| 0.0);
        assert!(!g.bins.is_empty());
        // 桶的索引区间必须首尾相接、无缝无叠，且总长等于合并索引总数
        let mut expect_start = 0u32;
        for b in &g.bins {
            assert_eq!(b.first_index, expect_start, "桶不连续，会漏画或重画");
            expect_start += b.index_count;
        }
        assert_eq!(expect_start as usize, g.indices.len());
        assert!(g.indices.iter().all(|&i| (i as usize) < g.verts.len()));
    }

    /// 分桶只该改变"这份索引怎么切成几段提交"，不该改变任何一个顶点或索引的数值。
    /// 2026-09-08：原来这里比的是 `merge()`（不分桶的第二份实现）——那份代码删了，
    /// 现在拿两个 cell 互比。**注意只比总数/包围盒/合法性，不比数值序列**：
    /// 多桶按桶键（BTreeMap 序）排顶点，单桶按摆放序排，两者顺序本来就不可比。
    #[test]
    fn binning_changes_segmentation_not_geometry() {
        let set = one_tri_set();
        let ps: Vec<PropPlacement> = (0..6)
            .map(|i| PropPlacement::new(0, i as f32 * 37.0 - 90.0, 0.0, 0.4, 1.5, false))
            .collect();
        let one = merge_binned(&set, &ps, SINGLE_BIN, |x, _| x * 0.01);
        let many = merge_binned(&set, &ps, 40.0, |x, _| x * 0.01);
        assert_eq!(one.verts.len(), many.verts.len(), "分桶不该改变顶点总数");
        assert_eq!(one.indices.len(), many.indices.len(), "分桶不该改变索引总数");
        assert_eq!(one.min, many.min);
        assert_eq!(one.max, many.max);
        assert!(many.indices.iter().all(|&i| (i as usize) < many.verts.len()));
        assert_eq!(one.bins.len(), 1, "∞ 桶宽应退化成单桶");
        assert!(many.bins.len() > 1, "40m 桶宽应切出多桶，否则这条测试什么都没比");
        // 每桶的索引段拼起来必须正好是整份索引，无缝无叠
        for g in [&one, &many] {
            let cover: u32 = g.bins.iter().map(|b| b.index_count).sum();
            assert_eq!(cover as usize, g.indices.len(), "桶覆盖的索引数不等于总索引数");
        }
    }

    #[test]
    fn placement_tint_is_deterministic_and_varies_by_position() {
        let base = PropPlacement {
            mesh: 3,
            x: 12.0,
            y: 0.0,
            z: -40.0,
            yaw: 0.0,
            scale: 1.0,
            solid: false,
            tint: None,
            atlas_cell: None,
            uv_scale: 1.0,
        };
        assert_eq!(placement_tint(&base), placement_tint(&base), "同一摆放必须得到同一色调");

        let mut moved = base;
        moved.x = 61.0;
        let (t1, t2) = (placement_tint(&base), placement_tint(&moved));
        assert_ne!(t1, t2, "不同位置必须得到不同色调，否则克隆军团照旧");
        for t in [t1, t2] {
            for c in t {
                assert!(c > 0.70 && c < 1.30, "色调必须落在温和区间，实际 {c}");
            }
        }

        // 位置先量化到 0.25m：同一格内的微小挪动应当给出同一色号，免得相邻的楼
        // 落进两个不同色阶而显得是随机噪点
        let mut nudged = base;
        nudged.x += 0.05;
        assert_eq!(placement_tint(&base), placement_tint(&nudged));
    }

    #[test]
    fn merge_binned_is_deterministic() {
        let Some(set) = kit() else { return };
        let ps: Vec<PropPlacement> = (0..set.len())
            .map(|i| PropPlacement::new(i, (i as f32 - 7.0) * 41.0, 0.0, i as f32, 1.0, false))
            .collect();
        let a = merge_binned(&set, &ps, 40.0, |_, _| 0.0);
        let b = merge_binned(&set, &ps, 40.0, |_, _| 0.0);
        assert_eq!(a.bins, b.bins, "同一输入必须产出同一分桶，否则每次重载几何都在变");
        assert_eq!(a.verts.len(), b.verts.len());
    }

    #[test]
    fn merge_binned_skips_unknown_mesh_without_panicking() {
        let set = one_tri_set();
        let mut ps = vec![PropPlacement::new(0, 0.0, 0.0, 0.0, 1.0, false)];
        ps.push(PropPlacement::new(9999, 10.0, 0.0, 0.0, 1.0, false)); // 不存在的下标
        let g = merge_binned(&set, &ps, 40.0, |_, _| 0.0);
        assert_eq!(g.verts.len(), 3, "越界下标应被跳过而不是拖垮整批");
        assert_eq!(g.bins.len(), 1);
    }

    /// 阴影建筑 LOD 专项（PROGRESS §14）：名单只含建筑盒体资产，且这些名字
    /// 必须真的存在于套件里——资产改名会让盒化静默失效，靠这条发现。
    #[test]
    fn shadow_box_list_is_exact_and_resolvable() {
        assert!(is_shadow_boxed("building_tall"));
        assert!(is_shadow_boxed("panel_block"));
        assert!(!is_shadow_boxed("tree_oak"), "树冠剪影就是阴影内容，不许盒化");
        assert!(!is_shadow_boxed("car_wreck"));
        assert!(!is_shadow_boxed("street_lamp"));
        assert!(!is_shadow_boxed("sandbag_wall"));
        let Some(set) = kit() else { return };
        for n in [
            "building_shed",
            "building_block",
            "building_wide",
            "building_corner",
            "building_tall",
            "panel_block",
        ] {
            assert!(set.index_of(n).is_some(), "名单资产 {n} 不在套件里");
        }
    }

    /// 阴影几何里建筑桶恰好 12 三角/件，非建筑（树）与全量几何逐桶一致。
    #[test]
    fn shadow_lod_boxes_buildings_and_keeps_the_rest() {
        let Some(set) = kit() else { return };
        let tall = set.index_of("building_tall").unwrap();
        let tree = set.index_of("tree_oak").unwrap();
        let ps = vec![
            PropPlacement::new(tall, 300.0, 300.0, 0.0, 1.0, false),
            PropPlacement::new(tall, 305.0, 300.0, 0.0, 1.0, false),
            PropPlacement::new(tree, -300.0, -300.0, 0.0, 1.0, false),
        ];
        let full = merge_binned(&set, &ps, 40.0, |_, _| 0.0);
        let lod = merge_shadow_binned(&set, &ps, 40.0, |_, _| 0.0);
        assert!(lod.indices.len() * 2 < full.indices.len(), "阴影几何必须比全量几何小一半以上");
        // 建筑桶：2 件 × 12 三角 = 24 三角 = 72 索引
        let b_bin = lod.bins.iter().find(|b| b.center[0] > 0.0).unwrap();
        assert_eq!(b_bin.index_count, 72, "两件盒化建筑应恰好 24 三角");
        // 树桶与全量几何同键同长
        let t_full = full.bins.iter().find(|b| b.center[0] < 0.0).unwrap();
        let t_lod = lod.bins.iter().find(|b| b.center[0] < 0.0).unwrap();
        assert_eq!(t_full.index_count, t_lod.index_count, "名单外的网格不该被动一根手指");
    }

    /// 盒壳绕序定式（教训 40 的判据搬到 CPU 路径）：翻面落盘后，顶面三角形
    /// 的 (x,z) 有向面积必须 > 0（从上方可见），底面 < 0。
    #[test]
    fn shadow_box_follows_horizontal_winding_rule() {
        let Some(set) = kit() else { return };
        let tall = set.index_of("building_tall").unwrap();
        let m = set.get(tall).unwrap();
        let top_y = m.max[1];
        let ps = vec![PropPlacement::new(tall, 0.0, 0.0, 0.0, 1.0, false)];
        let g = merge_shadow_binned(&set, &ps, 40.0, |_, _| 0.0);
        assert_eq!(g.verts.len(), 8);
        assert_eq!(g.indices.len(), 36);
        let mut tops = 0;
        let mut bottoms = 0;
        for tri in g.indices.chunks_exact(3) {
            let p = |i: &u32| g.verts[*i as usize];
            let (a, b, c) = (p(&tri[0]), p(&tri[1]), p(&tri[2]));
            let area = (b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0]);
            let eps = 1e-4;
            let at = |v: [f32; 11], y: f32| (v[1] - y).abs() < eps;
            if at(a, top_y) && at(b, top_y) && at(c, top_y) {
                assert!(area > 0.0, "顶面 (x,z) 面积={area} ≤ 0 ⇒ 从上方会被剔除");
                tops += 1;
            } else if at(a, 0.0) && at(b, 0.0) && at(c, 0.0) {
                assert!(area < 0.0, "底面 (x,z) 面积={area} ≥ 0 ⇒ 约定反了");
                bottoms += 1;
            }
        }
        assert_eq!((tops, bottoms), (2, 2), "盒壳必须有顶 2 三角 + 底 2 三角");
    }

    /// tint 通道回归（本轮读码抓到的旧 bug）：色调必须乘在 color(v8..11) 上、
    /// uv(v6,v7) 原样直通。旧代码乘在 v[6..9]——uv 被缩放、只有 color.r 染色。
    #[test]
    fn placement_tint_lands_on_color_channels_not_uv() {
        let set = PropSet {
            lod1: Vec::new(),
            lod2: Vec::new(),
            meshes: vec![PropMesh {
                name: "tri".into(),
                verts: vec![
                    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.75, 0.5, 0.6, 0.7],
                    [0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 0.25, 0.75, 0.5, 0.6, 0.7],
                    [0.0, 3.0, 0.0, 0.0, 1.0, 0.0, 0.25, 0.75, 0.5, 0.6, 0.7],
                ],
                indices: vec![0, 1, 2],
                min: [0.0; 3],
                max: [1.0; 3],
            }],
        };
        let p = PropPlacement::new(0, 12.0, -40.0, 0.0, 1.0, false);
        let tint = placement_tint(&p);
        let g = merge_binned(&set, &[p], 40.0, |_, _| 0.0);
        let v = g.verts[0];
        assert_eq!((v[6], v[7]), (0.25, 0.75), "uv 不许被 tint 缩放");
        assert!(
            (v[8] - 0.5 * tint[0]).abs() < 1e-6
                && (v[9] - 0.6 * tint[1]).abs() < 1e-6
                && (v[10] - 0.7 * tint[2]).abs() < 1e-6,
            "三个色通道必须各自乘上对应 tint：拿到 {:?}",
            &v[8..11]
        );
    }

    #[test]
    fn bin_visible_rejects_a_bin_outside_a_simple_frustum() {
        // 构造一个只看 +X 方向的退化视锥：左平面法线朝 -X，位于 x=0
        let mut planes = [[0.0f32; 4]; 6];
        planes[0] = [-1.0, 0.0, 0.0, 0.0]; // 法线朝外(-X)，d = -x
        let bin_at = |x: f32, r: f32| PropBin {
            first_index: 0,
            index_count: 3,
            center: [x, 0.0, 0.0],
            radius: r,
            min_vertex: 0,
            max_vertex: 2,
            atlas_cell: None,
            uv_scale: 1.0,
        };
        // x=+50、半径 2 的桶在左平面背面：d = -50，-50 + 2 = -48 < 0 → 不可见
        assert!(!bin_visible(&bin_at(50.0, 2.0), &planes, 0.0));
        // x=-50 → d = +50，在正面 → 可见
        assert!(bin_visible(&bin_at(-50.0, 2.0), &planes, 0.0));
        // 正好压在平面上、半径覆盖过去 → 可见
        assert!(bin_visible(&bin_at(1.0, 2.0), &planes, 0.0));
        // margin 会把边界外 1m 的桶也救回来（防逐帧抖动）
        assert!(!bin_visible(&bin_at(5.0, 2.0), &planes, 0.0));
        assert!(bin_visible(&bin_at(5.0, 2.0), &planes, 4.0));
    }

    #[test]
    fn prop_set_loads_blender_kit_deterministically() {
        let Some(a) = kit() else { return };
        assert!(a.len() >= 10, "应至少加载到 10 件道具，实际 {}", a.len());
        let b = PropSet::load_dir("assets/props").unwrap();
        assert_eq!(a.len(), b.len());
        for (x, y) in a.meshes.iter().zip(b.meshes.iter()) {
            assert_eq!(x.name, y.name, "两次加载顺序必须一致（实例下标依赖它）");
        }
        // 排序不变式
        let names: Vec<&str> = a.meshes.iter().map(|m| m.name.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted, "meshes 必须按名排序");
    }

    #[test]
    fn prop_meshes_follow_the_meter_and_base_origin_rules() {
        let Some(set) = kit() else { return };
        for m in &set.meshes {
            let h = m.height();
            assert!(h > 0.05 && h < 40.0, "{} 高度 {h} 不符合米制约定", m.name);
            assert!(
                m.min[1] > -1.0,
                "{} 原点不在底面（min.y={}）",
                m.name,
                m.min[1]
            );
            assert!(m.verts.len() > 24, "{} 顶点过少", m.name);
            let max_idx = *m.indices.iter().max().unwrap();
            assert!(max_idx < m.verts.len() as u32, "{} 索引越界", m.name);
        }
    }

    #[test]
    fn named_props_are_present() {
        let Some(set) = kit() else { return };
        for n in ["building_block", "tree_oak", "container_20ft", "panel_block"] {
            assert!(set.index_of(n).is_some(), "套件缺少 {n}");
        }
    }

    /// 判据：**六个建筑模块的包围盒必须等于设计套件的尺寸契约**（`build_city_kit.py::MODULES`）。
    ///
    /// 为什么需要这一条：仓库里有**两套**生成器都能产出同名的建筑资产 ——
    /// `tools/blender/build_city_kit.py`（2026-09-12 起的设计套件，实际入库的那套）与
    /// `tools/blender/gen_props.py` 的 `ASSETS` 表（旧的参数化建筑，已被取代）。
    /// 后者**高度逐件相同、水平只小 0.14m**（当年就是照同一批槽位标的）⇒ 光看"大概多大"
    /// 分辨不出来：用错生成器重跑并入库，`cargo test` 一路绿灯，而全城会静默退回
    /// `asset_building` 那一代的观感（D11 那条路的老几何）。
    ///
    /// 0.14 = 设计套件的**底座外扩**（±0.06/侧，实测 0.14/轴）—— 两套几何的可分辨特征。
    #[test]
    fn building_assets_match_the_designed_size_contract() {
        let Some(set) = kit() else { return };
        // (名字, w, d, 高度) —— 与 tools/blender/build_city_kit.py::MODULES 同源，改一处必须改两处
        const CONTRACT: [(&str, f32, f32, f32); 6] = [
            ("building_block", 14.0, 10.925, 10.390),
            ("building_wide", 18.0, 9.925, 10.390),
            ("building_tall", 12.0, 9.925, 13.790),
            ("building_corner", 11.0, 10.925, 10.390),
            ("building_shed", 13.0, 8.925, 6.990),
            ("panel_block", 20.5, 12.5, 17.325),
        ];
        const TOL: f32 = 0.02;
        const PLINTH: f32 = 0.14;
        for (name, w, d, h) in CONTRACT {
            let i = set.index_of(name).unwrap_or_else(|| panic!("套件缺少 {name}"));
            let m = &set.meshes[i];
            let (sx, sz) = (m.max[0] - m.min[0], m.max[2] - m.min[2]);
            assert!(
                (sx - (w + PLINTH)).abs() < TOL,
                "{name}: x 尺寸 {sx:.3}，契约 {:.3}（含底座外扩 {PLINTH}）—— 是不是用 gen_props.py 重跑过？",
                w + PLINTH
            );
            assert!(
                (sz - (d + PLINTH)).abs() < TOL,
                "{name}: z 尺寸 {sz:.3}，契约 {:.3}（含底座外扩 {PLINTH}）—— 是不是用 gen_props.py 重跑过？",
                d + PLINTH
            );
            assert!(
                (m.height() - h).abs() < TOL,
                "{name}: 高度 {:.3}，契约 {h:.3}",
                m.height()
            );
            assert!(m.min[1].abs() < 0.01, "{name}: 原点不在底面 min.y={}", m.min[1]);
        }
    }

    #[test]
    fn footprint_is_axis_aligned_at_zero_yaw() {
        let Some(set) = kit() else { return };
        let i = set.index_of("building_block").unwrap();
        let m = &set.meshes[i];
        let (hx, hz) = m.half_footprint();
        let p = PropPlacement::new(i, 10.0, -4.0, 0.0, 1.0, true);
        let (x, z, hw, hd, _, _) = p.aabb(&set).unwrap();
        assert_eq!((x, z), (10.0, -4.0));
        assert!((hw - hx).abs() < 1e-5 && (hd - hz).abs() < 1e-5);
    }

    #[test]
    fn footprint_swaps_axes_at_ninety_degrees() {
        let Some(set) = kit() else { return };
        let i = set.index_of("building_block").unwrap();
        let (hx, hz) = set.meshes[i].half_footprint();
        assert!(hx > hz, "该测试需要一个非正方形足迹");
        let p = PropPlacement::new(i, 0.0, 0.0, FRAC_PI_2, 1.0, true);
        let (_, _, hw, hd, _, _) = p.aabb(&set).unwrap();
        assert!((hw - hz).abs() < 1e-4, "90° 应交换轴: {hw} vs {hz}");
        assert!((hd - hx).abs() < 1e-4, "90° 应交换轴: {hd} vs {hx}");
    }

    #[test]
    fn footprint_at_forty_five_degrees_is_the_exact_rotated_aabb() {
        let Some(set) = kit() else { return };
        let i = set.index_of("building_block").unwrap();
        let (hx, hz) = set.meshes[i].half_footprint();
        let p = PropPlacement::new(i, 0.0, 0.0, std::f32::consts::FRAC_PI_4, 1.0, true);
        let (_, _, hw, hd, _, _) = p.aabb(&set).unwrap();
        // 45° 时两轴相等，且等于 (hx+hz)/√2
        let want = (hx + hz) / 2f32.sqrt();
        assert!((hw - want).abs() < 1e-4, "45° half_w 应为 {want}，实际 {hw}");
        assert!((hd - want).abs() < 1e-4, "45° half_d 应为 {want}，实际 {hd}");
    }

    #[test]
    fn scale_multiplies_the_footprint_and_lifts_the_centre() {
        let Some(set) = kit() else { return };
        let i = set.index_of("container_20ft").unwrap();
        let one = PropPlacement::new(i, 0.0, 0.0, 0.0, 1.0, true).aabb(&set).unwrap();
        let two = PropPlacement::new(i, 0.0, 0.0, 0.0, 2.0, true).aabb(&set).unwrap();
        // 元组不能用变量下标，摊成数组再逐分量比
        let (o, t): ([f32; 6], [f32; 6]) = (one.into(), two.into());
        for k in 2..6 {
            assert!(
                (t[k] - o[k] * 2.0).abs() < 1e-4,
                "分量 {k} 未随 scale 线性放大: {o:?} vs {t:?}"
            );
        }
    }

    /// 手工造一个只有 3 个顶点的网格，绕序与索引都已知，用来精确核对烘焙结果。
    fn tri_set() -> PropSet {
        let verts = vec![
            [1.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, 0.1, 0.2, 0.5, 0.25, 0.125],
            [0.0, 0.0, 2.0, 0.0, 1.0, 0.0, 0.3, 0.4, 0.5, 0.25, 0.125],
            [0.0, 3.0, 0.0, 0.0, 1.0, 0.0, 0.5, 0.6, 0.5, 0.25, 0.125],
        ];
        PropSet {
            lod1: Vec::new(),
            lod2: Vec::new(),
            meshes: vec![PropMesh {
                name: "tri".into(),
                verts,
                indices: vec![0, 1, 2],
                min: [0.0, 0.0, 0.0],
                max: [1.0, 3.0, 2.0],
            }],
        }
    }

    #[test]
    fn single_bin_at_identity_reproduces_source_vertices() {
        let set = tri_set();
        let p = PropPlacement::new(0, 0.0, 0.0, 0.0, 1.0, false);
        let g = merge_binned(&set, &[p], SINGLE_BIN, |_, _| 0.0);
        assert_eq!(g.verts.len(), 3);
        // 顶点位置逐位相同，但索引被刻意换了一次面（适配引擎 CLOCKWISE 约定）
        assert_eq!(g.indices, vec![0, 2, 1], "merge 必须交换三角形第二、三个索引");
        for (a, b) in g.verts.iter().zip(set.meshes[0].verts.iter()) {
            // 布局按导入器（assets.rs）：pos(0..3) nrm(3..6) uv(6..8) color(8..11)。
            // 位置/法线/UV 逐位相同；颜色是唯一被有意调制的通道。
            // ⚠ 本测试旧版把 tint 断言在 6..9 —— 那正是当年通道错位 bug 的形状
            //   （uv 被缩放、只有 color.r 染色），2026-09-19 阴影 LOD 专项修正。
            let geom_a = [a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]];
            let geom_b = [b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]];
            assert_eq!(geom_a, geom_b, "零位姿下位置/法线/UV 必须与源网格逐位相同");
            let tint = placement_tint(&p);
            for k in 0..3 {
                let want = (b[8 + k] * tint[k]).min(1.0);
                assert!(
                    (a[8 + k] - want).abs() < 1e-6,
                    "颜色必须恰为源色 × placement_tint（通道 {k}：得 {} 期望 {want}）",
                    a[8 + k]
                );
            }
        }
    }

    #[test]
    fn single_bin_rotates_positions_and_normals_about_y() {
        let set = tri_set();
        let p = PropPlacement::new(0, 0.0, 0.0, FRAC_PI_2, 1.0, false);
        let g = merge_binned(&set, &[p], SINGLE_BIN, |_, _| 0.0);
        // 源 (1,0,0) 绕 +Y 转 90° → (0,0,-1)
        let v = &g.verts[0];
        assert!(v[0].abs() < 1e-5, "x 应为 0，实际 {}", v[0]);
        assert!((v[2] + 1.0).abs() < 1e-5, "z 应为 -1，实际 {}", v[2]);
        assert!((v[1]).abs() < 1e-5, "y 不受旋转影响，实际 {}", v[1]);
        // 法线 (0,1,0) 保持竖直
        assert!((v[4] - 1.0).abs() < 1e-5, "竖直法线不应被 Y 轴旋转改变");
        // 源 (0,0,2) → (2,0,0)
        let w = &g.verts[1];
        assert!((w[0] - 2.0).abs() < 1e-5 && w[2].abs() < 1e-5, "转后应为 (2,0,0)，实际 {:?}", &w[..3]);
    }

    #[test]
    fn single_bin_applies_ground_then_placement_lift() {
        let set = tri_set();
        let p = PropPlacement::at(0, 5.0, 1.5, 7.0, 0.0, 1.0, false);
        let g = merge_binned(&set, &[p], SINGLE_BIN, |x, z| {
            assert!((x - 5.0).abs() < 1e-5 && (z - 7.0).abs() < 1e-5, "地高应在摆放点采样");
            2.25
        });
        // 源顶点 y=0 的两个点应落在 2.25 + 1.5 = 3.75
        assert!((g.verts[0][1] - 3.75).abs() < 1e-5, "实际 {}", g.verts[0][1]);
        // y=3 的顶点再加上 3·scale
        assert!((g.verts[2][1] - 6.75).abs() < 1e-5, "实际 {}", g.verts[2][1]);
    }

    #[test]
    fn single_bin_rebases_indices_and_keeps_them_in_range() {
        let set = tri_set();
        let ps = vec![
            PropPlacement::new(0, 0.0, 0.0, 0.0, 1.0, false),
            PropPlacement::new(0, 10.0, 0.0, 0.0, 1.0, false),
            PropPlacement::new(0, 20.0, 0.0, 0.0, 1.0, false),
        ];
        let g = merge_binned(&set, &ps, SINGLE_BIN, |_, _| 0.0);
        assert_eq!(g.verts.len(), 9);
        assert_eq!(g.indices.len(), 9);
        // 每件源索引 (0,1,2) 重基后再换面 → (b, b+2, b+1)
        assert_eq!(&g.indices[0..3], &[0, 2, 1], "第一件应重基到 0 并换面");
        assert_eq!(&g.indices[3..6], &[3, 5, 4], "第二件应重基到 3 并换面");
        assert_eq!(&g.indices[6..9], &[6, 8, 7], "第三件应重基到 6 并换面");
        assert!(g.indices.iter().all(|&i| (i as usize) < g.verts.len()));
    }


    /// 🔴 **全局包围盒必须从极值起步** —— 用一档"某一轴全为正"的几何来区分。
    ///
    /// 存在理由（2026-10-15，外部复核指出第 7 条前半，已对着代码确认）：
    /// `merge_binned_impl` 的桶内 `bin_min` / `bin_max` 是对的
    /// （`f32::MAX` / `f32::MIN`），而全局 `out` 原来直接沿用 `BinnedGeometry::default()`
    /// 的 `min/max = [0.0; 3]` ⇒ 只要**所有顶点在某个轴上全为正**（或全负），
    /// 那个轴的 `min`（或 `max`）就被**钉死在 0.0**。
    ///
    /// ⚠️ **为什么不能靠 `single_bin_of_real_kit_is_bounded_and_non_empty` 抓**：
    /// 那批道具摆在 `x = 0, 30, 60…`、且建筑原点在底面 ⇒ x/z 两侧都有顶点、
    /// y 的真实最小值恰好是 0 ⇒ **`[0,0,0]` 默认值与极值初始化结果完全相同**，
    /// 那条断言对那个 bug **不敏感**（实测：去掉极值初始化它照样绿）。
    ///
    /// ⇒ 这里刻意造一个**每个轴都严格大于 0** 的三角形（顶点 `(5,1,5)/(7,1,5)/(5,1,7)`），
    /// 摆在原点不动 ⇒ 任何"从 0 起步"的实现都会算出 `min = (0,0,0)` 而不是 `(5,1,5)`。
    #[test]
    fn merged_bounds_start_from_extremes_not_from_zero() {
        let set = PropSet {
            lod1: Vec::new(),
            lod2: Vec::new(),
            meshes: vec![PropMesh {
                name: "far_corner_tri".into(),
                // 每个轴都严格 > 0 —— 这正是区分"从 0 起步"与"从极值起步"的那一档
                verts: vec![
                    [5.0f32, 1.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                    [7.0, 1.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                    [5.0, 1.0, 7.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.5],
                ],
                indices: vec![0, 1, 2],
                min: [5.0, 1.0, 5.0],
                max: [7.0, 1.0, 7.0],
            }],
        };
        let ps = [PropPlacement::new(0, 0.0, 0.0, 0.0, 1.0, false)];
        let g = merge_binned(&set, &ps, SINGLE_BIN, |_, _| 0.0);
        assert!(!g.verts.is_empty(), "前提：合并应当产出顶点");

        // 从顶点反算真值（独立于实现的初始化方式）
        for k in 0..3 {
            let lo = g.verts.iter().map(|v| v[k]).fold(f32::MAX, f32::min);
            let hi = g.verts.iter().map(|v| v[k]).fold(f32::MIN, f32::max);
            assert_eq!(
                g.min[k], lo,
                "轴 {k}：包围盒下限 {} != 顶点实际最小值 {lo} —— \
                 从 `Default` 的 [0.0;3] 起步时，全正的那个轴会被钉死在 0.0 \
                 （而 `parts.rs` 的 `log::info!` 正是靠这个数告诉人\"道具摆到哪了\"）",
                g.min[k]
            );
            assert_eq!(g.max[k], hi, "轴 {k}：包围盒上限 {} != 顶点实际最大值 {hi}", g.max[k]);
        }
        // 正对照：这档几何确实每个轴都 > 0，否则上面那句"钉死在 0.0"就不成立
        for k in 0..3 {
            assert!(
                g.min[k] > 0.0,
                "前提不成立：轴 {k} 的最小值不是严格正的（{}）—— 这档构造失去了区分度",
                g.min[k]
            );
        }
    }

    #[test]
    fn single_bin_of_real_kit_is_bounded_and_non_empty() {
        let Some(set) = kit() else { return };
        let ps: Vec<PropPlacement> = (0..set.len())
            .map(|i| PropPlacement::new(i, i as f32 * 30.0, 0.0, 0.3, 1.0, false))
            .collect();
        let g = merge_binned(&set, &ps, SINGLE_BIN, |_, _| 0.0);
        assert!(!g.verts.is_empty());
        assert_eq!(g.verts.len(), set.meshes.iter().map(|m| m.verts.len()).sum::<usize>());
        assert_eq!(g.indices.len(), set.meshes.iter().map(|m| m.indices.len()).sum::<usize>());
        assert!(g.indices.iter().all(|&i| (i as usize) < g.verts.len()));
        // 全部套件摊在一条 30m 间隔的直线上，总跨度应当是有限且可预期的量级
        let span = g.max[0] - g.min[0];
        assert!(span > 100.0 && span < 2000.0, "合并后 X 跨度异常：{span}");
        assert!(g.max[1] < 40.0, "合并后高度异常：{}", g.max[1]);

        // 🔴 **包围盒必须与顶点集合的真实极值逐轴相等**
        // （2026-10-15 加，外部复核指出第 7 条前半）：
        // 上面两条断言**对那个 bug 不敏感** —— 道具全在 x>0 且从 0 附近起步，
        // 包围盒下限被钉在 0.0 时 `span` 只差"第一件道具的半宽"，照样落在 [100, 2000] 里。
        // ⇒ 这里**从顶点反算真值**（独立于实现的初始化方式），逐轴比对。
        for k in 0..3 {
            let lo = g.verts.iter().map(|v| v[k]).fold(f32::MAX, f32::min);
            let hi = g.verts.iter().map(|v| v[k]).fold(f32::MIN, f32::max);
            assert_eq!(
                g.min[k], lo,
                "轴 {k}：包围盒下限 {} != 顶点实际最小值 {lo}                  —— 从 `Default` 的 [0.0;3] 起步会让它在全正的一侧被钉死在 0.0",
                g.min[k]
            );
            assert_eq!(
                g.max[k], hi,
                "轴 {k}：包围盒上限 {} != 顶点实际最大值 {hi}",
                g.max[k]
            );
        }
    }

    /// 🔴 **契约表必须与真实资产逐件一致**（2026-10-20，第 13 批复核第 7 条）。
    ///
    /// 契约表是"无资产环境"的唯一尺寸来源；它一旦与资产漂移，桌面端与 Android 端的
    /// 碰撞表又会分叉。反向验证：改动表里任一数字 ⇒ 本判据红。
    /// 没有资产时本判据**跳过**（不是恒真：`prop_set` 为空时打印跳过原因）。
    #[test]
    fn contract_matches_loaded_assets() {
        let Ok(set) = PropSet::load_dir("assets/props") else {
            eprintln!("跳过：本机没有 assets/props（契约表只与真实资产比对）");
            return;
        };
        assert_eq!(
            CONTRACT_SIZES.len(),
            set.meshes.len(),
            "契约表条目数 {} != 资产件数 {} —— 资产增删后必须同步维护契约表",
            CONTRACT_SIZES.len(),
            set.meshes.len()
        );
        for (i, (&(name, w, d, h), mesh)) in CONTRACT_SIZES.iter().zip(set.meshes.iter()).enumerate() {
            assert_eq!(name, mesh.name, "第 {i} 件名字顺序不一致（契约表必须按名字排序）");
            let (hw, hd) = mesh.half_footprint();
            let (aw, ad, ah) = (hw * 2.0, hd * 2.0, mesh.max[1] - mesh.min[1]);
            assert!(
                (w - aw).abs() < 1e-3 && (d - ad).abs() < 1e-3 && (h - ah).abs() < 1e-3,
                "{name} 契约 ({w}, {d}, {h}) 与资产 ({aw}, {ad}, {ah}) 不一致（>1mm）"
            );
        }
    }

    /// 画质 M2 判据：**无 NORMAL 属性的道具必须生成单位平滑法线**。
    /// 反向验证：把 `ensure_smooth_normals` 改成直接 return ⇒ 本判据红。
    #[test]
    fn ensure_smooth_normals_fills_and_preserves() {
        // z=0 平面上的 CCW 四边形：法线应全是 +Z（单位长）
        let mut verts = vec![
            [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ];
        ensure_smooth_normals(&mut verts, &[0, 1, 2, 0, 2, 3]);
        for v in &verts {
            assert!((v[3] * v[3] + v[4] * v[4] + v[5] * v[5] - 1.0).abs() < 1e-4, "法线未归一化");
            assert!(v[5] > 0.99, "平面法线应指向 +Z，实际 {:?}", &v[3..6]);
        }
        // 🔴 **契约变更（2026-11-07）**：资产自带法线**会被重算覆盖**。
        // 原因：GLB 在 UV/材质接缝处复制顶点、各带不同朝向的法线，光照会出现一条固定的硬分界
        // （玩家报的"上深下浅、随俯仰移动"）。旧断言"已有法线必须原样保留"正是那条缺陷的成因，
        // 现在改为：**一律按位置合并重算**。
        // 平面上的三角形（CCW），但**旧的错误法线是 -Z**：重算后必须变成 +Z（跟着几何走）。
        let mut with_n = vec![
            [0.0f32, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [0.0, 1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ];
        ensure_smooth_normals(&mut with_n, &[0, 1, 2]);
        assert!(
            with_n.iter().all(|v| v[5] > 0.99),
            "重算后法线应跟着几何走（+Z），旧的 -Z 必须被覆盖，实际 {:?}",
            &with_n[0][3..6]
        );

        // 硬边保持锐利：一个立方体的两个相邻面共享位置，夹角 90° > 50° ⇒ **不合并**。
        // 顶点：0..3 是 z=0 面、4..7 是同位置的 z=1 面（位置量化后会撞在一起）。
        let mut boxy = vec![
            [0.0f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
        ];
        ensure_smooth_normals(&mut boxy, &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7]);
        // 0 号顶点（z=0 面）与 5/6 号（xz 面）位置不同；4 号与 1 号同位但夹角 90° ⇒ 各自保留
        let n1 = [boxy[1][3], boxy[1][4], boxy[1][5]];
        let n4 = [boxy[4][3], boxy[4][4], boxy[4][5]];
        let dot = n1[0] * n4[0] + n1[1] * n4[1] + n1[2] * n4[2];
        assert!(dot < 0.9, "90° 硬边不该被合并成平均法线（dot={dot}）");
        // 坏索引：不 panic、不生成（保持零）
        let mut bad = vec![[0.0f32; 11]; 3];
        ensure_smooth_normals(&mut bad, &[0, 1, 99]);
        assert!(bad.iter().all(|v| v[3] == 0.0 && v[4] == 0.0 && v[5] == 0.0));
    }

}

#[cfg(test)]
mod merge_chunks_tests {
    use super::*;

    fn mesh(name: &str, base_xy: f32, tri_off: u32) -> PropMesh {
        // 两三角的一个小面片：位置整体平移 base_xy，索引各自从 0 开始（模拟"每块独立"）
        let v = |dx: f32, dy: f32| [base_xy + dx, dy, base_xy, 0.0, 1.0, 0.0, 0.0, 0.0, 0.6, 0.6, 0.6];
        PropMesh {
            name: name.to_string(),
            verts: vec![v(0.0, 0.0), v(2.0, 0.0), v(0.0, 4.0)],
            indices: vec![0 + tri_off, 1 + tri_off, 2 + tri_off],
            min: [base_xy, 0.0, base_xy],
            max: [base_xy + 2.0, 4.0, base_xy],
        }
    }

    /// **每块一个 bin**：`merge_chunks` 的输出桶数必须等于块数，且每桶的
    /// `first_index / index_count` 正好覆盖它自己那段索引。
    ///
    /// 这条守着 2026-11-04 那个事故的一半：当时 chunk 与道具共用合并缓冲区，
    /// 桶的索引区间记错 ⇒ 屏幕上出现与块数无关的畸形几何。
    #[test]
    fn one_bin_per_chunk_with_exact_index_ranges() {
        let set = ChunkSet {
            meshes: vec![mesh("chunk_a", 0.0, 0), mesh("chunk_b", 10.0, 0)],
        };
        let g = merge_chunks(&set);
        assert_eq!(g.bins.len(), 2, "桶数必须等于块数");
        assert_eq!(g.indices.len(), 6);
        for (i, bin) in g.bins.iter().enumerate() {
            assert_eq!(bin.index_count, 3, "第 {i} 桶该有 3 个索引");
            assert_eq!(bin.first_index, (i * 3) as u32, "第 {i} 桶的 first_index 不对");
            // 桶内索引必须落在该桶自己的顶点区间里
            let lo = bin.min_vertex;
            let hi = bin.max_vertex;
            for k in bin.first_index..bin.first_index + bin.index_count {
                let idx = g.indices[k as usize];
                assert!(
                    (lo..=hi).contains(&idx),
                    "第 {i} 桶的索引 {idx} 超出自己的顶点区间 [{lo},{hi}]"
                );
            }
        }
    }

    /// **索引必须按块偏移**：第二块的索引要整体加上第一块的顶点数，
    /// 否则两块会引用同一批顶点（画面表现为"第二块变成第一块的形状"）。
    #[test]
    fn indices_of_later_chunks_are_offset_by_vertex_base() {
        let set = ChunkSet {
            meshes: vec![mesh("chunk_a", 0.0, 0), mesh("chunk_b", 10.0, 0)],
        };
        let g = merge_chunks(&set);
        assert_eq!(&g.indices[0..3], &[0, 1, 2], "第一块不该被偏移");
        assert_eq!(&g.indices[3..6], &[3, 4, 5], "第二块必须整体偏移 3（第一块的顶点数）");
    }

    /// 全局包围盒必须覆盖所有块（含**后面**的块），否则剔除会把远处的块裁掉。
    #[test]
    fn global_bounds_cover_all_chunks() {
        let set = ChunkSet {
            meshes: vec![mesh("chunk_a", 0.0, 0), mesh("chunk_b", 10.0, 0)],
        };
        let g = merge_chunks(&set);
        assert!((g.min[0] - 0.0).abs() < 1e-4, "min.x 应取所有块的最小值");
        assert!((g.max[0] - 12.0).abs() < 1e-4, "max.x 应取所有块的最大值（10+2）");
        assert!((g.max[1] - 4.0).abs() < 1e-4, "max.y 应是块内最高点");
    }

    /// 空集合 ⇒ 空几何、**0 桶**（调用方据此跳过上传；0 桶时不能去读 bins[0]）。
    #[test]
    fn empty_set_yields_no_bins() {
        let g = merge_chunks(&ChunkSet { meshes: Vec::new() });
        assert!(g.verts.is_empty() && g.indices.is_empty());
        assert!(g.bins.is_empty());
    }
}

#[cfg(test)]
mod load_from_source_tests {
    use super::*;
    use crate::engine::asset_source::{AssetSource, FsSource, MemSource};

    /// **端到端**：用 `MemSource` 跑完整的道具加载流程。
    ///
    /// 这条判据守的是 **Android 那条路径**：`AAssetManager` 与 `MemSource` 一样，
    /// 既不支持 `std::fs`、也不允许我们自己造目录 —— 只要"读字节 + 列目录"两个能力齐了，
    /// 加载器就必须能工作。做法：先用 `FsSource` 从真实仓库取两件道具的字节塞进 `MemSource`，
    /// 再用 `load_from(&mem, ...)` 加载，断言件数与名字都对。
    #[test]
    fn prop_set_loads_through_a_non_fs_source() {
        let fs = FsSource;
        let all = fs.list_dir("assets/props").expect("列举真实 assets/props 失败");
        let picked: Vec<String> = all
            .into_iter()
            .filter(|p| p.ends_with(".glb") && !p.contains("_lod1") && !p.contains("_lod2"))
            .take(2)
            .collect();
        assert!(picked.len() >= 2, "assets/props 里不足两件基础网格，判据无法成立");

        let mut mem = MemSource::new();
        for p in &picked {
            let bytes = fs.read(p).expect("读取真实道具失败");
            mem.insert(p, bytes);
        }
        // 只喂这两件 ⇒ 加载器必须只看到这两件（说明它真的走了传入的来源）
        let set = PropSet::load_from(&mem, "assets/props").expect("从 MemSource 加载失败");
        assert_eq!(set.len(), 2, "从 MemSource 加载到的件数不对");
        // 而且**不能**看到仓库里其他道具（防"悄悄回退到 std::fs"）
        assert!(
            set.len() < 10,
            "从 MemSource 拿到 {} 件（远多于 2） —— 说明加载器回退到了 std::fs",
            set.len()
        );
    }

    /// 反向验证：来源里没有这个目录时，必须**报错**而不是静默返回空集。
    /// （空集会让上层以为"本关没有道具"，属于最难查的那类静默失败。）
    #[test]
    fn missing_directory_is_an_error_not_an_empty_set() {
        let mem = MemSource::new();
        assert!(PropSet::load_from(&mem, "assets/props").is_err());
    }

    /// `ChunkSet::load_from` 同样走传入来源：给 0 件时返回 `None`（可选资产的语义）。
    #[test]
    fn chunk_set_through_source_returns_none_when_empty() {
        let mem = MemSource::new();
        assert!(ChunkSet::load_from(&mem, "assets/city_chunks").is_none());
    }
}

#[cfg(test)]
mod lod_tests {
    use super::*;

    /// **LOD 与整模的分桶必须逐桶对齐**（2026-10-31）：远处桶直接用 `prop_lod_bins[i]`
    /// 的 first_index/index_count ⇒ 前提是第 i 个桶在两套里是同一批摆放。
    ///
    /// 🔴 来自一次真实事故：首版拿整模的 first_index 去画低模缓冲，现场症状是
    /// "灌木/树被贴成亮绿色块"。这条判据钉住"两套桶顺序一致"这个前提。
    #[test]
    fn lod_bins_align_with_full_bins() {
        let Ok(set) = PropSet::load_dir("assets/props") else {
            eprintln!("跳过：本机没有 assets/props");
            return;
        };
        if set.lod1.is_empty() {
            eprintln!("跳过：没有 _lod1 资产");
            return;
        }
        // 用契约表造确定性摆放：每件沿 x 排开，覆盖全部件。
        let placements: Vec<PropPlacement> = CONTRACT_SIZES
            .iter()
            .enumerate()
            .map(|(i, &(name, ..))| {
                PropPlacement {
                    mesh: set.index_of(name).expect("契约里的件必须在套件里"),
                    x: i as f32 * 12.0,
                    y: 0.0,
                    z: 0.0,
                    yaw: 0.3,
                    scale: 1.0,
                    solid: false,
                    tint: None,
                    atlas_cell: None,
                    uv_scale: 1.0,
                }
            })
            .collect();
        let full = merge_binned(&set, &placements, 40.0, |_, _| 0.0);
        let lod = merge_binned_lod(&set, &placements, 40.0, |_, _| 0.0);
        assert_eq!(full.bins.len(), lod.bins.len(), "两套分桶数量不同");
        for (i, (a, b)) in full.bins.iter().zip(lod.bins.iter()).enumerate() {
            // 容差 0.5m：桶心 = **几何包围盒中心**，抽面会改动包围盒（实测最大差 0.33m，
            // 出现在低模抽面很重的件上），这不是顺序错位；**顺序错位会差几十米**。
            let dx = (a.center[0] - b.center[0]).abs();
            let dz = (a.center[2] - b.center[2]).abs();
            assert!(
                dx < 0.5 && dz < 0.5,
                "第 {i} 个桶的 center 差太多（dx={dx:.6} dz={dz:.6}）⇒ 两套桶顺序不一致"
            );
        }
    }
}


#[cfg(test)]
mod uv_sanitize_tests {
    use super::*;

    fn prop(name: &str, uvs: &[(f32, f32)]) -> PropMesh {
        let verts = uvs
            .iter()
            .map(|&(u, v)| [0.0f32, 0.0, 0.0, 0.0, 1.0, 0.0, u, v, 0.5, 0.5, 0.5])
            .collect();
        PropMesh {
            name: name.to_string(),
            verts,
            indices: vec![0, 1, 2],
            min: [0.0; 3],
            max: [1.0; 3],
        }
    }

    /// 事故真值：`utility_pole.glb` 的 UV 是常数 (0.50, 0.50) ⇒ 必须被清零。
    #[test]
    fn constant_uv_is_zeroed() {
        let mut set = PropSet {
            meshes: vec![prop("utility_pole", &[(0.5, 0.5), (0.5, 0.5), (0.5, 0.5)])],
            lod1: Vec::new(),
            lod2: Vec::new(),
        };
        assert_eq!(set.sanitize_degenerate_uv(), 1);
        assert!(set.meshes[0].verts.iter().all(|v| v[6] == 0.0 && v[7] == 0.0));
    }

    /// 反向验证：正常 UV（有跨度）**一个字节都不许动**，否则会把所有贴图件打回纯色。
    #[test]
    fn normal_uv_is_left_untouched() {
        let mut set = PropSet {
            meshes: vec![prop("bench", &[(0.25, 0.50), (0.31, 0.52), (0.29, 0.60)])],
            lod1: Vec::new(),
            lod2: Vec::new(),
        };
        assert_eq!(set.sanitize_degenerate_uv(), 0);
        assert_eq!(set.meshes[0].verts[0][6], 0.25);
        assert_eq!(set.meshes[0].verts[2][7], 0.60);
    }

    #[test]
    fn explicit_prop_tint_overrides_procedural_hash() {
        let mut mesh = prop("custom", &[(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)]);
        for v in &mut mesh.verts {
            v[8] = 1.0;
            v[9] = 1.0;
            v[10] = 1.0;
        }
        let set = PropSet {
            meshes: vec![mesh],
            lod1: Vec::new(),
            lod2: Vec::new(),
        };
        let p = PropPlacement::new(0, 12.0, -40.0, 0.0, 1.0, false).with_tint([0.5, 0.25, 0.125]);
        let merged = merge_binned(&set, &[p], 40.0, |_, _| 0.0);
        assert!((merged.verts[0][8] - 0.5).abs() < 1e-6);
        assert!((merged.verts[0][9] - 0.25).abs() < 1e-6);
        assert!((merged.verts[0][10] - 0.125).abs() < 1e-6);
    }
}
