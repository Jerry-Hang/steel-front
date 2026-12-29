//! 场景层：实体 + 变换 + 上下层级 —— **引擎化的地基**（2026-11-24 立，见 `docs/ENGINE-PLAN.md`）。
//!
//! 为什么先做它：编辑器里"拖拽一个物体"、渲染器"画一个物体"、AI 接口"移动一个物体"，
//! 这三件事改的都是同一个东西 —— **一张 `Transform` 表**。三者共用这张表，才才算得上
//! "人在编辑器里编辑的同时，AI 通过接口操作同一个场景"。
//!
//! 设计约束（与仓库既有约定一致）：
//! - **零第三方依赖**（`glam` 是已有的直接依赖，允许）。
//! - **`EntityId` 带 generation**：删除后旧 id 必须失效，否则"删掉的实体又被改到"这类
//!   静默事故会一直存在（本仓对"静默错误"的红线见 `docs/pitfalls/lying-gates.md`）。
//! - **上下成环必须当场报错**：层级是树，不是图。宁可返回 `Err` 也不要静默截断。

use glam::{Mat4, Quat, Vec3};

/// 实体句柄：`index` 指向槽位，`generation` 区分"同一槽位被复用"的前后两代。
///
/// 为什么不用裸 `usize`：删除后槽位会被新实体复用，裸下标会让**旧句柄悄悄指向新实体**。
/// 这类错误不会崩、不会报，只会让"我明明删了它"变成"它跑到别处去了"。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EntityId {
    index: u32,
    generation: u32,
}

/// 局部变换（相对上层节点）。组合顺序固定为 **T ∘ R ∘ S**（先缩放、再旋转、最后平移），
/// 与 Unity/Unreal 的常规一致 —— 编辑器 gizmo 拖动时依赖这个顺序。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn from_translation(translation: Vec3) -> Self {
        Transform {
            translation,
            ..Transform::IDENTITY
        }
    }

    /// 局部矩阵 = T · R · S。
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// 场景层可能返回的错误。全部是"调用方必须处理"的：没有静默兜底。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneError {
    /// 句柄无效（已删除，或从未存在，或属于被复用的上一代）。
    NoSuchEntity(EntityId),
    /// 把节点挂到自己或自己的后代下 ⇒ 成环。
    WouldCycle,
}

/// 实体默认材质颜色（与渲染快照默认颜色同源）。
pub const DEFAULT_TINT: [f32; 3] = [0.35, 0.85, 1.0];
/// 资产实例化默认材质颜色（白，保留 GLB 原材质/顶点色，避免被蓝青染色）。
pub const DEFAULT_PROP_TINT: [f32; 3] = [1.0, 1.0, 1.0];
/// 空工程默认太阳角 `(azim_deg, elev_deg)`。
pub const DEFAULT_PROJECT_SUN: (f32, f32) = (220.0, 45.0);

/// 场景级环境/渲染参数（World Settings）。默认值与既有默认渲染逐位一致。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EnvSettings {
    /// 雾强倍率（默认 1.0；0 = 关雾，>1 = 雾更重且起雾更近）。
    pub fog_density: f32,
    /// 曝光倍率（默认 1.0；作用于 ACES Tonemap 之前）。
    pub exposure: f32,
    /// 天空与远雾色调倍率（默认 `[1.0, 1.0, 1.0]`，线性 RGB）。
    pub sky_tint: [f32; 3],
}

impl Default for EnvSettings {
    fn default() -> Self {
        Self {
            fog_density: 1.0,
            exposure: 1.0,
            sky_tint: [1.0, 1.0, 1.0],
        }
    }
}

/// 检视面板与 `scene.set_env <preset>` 共用的预设循环表。
pub const ENV_PRESETS: [(&str, EnvSettings); 3] = [
    (
        "clear",
        EnvSettings {
            fog_density: 1.0,
            exposure: 1.0,
            sky_tint: [1.0, 1.0, 1.0],
        },
    ),
    (
        "hazy",
        EnvSettings {
            fog_density: 3.5,
            exposure: 0.90,
            sky_tint: [0.85, 0.88, 0.92],
        },
    ),
    (
        "dusk",
        EnvSettings {
            fog_density: 1.8,
            exposure: 0.85,
            sky_tint: [1.25, 0.72, 0.45],
        },
    ),
];

/// 实体的骨骼动画播放状态（仅在有值时参与存盘、转储与运行期时间步进）。
#[derive(Debug, Clone, PartialEq)]
pub struct AnimState {
    pub clip: String,
    pub time: f32,
    pub speed: f32,
}

/// 引擎内置行为列表（非解释器，最小确定性组件入口）。
///
/// 所有内置行为均**作用在局部变换（`Slot.local`）或局部材质**上，
/// 再通过节点层级矩阵（`world_matrix = parent_world * local`）合成世界变换。
pub const BUILTIN_BEHAVIORS: [&str; 6] = [
    "spin",
    "bob",
    "orbit",
    "orbit_local",
    "pulse_tint",
    "face_camera",
];

/// 计算仅绕 Y 轴朝向相机的偏航角（弧度），使局部 `+Z` 对准相机水平方位。
#[inline]
pub fn billboard_y_yaw(world_pos: Vec3, cam_pos: Vec3) -> Option<f32> {
    let dx = cam_pos.x - world_pos.x;
    let dz = cam_pos.z - world_pos.z;
    if !dx.is_finite() || !dz.is_finite() || dx * dx + dz * dz <= 1e-8 {
        None
    } else {
        Some(dx.atan2(dz))
    }
}

/// 判断行为名是否为受支持的内置行为。
pub fn is_valid_behavior(name: &str) -> bool {
    BUILTIN_BEHAVIORS.contains(&name)
}

struct Slot {
    generation: u32,
    alive: bool,
    /// **只读标记**：这类实体是"镜像"（每帧由玩法层重写），
    /// 编辑器/命令不许改它，存盘也不写它。
    ///
    /// 不加这个标记的后果很具体：镜像实体在场景里可选中、可拖动、可删，
    /// 而下一帧就被玩法层覆盖 ⇒ 用户看到"改了没反应"；更糟的是**存盘会把它们写进关卡**，
    /// 下次读回凭空多出一批实体，且看起来像关卡本来就有的。
    readonly: bool,
    /// 网格资产路径（`assets/props/x.glb`）。`None` = 没有网格（画方块）。
    ///
    /// 存**相对路径**而不是"加载后的几何"：场景要能存盘、要能跨进程读回，
    /// 而几何是资产系统的分工。等渲染器要画的时候再按路径取（同一路径只加载一次）。
    mesh: Option<String>,
    /// 是否进渲染快照（`SceneView`）。默认 true：`scene.spawn` 出来的东西就是"看得见的物体"；
    /// 世界根与玩家由 `Game::new` 显式关掉（它们是场景结构，不是要画的东西）。
    visible: bool,
    tint: [f32; 3],
    emissive: f32,
    atlas_cell: Option<(u8, u8)>,
    uv_scale: f32,
    anim: Option<AnimState>,
    behavior: Option<String>,
    behavior_rate: f32,
    behavior_time: f32,
    parent: Option<EntityId>,
    children: Vec<EntityId>,
    local: Transform,
}

/// 场景：一张槽位表（实体表）。**只有变换与层级**，组件表在后续阶段加（见 P0/P1 计划）。
pub struct Scene {
    slots: Vec<Slot>,
    alive: usize,
    /// 全局太阳角 `(azim_deg, elev_deg)`；`None` = 使用关卡默认值或环境变量。
    sun: Option<(f32, f32)>,
    /// 全局环境/渲染参数（雾强 / 曝光 / 天空色调）；`None` = 沿用默认值。
    env: Option<EnvSettings>,
    /// 编辑器 gizmo 位置吸附步长（米）；`0.0` = 关闭。
    snap_grid: f32,
    /// 编辑器 gizmo 旋转角度吸附步长（度）；`0.0` = 关闭。
    snap_angle: f32,
    /// 工程名称（`project.new [name]` 写入，存盘随工程头持久化）。
    project_name: Option<String>,
    /// 当前工程所在目录（仅运行期 `RV3D_PROJECT` 资产解析用，不落盘）。
    project_base_dir: Option<std::path::PathBuf>,
    /// 上次存盘 / 读入的工程文件路径（第 33 批；仅运行期，供 `project.save` / `project.load`
    /// 无参复用与 Ctrl+S 用；不进 TOML，也不随 `clear()` 清掉 —— undo 不能清掉"我在存哪个文件"）。
    project_file: Option<std::path::PathBuf>,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        Scene {
            slots: Vec::new(),
            alive: 0,
            sun: None,
            env: None,
            snap_grid: 0.0,
            snap_angle: 0.0,
            project_name: None,
            project_base_dir: None,
            project_file: None,
        }
    }

    /// 存活实体数。
    pub fn len(&self) -> usize {
        self.alive
    }

    /// 全局太阳角 `(方位角, 高度角)`（度）；`None` = 沿用默认。
    pub fn sun(&self) -> Option<(f32, f32)> {
        self.sun
    }

    /// 设置全局太阳角 `(方位角, 高度角)`（度）；传 `None` 恢复默认。
    pub fn set_sun(&mut self, sun: Option<(f32, f32)>) {
        self.sun = sun;
    }

    /// 全局环境/渲染参数；`None` = 沿用默认。
    pub fn env(&self) -> Option<EnvSettings> {
        self.env
    }

    /// 实际生效的环境参数（未设置时返回 `EnvSettings::default()`）。
    pub fn effective_env(&self) -> EnvSettings {
        self.env.unwrap_or_default()
    }

    /// 设置全局环境参数；传 `None` 恢复默认。
    pub fn set_env(&mut self, env: Option<EnvSettings>) {
        self.env = env;
    }

    /// 网格吸附步长（米，`0.0` = 关）。
    pub fn snap_grid(&self) -> f32 {
        self.snap_grid
    }

    /// 设置网格吸附步长（米；`<= 0.0` 关）。
    pub fn set_snap_grid(&mut self, meters: f32) {
        self.snap_grid = if meters.is_finite() && meters > 0.0 {
            meters
        } else {
            0.0
        };
    }

    /// 旋转角度吸附步长（度，`0.0` = 关）。
    pub fn snap_angle(&self) -> f32 {
        self.snap_angle
    }

    /// 设置旋转角度吸附步长（度；`<= 0.0` 关）。
    pub fn set_snap_angle(&mut self, degrees: f32) {
        self.snap_angle = if degrees.is_finite() && degrees > 0.0 {
            degrees
        } else {
            0.0
        };
    }

    /// 工程名称（无名或未新建空工程时为 `None`）。
    pub fn project_name(&self) -> Option<&str> {
        self.project_name.as_deref()
    }

    /// 设置工程名称。
    pub fn set_project_name(&mut self, name: Option<String>) {
        self.project_name = name;
    }

    /// 工程文件所在基准目录（运行期随 `RV3D_PROJECT` / `project.load` 更新）。
    pub fn project_base_dir(&self) -> Option<&std::path::Path> {
        self.project_base_dir.as_deref()
    }

    /// 设置运行期工程资产基准目录。
    pub fn set_project_base_dir(&mut self, dir: Option<std::path::PathBuf>) {
        self.project_base_dir = dir;
    }

    /// 上次存盘 / 读入的工程文件（`project.save` / `project.load` 无参复用）。
    pub fn project_file(&self) -> Option<&std::path::Path> {
        self.project_file.as_deref()
    }

    /// 记住工程文件路径（`project.new` 会清成 None，避免新工程 Ctrl+S 覆盖旧工程）。
    pub fn set_project_file(&mut self, path: Option<std::path::PathBuf>) {
        self.project_file = path;
    }

    /// 清空所有实体（读回场景文件前用）。
    ///
    /// 实现上**不重建 `Scene`**，而是把每个槽位置为存活=false 并把代号 +1：
    /// 这样外面持有的旧句柄（编辑器选中项、AI 侧记下的 id）会立刻失效，
    /// 而不是悄悄指向重建后的新实体。整表换掉看起来更干净，但会让旧句柄指向新实体。
    pub fn clear(&mut self) {
        for slot in self.slots.iter_mut() {
            if slot.alive {
                slot.alive = false;
                slot.atlas_cell = None;
                slot.uv_scale = 1.0;
                slot.anim = None;
                slot.parent = None;
                slot.children.clear();
                slot.generation = slot.generation.wrapping_add(1);
            }
        }
        self.alive = 0;
        self.sun = None;
        self.env = None;
        self.snap_grid = 0.0;
        self.snap_angle = 0.0;
        self.project_name = None;
        self.project_base_dir = None;
    }

    /// 该实体是否只读（镜像实体）。
    pub fn is_readonly(&self, id: EntityId) -> bool {
        self.slots
            .get(id.index as usize)
            .filter(|s| s.alive && s.generation == id.generation)
            .map(|s| s.readonly)
            .unwrap_or(false)
    }

    /// 设置只读标记（镜像实体用；不是"权限"，是"这份数据每帧会被别人重写"的声明）。
    pub fn set_readonly(&mut self, id: EntityId, on: bool) -> Result<(), SceneError> {
        self.slot_mut(id)?.readonly = on;
        Ok(())
    }

    /// 该实体的网格资产路径（没有则 `None`）。
    pub fn mesh_of(&self, id: EntityId) -> Option<String> {
        self.slots
            .get(id.index as usize)
            .filter(|s| s.alive && s.generation == id.generation)
            .and_then(|s| s.mesh.clone())
    }

    /// 绑定网格资产。传 `None` 表示恢复成方块。
    pub fn set_mesh(&mut self, id: EntityId, mesh: Option<String>) -> Result<(), SceneError> {
        self.slot_mut(id)?.mesh = mesh;
        Ok(())
    }

    /// 是否参与渲染（快照 `SceneView` 只取 true 的）。
    pub fn is_visible(&self, id: EntityId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|s| s.alive && s.generation == id.generation && s.visible)
    }

    pub fn set_visible(&mut self, id: EntityId, visible: bool) -> Result<(), SceneError> {
        self.slot_mut(id)?.visible = visible;
        Ok(())
    }

    /// 遍历所有存活实体（槽位顺序）以及它们的局部变换。
    ///
    /// 序列化（`engine::scene_io`）与编辑器场景树都靠它 —— 遍历顺序稳定，
    /// 存出来的文件 diff 才可读（不是每次跑都换一个顺序）。
    pub fn iter_alive(&self) -> impl Iterator<Item = (EntityId, Transform)> + '_ {
        self.slots.iter().enumerate().filter_map(|(i, s)| {
            s.alive.then_some((
                EntityId {
                    index: i as u32,
                    generation: s.generation,
                },
                s.local,
            ))
        })
    }

    /// 槽位下标（**只给序列化/诊断用**：它是实现细节，不是身份，身份是 `EntityId`）。
    pub fn index_of(&self, id: EntityId) -> usize {
        id.index as usize
    }

    /// 按槽位下标查找存活实体（命令接口 `<id>` 解析用）。
    pub fn entity_at_index(&self, index: usize) -> Option<EntityId> {
        self.slots.get(index).filter(|s| s.alive).map(|s| EntityId {
            index: index as u32,
            generation: s.generation,
        })
    }

    pub fn is_alive(&self, id: EntityId) -> bool {
        self.slots
            .get(id.index as usize)
            .is_some_and(|s| s.alive && s.generation == id.generation)
    }

    fn slot(&self, id: EntityId) -> Result<&Slot, SceneError> {
        match self.slots.get(id.index as usize) {
            Some(s) if s.alive && s.generation == id.generation => Ok(s),
            _ => Err(SceneError::NoSuchEntity(id)),
        }
    }

    fn slot_mut(&mut self, id: EntityId) -> Result<&mut Slot, SceneError> {
        match self.slots.get_mut(id.index as usize) {
            Some(s) if s.alive && s.generation == id.generation => Ok(s),
            _ => Err(SceneError::NoSuchEntity(id)),
        }
    }

    /// 新建实体。`parent` 必须是有效句柄。
    pub fn spawn(&mut self, parent: Option<EntityId>, local: Transform) -> EntityId {
        if let Some(p) = parent {
            // 上层句柄无效时不建半个实体出来：直接当作编程错误暴露（调用方应先 is_alive）。
            assert!(self.is_alive(p), "spawn: 上层句柄无效 {p:?}");
        }
        // 复用第一个空槽（编辑器里会反复增删，不留空洞）。
        let index = match self.slots.iter().position(|s| !s.alive) {
            Some(i) => i,
            None => {
                self.slots.push(Slot {
                    generation: 0,
                    alive: false,
                    mesh: None,
                    readonly: false,
                    visible: true,
                    tint: DEFAULT_TINT,
                    emissive: 0.0,
                    atlas_cell: None,
                    uv_scale: 1.0,
                    anim: None,
                    behavior: None,
                    behavior_rate: 1.0,
                    behavior_time: 0.0,
                    parent: None,
                    children: Vec::new(),
                    local: Transform::IDENTITY,
                });
                self.slots.len() - 1
            }
        };
        let slot = &mut self.slots[index];
        slot.alive = true;
        slot.visible = true;
        slot.mesh = None;
        slot.readonly = false;
        slot.tint = DEFAULT_TINT;
        slot.emissive = 0.0;
        slot.atlas_cell = None;
        slot.uv_scale = 1.0;
        slot.anim = None;
        slot.behavior = None;
        slot.behavior_rate = 1.0;
        slot.behavior_time = 0.0;
        slot.parent = parent;
        slot.children.clear();
        slot.local = local;
        let id = EntityId {
            index: index as u32,
            generation: slot.generation,
        };
        if let Some(p) = parent {
            // 上面已断言存活，这里不会再失败。
            if let Ok(ps) = self.slot_mut(p) {
                ps.children.push(id);
            }
        }
        self.alive += 1;
        id
    }

    /// 删除实体**及其全部后代**（级联）。
    ///
    /// 级联是硬要求：编辑器里删一个上层节点却留下没人管的深层后代，下一帧就会看到"删不掉的残留"。
    pub fn despawn(&mut self, id: EntityId) -> Result<(), SceneError> {
        self.slot(id)?; // 校验句柄
        // 先收集整棵子树（显式栈，不递归 —— 层级可能很深）。
        let mut stack = vec![id];
        let mut doomed: Vec<EntityId> = Vec::new();
        while let Some(cur) = stack.pop() {
            if let Ok(s) = self.slot(cur) {
                stack.extend(s.children.iter().copied());
                doomed.push(cur);
            }
        }
        // 把自己从上层节点的 children 里摘掉（上层不受影响）
        if let Ok(parent) = self.parent(id) {
            if let Some(p) = parent {
                if let Ok(ps) = self.slot_mut(p) {
                    ps.children.retain(|c| *c != id);
                }
            }
        }
        for e in doomed {
            if let Some(s) = self.slots.get_mut(e.index as usize) {
                s.alive = false;
                s.atlas_cell = None;
                s.uv_scale = 1.0;
                s.anim = None;
                s.parent = None;
                s.children.clear();
                // 代号自增 ⇒ 旧句柄永久失效（除非它恰好绕满 2^32 代）
                s.generation = s.generation.wrapping_add(1);
            }
            self.alive -= 1;
        }
        Ok(())
    }

    pub fn local(&self, id: EntityId) -> Result<Transform, SceneError> {
        Ok(self.slot(id)?.local)
    }

    pub fn set_local(&mut self, id: EntityId, local: Transform) -> Result<(), SceneError> {
        self.slot_mut(id)?.local = local;
        Ok(())
    }

    pub fn tint_of(&self, id: EntityId) -> Result<[f32; 3], SceneError> {
        Ok(self.slot(id)?.tint)
    }

    pub fn set_tint(&mut self, id: EntityId, rgb: [f32; 3]) -> Result<(), SceneError> {
        let s = self.slot_mut(id)?;
        s.tint = [
            if rgb[0].is_finite() { rgb[0].clamp(0.0, 1.0) } else { s.tint[0] },
            if rgb[1].is_finite() { rgb[1].clamp(0.0, 1.0) } else { s.tint[1] },
            if rgb[2].is_finite() { rgb[2].clamp(0.0, 1.0) } else { s.tint[2] },
        ];
        Ok(())
    }

    pub fn emissive_of(&self, id: EntityId) -> Result<f32, SceneError> {
        Ok(self.slot(id)?.emissive)
    }

    pub fn set_emissive(&mut self, id: EntityId, intensity: f32) -> Result<(), SceneError> {
        let s = self.slot_mut(id)?;
        if intensity.is_finite() {
            s.emissive = intensity.max(0.0);
        }
        Ok(())
    }

    pub fn atlas_cell_of(&self, id: EntityId) -> Result<Option<(u8, u8)>, SceneError> {
        Ok(self.slot(id)?.atlas_cell)
    }

    pub fn uv_scale_of(&self, id: EntityId) -> Result<f32, SceneError> {
        Ok(self.slot(id)?.uv_scale)
    }

    /// 设置实体贴图图集槽位 `(col, row)`（`0..4`）与 UV 平铺倍数；传 `None` 清除并重置 `uv_scale=1.0`。
    pub fn set_atlas_cell(
        &mut self,
        id: EntityId,
        cell: Option<(u8, u8)>,
        uv_scale: f32,
    ) -> Result<(), SceneError> {
        let s = self.slot_mut(id)?;
        s.atlas_cell = cell.map(|(c, r)| (c.min(3), r.min(3)));
        if s.atlas_cell.is_none() {
            s.uv_scale = 1.0;
        } else if uv_scale.is_finite() && uv_scale > 0.0 {
            s.uv_scale = uv_scale;
        }
        Ok(())
    }

    pub fn anim_of(&self, id: EntityId) -> Result<Option<AnimState>, SceneError> {
        Ok(self.slot(id)?.anim.clone())
    }

    pub fn set_anim(&mut self, id: EntityId, anim: Option<AnimState>) -> Result<(), SceneError> {
        let s = self.slot_mut(id)?;
        s.anim = anim.map(|mut a| {
            if !a.time.is_finite() {
                a.time = 0.0;
            }
            if !a.speed.is_finite() {
                a.speed = 1.0;
            }
            a
        });
        Ok(())
    }

    /// 播放态按 `dt` 推进场景内全部实体的动画时间；编辑态保持静止（只读转储哈希逐帧相同）。
    pub fn step_animations(&mut self, play: bool, dt: f32) {
        if !play || !dt.is_finite() || dt <= 0.0 {
            return;
        }
        for slot in &mut self.slots {
            if !slot.alive {
                continue;
            }
            if let Some(anim) = slot.anim.as_mut() {
                if anim.speed.is_finite() {
                    anim.time += dt * anim.speed;
                }
            }
        }
    }

    pub fn behavior_of(&self, id: EntityId) -> Result<Option<String>, SceneError> {
        Ok(self.slot(id)?.behavior.clone())
    }

    pub fn behavior_rate_of(&self, id: EntityId) -> Result<f32, SceneError> {
        Ok(self.slot(id)?.behavior_rate)
    }

    pub fn behavior_time_of(&self, id: EntityId) -> Result<f32, SceneError> {
        Ok(self.slot(id)?.behavior_time)
    }

    /// 设置实体内置行为与速率；传 `None` 清除行为并复位 `rate=1.0`。
    pub fn set_behavior(
        &mut self,
        id: EntityId,
        behavior: Option<String>,
        rate: f32,
    ) -> Result<(), String> {
        if !rate.is_finite() || rate <= 0.0 {
            return Err(format!("行为速率必须为正有限数：{rate}"));
        }
        if let Some(ref b) = behavior {
            if !is_valid_behavior(b) {
                return Err(format!(
                    "未知行为 '{b}'，可选：{:?}",
                    BUILTIN_BEHAVIORS
                ));
            }
        }
        let s = self.slot_mut(id).map_err(|e| format!("{e:?}"))?;
        s.behavior = behavior;
        s.behavior_rate = if s.behavior.is_some() { rate } else { 1.0 };
        s.behavior_time = 0.0;
        Ok(())
    }

    /// 恢复序列化中的行为相位（`scene_io` 与快照内部使用）。
    pub(crate) fn restore_behavior_time(&mut self, id: EntityId, time: f32) {
        if let Ok(s) = self.slot_mut(id) {
            if time.is_finite() && time >= 0.0 {
                s.behavior_time = time;
            }
        }
    }

    fn ancestor_world_rotation(&self, id: EntityId) -> Quat {
        let mut chain = Vec::new();
        let mut cur = self.slot(id).ok().and_then(|s| s.parent);
        let mut guard = 0usize;
        while let Some(p) = cur {
            chain.push(p);
            cur = self.slot(p).ok().and_then(|s| s.parent);
            guard += 1;
            if guard > self.slots.len() + 1 {
                break;
            }
        }
        let mut rot = Quat::IDENTITY;
        for p in chain.iter().rev() {
            if let Ok(s) = self.slot(*p) {
                rot = (rot * s.local.rotation).normalize();
            }
        }
        rot
    }

    /// 播放态按 `dt` 推进场景内全部实体的内置行为（编辑态或暂停保持静止，与动画时间轴共用 sim 门控）。
    ///
    /// 所有内置行为严格作用在 `Slot.local`（局部变换），由层级矩阵合成世界位移与世界旋转。
    pub fn step_behaviors(&mut self, play: bool, dt: f32) {
        if !play { // behavior_edit_gate
            return;
        }
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        let n = self.slots.len();
        for idx in 0..n {
            let (id, alive, readonly, beh_opt, rate_raw, t0, has_parent, local_pos) = {
                let s = &self.slots[idx];
                (
                    EntityId {
                        index: idx as u32,
                        generation: s.generation,
                    },
                    s.alive,
                    s.readonly,
                    s.behavior.clone(),
                    s.behavior_rate,
                    s.behavior_time,
                    s.parent.is_some(),
                    s.local.translation,
                )
            };
            if !alive || readonly {
                continue;
            }
            let Some(beh) = beh_opt.as_deref() else {
                continue;
            };
            let rate = if rate_raw.is_finite() && rate_raw > 0.0 {
                rate_raw
            } else {
                1.0
            };
            let t1 = t0 + dt;
            let tau_r = std::f32::consts::TAU * rate;
            let _parent_rot = self.ancestor_world_rotation(id);
            let beh_frame = Quat::IDENTITY; // behavior_local_transform
            let slot = &mut self.slots[idx];
            match beh { // behavior_step_body
                "spin" => {
                    let angle = tau_r * dt;
                    slot.local.rotation =
                        (glam::Quat::from_rotation_y(angle) * slot.local.rotation).normalize();
                }
                "bob" => {
                    let dy = 0.35 * ((tau_r * t1).sin() - (tau_r * t0).sin());
                    slot.local.translation += beh_frame * Vec3::new(0.0, dy, 0.0);
                }
                "orbit" => {
                    let dx = 0.60 * ((tau_r * t1).cos() - (tau_r * t0).cos());
                    let dz = 0.60 * ((tau_r * t1).sin() - (tau_r * t0).sin());
                    slot.local.translation += beh_frame * Vec3::new(dx, 0.0, dz);
                }
                "orbit_local" => {
                    let delta = if has_parent && local_pos.x.hypot(local_pos.z) > 1e-4 {
                        let angle = tau_r * dt;
                        (glam::Quat::from_rotation_y(angle) * local_pos) - local_pos
                    } else {
                        let dx = 0.60 * ((tau_r * t1).cos() - (tau_r * t0).cos());
                        let dz = 0.60 * ((tau_r * t1).sin() - (tau_r * t0).sin());
                        Vec3::new(dx, 0.0, dz)
                    };
                    slot.local.translation += beh_frame * delta;
                }
                "pulse_tint" => {
                    let g0 = 0.6 + 0.4 * (tau_r * t0).cos();
                    let g1 = 0.6 + 0.4 * (tau_r * t1).cos();
                    let ratio = g1 / g0.max(1e-4);
                    for c in &mut slot.tint {
                        *c *= ratio;
                    }
                }
                "face_camera" => {
                    // 仅绕 Y 轴朝向在播放态经 sync_face_camera 更新，在编辑态仅于渲染提取期计算。
                }
                _ => {}
            }
            slot.behavior_time = t1;
        }
    }

    /// 播放态把 `face_camera` 实体的局部 Y 朝向同步到对准 `cam_pos`；编辑态严禁写回 `Slot.local`。
    pub fn sync_face_camera(&mut self, play: bool, cam_pos: Vec3) {
        if !play { // face_camera_no_edit_writeback
            return;
        }
        let n = self.slots.len();
        for idx in 0..n {
            let (id, alive, readonly, is_face_cam) = {
                let s = &self.slots[idx];
                (
                    EntityId {
                        index: idx as u32,
                        generation: s.generation,
                    },
                    s.alive,
                    s.readonly,
                    s.behavior.as_deref() == Some("face_camera"),
                )
            };
            if !alive || readonly || !is_face_cam {
                continue;
            }
            let Ok(world_pos) = self.world_matrix(id).map(|m| m.w_axis.truncate()) else {
                continue;
            };
            let Some(yaw) = billboard_y_yaw(world_pos, cam_pos) else {
                continue;
            };
            let parent_rot = self.ancestor_world_rotation(id);
            let local_rot = (parent_rot.inverse() * glam::Quat::from_rotation_y(yaw)).normalize();
            self.slots[idx].local.rotation = local_rot;
        }
    }

    #[cfg(test)]
    pub fn generation_of(&self, id: EntityId) -> u32 {
        id.generation
    }

    pub fn parent(&self, id: EntityId) -> Result<Option<EntityId>, SceneError> {
        Ok(self.slot(id)?.parent)
    }

    pub fn children(&self, id: EntityId) -> Result<&[EntityId], SceneError> {
        Ok(&self.slot(id)?.children)
    }

    /// 改上层节点。拒绝 `parent == child` 与"把更上层的节点挂到自己的后代下"（成环）。
    ///
    /// 关键：**局部变换保持不变**（不重新解算世界位置）。编辑器里改层级与改坐标是两件事，
    /// 混在一起会让"拖进另一个上层节点"时物体莫名位移。
    pub fn set_parent(&mut self, child: EntityId, parent: Option<EntityId>) -> Result<(), SceneError> {
        self.slot(child)?;
        if let Some(p) = parent {
            if p == child {
                return Err(SceneError::WouldCycle);
            }
            self.slot(p)?;
            // 从 p 往上走，若遇到 child ⇒ 成环
            let mut cur = Some(p);
            let mut guard = 0usize;
            while let Some(c) = cur {
                if c == child {
                    return Err(SceneError::WouldCycle);
                }
                cur = self.slot(c)?.parent;
                guard += 1;
                // 防御：已有数据结构里不该出现环；真出现了也不要死循环
                if guard > self.slots.len() + 1 {
                    return Err(SceneError::WouldCycle);
                }
            }
        }
        // 从旧上层节点的 children 里摘掉
        let old = self.slot(child)?.parent;
        if let Some(o) = old {
            if let Ok(os) = self.slot_mut(o) {
                os.children.retain(|c| *c != child);
            }
        }
        self.slot_mut(child)?.parent = parent;
        if let Some(p) = parent {
            if let Ok(ps) = self.slot_mut(p) {
                ps.children.push(child);
            }
        }
        Ok(())
    }

    /// 世界矩阵 = 根 → 该节点 的局部矩阵连乘。
    pub fn world_matrix(&self, id: EntityId) -> Result<Mat4, SceneError> {
        let mut chain: Vec<EntityId> = vec![id];
        let mut cur = self.slot(id)?.parent;
        let mut guard = 0usize;
        while let Some(p) = cur {
            chain.push(p);
            cur = self.slot(p)?.parent;
            guard += 1;
            if guard > self.slots.len() + 1 {
                return Err(SceneError::WouldCycle);
            }
        }
        let mut m = Mat4::IDENTITY;
        for e in chain.iter().rev() {
            m *= self.slot(*e)?.local.matrix();
        }
        Ok(m)
    }

    /// 按先根顺序收集实体及其全部可编辑后代句柄。
    pub fn collect_subtree_preorder(&self, root: EntityId) -> Result<Vec<EntityId>, SceneError> {
        self.slot(root)?;
        let mut stack = vec![root];
        let mut out = Vec::new();
        while let Some(cur) = stack.pop() {
            let Ok(s) = self.slot(cur) else {
                continue;
            };
            if s.readonly && cur != root {
                continue;
            }
            out.push(cur);
            for &ch in s.children.iter().rev() {
                stack.push(ch);
            }
        }
        Ok(out)
    }

    /// 复制子树时把内部子节点的旧上层句柄映射到对应新实体句柄。
    pub fn remap_duplicated_parent(
        orig_parent: Option<EntityId>,
        id_map: &[(EntityId, EntityId)],
    ) -> Option<EntityId> {
        orig_parent.map(|op| {
            id_map
                .iter()
                .find(|(old, _)| *old == op)
                .map(|(_, new_id)| *new_id)
                .unwrap_or(op)
        })
    }

    /// 复制实体及其整棵可编辑子树（含位置/旋转/缩放、可见性、网格、颜色/自发光/图集、动画与重映射层级）。
    pub fn duplicate_subtree(
        &mut self,
        root: EntityId,
    ) -> Result<(EntityId, Vec<EntityId>), SceneError> {
        let orig_ids = self.collect_subtree_preorder(root)?;
        let mut id_map: Vec<(EntityId, EntityId)> = Vec::with_capacity(orig_ids.len());
        let mut snapshots = Vec::with_capacity(orig_ids.len());
        for &oid in &orig_ids {
            let s = self.slot(oid)?;
            snapshots.push((
                oid,
                s.parent,
                s.local,
                s.visible,
                s.mesh.clone(),
                s.tint,
                s.emissive,
                s.atlas_cell,
                s.uv_scale,
                s.anim.clone(),
                s.behavior.clone(),
                s.behavior_rate,
            ));
        }
        for (
            oid,
            _op,
            local,
            visible,
            mesh,
            tint,
            emissive,
            atlas_cell,
            uv_scale,
            anim,
            behavior,
            behavior_rate,
        ) in &snapshots
        {
            let nid = self.spawn(None, *local);
            let _ = self.set_visible(nid, *visible);
            if let Some(m) = mesh {
                let _ = self.set_mesh(nid, Some(m.clone()));
            }
            let _ = self.set_tint(nid, *tint);
            let _ = self.set_emissive(nid, *emissive);
            let _ = self.set_atlas_cell(nid, *atlas_cell, *uv_scale);
            let _ = self.set_anim(nid, anim.clone());
            let _ = self.set_behavior(nid, behavior.clone(), *behavior_rate);
            id_map.push((*oid, nid));
        }
        for (oid, orig_parent, _, _, _, _, _, _, _, _, _, _) in &snapshots {
            if let Some(&(_, nid)) = id_map.iter().find(|(o, _)| o == oid) {
                let mapped_parent = Self::remap_duplicated_parent(*orig_parent, &id_map);
                if let Some(p) = mapped_parent {
                    self.set_parent(nid, Some(p))?;
                }
            }
        }
        let new_root = id_map[0].1;
        let new_ids = id_map.into_iter().map(|(_, n)| n).collect();
        Ok((new_root, new_ids))
    }

    /// 世界变换（从 `world_matrix` 拆解 T / R / S）。
    ///
    /// 层级缩放策略：子局部矩阵左乘上层世界矩阵（`M_world = M_parent * M_local`），
    /// 局部平移按上层世界缩放/旋转后加到上层位置上，世界朝向沿链右乘（`R_parent * R_local`），
    /// 世界缩放按上层缩放与子局部缩放相乘（单轴为零时退化为逐轴相乘，不产生 NaN）。
    pub fn world_transform(&self, id: EntityId) -> Result<Transform, SceneError> {
        let m = self.world_matrix(id)?;
        let translation = m.w_axis.truncate();
        let sx = m.x_axis.truncate().length();
        let sy = m.y_axis.truncate().length();
        let sz = m.z_axis.truncate().length();
        if sx > 1e-6 && sy > 1e-6 && sz > 1e-6 {
            let (scale, rotation, pos) = m.to_scale_rotation_translation();
            return Ok(Transform {
                translation: pos,
                rotation: rotation.normalize(),
                scale,
            });
        }
        let mut chain: Vec<EntityId> = vec![id];
        let mut cur = self.slot(id)?.parent;
        let mut guard = 0usize;
        while let Some(p) = cur {
            chain.push(p);
            cur = self.slot(p)?.parent;
            guard += 1;
            if guard > self.slots.len() + 1 {
                return Err(SceneError::WouldCycle);
            }
        }
        let mut rotation = Quat::IDENTITY;
        let mut scale = Vec3::ONE;
        for e in chain.iter().rev() {
            let l = self.slot(*e)?.local;
            rotation = (rotation * l.rotation).normalize();
            scale *= l.scale;
        }
        Ok(Transform {
            translation,
            rotation,
            scale,
        })
    }

    /// 渲染提取期使用的世界变换：对 `face_camera` 实体按当前相机位置仅绕 Y 轴朝向相机，
    /// 不写回场景数据（保证编辑态下 `dump_lines` 哈希永不变动）。
    pub fn world_transform_for_camera(
        &self,
        id: EntityId,
        cam_pos: Option<Vec3>,
    ) -> Result<Transform, SceneError> {
        let mut wt = self.world_transform(id)?;
        if let Some(cam) = cam_pos {
            if self.behavior_of(id).ok().flatten().as_deref() == Some("face_camera") {
                if let Some(yaw) = billboard_y_yaw(wt.translation, cam) {
                    wt.rotation = Quat::from_rotation_y(yaw);
                }
            }
        }
        Ok(wt)
    }

    /// 渲染提取期使用的世界矩阵（见 `world_transform_for_camera`）。
    pub fn world_matrix_for_camera(
        &self,
        id: EntityId,
        cam_pos: Option<Vec3>,
    ) -> Result<Mat4, SceneError> {
        if let Some(cam) = cam_pos {
            if self.behavior_of(id).ok().flatten().as_deref() == Some("face_camera") {
                return Ok(self.world_transform_for_camera(id, Some(cam))?.matrix());
            }
        }
        self.world_matrix(id)
    }
}

fn cached_glb_geometry_counts(path: &str) -> Option<(usize, usize)> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<String, Option<(usize, usize)>>>> = OnceLock::new();
    let norm = path.trim().replace('\\', "/");
    if norm.is_empty() {
        return None;
    }
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(hit) = guard.get(&norm) {
            return *hit;
        }
    }
    let counts = crate::engine::asset_source::global()
        .read(&norm)
        .ok()
        .and_then(|raw| crate::engine::assets::parse_glb(&raw).ok())
        .map(|m| (m.verts.len(), m.indices.len()));
    if let Ok(mut guard) = cache.lock() {
        guard.insert(norm, counts);
    }
    counts
}

/// 场景只读统计快照（供 `scene.stats`、`scene.dump` 与编辑器检视面板共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SceneStats {
    pub entities: usize,
    pub prop_buckets: usize,
    pub vertices: usize,
    pub indices: usize,
    pub material_variants: usize,
    pub lights: usize,
}

impl SceneStats {
    /// 按 `Scene` 当前状态计算确定性统计（`prop_buckets` 按 10m 空间格与 `atlas_cell` 去重分桶）。
    pub fn from_scene(scene: &Scene) -> Self {
        const BUCKET_CELL_M: f32 = 10.0;
        let mut entities = 0usize;
        let mut vertices = 0usize;
        let mut indices = 0usize;
        let mut lights = 1usize; // 太阳方向光始终存在（自定义或默认）
        let mut buckets: std::collections::BTreeSet<(i32, i32, Option<(u8, u8)>, bool)> =
            std::collections::BTreeSet::new();
        let mut mats: std::collections::BTreeSet<Option<(u8, u8)>> =
            std::collections::BTreeSet::new();
        for (id, local) in scene.iter_alive() {
            if true { // scene_stats_sync
                entities += 1;
                if !scene.is_visible(id) {
                    continue;
                }
                if scene.emissive_of(id).unwrap_or(0.0) > 0.0 {
                    lights += 1;
                }
                let ac = scene.atlas_cell_of(id).ok().flatten();
                mats.insert(ac);
                let mesh = scene.mesh_of(id);
                let w = scene
                    .world_matrix(id)
                    .map(|m| m.w_axis.truncate())
                    .unwrap_or(local.translation);
                let cx = (w.x / BUCKET_CELL_M).floor() as i32;
                let cz = (w.z / BUCKET_CELL_M).floor() as i32;
                buckets.insert((cx, cz, ac, mesh.is_some()));
                match mesh {
                    Some(ref path) => {
                        if let Some((vc, ic)) = cached_glb_geometry_counts(path) {
                            vertices += vc;
                            indices += ic;
                        }
                    }
                    None => {
                        // 未绑网格的可见实体走 SceneView 单位立方代理（24 顶点 / 36 索引）。
                        vertices += 24;
                        indices += 36;
                    }
                }
            }
        }
        Self {
            entities,
            prop_buckets: buckets.len(),
            vertices,
            indices,
            material_variants: mats.len(),
            lights,
        }
    }

    /// 叠加城市模式渲染器基线统计（仅非自定义工程时使用，避免重复计数）。
    pub fn with_live_offset(
        mut self,
        prop_buckets: usize,
        vertices: usize,
        indices: usize,
        extra_lights: usize,
    ) -> Self {
        self.prop_buckets += prop_buckets;
        self.vertices += vertices;
        self.indices += indices;
        self.lights += extra_lights;
        self
    }

    pub fn format_kv(&self) -> String {
        format!(
            "entities={} prop_buckets={} vertices={} indices={} material_variants={} lights={}",
            self.entities,
            self.prop_buckets,
            self.vertices,
            self.indices,
            self.material_variants,
            self.lights
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_2;

    fn approx(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-5
    }

    /// 🔴 世界矩阵必须沿上层链组合：上层的**旋转会带着下层一起转**。
    ///
    /// 手算：上层 T=(2,0,0)、R=绕 Y 轴 +90°；子 local T=(0,0,1)（无旋转无缩放）。
    /// `rot_y(90°)·(0,0,1)` = (1,0,0) ⇒ 世界位置 = (1,0,0)+(2,0,0) = **(3,0,0)**。
    ///
    /// 反向验证：把 `world_matrix` 里的 `m *= local` 改成 `m = local`（只取本节点）⇒ 立刻红。
    #[test]
    fn scene_transform_composes_through_parents() {
        let mut s = Scene::new();
        let parent = s.spawn(
            None,
            Transform {
                translation: Vec3::new(2.0, 0.0, 0.0),
                rotation: Quat::from_rotation_y(FRAC_PI_2),
                scale: Vec3::ONE,
            },
        );
        let child = s.spawn(Some(parent), Transform::from_translation(Vec3::new(0.0, 0.0, 1.0)));
        let wp = s.world_matrix(child).expect("child 存活").w_axis.truncate();
        assert!(
            approx(wp, Vec3::new(3.0, 0.0, 0.0)),
            "子节点的世界位置应为 (3,0,0)，实际 {wp:?}"
        );
        // 上层自身没有更上一层 ⇒ 世界矩阵 == 局部矩阵
        let pp = s.world_matrix(parent).expect("parent 存活").w_axis.truncate();
        assert!(approx(pp, Vec3::new(2.0, 0.0, 0.0)), "上层自身位置应为 (2,0,0)");
    }

    /// 上层的缩放也必须传给下层（否则编辑器里缩放手感不对）。
    /// 上层 S=(2,2,2)，子 local T=(1,0,0) ⇒ 世界位置 (2,0,0)。
    #[test]
    fn scene_scale_propagates_to_children() {
        let mut s = Scene::new();
        let p = s.spawn(
            None,
            Transform {
                translation: Vec3::ZERO,
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(2.0),
            },
        );
        let c = s.spawn(Some(p), Transform::from_translation(Vec3::new(1.0, 0.0, 0.0)));
        let wp = s.world_matrix(c).unwrap().w_axis.truncate();
        assert!(approx(wp, Vec3::new(2.0, 0.0, 0.0)), "实际 {wp:?}");
    }

    /// 层级是**树**：自挂、以及把更上层的节点挂到自己的后代下都必须报错。
    /// 反向验证：删掉 `WouldCycle` 判断 ⇒ 这条红（并且 `world_matrix` 会靠 guard 兜住）。
    #[test]
    fn scene_rejects_cycles() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(Some(a), Transform::IDENTITY);
        let c = s.spawn(Some(b), Transform::IDENTITY);
        assert_eq!(s.set_parent(a, Some(a)), Err(SceneError::WouldCycle), "自挂必须被拒");
        assert_eq!(
            s.set_parent(a, Some(c)),
            Err(SceneError::WouldCycle),
            "把上一层挂到自己的深层后代下必须被拒"
        );
        // 合法的改上一层仍然可以
        assert!(s.set_parent(c, Some(a)).is_ok(), "改成兄弟层级应允许");
        assert_eq!(s.parent(c).unwrap(), Some(a));
        assert_eq!(s.children(b).unwrap().len(), 0, "改上层后旧上层的 children 要摘干净");
        assert_eq!(s.children(a).unwrap().len(), 2);
    }

    /// 删除上层节点必须级联删掉所有后代，且**旧句柄永久失效**（generation 守卫）。
    #[test]
    fn scene_despawn_cascades() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(Some(a), Transform::IDENTITY);
        let c = s.spawn(Some(b), Transform::IDENTITY);
        assert_eq!(s.len(), 3);
        s.despawn(a).unwrap();
        assert_eq!(s.len(), 0, "级联后应无存活实体");
        for (name, id) in [("a", a), ("b", b), ("c", c)] {
            assert_eq!(
                s.world_matrix(id),
                Err(SceneError::NoSuchEntity(id)),
                "{name} 的旧句柄必须失效"
            );
        }
        // 槽位复用后，旧句柄仍然失效（generation 不同）
        let fresh = s.spawn(None, Transform::IDENTITY);
        assert_ne!(fresh, a, "槽位复用后句柄必须与旧的**不相等**（否则旧句柄会指向新实体）");
        assert_eq!(s.set_local(a, Transform::IDENTITY), Err(SceneError::NoSuchEntity(a)));
        assert!(s.set_local(fresh, Transform::IDENTITY).is_ok());
    }

    /// 🔴 **分层硬零**：真引擎目录不许依赖玩法目录（见 `docs/ENGINE-PLAN.md` §3）。
    ///
    /// P1a 已完成：`renderer.rs` 只从 `engine::world` 取世界几何类型，对 `engine::game`
    /// 的引用为 0 ⇒ 本判据的 `RENDERER_BASELINE = 0` 为硬零（不再是"上限 1"），
    /// 且**新增的 `engine/scene.rs` 自身必须是 0**。
    ///
    /// 反向验证：在 `engine/renderer/` 任一新文件里加一行 `use crate::engine` + `::game::Npc;`
    /// ⇒ 立刻红。
    #[test]
    fn engine_layer_does_not_grow_game_dependencies() {
        // P1a 已完成：renderer 对玩法目录的引用降到 **0**，这条从"上限"变成"硬零"。
        const RENDERER_BASELINE: usize = 0;
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        walk(&p, out);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        out.push(p);
                    }
                }
            }
        }
        let mut files = Vec::new();
        walk(std::path::Path::new("src/engine/renderer"), &mut files);
        files.push(std::path::PathBuf::from("src/engine/renderer.rs"));
        // 拼接而不是写死：判据文件里若出现完整路径，会**自己命中自己**（本会话已踩过一次）。
        const NEEDLE: &str = concat!("crate::engine", "::", "game");
        let mut hits = Vec::new();
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else { continue };
            for (i, line) in text.lines().enumerate() {
                if line.contains(NEEDLE) {
                    hits.push(format!("{}:{}", f.display(), i + 1));
                }
            }
        }
        assert!(
            hits.len() <= RENDERER_BASELINE,
            "引擎目录对玩法目录的引用从 {RENDERER_BASELINE} 行涨到 {} 行：{hits:?}\\\
             ；新代码请走 `engine::scene` 或 `engine::world`，别把玩法概念再引进来",

            hits.len()
        );
        // 场景层自己是硬 0：它是新代码，没有历史负担
        let scene_src = include_str!("scene.rs");
        assert!(
            !scene_src.contains(NEEDLE),
            "engine/scene.rs 不许引用 game 层（它就是用来切断这条依赖的）"
        );
    }
}
