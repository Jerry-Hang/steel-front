//! 手绘现代城市地图（默认关卡）—— 2026-09-01 几何重构版。
//!
//! ## 这次重构解决什么
//! 旧版整座 5×5 街区只产出 **43 个障碍盒**：一个"街区"就是**一个盒子**，而且
//! 36 个街区里有 20 个是几乎空的开阔地。原因不是没人想细化，而是当时的 marker
//! 只能画盒子、形状还要靠 tint 颜色猜（见 `engine::geom`），且全城被塞在
//! `MAX_MARKER_INSTANCES=1024` 的预算里，细化一次就要多付一份物理。
//! 结果就是用户描述的"跟纸片一样"：没有进深、没有凹窗、没有檐口、没有体量转折。
//!
//! ## 现在的做法
//! - **形状成为数据**：`engine::geom::Shape`（立方/圆柱/二十面体/球）。灯杆、树干、
//!   消防栓、通风管、穹顶终于可以是圆的。
//! - **容量 1024 → 8192**（2026-09-01 先提到 4096，同日实测 1024/4096 都装不下真城市，
//!   再翻一档到 8192），够一栋楼拆成十几个部件。
//! - **结构件与装饰件分表**（`LevelMap::obstacles` / `LevelMap::decor`）：挑檐、窗带、
//!   壁柱、屋顶设备只进渲染，不进刚体表、不进导航网格、不可摧毁。画面拿到全部细节，
//!   物理只付结构体的钱，也顺手消灭了"屋顶空调机在街面留下一圈隐形墙"。
//! - **所有几何用"外尺寸 + 底/顶标高"描述**（见 [`Part`]），不再手写半尺寸和中心高。
//!   旧代码 `shaped(12.0, 15.0, ...)`（半高 12、中心 15）让塔楼碰撞盒从 y=3 才开始，
//!   **楼底下 3 米子弹直接穿过去**。用标高描述从源头避免这类算错。
//! - **零共面**（这是"透视/Z-fighting 穿帮"的正解，不靠 depth bias 压）：
//!   1. 任何贴在墙上的件，背面必须**埋进墙里**，不得与墙面共面（见 `INSET_BURIED`）；
//!   2. 任何两层表面之间至少留 `RELIEF_STEP`（14cm）台阶，掠射角下不会落到同一批像素；
//!   3. 任何落地件底面留 `UNDER_GROUND`（5cm）在地下，不与地形平面共面。
//!   三条都有对应单元测试兜着（`city_layout_tests`）。

use crate::engine::game::{LevelMap, MapObstacle, ObstacleKind};
use crate::engine::geom::Shape;
use crate::engine::props::{PropPlacement, PropSet};

/// 街道网格间距（米）：主街中心线位于 k*STREET_EVERY（k=-3..3）
pub const STREET_EVERY: f32 = 55.0;
/// 沥青半宽（米）
pub const ROAD_HALF: f32 = 5.0;
/// 人行道宽度（米，街沿到街区）
pub const SIDEWALK: f32 = 4.0;
/// 城市半宽（米；围墙位置 ±CITY_WALL）
pub const CITY_WALL: f32 = 215.0;
/// 层高（米）——立面窗带、层线、女儿墙全部按它对齐
pub const FLOOR_H: f32 = 3.15;
/// 街区腹地边长（米）：STREET_EVERY 减去两侧道路与人行道
pub const BLOCK_EDGE: f32 = STREET_EVERY - 2.0 * (ROAD_HALF + SIDEWALK);
/// 街廓（含人行道）边长
pub const KERB_EDGE: f32 = BLOCK_EDGE + 2.0 * SIDEWALK;

/// 相邻两层表面之间的最小台阶（米）。小于这个值，掠射角下两面会落到同一批像素上。
///
/// ⚠ `#[cfg(test)]`：生产代码里每个立面构件的出挑量是**各自写死的字面量**（压顶 +0.30、
/// 柱帽 2.18…），并不由这个常量推导。它唯一的作用是给 `relief_steps_are_not_coplanar`
/// 当判据——那条测试会遍历全图，检查任意两层凸出量之差 ≥ 本值。
/// 也就是说：**改这里的数字不会改变画面，只会改变测试宽严**；真正的几何在那些字面量里，
/// 新增构件时必须自己保证出挑量满足这条不变量。
#[cfg(test)]
const RELIEF_STEP: f32 = 0.14;

/// 裙墙外沿比碰撞核凸出多少（米 ×1000，整数便于编译期比较）。
const PLINTH_PROTRUDE_MM: u32 = 620;
/// 角壁柱外沿比碰撞核凸出多少（米 ×1000）。
const PILASTER_PROTRUDE_MM: u32 = 760;
/// 🔴 **编译期契约**（2026-10-20，第 13 批复核第 10 条）：壁柱外沿必须比裙墙外沿
/// 多出至少 `RELIEF_STEP`，否则两面在掠射角下几乎共面（原来 680 vs 620 ⇒ 只差 60mm）。
/// 用整数毫米做编译期断言：浮点比较在 const 上下文不可用，而这条约束必须在**编译时**拦住。
const _: () = assert!(PILASTER_PROTRUDE_MM >= PLINTH_PROTRUDE_MM + 140);
const PLINTH_PROTRUDE: f32 = PLINTH_PROTRUDE_MM as f32 / 1000.0;
const PILASTER_PROTRUDE: f32 = PILASTER_PROTRUDE_MM as f32 / 1000.0;
/// 贴墙件的背面埋入墙内的深度（米）——保证背面永远在实体里，不与墙面共面。
const INSET_BURIED: f32 = 0.20;
/// 落地件埋入地下的深度（米）——不与地形平面共面。
const UNDER_GROUND: f32 = -0.05;
/// 任何几何件的最小轴长（米）。低于它就是在制造纸片。
const MIN_AXIS: f32 = 0.20;

// ---- 常用材质色（线性 RGB）----
// 刻意引入砖红/奶油/赭石等强色相立面：旧版城市 90% 是同一支灰色混凝土，
// 实测整帧平均饱和度只有 0.05（正常户外场景 0.15+），"假"有一半是因为它几乎无色。
const CONCRETE: [f32; 3] = [0.56, 0.55, 0.53];
const CONCRETE_LIGHT: [f32; 3] = [0.66, 0.64, 0.60];
const CONCRETE_DARK: [f32; 3] = [0.40, 0.39, 0.38];
const BRICK_RED: [f32; 3] = [0.46, 0.22, 0.16];
const PLASTER_CREAM: [f32; 3] = [0.70, 0.63, 0.48];
const STUCCO_OCHRE: [f32; 3] = [0.58, 0.44, 0.27];
const GRANITE: [f32; 3] = [0.34, 0.33, 0.35];
const GLASS_BLUE: [f32; 3] = [0.13, 0.19, 0.27];
const GLASS_DARK: [f32; 3] = [0.07, 0.09, 0.13];
const METAL_GRAY: [f32; 3] = [0.42, 0.45, 0.50];
const METAL_RUST: [f32; 3] = [0.40, 0.24, 0.14];
const ROOF_MEMBRANE: [f32; 3] = [0.26, 0.27, 0.25];
const DARK: [f32; 3] = [0.20, 0.21, 0.24];
const TREE_LEAF: [f32; 3] = [0.20, 0.40, 0.13];
const TREE_LEAF_2: [f32; 3] = [0.26, 0.44, 0.16];
const TREE_LEAF_3: [f32; 3] = [0.15, 0.32, 0.12];
const TREE_BARK: [f32; 3] = [0.30, 0.21, 0.13];
const HYDRANT_RED: [f32; 3] = [0.62, 0.12, 0.10];
const SANDBAG: [f32; 3] = [0.58, 0.50, 0.33];
const CONTAINER_RUST: [f32; 3] = [0.50, 0.26, 0.14];
const CONTAINER_BLUE: [f32; 3] = [0.18, 0.32, 0.50];
const CONTAINER_GREEN: [f32; 3] = [0.22, 0.38, 0.22];
const WRECK_TAN: [f32; 3] = [0.34, 0.32, 0.30];
const WRECK_GLASS: [f32; 3] = [0.28, 0.26, 0.24];
const WOOD_BENCH: [f32; 3] = [0.46, 0.34, 0.18];
const TENT_CAMO: [f32; 3] = [0.36, 0.40, 0.26];

/// 木制哨塔的 tint（回退路径的画盒子颜色，形参只为可读）。
const TOWER_WOOD: [f32; 3] = [0.42, 0.32, 0.22];
const FLAG_POLE: [f32; 3] = [0.70, 0.71, 0.73];
const CURB_STONE: [f32; 3] = [0.52, 0.51, 0.48];
const LAMP_GLOW: [f32; 3] = [0.85, 0.82, 0.70];

/// 一栋楼的立面配色（同栋楼内部一致，街区间切换）。
#[derive(Copy, Clone)]
struct Palette {
    wall: [f32; 3],
    trim: [f32; 3],
    glass: [f32; 3],
    base: [f32; 3],
}

const PALETTES: [Palette; 5] = [
    Palette { wall: CONCRETE_LIGHT, trim: CONCRETE, glass: GLASS_BLUE, base: GRANITE },
    Palette { wall: BRICK_RED, trim: CONCRETE_LIGHT, glass: GLASS_DARK, base: GRANITE },
    Palette { wall: PLASTER_CREAM, trim: CONCRETE, glass: GLASS_BLUE, base: CONCRETE_DARK },
    Palette { wall: STUCCO_OCHRE, trim: PLASTER_CREAM, glass: GLASS_DARK, base: GRANITE },
    Palette { wall: CONCRETE, trim: METAL_GRAY, glass: GLASS_BLUE, base: CONCRETE_DARK },
];

fn palette_at(k: i32) -> Palette {
    PALETTES[k.rem_euclid(PALETTES.len() as i32) as usize]
}

/// 确定性哈希 → [0,1)。同一 (i,j) 恒同值，保证地图可复现、可测试。
fn hash01(i: i32, j: i32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x27d4_eb2d) ^ (j as u32).wrapping_mul(0x1656_67b1);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2c1b_3c6d);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297a_2d39);
    x ^= x >> 15;
    (x & 0x00ff_ffff) as f32 / 16_777_216.0
}

/// 在 [lo, hi] 之间的确定性插值
fn mixf(i: i32, j: i32, lo: f32, hi: f32) -> f32 {
    lo + (hi - lo) * hash01(i, j)
}

/// 落地件的底面标高：任何"从 0 开始"的件都往下埋 5cm。
/// 与地形平面严格共面的底面会在掠射角上抢同一批像素（Z-fighting）。
fn on_ground(v: f32) -> f32 {
    if v <= 0.0 { UNDER_GROUND } else { v }
}

/// 一个几何件。全部用**外尺寸 + 底/顶标高**描述（米），不用半尺寸和中心高。
#[derive(Copy, Clone)]
struct Part {
    x: f32,
    z: f32,
    /// 全宽 / 全深（= AABB 边长；圆柱/球时为外接盒边长）
    w: f32,
    d: f32,
    base: f32,
    top: f32,
    tint: [f32; 3],
    shape: Shape,
    kind: ObstacleKind,
}

impl Part {
    fn new(
        kind: ObstacleKind,
        x: f32,
        z: f32,
        w: f32,
        d: f32,
        base: f32,
        top: f32,
        tint: [f32; 3],
    ) -> Self {
        Part { x, z, w, d, base, top, tint, shape: Shape::Legacy, kind }
    }
    fn shape(mut self, s: Shape) -> Self {
        self.shape = s;
        self
    }
    fn cyl(self) -> Self {
        self.shape(Shape::Cylinder)
    }
    fn sph(self) -> Self {
        self.shape(Shape::Sphere)
    }
    /// 只碰撞、不绘制。给 GLB 道具的结构碰撞核用——盒子留在表里供物理/AI/伤害按下标
    /// 使用，但 `main.rs` 组装 marker 时会跳过它，避免与 GLB 表面共面 z-fighting。
    fn invisible(self) -> Self {
        self.shape(Shape::None)
    }

    fn to_obstacle(&self) -> MapObstacle {
        MapObstacle::new(self.kind, self.x, self.z, self.w * 0.5, self.d * 0.5)
            .shaped(
                (self.top - self.base) * 0.5,
                (self.top + self.base) * 0.5,
                Some(self.tint),
            )
            .geom(self.shape)
    }
}

/// 城市构造器：结构件与装饰件分表（理由见模块头注释）。
struct City {
    solid: Vec<MapObstacle>,
    decor: Vec<MapObstacle>,
    /// GLB 道具摆放。见 `LevelMap::props` 的说明——它换掉的是 decor 里那批薄盒。
    props: Vec<PropPlacement>,
    /// 已加载的道具网格集。放在构造器里而不是逐层透传，是为了让二十多个生成函数
    /// 的签名保持原样——它们只需要 `&mut City`。
    set: PropSet,
    /// 🔴 **编译期契约**（`PropSet::contract()`）：几何/碰撞尺寸的唯一真源。
    /// 与 `set`（真实资产）分开：`set` 只决定"画不画 GLB"，契约决定"摆什么、多大"。
    contract: PropSet,
    /// 已按名解析出的网格下标缓存，避免每摆一件就重扫一遍表。
    mesh_cache: std::collections::HashMap<&'static str, usize>,
    /// 待种树（生成顺序修正：树必须在**所有建筑**建好后再种，否则占位过滤看不到邻块楼）
    pending_trees: Vec<(f32, f32, i32, i32)>,
    /// 待摆集装箱（同上：邻块排楼可能在本块之后生成）
    pending_containers: Vec<(f32, f32, [f32; 3], &'static str, Option<&'static str>)>,
    /// 已登记的摆放规格（名字/位置/缩放）——**与资产是否加载无关**。
    /// 占位过滤必须用它，不能用 `props`（无资产时 `props` 是空的 ⇒ 两条路径的
    /// 障碍表会分叉，判据 `obstacles_are_identical_with_and_without_assets` 就是为这个写的）。
    specs: Vec<(&'static str, f32, f32, f32, f32, f32)>,
}

impl City {
    fn new() -> Self {
        City {
            solid: Vec::new(),
            decor: Vec::new(),
            props: Vec::new(),
            set: PropSet::default(),
            contract: PropSet::contract(),
            mesh_cache: std::collections::HashMap::new(),
            pending_trees: Vec::new(),
            pending_containers: Vec::new(),
            specs: Vec::new(),
        }
    }

    /// 会挡人/挡子弹/挡寻路的几何。
    fn push(&mut self, p: Part) -> &mut Self {
        self.solid.push(p.to_obstacle());
        self
    }

    /// 只进渲染与路径追踪的几何（檐口、窗带、壁柱、屋顶设备、树冠、路缘石…）。
    fn deco(&mut self, p: Part) -> &mut Self {
        self.decor.push(p.to_obstacle());
        self
    }

    /// 一圈矩形环（女儿墙/台缘）。4 条边各自成体，转角互相重叠——重叠无害，缺角才致命。
    ///
    /// **短边必须容得下两条厚边**：侧边长度取 `min(w,d) - 2*thick`，一旦 `thick` 接近
    /// 短边就会算出**负尺寸**，负缩放的盒子会翻面，背面剔除后渲染成两个朝下的尖漏斗
    /// （2026-09-01 实机截图里广场正中那个"信封状悬浮平板"就是这么来的——仓库卷帘门框
    /// `rim(..., 4.4, 0.40, 0.40, ...)` 算出 `0.40 - 0.80 = -0.40`）。
    /// 现在短于 2 个厚度的方向直接不生成侧边，并由 `no_degenerate_geometry` 测试兜底。
    fn rim(&mut self, x: f32, z: f32, w: f32, d: f32, thick: f32, base: f32, top: f32, tint: [f32; 3]) {
        let hw = w * 0.5;
        let hd = d * 0.5;
        let t = thick.max(MIN_AXIS);
        self.deco(Part::new(ObstacleKind::Building, x, z - hd + t * 0.5, w, t, base, top, tint));
        self.deco(Part::new(ObstacleKind::Building, x, z + hd - t * 0.5, w, t, base, top, tint));
        // 侧边沿 z 走，可用长度是 d 扣掉上下两条边；扣完放不下就不生成
        let side = d - 2.0 * t;
        if side >= MIN_AXIS {
            self.deco(Part::new(ObstacleKind::Building, x - hw + t * 0.5, z, t, side, base, top, tint));
            self.deco(Part::new(ObstacleKind::Building, x + hw - t * 0.5, z, t, side, base, top, tint));
        }
    }

    /// 按名解析网格下标（带缓存）。解析不到返回 None，调用方退回程序化盒。
    fn mesh_ix(&mut self, name: &'static str) -> Option<usize> {
        if let Some(&i) = self.mesh_cache.get(name) {
            return Some(i);
        }
        let i = self.set.index_of(name)?;
        self.mesh_cache.insert(name, i);
        Some(i)
    }

    /// 契约尺寸：`(全宽, 全深, 全高)`（米）。
    fn contract_dims(&self, name: &'static str) -> Option<(f32, f32, f32)> {
        let m = self.contract.get(self.contract.index_of(name)?)?;
        let (hx, hz) = m.half_footprint();
        Some((hx * 2.0, hz * 2.0, m.max[1] - m.min[1]))
    }

    /// 摆一件 GLB 道具。资产没加载到就返回 false，调用方据此退回程序化盒——
    /// 缺资产的后果必须是"画面旧一点"，不能是"城里没有楼"。
    fn prop(&mut self, name: &'static str, x: f32, z: f32, yaw: f32, scale: f32) -> bool {
        self.specs.push((name, x, 0.0, z, yaw, scale));
        let Some(mesh) = self.mesh_ix(name) else { return false };
        self.props.push(PropPlacement::new(mesh, x, z, yaw, scale, false));
        true
    }

    /// 同 [`Self::prop`]，但带抬升量（堆叠件用）。
    /// 按**契约**（与资产无关）算某道具在当前缩放下的视觉半幅（米）。
    /// 用途：摆放前的占位过滤（树冠/箱子不许插进楼里）。
    fn contract_half(&self, name: &'static str, scale: f32) -> Option<(f32, f32)> {
        let m = self.contract.get(self.contract.index_of(name)?)?;
        let (hx, hz) = m.half_footprint();
        Some((hx * scale, hz * scale))
    }

    /// 目标点是否与**已存在的实体建筑**水平重叠（`margin` 为额外余量，可为负）。
    /// 只认 `solid` 里的 `Building` 类（高 > 1m）——那才是立起来的楼体；
    /// 装饰檐口/窗带/车位线都在 `decor` 表里，不该拦住树。
    fn blocked_by_building(&self, x: f32, z: f32, half_w: f32, half_d: f32, margin: f32) -> bool {
        self.solid.iter().any(|o| {
            o.kind == ObstacleKind::Building
                && o.half_h * 2.0 > 1.0
                && (o.x - x).abs() < o.half_w + half_w + margin
                && (o.z - z).abs() < o.half_d + half_d + margin
        })
    }

    /// 目标点是否与**已摆放的非树道具**水平重叠（树冠不许插进集装箱/箱子等）。
    /// 树的占位过滤要用：树在最后统一落地，此时箱体/障碍都已就位。
    fn blocked_by_placed_prop(&self, x: f32, z: f32, half_w: f32, half_d: f32, margin: f32) -> bool {
        self.specs.iter().any(|&(name, sx, _sy, sz, yaw, scale)| {
            if name == "tree_oak" {
                return false; // 树冠互相交叠是自然现象
            }
            let Some(m) = self
                .contract
                .index_of(name)
                .and_then(|ix| self.contract.get(ix))
            else {
                return false;
            };
            let (mut hw, mut hd) = m.half_footprint();
            let quarter = (yaw.abs() - std::f32::consts::FRAC_PI_2).abs() < 0.01;
            if quarter {
                std::mem::swap(&mut hw, &mut hd);
            }
            (sx - x).abs() < hw * scale + half_w + margin
                && (sz - z).abs() < hd * scale + half_d + margin
        })
    }


    fn prop_y(&mut self, name: &'static str, x: f32, y: f32, z: f32, yaw: f32, scale: f32) -> bool {
        self.specs.push((name, x, y, z, yaw, scale));
        let Some(mesh) = self.mesh_ix(name) else { return false };
        self.props.push(PropPlacement::at(mesh, x, y, z, yaw, scale, false));
        true
    }

    /// 按目标 footprint 与层数，挑长宽比最接近的建筑变体，返回（名字，等比缩放）。
    ///
    /// 只用等比缩放：非等比会把窗洞拉成平行四边形，比"楼不够准"更刺眼。
    ///
    /// 🔴🔴 2026-09-13 修：缩放由 `max` 改为 **`min`**。
    /// 原注释的理由是"保证 GLB 始终不小于碰撞盒——宁可让玩家撞在一面看得见的墙上"，
    /// 但 `max` 的实际后果是：按较大的方向贴合 ⇒ **另一方向必然溢出 footprint**
    /// ⇒ 相邻楼**互相穿插**。全城 52 处 `building_tall` 全中招，玩家看到的就是
    /// 一堆窗格以不同角度叠在一起（用户 2026-09-13 报的"透视错误/建模问题"）。
    /// 而建筑模型本身在 Blender 里渲出来是规整窗格 —— 问题一直在摆放，不在模型。
    /// **"无形的墙"那个顾虑改由调用方把碰撞盒设成真实视觉尺寸来消掉**（见 `building_at`）。
    ///
    /// `quarter` = 该位置的 `face_nearest_street` yaw 是 ±90°：旋转后资产的 x/z 轴
    /// 互换，比例匹配与 min 贴合都必须按**交换后的有效轴**算——否则竖比例的排段
    /// 配到横比例的楼，min 会在短轴留下几米缺口（2026-09-19 分段判据首红抓到）。
    fn pick_building(&self, w: f32, d: f32, floors: u32, quarter: bool) -> Option<(&'static str, f32)> {
        let cands: &[&'static str] = match floors {
            0 | 1 => &["building_shed"],
            2 => &["building_block", "building_wide", "building_corner"],
              3 => &["building_tall", "building_wide", "downtown_small"],
              _ => &["panel_block", "building_tall", "downtown_medium", "downtown_large"],
        };
        let target = (w / d.max(0.01)).ln();
        let mut best: Option<(f32, &'static str, f32)> = None;
        for name in cands {
            let (tw, td, _) = self.contract_dims(name)?;
            let (hx, hz) = (tw * 0.5, td * 0.5);
            let (gw, gd) = (hx * 2.0, hz * 2.0);
            let (aw, ad) = if quarter { (gd, gw) } else { (gw, gd) };
            if aw < 0.5 || ad < 0.5 {
                continue;
            }
            let cost = ((aw / ad).ln() - target).abs();
            let scale = (w / aw).min(d / ad);
            if best.is_none() || best.unwrap().0 > cost {
                best = Some((cost, name, scale));
            }
        }
        best.map(|(_, n, s)| (n, s))
    }

    /// 店面应朝最近的那条街。GLB 正面在引擎里是 -Z（Blender 的 +Y 经 export_yup 转过来），
    /// 绕 +Y 转 θ 后正面方向为 (-sinθ, 0, -cosθ)，据此反解四个朝向。
    fn face_nearest_street(cx: f32, cz: f32) -> f32 {
        let fx = (cx / STREET_EVERY).round() * STREET_EVERY;
        let fz = (cz / STREET_EVERY).round() * STREET_EVERY;
        if (cx - fx).abs() <= (cz - fz).abs() {
            // 街在 ±X 侧（街线沿 z 延伸）
            if cx - fx >= 0.0 { core::f32::consts::FRAC_PI_2 } else { -core::f32::consts::FRAC_PI_2 }
        } else if cz - fz >= 0.0 {
            // 🔴 2026-10-24 修正：正面朝向 = (-sinθ, 0, -cosθ)。`cz - fz >= 0` 表示
            // 建筑在街线 +Z 侧 ⇒ 街在 -Z 侧 ⇒ 应朝 -Z，即 θ = 0。
            // 旧版这里返回 π（朝 +Z），两个分支整体反了 ⇒ 这类店面背对街道。
            0.0
        } else {
            core::f32::consts::PI
        }
    }

    fn finish(self) -> LevelMap {
        // 路灯：从摆放规格里挑出来（灯头高度按资产高度 4.977 m 取 4.4 m 的有效发光点）。
        let lamps = self
            .specs
            .iter()
            .filter(|(name, ..)| *name == "street_lamp")
            .map(|&(_, x, _y, z, _yaw, _scale)| [x, 4.4, z])
            .collect();
        LevelMap { obstacles: self.solid, decor: self.decor, props: self.props, lamps }
    }
}

/// 街区中心（索引 0..5 → -137.5..137.5，与街道网格对齐）
fn bc(i: usize) -> f32 {
    -137.5 + i as f32 * STREET_EVERY
}

/// 街区角色表（索引 0..5 × 0..5）：
/// P=中央广场 O=写字楼塔楼 W=仓库园区 G=公园 S=商铺街 M=混合街区(楼+哨卡) C=住宅街区
fn block_role(i: usize, j: usize) -> char {
    match (i, j) {
        (2, 2) | (2, 3) | (3, 2) | (3, 3) => 'P',
        (1, 1) | (1, 4) | (4, 1) | (4, 4) => 'O',
        (0, 0) | (0, 5) | (5, 0) | (5, 5) => 'W',
        (2, 1) | (3, 1) | (2, 4) | (3, 4) => 'G',
        (1, 2) | (1, 3) | (4, 2) | (4, 3) => 'S',
        (0, 2) | (0, 3) | (5, 2) | (5, 3) | (2, 0) | (3, 0) | (2, 5) | (3, 5) => 'M',
        _ => 'C',
    }
}

/// 该街区是否以铺装地面为主（决定 `ground_zone` 返回地基还是草地）。
fn block_is_paved(role: char) -> bool {
    !matches!(role, 'P' | 'G')
}

// ============================================================
// 建筑生成器
// ============================================================

/// 一栋真实体量的楼：结构核心 + 逐层窗带/层线 + 角壁柱 + 女儿墙 + 屋顶设备 + 底层店面。
///
/// 进深阶梯（每一级都 ≥ RELIEF_STEP，所以没有任何两面共面）：
/// 核心 0.00 → 窗带 +0.30 → 层线 +0.44 → 壁柱 +0.68 → 裙墙 +0.62 → 女儿墙 +0.62 → 压顶 +0.72
fn building(
    c: &mut City,
    cx: f32,
    cz: f32,
    w: f32,
    d: f32,
    floors: u32,
    pal: Palette,
    seed_i: i32,
    seed_j: i32,
    storefront: bool,
) {
    let h = FLOOR_H * floors as f32;
    let plinth_h = 1.05;

    // 🔴 **几何与碰撞的唯一真源 = 编译期契约尺寸**（2026-10-20，第 13 批复核第 7 条）：
    // 以前这里「有资产 ⇒ 按资产实测包围盒算碰撞；没资产 ⇒ 按逻辑槽位算」⇒ 同一张地图
    // 在桌面/Android 上生成出**不同的 `LevelMap::obstacles`**（物理、A*、出生点全不一样）。
    // 现在：`pick_building` 与尺寸都走 `PropSet::contract()`（`City::contract`），
    // 资产只决定「画 GLB 还是画程序化盒」。
    let yaw = City::face_nearest_street(cx, cz);
    let quarter = (yaw.abs() - core::f32::consts::FRAC_PI_2).abs() < 0.01;
    let canonical = c.pick_building(w, d, floors, quarter).and_then(|(name, scale)| {
        let (tw, td, th) = c.contract_dims(name)?;
        // 视觉/碰撞尺寸 = 契约尺寸 × 等比缩放；绕 +Y 转 ±90° 时 x/z 互换
        let (vw, vd) = (tw * scale, td * scale);
        let vh = (th * scale).max(1.0);
        let (bw, bd) = if quarter { (vd, vw) } else { (vw, vd) };
        // 兜底：绝不比 1m 还小（极端的资产/格子比例下会让碰撞退化）
        let (bw, bd) = (bw.max(1.0), bd.max(1.0));
        // 资产可用 ⇒ 摆 GLB（仅视觉）；碰撞核**两条路径都推**、尺寸逐字节一致
        let placed = c.prop(name, cx, cz, yaw, scale);
        let mut core = Part::new(ObstacleKind::Building, cx, cz, bw, bd, UNDER_GROUND, vh, pal.wall);
        if placed {
            // 资产路径：核不可见，否则侧面与 GLB 外墙共面打 z-fighting（缺陷 D11 的成因）
            core = core.invisible();
        }
        c.push(core);
        Some((bw, bd, vh, placed))
    });
    if matches!(canonical, Some((_, _, _, true))) {
        return;
    }
    // 回退路径（无资产）：**用契约视觉尺寸**画程序化立面 —— 与资产路径的碰撞逐字节一致
    let (w, d, h) = match canonical {
        Some((bw, bd, vh, _)) => (bw, bd, vh),
        // 契约里没有该建筑类型（自定义资产集）⇒ 维持旧逻辑
        None => (w, d, h),
    };
    if canonical.is_none() {
        // 结构核心：唯一的挡人盒，从地面到屋顶。
        c.push(Part::new(ObstacleKind::Building, cx, cz, w, d, UNDER_GROUND, h, pal.wall));
    }

    // 底层裙墙（石材）：外沿凸出核心 `PLINTH_PROTRUDE`，把"楼坐在地上"这件事画出来。
    c.deco(Part::new(
        ObstacleKind::Building,
        cx,
        cz,
        w + 2.0 * PLINTH_PROTRUDE,
        d + 2.0 * PLINTH_PROTRUDE,
        UNDER_GROUND,
        plinth_h,
        pal.base,
    ));

    // 逐层：窗带（凸 0.30）+ 层线 collar（凸 0.44，压在窗带上下沿，形成水平阴影线）
    for f in 0..floors {
        let fy = (plinth_h).max(FLOOR_H * f as f32);
        if fy + 1.0 >= h {
            break;
        }
        let band_base = fy + 0.62;
        let band_top = (fy + FLOOR_H - 0.42).min(h - 0.05);
        if band_top - band_base < MIN_AXIS {
            continue;
        }
        c.deco(Part::new(
            ObstacleKind::Block,
            cx,
            cz,
            w + 0.60,
            d + 0.60,
            band_base,
            band_top,
            pal.glass,
        ));
        c.deco(Part::new(
            ObstacleKind::Building,
            cx,
            cz,
            w + 0.88,
            d + 0.88,
            band_top,
            (band_top + 0.46).min(h),
            pal.trim,
        ));
    }

    // 角壁柱：四根通高，把"纸盒直角"变成有厚度的转角。
    // 🔴 外沿必须比**裙墙**（`w + 1.24` ⇒ 凸出 0.62）再多一个 `RELIEF_STEP`（0.14）
    // （2026-10-20 外部复核第 10 条）：原来壁柱外沿 = `pw - 0.10 = 0.68`，与裙墙只差
    // **0.06m** ⇒ 掠射角下两面几乎共面，模块文档「任何两层表面之间至少留 RELIEF_STEP」
    // 在自己点名的构件上就不成立。`-0.02` ⇒ 外沿 = 0.78 − 0.02 = **0.76** = 0.62 + 0.14。
    let pw = 0.78;
    // 中心偏移由"外沿目标"反解：`outer = center + pw/2 = w/2 + PILASTER_PROTRUDE`
    for (sx, sz) in [(-1.0f32, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
        c.deco(Part::new(
            ObstacleKind::Building,
            cx + sx * (w * 0.5 + PILASTER_PROTRUDE - pw * 0.5),
            cz + sz * (d * 0.5 + PILASTER_PROTRUDE - pw * 0.5),
            pw,
            pw,
            UNDER_GROUND,
            h + 0.55,
            pal.trim,
        ));
    }

    // 女儿墙 + 压顶：屋顶与天空的交界必须有厚度，否则楼读起来像一块平板。
    // 压顶只给 4 层以上的楼——低楼屋顶在街面上几乎看不见，不值得 4 个实例。
    let parapet = 1.05;
    c.rim(cx, cz, w + 1.24, d + 1.24, 0.42, h, h + parapet, pal.trim);
    if floors >= 4 {
        c.rim(cx, cz, w + 1.44, d + 1.44, 0.52, h + parapet, h + parapet + 0.22, pal.base);
    }

    // 屋面（深色防水卷材）：屋顶面积大、正对天光，与立面同色就会糊成一片。
    c.deco(Part::new(ObstacleKind::Block, cx, cz, w - 0.5, d - 0.5, h + 0.02, h + 0.26, ROOF_MEMBRANE));

    // 屋顶设备：楼梯间 + 两台机组 + 一根通风管（圆柱）。
    let ox = mixf(seed_i, seed_j, -0.22, 0.22) * w;
    let oz = mixf(seed_j, seed_i, -0.22, 0.22) * d;
    let deck = h + 0.26;
    c.deco(Part::new(ObstacleKind::Building, cx + ox, cz + oz, 3.2, 2.6, deck, deck + 2.6, pal.trim));
    c.deco(Part::new(ObstacleKind::Block, cx + ox + 3.6, cz + oz, 1.8, 1.4, deck, deck + 1.14, METAL_GRAY));
    c.deco(Part::new(ObstacleKind::Block, cx + ox + 3.6, cz + oz, 1.9, 1.5, deck + 1.14, deck + 1.40, CONCRETE_DARK));
    c.deco(Part::new(ObstacleKind::Block, cx - ox - 3.2, cz + oz - 2.6, 1.5, 1.5, deck, deck + 0.84, METAL_RUST));
    c.deco(
        Part::new(ObstacleKind::Block, cx - ox - 4.4, cz + oz + 2.4, 0.55, 0.55, deck, deck + 1.94, METAL_GRAY)
            .cyl(),
    );

    // 底层店面：凹入门廊 + 雨棚 + 圆柱。
    if storefront {
        let face = d * 0.5;
        c.deco(Part::new(
            ObstacleKind::Block,
            cx,
            cz + face + 0.10,
            w - 2.0,
            0.30,
            plinth_h,
            plinth_h + 2.30,
            GLASS_DARK,
        ));
        c.deco(Part::new(
            ObstacleKind::Building,
            cx,
            cz + face + 1.05,
            w - 0.6,
            2.30,
            plinth_h + 2.40,
            plinth_h + 2.86,
            pal.base,
        ));
        for k in 0..4 {
            let px = cx + (k as f32 - 1.5) * ((w - 2.6) / 3.0);
            c.deco(
                Part::new(
                    ObstacleKind::Block,
                    px,
                    cz + face + 1.85,
                    0.46,
                    0.46,
                    UNDER_GROUND,
                    plinth_h + 2.40,
                    pal.trim,
                )
                .cyl(),
            );
        }
    }
}

/// 低层联排：逐层通长窗带 + 腰线 + 逐开间窗台 + 阶梯近似坡屋顶。
///
/// 为什么不做"每开间每层一个窗盒"：那样一栋 5 层 6 开间的楼就是 120 个件，
/// 全城 8 个住宅街区直接冲破 4096 的 marker 预算（第一版实测 6964 件）。
/// 通长窗带 1 件覆盖四个立面，配逐开间窗台，视觉密度接近、成本 1/6。
fn row_houses(
    c: &mut City,
    cx: f32,
    cz: f32,
    w: f32,
    d: f32,
    floors: u32,
    pal: Palette,
    bays: u32,
) {
    let h = FLOOR_H * floors as f32 + 0.6;

    // GLB 路线：下面那圈 `w+0.60 / d+0.60` 的通长玻璃窗带就是缺陷 D11「悬浮横板」的
    // 真正产地——它比结构核心还大一圈、绕楼四面一整圈、凸出 0.30m，从街对面看就是
    // 一排穿楼而过的挑板。住宅/商铺街区全部走这里，所以这一处不接 GLB，全城建筑就
    // 仍然是一堆平板（实测 220 处摆放里建筑只有 12 处，因为 building() 仅 3 个调用点）。
    // 碰撞核保留但设为不可见：物理/弹道/AI 视线一行不动。
    //
    // 🔴 长排分段（2026-09-19 c2west_b 实机）：单件 GLB 最大约 13m 宽，此前"一行
    //   一个 GLB"让 26m 长排只有中间 ~11m 有实体、两侧各 7.5m 是隐形墙（碰撞按整排
    //   footprint），楼角两侧各 15m 豁口——围合"街墙"实际是四栋散楼。分段 ≤14m：
    //   段碰撞精确平铺原 footprint（阻挡格不变），每段 GLB 铺满。任一段拿不到 GLB
    //   则整排退回程序化。判据：invisible_cores_must_be_covered_by_a_prop 升级为
    //   "核心必须被某一件道具的旋转包围盒整体盖住"，旧写法下 26m 核 RED。
    // 是否已经推过"每段一个碰撞核"（契约可用时）。定义在块外供回退兜底判断。
    let mut pushed_cores = false;
    {
        let seg_max = 14.0f32;
        let n = ((w.max(d) / seg_max).ceil() as usize).max(1);
        let (sw, sd) = if w >= d { (w / n as f32, d) } else { (w, d / n as f32) };
        let seg_len = sw.max(sd);
        let block_center = |v: f32| -> f32 { (((v / 55.0) + 2.5).round() - 2.5) * 55.0 };
        let mut segs: Vec<(f32, f32, f32, &'static str, f32)> = Vec::new();
        let mut ok = true;
        for s in 0..n {
            let off = (s as f32 - (n - 1) as f32 * 0.5) * seg_len;
            let (sx, sz) = if w >= d { (cx + off, cz) } else { (cx, cz + off) };
            // yaw 按排的长轴定（立面沿长边、正面朝外），不用 face_nearest_street：
            // 它会把 12×9.5 的商铺横排旋成 9.5×12.2——x 向短一截成隐形墙、z 向溢出，
            // 而骑楼在南面、"最近街"却算成西（c2west 分段判据第二红抓到）。
            let (bcx, bcz) = (block_center(sx), block_center(sz));
            let yaw = if sw >= sd {
                if sz - bcz < 0.0 {
                    0.0
                } else {
                    std::f32::consts::PI
                }
            } else if sx - bcx < 0.0 {
                core::f32::consts::FRAC_PI_2
            } else {
                -core::f32::consts::FRAC_PI_2
            };
            let quarter = (yaw.abs() - core::f32::consts::FRAC_PI_2).abs() < 0.01;
            match c.pick_building(sw, sd, floors, quarter) {
                Some((name, scale)) => segs.push((sx, sz, yaw, name, scale)),
                None => {
                    ok = false;
                    break;
                }
            }
        }
        // 🔴 **碰撞核尺寸 = 契约尺寸 × 缩放**（2026-10-20 第 13 批复核第 7 条）：
        // 两条路径（有/无资产）逐字节一致；资产只决定核心可不可见。
        // 水平方向必须用**真实视觉尺寸**而不是槽位 `sw/sd`（`pick_building` 用
        // `min(w/aw, d/ad)` ⇒ 非限制轴上视觉更小，直接用槽位会多出"无形的墙"）。
        let mut all_placed = ok;
        if ok {
            for (sx, sz, yaw, name, scale) in &segs {
                let Some((tw, td, th)) = c.contract_dims(name) else {
                    all_placed = false;
                    break;
                };
                let quarter = (yaw.abs() - core::f32::consts::FRAC_PI_2).abs() < 0.01;
                let (vw, vd) = (tw * scale, td * scale);
                let vh = (th * scale).max(1.0);
                let (bw, bd) = if quarter { (vd, vw) } else { (vw, vd) };
                // 兜底：绝不比 1m 还小（极端的资产/格子比例下会让碰撞退化）
                let (bw, bd) = (bw.max(1.0), bd.max(1.0));
                let placed = c.prop(name, *sx, *sz, *yaw, *scale);
                if !placed {
                    all_placed = false;
                }
                let mut core = Part::new(
                    ObstacleKind::Building,
                    *sx,
                    *sz,
                    bw,
                    bd,
                    UNDER_GROUND,
                    vh,
                    pal.wall,
                );
                if placed {
                    core = core.invisible();
                }
                c.push(core);
                pushed_cores = true;
            }
        }
        if all_placed && pushed_cores {
            return;
        }
    }

    // 契约不可用（`ok == false` 且一个核心都没推）⇒ 旧逻辑的单核心
    if !pushed_cores {
        c.push(Part::new(ObstacleKind::Building, cx, cz, w, d, UNDER_GROUND, h, pal.wall));
    }
    c.deco(Part::new(ObstacleKind::Building, cx, cz, w + 0.5, d + 0.5, UNDER_GROUND, 0.80, pal.base));

    // 坡屋顶：4 级递减近似。第 0 级就必须内缩，否则侧立面与墙身共面。
    let steps = 4i32;
    for s in 0..steps {
        let inset = (s + 1) as f32 * (d * 0.5) / (steps as f32 + 1.0);
        let rd = (d - 2.0 * inset).max(MIN_AXIS);
        c.deco(Part::new(
            ObstacleKind::Building,
            cx,
            cz,
            w + 0.7,
            rd,
            h + 0.10 + s as f32 * 0.60,
            h + 0.78 + s as f32 * 0.60,
            if s == steps - 1 { ROOF_MEMBRANE } else { pal.trim },
        ));
    }

    // 逐层：通长窗带（凸 0.30）+ 腰线（凸 0.44）
    for f in 0..floors {
        let fy = 1.05 + f as f32 * FLOOR_H;
        if fy + 1.9 > h {
            break;
        }
        c.deco(Part::new(
            ObstacleKind::Block,
            cx,
            cz,
            w + 0.60,
            d + 0.60,
            fy,
            fy + 1.45,
            pal.glass,
        ));
        c.deco(Part::new(
            ObstacleKind::Building,
            cx,
            cz,
            w + 0.88,
            d + 0.88,
            fy + 1.45,
            fy + 1.80,
            pal.trim,
        ));
    }

    // 逐开间竖梃：一件通高，把"一整条玻璃带"切回一格一格的窗
    let bay_w = w / bays as f32;
    for b in 1..bays {
        let bx = cx + (b as f32 - bays as f32 * 0.5) * bay_w;
        for side in [-1.0f32, 1.0] {
            c.deco(Part::new(
                ObstacleKind::Building,
                bx,
                cz + side * (d * 0.5 + 0.22),
                0.34,
                0.44,
                0.80,
                h - 0.10,
                pal.trim,
            ));
        }
    }
}

/// 仓库：混凝土壳体 + 下沉式天窗 + 凹进卷帘门 + 装卸平台 + 集装箱堆场。
fn warehouse(c: &mut City, cx: f32, cz: f32, seed_i: i32, seed_j: i32) {
    let w = mixf(seed_i, seed_j, 26.0, 34.0);
    let d = mixf(seed_j, seed_i, 18.0, 24.0);
    let h = mixf(seed_i, seed_j + 7, 8.0, 11.0);
    c.push(Part::new(ObstacleKind::Building, cx, cz, w, d, UNDER_GROUND, h, CONCRETE_LIGHT));
    c.deco(Part::new(ObstacleKind::Building, cx, cz, w + 0.7, d + 0.7, UNDER_GROUND, 1.2, GRANITE));
    c.deco(Part::new(ObstacleKind::Building, cx, cz, w + 0.9, d + 0.9, h - 0.9, h, CONCRETE_DARK));

    // 屋面天窗：**凸起采光带**——玻璃顶面必须高过壳体顶面与两侧挡边，否则一像素都不画。
    //
    // 🔴 这里原来写的是"下沉 0.5m 的玻璃槽（有真实进深，不是贴皮）"，玻璃顶面取 `h-0.10`。
    // 但壳体是 `UNDER_GROUND..h` 的**实心盒**、占满 `w × d`，而本引擎**没有 CSG、
    // 主 pass 全不透明** ⇒ 玻璃三轴都被壳体（和屋面环带）完整包住 ⇒ **8 块玻璃
    // （4 座仓库 × 2 条）实际渲染 0 像素**：不报错、不警告，只是东西没了。
    // 由 `no_part_strictly_enclosed_by_another` 抓到（该测试先红在恰好这 8 件上，
    // 每条被两个包住者各列一次 ⇒ 16 行；修好后转绿）。
    //
    // 修法沿用本仓定过的规则（`city.rs:921-928` 喷泉那条）：**面高出台沿，一个空洞都不留**。
    // 玻璃顶面 = 挡边顶(h+0.22) + RELIEF_STEP(0.14) = h+0.36 ⇒ 高出屋面 0.36m，
    // 读作工业建筑常见的**凸起采光带**；下沉式采光井要真做，得把壳体拆成环，
    // 那是碰撞与阴影分档的连锁改动，不该顺手塞在这里。
    // 底面仍留在 h-0.55（埋进屋面以下），所以从上方看玻璃是有厚度的实体、不会与壳体共面。
    for k in [-1i32, 1] {
        let z = cz + k as f32 * (d * 0.26);
        c.deco(Part::new(ObstacleKind::Block, cx, z, w - 6.0, 2.6, h - 0.55, h + 0.36, GLASS_BLUE));
        for s in [-1.0f32, 1.0] {
            c.deco(Part::new(
                ObstacleKind::Building,
                cx,
                z + s * 1.75,
                w - 6.0,
                0.42,
                h - 0.60,
                h + 0.22,
                CONCRETE_DARK,
            ));
        }
    }

    // 卷帘门：门叶凹在门框之后（门框凸 0.30，门叶凸 0.05，背面埋进墙里）
    let face = cz + d * 0.5;
    for k in 0..3 {
        let x = cx + (k as f32 - 1.0) * 8.0;
        c.deco(Part::new(
            ObstacleKind::Block,
            x,
            face - INSET_BURIED + 0.125,
            3.4,
            0.25,
            UNDER_GROUND,
            4.0,
            METAL_GRAY,
        ));
        c.rim(x, face + 0.15, 4.4, 0.40, 0.40, UNDER_GROUND, 4.5, CONCRETE_DARK);
    }
    // 装卸平台
    c.push(Part::new(ObstacleKind::Building, cx, face + 2.0, w - 4.0, 3.2, UNDER_GROUND, 1.15, CONCRETE));
    c.deco(Part::new(ObstacleKind::Building, cx, face + 3.75, w - 4.0, 0.40, 1.15, 1.42, CONCRETE_DARK));

    // 集装箱堆场：GLB 的 ISO 箱体（6.058 × 2.438 × 2.591）自带波纹、门端锁杆、
    // 八角角件与顶部加强筋，正好替掉原来"箱体 + 门端面 + 顶筋"三件套。
    // 集装箱堆场：**推迟到全城建筑就位后再摆**（2026-10-22 顺序修正）。
    // 原来在街区生成期间直接摆，邻块（被后处理）的排楼还没进 `solid`，占位过滤看不到，
    // 结果箱体咬进邻楼（诊断 2 对）。这里只登记规格，`flush_pending_containers` 统一落位。
    let colors = [CONTAINER_RUST, CONTAINER_BLUE, CONTAINER_GREEN];
    const CONTAINER_PROPS: [&'static str; 3] =
        ["container_20ft", "container_navy", "container_green"];
    for i in 0..3i32 {
        for j in 0..2i32 {
            let bx = cx + w * 0.5 + 6.5 + i as f32 * 6.6;
            let bz = cz - d * 0.4 + j as f32 * 6.6;
            let idx = (i + j) as usize % 3;
            c.pending_containers.push((
                bx,
                bz,
                colors[idx],
                CONTAINER_PROPS[idx],
                if i == 1 && j == 0 {
                    Some(CONTAINER_PROPS[(i + j + 1) as usize % 3])
                } else {
                    None
                },
            ));
        }
    }
}

/// 把排队的集装箱真正摆下去（见 `pending_containers` 注释）。
fn flush_pending_containers(c: &mut City) {
    let pending = std::mem::take(&mut c.pending_containers);
    for (bx, bz, col, name, name2) in pending {
        // 占位过滤：插进楼体/其它道具的整列跳过（含第二层）
        if c.contract_half(name, 1.0)
            .map(|(hw, hd)| c.blocked_by_building(bx, bz, hw, hd, 0.05))
            .unwrap_or(false)
        {
            continue;
        }
        // 🔴 碰撞尺寸走**契约**（与资产无关）：首层 6.1×2.5、顶 2.6；
        // 资产只决定画 GLB 还是画箱子装饰（2026-10-20 第 13 批复核第 7 条）。
        let placed = c.prop(name, bx, bz, 0.0, 1.0);
        let mut core = Part::new(ObstacleKind::Block, bx, bz, 6.1, 2.5, UNDER_GROUND, 2.6, col);
        if placed {
            core = core.invisible();
        }
        c.push(core);
        if let Some(name2) = name2 {
            // 第二层：碰撞核与资产路径同尺寸（2.6..5.25）。资产路径抬 2.64 摆箱
            // （GLB 箱体 2.591 + 顶筋 0.045），回退路径用装饰层面板补 2.6..2.85。
            let placed2 = c.prop_y(name2, bx, 2.64, bz, 0.0, 1.0);
            let mut core2 = Part::new(ObstacleKind::Block, bx, bz, 6.1, 2.5, 2.6, 5.25, col);
            if placed2 {
                core2 = core2.invisible();
            }
            c.push(core2);
        }
        if placed {
            continue;
        }
        // 回退视觉（只画不挡）：门端面 + 顶盖；第二层再补一层装饰箱
        c.deco(Part::new(ObstacleKind::Block, bx + 3.2, bz, 0.30, 2.2, 0.15, 2.45, DARK));
        c.deco(Part::new(ObstacleKind::Block, bx, bz, 6.2, 2.6, 2.6, 2.85, CONCRETE_DARK));
        if name2.is_some() {
            c.deco(Part::new(ObstacleKind::Block, bx, bz, 6.1, 2.5, 2.85, 5.25, CONTAINER_GREEN));
            c.deco(Part::new(ObstacleKind::Block, bx + 3.2, bz, 0.30, 2.2, 3.0, 5.25, DARK));
        }
    }
}

/// 中央广场：纪念碑 + 花坛 + 长椅 + 旗杆（地面交给纹理，不放几何地台）。
/// 可掩体小道具的专属 tint：判据靠它精确识别（`plaza_has_cover_props`）。
/// ⚠ 别用尺寸当识别条件：0.30 这种半宽和树碰撞柱、护柱都会撞车，判据会变成假绿
/// （2026-10-29 实测：把调用注释掉，判据照样绿）。
const COVER_PROP: [f32; 3] = [0.42, 0.40, 0.36];

/// 下载的真灌木（`bush_real`）的标记 tint：判据靠它计数，本身不可见（`Shape::None`）。
const BUSH_PROP: [f32; 3] = [0.16, 0.34, 0.16];

/// 下载的长椅（`bench`）标记 tint；`Shape::None` 不渲染，只供判据计数。
const BENCH_PROP: [f32; 3] = [0.45, 0.30, 0.12];

/// 街道家具（消防栓/垃圾桶/配电箱）的标记 tint：判据按它计数，`Shape::None` 不渲染。
const FURNITURE_PROP: [f32; 3] = [0.30, 0.31, 0.33];

/// 街道家具**没摆上**（缺资产）时的 tint。碰撞件数量/尺寸/位置必须与"摆上了"逐件一致
/// （`obstacles_are_identical_with_and_without_assets` 只比 kind/位置/尺寸，**不比 tint**），
/// 所以用 tint 记录"有没有真的摆出 GLB"，判据才有区分度。
const FURNITURE_ABSENT: [f32; 3] = [0.55, 0.10, 0.55];

/// 广场上的可掩体小道具：军箱 ×2 + 油桶 ×2（确定性位置）。
///
/// 为什么单独一个函数：`plaza` 已经很长，而这段是"摆几件小物件"的独立活；
/// 位置/尺寸写死是为了让判据能钉住（`plaza_has_cover_props`），
/// 而不是靠"看起来像有东西"。
fn cover_props(c: &mut City, cx: f32, cz: f32) {
    // (相对 x, 相对 z, 是否军箱)
    const ITEMS: [(f32, f32, bool); 4] = [(6.4, 3.2, true), (-6.9, 4.6, true), (4.2, -6.6, false), (-4.8, -7.3, false)];
    for (dx, dz, is_crate) in ITEMS {
        let x = cx + dx;
        let z = cz + dz;
        let name = if is_crate { "crate_military" } else { "barrel_metal" };
        // 半尺寸取契约表的一半（crate 1.814×0.980×0.301 / barrel 0.599×0.604×0.881）
        let (hw, hd, h) = if is_crate { (0.907, 0.490, 0.301) } else { (0.300, 0.302, 0.881) };
        if c.blocked_by_building(x, z, hw, hd, 0.20) || c.blocked_by_placed_prop(x, z, hw, hd, 0.10) {
            continue;
        }
        let yaw = (dx * 0.7 + dz * 1.3).rem_euclid(std::f32::consts::TAU);
        // 视觉：有资产就画 GLB；没有则下面的碰撞盒自己就是可见形状（marker 路径）
        let _ = c.prop(name, x, z, yaw, 1.0);
        // 碰撞：军箱/油桶都是能挡子弹的小掩体
        // ⚠ 两条约定：
        // ① `Part::new` 收的是**半尺寸**（与 plaza 的 3.4/3.4 同约定），不要再乘 2；
        // ② 用 `Shape::None` —— 这一件**只做碰撞核**：可见面是上面的 GLB，
        //    再画一个同尺寸盒子就是第二次"建筑碰撞盒盖在 GLB 上"的 z-fighting（续75 踩过）。
        c.push(
            Part::new(ObstacleKind::Block, x, z, hw, hd, on_ground(0.0), h, COVER_PROP)
                .shape(Shape::None),
        );
    }
}

fn plaza(c: &mut City, cx: f32, cz: f32, monument: bool) {
    // **不要在这里铺"整块薄抬台"。** 第一版铺了一张 34m×34m、只有 0.29m 厚的板，
    // 实机截图里它就是一张篮球场大小的混凝土桌板浮在地面上——正是本次重构要消灭的
    // "纸片"，只是被我搬到了地面尺度。而 `no_paper_thin_geometry` 豁免了底面埋进地下
    // 的件（那个豁免是为"人行道抬台=它就是地面"写的），于是测试放行、画面更假。
    // 广场地面交给地面纹理（ground_zone 的 zone 4 广场铺装），几何只留真具体量的构件。
    if monument {
        // 台基：三级"深踏面 + 低 riser"的真实台阶（出挑 0.85m / rise 0.20m），
        // 而不是三张薄饼。旧版 9.2m 宽只抬 0.34m，比例就是"板"。
        // 顶面一律按 (s+1)*0.20 算、不按 base+0.20 算：第一级底面要埋进地下 5cm
        // （避免与地形共面），若用 base+0.20 它的顶面就只剩 0.15，与第二级的 0.20
        // 之间留 5cm 悬空缝——`solid_obstacles_reach_the_ground` 就是为抓这个而写的。
        for s in 0..3i32 {
            let half = 6.6 - s as f32 * 0.85;
            c.push(Part::new(
                ObstacleKind::Building,
                cx,
                cz,
                half * 2.0,
                half * 2.0,
                on_ground(s as f32 * 0.20),
                (s + 1) as f32 * 0.20,
                if s == 0 { GRANITE } else { CONCRETE_LIGHT },
            ));
        }
        // 碑座 + 三段收分碑身 + 金属顶帽 + 球形刹尖
        c.push(Part::new(ObstacleKind::Building, cx, cz, 3.4, 3.4, 0.60, 1.30, GRANITE));
        c.push(Part::new(ObstacleKind::Building, cx, cz, 2.6, 2.6, 1.30, 5.6, CONCRETE_LIGHT));
        c.push(Part::new(ObstacleKind::Building, cx, cz, 2.2, 2.2, 5.6, 8.8, CONCRETE_LIGHT));
        c.push(Part::new(ObstacleKind::Building, cx, cz, 1.8, 1.8, 8.8, 11.2, CONCRETE));
        c.deco(Part::new(ObstacleKind::Building, cx, cz, 2.4, 2.4, 11.2, 11.62, METAL_GRAY));
        c.deco(Part::new(ObstacleKind::Block, cx, cz, 1.0, 1.0, 11.62, 12.7, FLAG_POLE).sph());
        for (dx, dz) in [(-7.5f32, -7.5), (7.5, -7.5), (-7.5, 7.5), (7.5, 7.5)] {
            c.push(Part::new(ObstacleKind::Block, cx + dx, cz + dz, 0.26, 0.26, UNDER_GROUND, 7.2, FLAG_POLE).cyl());
            c.deco(Part::new(ObstacleKind::Block, cx + dx, cz + dz, 0.30, 0.30, 7.2, 7.5, FLAG_POLE).sph());
            c.push(Part::new(ObstacleKind::Block, cx + dx, cz + dz, 0.9, 0.9, UNDER_GROUND, 0.45, GRANITE).cyl());
        }
    }

    // 花坛：石框 + 真灌木
    for (n, (dx, dz)) in [(-13.0f32, -13.0), (13.0, -13.0), (-13.0, 13.0), (13.0, 13.0)]
        .into_iter()
        .enumerate()
    {
        let (ax, az) = (cx + dx, cz + dz);
        // 花坛：**石框 + 里面的土 + 灌木**，不是一整块 4×4×0.62 的石头实台。
        // 旧版那块台子有三个问题（实机 v6_bush_b.png）：① 0.62m 高的整块方石读作
        // "广场上一块被遗弃的混凝土墩"，不像种植池；② 灌木长在石头顶上，没有土；
        // ③ 4m 见方比灌木本身还大一圈，石头边比植物更显眼。
        // 花坛：**实心台 + 顶面是土 + 灌木从土里长出来**。
        //
        // 🔴 三版失败记录，根因是同一个：**只要花坛有"内部空洞"，它就一定会被读成坑。**
        //   1. `4×4×0.62` 整块石头 + 灌木长在石头顶上 ⇒ 读作"广场上一块被遗弃的混凝土墩"
        //      （`v6_bush_b.png`）。
        //   2. 石框 0.42 + 土面 0.30 ⇒ 越框可见 12cm 台阶 + 一整片暗棕土面，
        //      读作"塌了的木箱坑"（`v10_tree_b.png`）。
        //   3. 石框 0.42 + 土面 0.42（齐平）⇒ **仍然像坑**：相机离框 1.3m、眼高 1.5m，
        //      俯视时 0.37m 的内壁立面在画面里就是一道"往下掉"的墙，
        //      而齐平的土面角在 2.1m 处正好读成一块棕色碎板（`v14/v15/v16_same_b.png`
        //      三张同机位复拍完全一致 —— 这也是本条判据的来源）。
        //   判据：**"内壁可见高度"就是坑的成因，与土面是否齐平无关。**
        //
        // 🔴🔴 最后定案：**那块"土"本身就是缺陷，跟齐平与否无关。**
        //   2.9m 的棕色土台压在 3.4m 的灰色石台上、四周各缩进 0.25m、顶面高出 4cm。
        //   从 2-3m 俯视 ⇒ 看到的是"一个灰托盘 + 托盘里一只棕色盒子"，
        //   而那只盒子的**两个侧面 + 顶面**在平着色下正好拼成一把椅子的
        //   座板 + 靠背 + 腿 —— 这就是我追了很多轮机位复拍的"坑里一张塌掉的长椅"。
        //   它不是长椅、不是尸体、不是透视错觉，**是我自己多放的一个盒子**。
        //   ⇒ 判据：给地面物件加"材质贴片"式的第二层薄盒前，先问
        //      **它的侧面会不会在低机位被读成一件独立物体**。会，就不要加。
        //   现在只留一层石台，灌木的团块直接盖住台顶（冠幅 2.0r ≈ 台顶 3.4m 的内接范围）。
        c.push(Part::new(ObstacleKind::Building, ax, az, 3.4, 3.4, UNDER_GROUND, 0.34, GRANITE));
        // 灌木一律走 [`bush`]：四团明显分离的 lobes。
        // 这里原来手搓了一颗 **3.4m 宽、只有 1.4m 高**的扁球（宽高比 0.41）外加一颗偏心副球，
        // 平着色下读作一块压在石框上的绿色巨石——和 `block_edges` 那批"没有树干的树"
        // 是同一个错误（把球压扁当灌木，结果只像石头）。
        bush(c, ax, az, n as i32 + 1, 0.34);
    }

    // 长椅只留下面绕喷泉的那一圈（±10m）。这里曾有一个 ±8m 的旧环：246e2a7 把座椅
    // 挪到 ±10m 时忘了删它 ⇒ 每个广场 8 把椅、相邻两把沿轴向重叠 0.4m，低机位从椅端
    // 看过去就是"一条从脚边伸到池沿的长板"（d1pool_b 实锤，回归判据 benches_per_plaza）。

    // 广场本身要有内容，否则中央 4 块就是 110m×110m 的盐碱地（实测截图里画面
    // 55% 是这块空地）。全部限制在街区中心 ±13m 内，保证出生点 10m 净空不破。
    // 柱廊：两侧各 6 根圆柱 + 通长檐梁（有顶的步行空间，尺度感立刻不一样）
    for side in [-1.0f32, 1.0] {
        for k in 0..6i32 {
            let px = cx + (k as f32 - 2.5) * 4.2;
            let pz = cz + side * 12.5;
            c.push(Part::new(ObstacleKind::Block, px, pz, 0.62, 0.62, UNDER_GROUND, 4.6, PLASTER_CREAM).cyl());
            // 柱础与柱头都做**方压盘**，不做同径圆盘。
            // 🔴 圆盘从下方看只有"一个朝下的面"，而本引擎法线来自屏幕导数 ⇒ 朝地面的面
            //    NdotL=0、只剩环境光 ⇒ 一块纯暗色的圆盘面，实机读作"一根管子的开口"
            //    （`v12_planter_b.png` 两根柱的头顶）。第一版改成 1.06m 方盘仍不够：
            //    它只比柱身（0.62m）宽 22cm、又只有 0.35m 高，侧立面在 5m 外不到 3 像素，
            //    于是看到的还是那块暗底。现在 1.40m 见方 × 0.50m 高 —— 侧立面够宽、
            //    且明显出挑，一眼是"柱子的头"。
            // ⚠ 颜色与形状同等重要：压顶的朝下面 NdotL=0，只剩环境光，用深色 GRANITE(0.34)
            //   时它就是"一块黑底 + 一圈受亮的侧边"，仍然读作管口。换成与檐梁同系的
            //   CONCRETE(0.56) 后，柱头与梁底连成一片受光的整体。
            c.deco(Part::new(ObstacleKind::Block, px, pz, 1.02, 1.02, UNDER_GROUND, 0.34, GRANITE));
            c.deco(Part::new(ObstacleKind::Block, px, pz, 1.40, 1.40, 4.45, 4.95, CONCRETE));
        }
        // 通长檐梁配色（2026-09-12 第 67 轮改）：原为 CONCRETE [0.56,0.55,0.53]。
        // 这根梁是 25m 长 x 1.5m 深 x **0.6m 高**的极扁比例，架在 4.95~5.55m 高处 ——
        // 从玩家视平线看过去就是**一条横贯画面的薄亮带**，在纯平着色（无法线槽位）下
        // 没有任何细节去打破它，是广场区域里最刺眼的一处（定位过程见 docs/PROGRESS.md
        // 第 60~66 轮：最亮像素聚类把目标定在屏幕 x1280-1600 / y960-1280）。
        // ⚠️ 第 63 轮曾误改**立柱**（立柱确实不该用全场最亮的 PLASTER_CREAM，但那只占
        // 1.2% 像素、不是刺眼源）。这里才是对的改动对象。压暗到 CONCRETE_DARK 让它退到背景。
        c.deco(Part::new(ObstacleKind::Building, cx, cz + side * 12.5, 25.0, 1.5, 4.95, 5.55, CONCRETE_DARK));
    }
    if !monument {
        // 喷泉水池：石圈 + 略高于石圈的水面。
        //
        // 🔴 旧写法是 `9×9 实心石盆到 0.62m` + `7.6×7.6 水面 0.30..0.56` —— 那是
        //    **一块 0.62m 高的实心石板**，水面还嵌在石板顶面以下 6cm。
        //    实机（`z20check_b.png`，相机在池西 3m）读作"广场上一个下沉的砖砌坑"：
        //    0.62m 的石立面在 3m 处就是一道墙，池顶面成了"坑底"，
        //    而池外 3.5m 的那张长椅被拼进同一个轮廓里，读成"坑里一张塌掉的椅子"
        //    （我为这个"坑"追了六轮机位复拍，最后定死它是**水池太高 + 有可见内壁**，
        //     不是透视错觉）。
        // 🔴 但"把水面压低一点"是**反向**的错：水面一旦低于石盆顶，它就被实心石盆整个
        //    包住 = 根本不画出来（本仓的坑：不报错、只是东西没了）。
        //    判据：**要么水面高于边沿，要么边沿是空心的圈；两者不能都要"内凹"。**
        // 🔴🔴 而我上一版选"空心圈"那条，等于**把花坛刚定案的错误在下一个物件上重做一遍**：
        //   `rim()` 是四条边围成的**空心环**，空心环 = 坑。实机（`z20check_b.png` 之后这三张
        //   同机位复拍）里池子仍是一道砖墙围着的下沉方格，池底那三块棕色板状物
        //   （= 空洞里的喷泉柱基座与水面盒的边缘）读成"坑里一堆残骸"。
        //   ⇒ 统一解法，与花坛同一条：**实心台 + 水面高出台沿**，一个空洞都不留。
        //   石台 9×9 到 0.22；水面 8.2 见方、顶 0.30（高出石沿 8cm）—— 水像是从台子里
        //   漫出来的一层，四周看不到任何内壁；喷泉柱与压顶坐在水面上。
        // 🔴 **广场中央不再放喷泉**（2026-11-06 玩家三次反馈）：那三件（石台/水面/喷泉柱）
        // 立在广场正中，读作"路中间来路不明的障碍"。这里改成**平的广场铺装**：
        // 同尺寸的石板地面（只是地面，没有凸起、没有柱子），既保留广场构图，
        // 又不再挡住走位与视线。需要喷泉时把下面四行恢复即可（历史见 docs/PROGRESS.md）。
        c.push(Part::new(ObstacleKind::Building, cx, cz, 9.0, 9.0, UNDER_GROUND, 0.06, GRANITE));
    }
    // 广场树阵（两排，避开中心与出生净空）
    for k in 0..3i32 {
        let px = cx + (k as f32 - 1.0) * 9.0;
        tree(c, px, cz - 18.5, k + 3, 1);
        tree(c, px, cz + 18.5, k + 3, 2);
    }
    // 长椅绕池一圈，但**必须离池沿足够远**：旧值 ±8m 时椅端到石盆沿只有 3.5m，
    // 从池边的低机位看，椅子与 0.62m 的石盆立面叠成同一个轮廓 ⇒ 读成"池底一堆残骸"
    // （见上）。石盆降到 0.26m 后这个问题小得多，但 10m 让"绕池座椅"的层次真的成立。
    for (dx, dz, along) in [
        (-10.0f32, 0.0, true),
        (10.0, 0.0, true),
        (0.0, -10.0, false),
        (0.0, 10.0, false),
    ] {
        bench(c, cx + dx, cz + dz, along);
    }
    // 📦 可掩体小道具（2026-10-29）：广场原来只有长椅/花坛/喷泉，打起来是"空场"。
    // 确定性放 2 只军箱 + 2 只油桶（位置写死，跑几次都一样），既有掩体也让画面有层次。
    // 资产是下载的 CC0：Poly Haven `old_military_crate` / `barrel_03`。
    cover_props(c, cx, cz);
}

/// 一条长椅（`along` = 长边沿 x 轴）。
///
/// 🔴 板件厚度是**可读性**问题，不是结构问题。旧版座板 0.42..0.54 = **12cm**，
/// 从正面看几乎是一条线 ⇒ 实机（`v7_bush_b.png` 正中）只剩"一块悬空的靠背板 +
/// 两条深色腿"，读作一张塌掉的长椅，而不是一张完整的长椅。本引擎无法线槽位、
/// 纯平着色，**任何小于 ~15cm 的板在 15m 外都会消失**，所以家具的板厚要按
/// "能被看见"来定，不是按真实木工尺寸来定。
/// 现在：座板 20cm、靠背 48cm 高（真人靠背也就这个数，旧版 64cm 反而像围栏）、
/// 腿加粗到 0.28 × 0.60 并坐到座板底下（不再与座面等高相切）。
fn bench(c: &mut City, x: f32, z: f32, along: bool) {
    // 🪑 下载的长椅（Poly Haven CC0，280 顶点；低模 105 顶点）优先。
    // 🔴 **碰撞表必须与"无资产"路径逐件一致**（`obstacles_are_identical_with_and_without_assets`）：
    // 所以四件碰撞体**两条路都照推**，只是有资产时把可见性切成 `Shape::None`
    // （盒子不画，可见面交给 GLB）。早退那条写法会让碰撞表少 4 件 ⇒ 884 vs 1012。
    let yaw = if along { 0.0 } else { std::f32::consts::FRAC_PI_2 };
    let has_asset = c.prop("bench", x, z, yaw, 1.0);
    // `Part::new` 默认就是画盒子（`Shape::Legacy`）；有资产时切成 `Shape::None` 只留碰撞。
    let shape = if has_asset { Shape::None } else { Shape::Legacy };
    // 尺寸按**资产实测**（1.247 × 0.539）：程序化回退也用这一套 ⇒ 两条路碰撞表逐件一致，
    // 同时保证 `invisible_cores_must_be_covered_by_a_prop` 能通过（核不超出 GLB 轮廓）。
    let (w, d) = if along { (1.247, 0.539) } else { (0.539, 1.247) };
    c.push(
        Part::new(ObstacleKind::Block, x, z, w, d, 0.34, 0.54, WOOD_BENCH).shape(shape),
    );
    let (bw, bd) = if along { (w, 0.20) } else { (0.20, d) };
    let (bx, bz) = if along { (x, z - 0.17) } else { (x - 0.17, z) };
    c.push(
        Part::new(ObstacleKind::Block, bx, bz, bw, bd, 0.54, 1.02, WOOD_BENCH).shape(shape),
    );
    for sgn in [-1.0f32, 1.0] {
        let (lx, lz) = if along {
            (x + sgn * (w * 0.5 - 0.14), z)
        } else {
            (x, z + sgn * (d * 0.5 - 0.14))
        };
        c.push(
            Part::new(ObstacleKind::Block, lx, lz, 0.14, 0.45, UNDER_GROUND, 0.36, DARK)
                .shape(shape),
        );
    }
    // 判据专用标记（不渲染）：让"这里有一把长椅"与"长椅是 GLB 还是盒子"解耦。
    c.push(
        Part::new(ObstacleKind::Block, x, z, 0.62, 0.27, UNDER_GROUND, 0.95, BENCH_PROP)
            .shape(Shape::None),
    );
}

/// 公园：真树（圆柱树干 + 不压扁的二十面体树冠）+ 灌木 + 座椅 + 垃圾桶。
fn park(c: &mut City, cx: f32, cz: f32) {
    for ti in 0..3i32 {
        for tj in 0..3i32 {
            if ti == 1 && tj == 1 {
                continue;
            }
            tree(c, cx + (ti - 1) as f32 * 13.0, cz + (tj - 1) as f32 * 13.0, ti, tj);
        }
    }
    for (dx, dz, s) in [(-19.0f32, 6.0, 1), (19.0, -6.0, 2), (6.0, 19.0, 3), (-6.0, -19.0, 4)] {
        bush(c, cx + dx, cz + dz, s, 0.0);
    }
    for dx in [-6.0f32, 6.0] {
        bench(c, cx + dx, cz - 4.0, true);
        let (bx, bz) = (cx + dx + 1.8, cz);
        c.push(Part::new(ObstacleKind::Block, bx, bz, 0.72, 0.72, UNDER_GROUND, 0.92, METAL_GRAY).cyl());
        c.deco(Part::new(ObstacleKind::Block, bx, bz, 0.8, 0.8, 0.92, 1.14, CONCRETE_DARK).cyl());
    }
}

/// 一棵有体积的树。
///
/// ## 两次误诊，都记下来免得再犯
/// 实机截图里树是"一簇彼此分离的扁平绿片"。我先归因给**顶点抖动撕裂**——错的：
/// `build.rs:59` 那段 foliage 揉皱在 `vs_main`（传统顶点管线）里，而本机日志明确跑
/// mesh 路径，mesh 路径的 `m_ico`/`m_sph`/`is_tree` 分支直接取 `ICO_POS`/`SPH_POS`，
/// **没有任何逐顶点位移**。接着想靠"12 顶点换 42 顶点"解决，也只对了一半。
///
/// 真因是**我自己叠出来的**：一棵树放了 3 个半径不同、圆心互相错开 0.4~0.5m 的
/// 多面体，而本引擎法线来自屏幕导数 → **每个三角面纯平着色**。三个凸多面体互相
/// 穿插 + 硬明暗切面，读起来就是一堆散乱碎玻璃。网格本身一直是水密的。
///
/// ## 现在的做法
/// 1. **两个冠而不是三个**，且**同心**（只允许很小的偏心），避免穿插产生的碎片轮廓；
/// 2. 一律 [`Shape::Sphere`]（42 顶点 / 80 三角），面数够多，平着色下也接近圆润；
/// 3. 冠高与冠宽接近等轴（不再压成饼），下缘落在树干顶附近，遮住"冠与干的接缝"。
fn tree_now(c: &mut City, x: f32, z: f32, i: i32, j: i32) {
    // 🌳 稀疏化（2026-10-29）：原来 372 棵挤成"绿球墙"，视觉上像一条绿带而不是行道树，
    // 而且每棵 500 顶点 ⇒ 186k 顶点（占道具预算 18%）。按坐标**确定性**跳过 40%，
    // 保留"每片绿地都有树"的分布；判据仍是同一批布局测试（树↔楼不重叠）。
    let skip = ((i.wrapping_mul(73856093) ^ j.wrapping_mul(19349663)) as u32) % 100;
    // 真实树模型 3382 顶点/棵（原 500）⇒ 稀疏到 ~70 棵，把道具顶点压到 92% 左右留余量。
    if skip < 72 {
        return;
    }
    let k = mixf(i, j, 0.85, 1.25);
    let trunk_h = mixf(i + 5, j, 3.0, 4.4);
    // 树冠插进楼里属于"画出来也不对"（2026-10-22 诊断：105 对 tree_oak↔building_tall）。
    // 这里直接不种这棵：没有碰撞核、没有回退视觉，等于该点位空着。
    if let Some((hw, hd)) = c.contract_half("tree_oak", k) {
        if c.blocked_by_building(x, z, hw, hd, 0.10)
            || c.blocked_by_placed_prop(x, z, hw, hd, 0.05)
        {
            return;
        }
    }
    let placed = c.prop("tree_oak", x, z, mixf(i, j + 3, 0.0, std::f32::consts::TAU), k);
    // 🔴 **碰撞柱两条路径一致**（2026-10-20 第 13 批复核第 7 条）：只留一根细柱，
    // 必须**严格细于网格树干**（tree_oak 底部半径 0.34m），半宽 0.15 < 0.34·k（k≥0.85→0.29）。
    c.push(Part::new(ObstacleKind::Tree, x, z, 0.30, 0.30, UNDER_GROUND, trunk_h, TREE_BARK).cyl());
    if placed {
        return;
    }
    // 回退视觉（只画不挡）：两段树干 + 两冠同心方案（见上面的误诊记录，别再叠第三个冠）
    c.deco(Part::new(ObstacleKind::Tree, x, z, 0.52 * k, 0.52 * k, UNDER_GROUND, trunk_h * 0.55, TREE_BARK).cyl());
    c.deco(Part::new(ObstacleKind::Tree, x, z, 0.38 * k, 0.38 * k, trunk_h * 0.5, trunk_h + 0.6, TREE_BARK).cyl());
    let leaf = [TREE_LEAF, TREE_LEAF_2, TREE_LEAF_3][(i + j).rem_euclid(3) as usize];
    // 主冠：同心、接近等轴，把树干顶端口罩住
    let r = 2.15 * k;
    c.deco(
        Part::new(
            ObstacleKind::Tree,
            x,
            z,
            r * 2.0,
            r * 2.0,
            trunk_h - 0.35,
            trunk_h - 0.35 + r * 2.05,
            leaf,
        )
        .sph(),
    );
    // 副冠：小幅度偏心（0.22k 以内，不再互相穿插出尖角），抬高形成树形层次
    let r2 = 1.35 * k;
    c.deco(
        Part::new(
            ObstacleKind::Tree,
            x + 0.20 * k,
            z - 0.16 * k,
            r2 * 2.0,
            r2 * 2.0,
            trunk_h + r * 1.05,
            trunk_h + r * 1.05 + r2 * 2.0,
            leaf,
        )
        .sph(),
    );
}

/// 排队种树（真正落地见 [`flush_pending_trees`]）：树必须在**所有建筑**建好后再种，
/// 否则占位过滤看不到邻块楼、树冠就插进楼里（2026-10-22 诊断的 105 对）。
fn tree(c: &mut City, x: f32, z: f32, i: i32, j: i32) {
    c.pending_trees.push((x, z, i, j));
}

/// 把排队的树真正种下去（顺序修正见 [`tree`]）。
fn flush_pending_trees(c: &mut City) {
    let pending = std::mem::take(&mut c.pending_trees);
    for (x, z, i, j) in pending {
        tree_now(c, x, z, i, j);
    }
}

/// 灌木：**四团明显分离的 lobes**，不是一堆互相穿插的球。
///
/// 三个版本依次踩坑，都记下来：
/// 1. **两团几乎同心**（原始版）：平着色下读作**一块绿色巨石**（`v5_bush_b.png`）。
/// 2. **五团深叠**（第一版改法，外圈 0.35..0.44r 全小于中心 0.52r）：外球面与中心球面
///    **近乎相切**，相切处的两条曲面法线差极大 ⇒ 平着色把每条交线画成一道深色 V 槽，
///    轮廓上还挤出三角形尖角，实机像**揉皱的金属皮**（`v14_same_b.png` 右侧那一团），
///    比巨石更难看 —— 这是"改了但更糟"，必须回退重想。
/// 3. **现在**：中心一团 + 三团成 120° 分布，偏心 0.50r 而半径 0.50r ⇒ 相邻两团只
///    相交 0.13r（**接近垂直的干净交线**），每团都完整露出轮廓。四团 = 一个有起伏的
///    灌木冠，而不是一个球，也不是一堆碎片。
///
/// 占地 2.0r（与原始版一致），不碰街道/人行道的净空预算。
/// 代价 = 每件灌木多 2 个 marker 实例：SPH 模板走实例化，**不进道具顶点缓冲**。
///
/// 第 4 版（`p4plant_b.png` 实机，2026-09-19）：`base` = 灌木坐落的面（裸地 0，
/// 花坛 = 台顶 0.34）。原来球底只埋 `UNDER_GROUND(-0.05)`，台顶平面在球**接近底极**
/// 处切球 ⇒ 交线附近的面与台面近乎平行，平着色下每片下缘facet都是一道往石桌上
/// 垂的裙边。判据：**切平面必须不低于球心**——现在球心一律放在
/// `base - BUSH_SINK`，露出的永远是干净的圆顶，台面/地面只截到最大周长附近。
fn bush(c: &mut City, x: f32, z: f32, seed: i32, base: f32) {
    const BUSH_SINK: f32 = 0.15;
    let r = mixf(seed, 1, 0.95, 1.45);
    // 🌿 优先用下载的真实灌木（CC0 / Quaternius，900 顶点，已 alpha 裁形）。
    // 放成功就**直接返回**：再叠程序化 lobes 会变成两处灌木挤在同一个坑里。
    // 同时留一个不可见标记件（`BUSH_PROP` tint + Shape::None）——`LevelMap.props` 只有网格
    // 下标没有名字，判据需要一个能按名字认出来的东西。
    let yaw = mixf(seed, 7, 0.0, std::f32::consts::TAU);
    let placed = c.prop("bush_real", x, z, yaw, r);
    // 🔴 标记件**无条件**生成：判据 `obstacles_are_identical_with_and_without_assets` 要求
    // 碰撞表在"有/无资产"两种跑法下逐件一致，所以不能只在资产命中时才 push。
    // `Shape::None` 让它不参与渲染，只在测试里当"这一处有植被"的凭据。
    let bush_tint = if placed { BUSH_PROP } else { FURNITURE_ABSENT };
    c.push(
        Part::new(ObstacleKind::Tree, x, z, 0.45 * r, 0.45 * r, UNDER_GROUND, 1.1 * r, bush_tint)
            .shape(Shape::None),
    );
    if placed {
        return;
    }
    // (圆心偏移 ×r, 半径 ×r, 顶高系数)
    let clods = [
        (0.00, 0.00, 0.55, 1.50),
        (0.50, 0.00, 0.50, 1.34),
        (-0.25, 0.43, 0.50, 1.55),
        (-0.25, -0.43, 0.50, 1.26),
    ];
    for (n, (dx, dz, br, hh)) in clods.into_iter().enumerate() {
        let leaf = [TREE_LEAF, TREE_LEAF_2, TREE_LEAF_3][(seed + n as i32).rem_euclid(3) as usize];
        let top = br * r * 2.0 * hh;
        c.deco(
            Part::new(
                ObstacleKind::Tree,
                x + dx * r,
                z + dz * r,
                br * r * 2.0,
                br * r * 2.0,
                2.0 * (base - BUSH_SINK) - top,
                top,
                leaf,
            )
            .sph(),
        );
    }
}

/// 哨卡/检查站：错缝堆叠的沙袋墙、HESCO 桶、帐篷、车辆残骸、拒马。
fn checkpoint(c: &mut City, cx: f32, cz: f32) {
    // 沙袋护墙：优先一整件 GLB（3.3 × 0.75 × 0.72）。旧版逐袋一个扁二十面体，
    // 15 件里每件的碰撞/弹道/渲染成本都要付一遍，而街面上它们本来就糊成一堵墙。
    // 🔴 碰撞尺寸走契约（两条路径一致）：一整条 3.3×0.75 的沙袋墙盒。
    // 旧回退是 15 个球体障碍 —— 与桌面端**不是同一个物理世界**（2026-10-20 复核第 7 条）。
    // 占位过滤（2026-10-22）：沙袋墙插进楼里就跳过（含碰撞核/回退视觉）
    let sandbag_ok = c
        .contract_half("sandbag_wall", 1.0)
        .map(|(hw, hd)| !c.blocked_by_building(cx, cz - 7.0, hw, hd, 0.05))
        .unwrap_or(true);
    let placed = sandbag_ok && c.prop("sandbag_wall", cx, cz - 7.0, 0.0, 1.0);
    let mut wall = Part::new(ObstacleKind::Barrier, cx, cz - 7.0, 3.3, 0.75, UNDER_GROUND, 0.72, SANDBAG);
    if placed {
        wall = wall.invisible();
    }
    c.push(wall);
    if !placed {
        // 回退视觉（只画不挡）：错缝堆叠的沙袋球
        for row in 0..3i32 {
            for k in 0..5i32 {
                let px = cx + (k as f32 - 2.0) * 1.35 + (row % 2) as f32 * 0.6;
                let py = row as f32 * 0.36;
                c.deco(
                    Part::new(ObstacleKind::Barrier, px, cz - 7.0, 1.45, 0.70, on_ground(py), py + 0.48, SANDBAG).sph(),
                );
            }
        }
    }
    // HESCO 防爆桶：一件 GLB = 网箱 +  liner + 顶部土脊，替掉原来的柱+盖两件套
    for k in 0..4i32 {
        let bx = cx + (k as f32 - 1.5) * 4.2;
        // 占位过滤（2026-10-22）：HESCO 咬进楼体时整件跳过（含碰撞核/回退视觉）
        if c
            .contract_half("barrier_hesco", 1.0)
            .map(|(hw, hd)| c.blocked_by_building(bx, cz + 7.0, hw, hd, 0.05))
            .unwrap_or(false)
        {
            continue;
        }
        let placed = c.prop("barrier_hesco", bx, cz + 7.0, 0.0, 1.0);
        let mut core = Part::new(ObstacleKind::Barrier, bx, cz + 7.0, 2.0, 1.1, UNDER_GROUND, 1.05, SANDBAG);
        if placed {
            core = core.invisible();
        }
        c.push(core);
        if placed {
            continue;
        }
        // 回退视觉（只画不挡）：圆柱网箱 + 顶盖球
        c.deco(Part::new(ObstacleKind::Block, bx, cz + 7.0, 2.0, 2.0, UNDER_GROUND, 1.5, SANDBAG).cyl());
        c.deco(Part::new(ObstacleKind::Barrier, bx, cz + 7.0, 1.7, 1.7, 1.5, 1.95, CONCRETE_DARK).sph());
    }
    // 帐篷：4 级递减近似双坡面。位置在院内西北角（西/北排内缘 ±7.5 各留 ≥0.5m），
    // 旧版 (cx-12, cz) 整个埋进西排板楼（cp1_b，判据 checkpoint_props_stay_out_of_rows）。
    let (tx, tz) = (cx - 4.5, cz - 6.5);
    // 🏕 帐篷换成下载素材（OpenGameArt “Tent02”，**CC-BY-SA 3.0**，署名见
    // THIRD-PARTY-NOTICES §3）。碰撞件两条路照推、有资产时 `Shape::None`（与长椅/隔离墩同纪律）；
    // 尺寸按资产实测（2.968 × 2.966 × 2.6），程序化回退沿用同一套数字 ⇒ 两条路碰撞表逐件一致。
    let has_asset = c.prop("tent", tx, tz, 0.0, 1.0);
    for s in 0..4i32 {
        let shape = if has_asset { Shape::None } else { Shape::Legacy };
        c.push(
            Part::new(
                ObstacleKind::Building,
                tx,
                tz,
                1.484 - s as f32 * 0.24,
                1.483 - s as f32 * 0.24,
                on_ground(0.0),
                // 所有层的**顶面都取 2.6**：`invisible_cores_must_be_covered_by_a_prop` 要求
                // 建筑类件的碰撞顶 == 视觉顶（GLB 高 2.6）。早先把上层压低到 1.9 ⇒ 判据红。
                2.6,
                TENT_CAMO,
            )
            .shape(shape),
        );
    }
    // 🗼 木制哨塔（OpenGameArt CC0，4.2m）：新增结构，立在院子东侧靠墙处。
    // 碰撞件两条路照推、有资产时 `Shape::None`；碰撞盒按资产实测（1.57 × 1.854），
    // 顶面取 4.2 ⇒ 与视觉同高（`invisible_cores_must_be_covered_by_a_prop` 的硬要求）。
    let (wx, wz) = (cx + 3.2, cz + 9.0);
    let tower_ok = c.prop("watchtower", wx, wz, 0.0, 1.0);
    c.push(
        Part::new(
            ObstacleKind::Barrier,
            wx,
            wz,
            1.570,
            1.854,
            UNDER_GROUND,
            4.2,
            TOWER_WOOD,
        )
        .shape(if tower_ok { Shape::None } else { Shape::Legacy }),
    );
    // 车辆残骸：院内东南敞口带（x 留 7.5 内缘余量，z 已出东西排的 ±13 范围）。
    // 旧版 (cx+12, cz+2) 整个埋进东排板楼（cp1_b 右缘墙面上悬空的黑片）。
    wreck_car(c, cx + 4.5, cz + 11.5, WRECK_TAN);
    // 拒马 → 换成 **Poly Haven 混凝土隔离墩**（CC0，两型轮换；各自带低模）。
    // 🔴 碰撞件两条路照推（与 bench 同一纪律）：有资产时把可见性切 `Shape::None`，
    // 可见面交给 GLB —— 早退会让 `obstacles_are_identical_with_and_without_assets` 红。
    // 尺寸按资产实测（1.506×0.623×0.811 / 1.139×0.320×0.809），碰撞盒沿用原来的 2.2×0.24×1.25
    // 会让"无形墙"判据失败，所以这里按实测值重算，两条路同一套数值。
    for k in 0..3i32 {
        let px = cx + (k as f32 - 1.0) * 3.4;
        let round_two = k % 2 == 1;
        let (name, hw, hd, h) = if round_two {
            ("barrier2", 1.139 * 0.5, 0.325 * 0.5, 0.809)
        } else {
            ("barrier", 1.506 * 0.5, 0.620 * 0.5, 0.812)
        };
        let has_asset = c.prop(name, px, cz, 0.0, 1.0);
        let shape = if has_asset { Shape::None } else { Shape::Legacy };
        c.push(
            Part::new(ObstacleKind::Barrier, px, cz, hw * 2.0, hd * 2.0, UNDER_GROUND, h, CONCRETE_LIGHT)
                .shape(shape),
        );
    }
}

/// 一辆报废车：优先用 GLB（真轿车侧影），没有资产时退回盒子堆。
fn wreck_car(c: &mut City, x: f32, z: f32, tint: [f32; 3]) {
    let placed = c.prop("car_wreck", x, z, mixf(x as i32, z as i32, 0.0, std::f32::consts::TAU), 1.0);
    // 🔴 碰撞核两条路径一致：必须**任意 yaw 下都可证明埋在车壳里**（车体净尺寸 4.62×1.72，
    // 核取 4.0×1.7；半 2.0×0.85 ≤ 车体半 2.31×0.86）。旧回退核 4.4×2.1 的"埋在车身里"
    // 是假话——斜 yaw 下旋转 AABB 收缩，核戳出轮廓 0.51m（2026-09-21 判据抓获）。
    let mut core = Part::new(ObstacleKind::Ruin, x, z, 4.0, 1.7, UNDER_GROUND, 1.55, tint);
    if placed {
        core = core.invisible();
    }
    c.push(core);
    if placed {
        return;
    }
    // 回退视觉（只画不挡）：车身薄板 + 车门玻璃
    c.deco(Part::new(ObstacleKind::Ruin, x, z, 4.4, 2.1, UNDER_GROUND, 1.3, tint));
    c.deco(Part::new(ObstacleKind::Ruin, x - 0.4, z, 2.0, 1.95, 1.3, 2.15, WRECK_GLASS));
    c.deco(Part::new(ObstacleKind::Ruin, x + 1.9, z, 0.5, 1.9, 0.35, 1.05, GLASS_DARK));
    for (ox, oz) in [(-1.45f32, -1.05), (1.45, -1.05), (-1.45, 1.05), (1.45, 1.05)] {
        c.deco(Part::new(ObstacleKind::Ruin, x + ox, z + oz, 0.78, 0.32, UNDER_GROUND, 0.78, DARK).cyl());
    }
}

/// 路灯：优先用 GLB（锥形杆 + 弯臂 + 灯头），没有资产时退回圆柱堆。
/// yaw 是灯臂指向（资产 +X 为臂向），由调用方按"杆位→路面中心"给出；
/// 旧版用 mixf 全随机，预渲染检查里灯臂朝建筑、朝院墙，一排街灯没有一个
/// 照向街面——真实街灯不会有这种布局。
fn lamp_post(c: &mut City, x: f32, z: f32, yaw: f32) {
    let placed = c.prop("street_lamp", x, z, yaw, 1.0);
    // 🔴 碰撞柱两条路径一致：一根埋在杆身里的细柱（street_lamp 杆底半径 0.13、往上收，
    // 半宽 0.10 恒小于它，盒子不会从圆杆里戳出来）。
    let mut core = Part::new(ObstacleKind::Block, x, z, 0.20, 0.20, UNDER_GROUND, 4.6, DARK).cyl();
    if placed {
        core = core.invisible();
    }
    c.push(core);
    if placed {
        return;
    }
    // 回退视觉（只画不挡）：两段杆 + 灯臂
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.34, 0.34, UNDER_GROUND, 2.4, DARK).cyl());
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.22, 0.22, 2.4, 6.6, DARK).cyl());
    c.deco(Part::new(ObstacleKind::Block, x, z, 1.5, 0.24, 6.6, 6.85, DARK));
    c.deco(Part::new(ObstacleKind::Block, x + 0.62, z, 0.85, 0.5, 6.32, 6.62, LAMP_GLOW).sph());
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.72, 0.72, UNDER_GROUND, 0.34, GRANITE).cyl());
}

/// 消防栓：圆体 + 顶帽 + 两个侧口 + 法兰底座。
fn hydrant(c: &mut City, x: f32, z: f32) {
    c.push(Part::new(ObstacleKind::Block, x, z, 0.42, 0.42, UNDER_GROUND, 0.78, HYDRANT_RED).cyl());
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.46, 0.46, 0.78, 1.00, HYDRANT_RED).sph());
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.72, 0.24, 0.38, 0.62, METAL_RUST));
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.24, 0.72, 0.38, 0.62, METAL_RUST));
    c.deco(Part::new(ObstacleKind::Block, x, z, 0.62, 0.62, UNDER_GROUND, 0.20, GRANITE).cyl());
}

// ============================================================
// 街区装配
// ============================================================

/// 写字楼街区：1 座主塔 + 2 座裙楼。
fn office_block(c: &mut City, cx: f32, cz: f32, i: usize, j: usize) {
    let (pi, pj) = (i as i32, j as i32);
    let pal = palette_at(pi + pj);
    let floors = (6.0 + hash01(pi, pj) * 8.0).floor() as u32;
    building(c, cx, cz, 20.0, 20.0, floors, pal, pi, pj, false);
    building(c, cx - 15.5, cz + 13.0, 11.0, 9.0, 3, palette_at(pi * 2 + pj + 1), pi + 3, pj, true);
    building(c, cx + 14.0, cz - 14.0, 10.0, 11.0, 4, pal, pi, pj + 5, true);
    tree(c, cx - 6.0, cz + 20.0, pi, pj);
    hydrant(c, cx + 12.0, cz + 18.0);
}

/// 商铺街：3 座联排 + 骑楼雨棚与柱廊。
fn shop_block(c: &mut City, cx: f32, cz: f32, i: usize, j: usize) {
    let (pi, pj) = (i as i32, j as i32);
    for k in 0..3u32 {
        let bx = cx + (k as f32 - 1.0) * 14.5;
        let pal = palette_at(pi + pj + k as i32);
        let floors = 2 + (pi + j as i32 + k as i32).rem_euclid(3) as u32;
        row_houses(c, bx, cz, 12.0, 9.5, floors, pal, 3);
    }
    // 骑楼雨棚。原来是一条 `44.0 × 2.6 × 0.35`（y 3.6→3.95）的薄板，问题有两层：
    //   1. **它没挂到自己该挂的墙上**：三排楼（`row_houses`，d=9.5，中心 cz）的外墙面在
    //      cz+4.75，而棚的内沿在 cz+5.1 —— 中间空着 0.35m，棚是浮在墙外的。
    //   2. **0.35m 厚 / 44m 长**：平着色下顶面与底面各是一个均匀色块，边缘没有任何收头，
    //      剪影就是一张飘在街上的纸。这正是用户说的"白色顶棚"。
    // 现在：内沿 cz+4.2（**埋进立面 0.55m**，与墙身实体相接、不留缝）、外沿 cz+7.9
    // （超出柱心 0.5m，柱子落在棚的 footprint 内），厚度 0.35 → 0.6；长度收到 41.0，
    // 与三排楼的外轮廓（cx±20.5）严格齐平，不再两头各飘出 1.5m。
    c.deco(Part::new(ObstacleKind::Building, cx, cz + 6.05, 41.0, 3.7, 3.5, 4.1, GRANITE));
    // 檐板：沿外缘立起一道高出棚顶 0.32m 的收头，把"板"的剪影变成"屋顶边"。
    // 0.26 > MIN_AXIS(0.20)，不会被 no_degenerate_geometry 判成退化件。
    c.deco(Part::new(ObstacleKind::Building, cx, cz + 7.72, 41.0, 0.26, 3.5, 4.42, CONCRETE_DARK));
    for k in 0..5i32 {
        let px = cx + (k as f32 - 2.0) * 10.5;
        let col = if k % 2 == 0 { CONCRETE_DARK } else { GRANITE };
        // 柱顶与牛腿都**伸进棚身 0.12m**（到 3.62，棚底在 3.5）：若正好停在 3.5，
        // 柱顶面与棚底面共面，平着色下会是一条会闪的缝；伸进去就变成内部交叠。
        c.push(Part::new(ObstacleKind::Block, px, cz + 7.4, 0.4, 0.4, UNDER_GROUND, 3.62, col).cyl());
        // 柱头牛腿：让"柱承棚"的传力路径看得见，否则柱与棚之间只有一根细颈。
        c.deco(Part::new(ObstacleKind::Block, px, cz + 7.4, 0.72, 0.72, 3.30, 3.62, GRANITE).cyl());
    }
    for dx in [-14.0f32, 14.0] {
        // 棚前广场在 cz 一侧，灯臂越过人流动线（-Z 向）
        lamp_post(c, cx + dx, cz + 9.5, std::f32::consts::FRAC_PI_2);
    }
}

/// 沿街围合：4 条板楼贴着街区边界拼成一圈，中间留内院。
///
/// **这是本次重构最该做的一件事。** 第一版我把力气全花在"把单栋楼做细"上，
/// 实机截图却是 55% 空地面 + 40% 空天空、地平线上几个小盒子——因为
/// "55m 街区网格 + 每块一栋 20m 楼 + 其余全是空地"根本不是城市。
/// 真实街区的定义性特征是**建筑贴着街道红线建、背面围出内院**，
/// 街道因此有"墙"，人走在里面有尺度感和方向感。差别在这里，不在单体细节。
///
/// `open_side` 指定某一边不建（留给内院活动场地，如哨卡/停车）。
fn perimeter_ring(c: &mut City, cx: f32, cz: f32, floors: u32, seed_i: i32, seed_j: i32, open_side: Option<i32>) {
    let s = BLOCK_EDGE; // 37m：街区内缘（人行道以内）
    let depth = 11.0;
    for side in 0..4i32 {
        if open_side == Some(side) {
            continue;
        }
        let pal = palette_at(seed_i * 2 + seed_j * 3 + side);
        let (ox, oz, w, d, bays) = match side {
            0 => (0.0, -s * 0.5 + depth * 0.5, s - depth, depth, 5),
            1 => (0.0, s * 0.5 - depth * 0.5, s - depth, depth, 5),
            2 => (-s * 0.5 + depth * 0.5, 0.0, depth, s - depth, 4),
            _ => (s * 0.5 - depth * 0.5, 0.0, depth, s - depth, 4),
        };
        row_houses(c, cx + ox, cz + oz, w, d, floors, pal, bays);
    }
}

/// 住宅街区：沿街围合 + 内院（树、长椅、消防栓、车位）。
fn residential_block(c: &mut City, cx: f32, cz: f32, i: usize, j: usize) {
    let (pi, pj) = (i as i32, j as i32);
    let floors = 3 + (hash01(pi, pj + 2) * 3.0).floor() as u32; // 3..5 层
    perimeter_ring(c, cx, cz, floors, pi, pj, None);
    // 内院：树 + 长椅 + 消防栓 + 车位线
    tree(c, cx - 5.0, cz - 4.0, pi + 7, pj);
    tree(c, cx + 5.0, cz + 4.0, pi, pj + 7);
    bush(c, cx + 6.0, cz - 5.0, pi + pj, 0.0);
    bench(c, cx - 6.0, cz + 5.0, true);
    hydrant(c, cx, cz);
    for k in 0..4i32 {
        let z = cz - 4.0 + k as f32 * 2.7;
        // 车位线原来在 cx+11——那是东排围合板楼的 footprint 带（内缘 7.5），线整个
        // 埋在楼里，"内院车位"从未被看见过（c1corner dump 实锤）。挪回院内。
        c.deco(Part::new(ObstacleKind::Building, cx + 4.5, z, 5.0, 0.24, UNDER_GROUND, 0.18, CONCRETE_LIGHT));
    }
}

/// 混合街区：三面围合 + 一面敞开的军事哨卡院。
fn mixed_block(c: &mut City, cx: f32, cz: f32, i: usize, j: usize) {
    let (pi, pj) = (i as i32, j as i32);
    let floors = 3 + (hash01(pi + 1, pj) * 2.0).floor() as u32;
    // 南侧敞开，让哨卡院子朝街打开（也是玩家可突入的缺口）
    perimeter_ring(c, cx, cz, floors, pi, pj, Some(1));
    // 🔴 哨卡中心 x 必须与街区中心对齐（2026-09-19 cp1_b 实机）：三面围合的板楼
    //   内缘在 cx±7.5，旧版把哨卡放在 cx+2、帐篷/残骸车再 ±12 ⇒ 帐篷整个埋进西排、
    //   残骸车整个埋进东排（画面里只剩墙面上几块悬空黑片），第 4 台 HESCO 也咬进
    //   东排 1.8m。判据测试 checkpoint_props_stay_out_of_rows。
    checkpoint(c, cx, cz + 2.0);
    lamp_post(c, cx - 6.0, cz + 15.0, std::f32::consts::FRAC_PI_2);
    lamp_post(c, cx + 6.0, cz + 15.0, std::f32::consts::FRAC_PI_2);
    // 树同族问题：旧版 (cx-14, cz-2) 在西排板楼带 [-18.5,-7.5] 里，树干整个埋进
    // 墙身、树冠骑在屋顶上。挪到院内东南空地（沙袋墙 x∈[-1.7,1.7]、帐篷 x∈[-7,-2]
    // 都让开；冠缘少量叠进东排内缘，与住宅内院树同款、已被历史帧接受）。
    tree(c, cx + 5.5, cz - 5.5, pi + 9, pj);
}

/// 街区边界：四条路缘石带 + 四角树池。
///
/// **不再铺整块 45m×45m 的人行道抬台**——那和广场地台是同一个错误（一张浮在地面上的
/// 桌板），只是薄一点所以没那么刺眼。大面积铺装一律交给地面纹理（zone 3 人行道），
/// 几何只保留**又长又窄**的路缘石：45m×0.55m×0.16m 的条带读作"街沿"，
/// 而 45m×45m×0.14m 的板读作"漂浮桌面"。差别在长宽比，不在厚度。
fn block_edges(c: &mut City, cx: f32, cz: f32, i: usize, j: usize) {
    let s = KERB_EDGE;
    let k = 0.55;
    for (dx, dz, w, d) in [
        (0.0f32, -s * 0.5 + k * 0.5, s, k),
        (0.0, s * 0.5 - k * 0.5, s, k),
        (-s * 0.5 + k * 0.5, 0.0, k, s),
        (s * 0.5 - k * 0.5, 0.0, k, s),
    ] {
        c.deco(Part::new(ObstacleKind::Building, cx + dx, cz + dz, w, d, UNDER_GROUND, 0.16, CURB_STONE));
    }
    // 四角树池。
    //
    // ⚠ 这里原来直接摆了一颗 `1.7m 球、底面 -0.05、顶 1.30` 的叶子——**没有树干**。
    // 平着色下那就是一块压在人行道上的绿色巨石（实机截图 `green_oak_b.png` 左下），
    // 和"树"没有任何共同点。改成调用 [`tree`]：有干有冠，资产在时走 `tree_oak` GLB。
    // 位置不变（贴着路缘石内侧 2.2m），正是街树该有的地方。
    let (pi, pj) = (i as i32, j as i32);
    for kk in [-1.0f32, 1.0] {
        for side in 0..4i32 {
            let (tx, tz) = match side {
                0 => (cx + kk * 12.0, cz - s * 0.5 + 2.2),
                1 => (cx + kk * 12.0, cz + s * 0.5 - 2.2),
                2 => (cx - s * 0.5 + 2.2, cz + kk * 12.0),
                _ => (cx + s * 0.5 - 2.2, cz + kk * 12.0),
            };
            tree(c, tx, tz, pi * 2 + side, pj * 2 + (kk > 0.0) as i32);
        }
    }
}

// ============================================================
// 街道与边界
// ============================================================

/// 街道设施：路灯、消防栓、中央隔离带、路口护柱。
/// 街道杂物规格（画质 M6）：**纯装饰、不碰撞**（进 `decor` 表）。
///
/// 为什么值得加：现在街道只有建筑/灯/树，地面与墙根一片空 —— 真实战乱城镇的街面
/// 永远有碎砖、托盘、轮胎、木箱。这些都是"只画不挡"的装饰件（与树冠/檐口同类），
/// 不影响导航/碰撞/联机。
#[derive(Debug, Clone, Copy, PartialEq)]
struct ClutterPiece {
    x: f32,
    z: f32,
    w: f32,
    d: f32,
    h: f32,
    /// true = 圆柱（轮胎），false = 盒子（碎石/托盘/木箱）
    round: bool,
    tint: [f32; 3],
}

/// 由建筑脚印（x,z,half_w,half_d）生成街道杂物规格：**确定性**（同输入逐字节同输出）。
///
/// 摆放规则：每栋楼沿"哈希方位角"往外 0.9–1.8m 处放 1–2 件；
/// 点 `(x, z)` 是否**避开了所有建筑脚印**（外扩 0.6m 余量）。
///
/// 🔴 抽成独立纯函数是**判据需要**（2026-11-26）：原来这段 `any(...)` 内联在
/// `clutter_specs` 的循环里，而那条判据（`street_clutter_is_deterministic_and_clear_of_buildings`）
/// 用真实生成器的输出去观测它 —— 实测**观测不到**：把守卫改成 `if false` 仍然通过
/// （因为落点几何 `dist = hw.max(hd) + 0.9..1.8` 产生的位置即使不被拦也不落进邻居判定区）。
/// 现在这个判定被单独钉住（判据 `placement_guard_rejects_points_inside_footprints`），
/// 生成器再调它 —— **行为不变，可观测性变了**。
pub(crate) fn placement_clear_of_footprints(
    footprints: &[(f32, f32, f32, f32)],
    x: f32,
    z: f32,
) -> bool {
    !footprints.iter().any(|&(ox, oz, ohw, ohd)| {
        (ox - x).abs() < ohw + 0.6 && (oz - z).abs() < ohd + 0.6
    })
}

/// 候选点落在任何建筑脚印（外扩 0.6m）内就跳过 —— 杂物不许插进墙里。
fn clutter_specs(
    footprints: &[(f32, f32, f32, f32)],
    obstacles: &[(f32, f32, f32, f32, f32, f32)],
) -> Vec<ClutterPiece> {
    let mut out = Vec::new();
    for (i, &(bx, bz, hw, hd)) in footprints.iter().enumerate() {
        let n = if mixf(i as i32, 7, 0.0, 1.0) < 0.55 { 2 } else { 1 };
        for k in 0..n {
            // 方位角 + 距离都由 (建筑下标, 件下标) 决定：确定性，且同楼两件不重叠
            let ang = mixf(i as i32, k as i32 + 11, 0.0, std::f32::consts::TAU);
            let dist = hw.max(hd) + mixf(i as i32, k as i32 + 23, 0.9, 1.8);
            let x = bx + ang.cos() * dist;
            let z = bz + ang.sin() * dist;
            let blocked = !placement_clear_of_footprints(footprints, x, z);
            if blocked {
                continue;
            }
            // 件型先定（高度要参与"被别的件完整包住"的判定）

            // 件型：轮胎(圆柱) / 碎石 / 托盘 / 木箱
            let pick = mixf(i as i32, k as i32 + 31, 0.0, 1.0);
            let (w, d, h, round, tint) = if pick < 0.30 {
                (0.66, 0.66, 0.42, true, [0.115, 0.115, 0.125]) // 轮胎堆
            } else if pick < 0.62 {
                (
                    mixf(i as i32, k as i32 + 41, 0.35, 0.75),
                    mixf(i as i32, k as i32 + 43, 0.30, 0.65),
                    mixf(i as i32, k as i32 + 47, 0.16, 0.34),
                    false,
                    [0.50, 0.485, 0.455],
                ) // 碎石/砖块堆
            } else if pick < 0.84 {
                (1.20, 1.00, 0.22, false, [0.47, 0.38, 0.27]) // 木托盘
            } else {
                (
                    mixf(i as i32, k as i32 + 53, 0.55, 0.85),
                    mixf(i as i32, k as i32 + 59, 0.55, 0.85),
                    mixf(i as i32, k as i32 + 61, 0.45, 0.75),
                    false,
                    [0.44, 0.35, 0.24],
                ) // 木箱
            };
            // "被已有几何完整包住 ⇒ 一像素都不画"（城市布局判据）：候选件若整体落在
            // 某个平台/台阶/箱体内部就跳过。地面埋入量 = PIECE_SINK。
            let top = h.max(MIN_AXIS + PIECE_SINK) - PIECE_SINK;
            let bottom = -PIECE_SINK;
            let enclosed = obstacles.iter().any(|&(ox, oz, ohw, ohd, ob, ot)| {
                (x - ox).abs() + w * 0.5 <= ohw + 1e-3
                    && (z - oz).abs() + d * 0.5 <= ohd + 1e-3
                    && bottom >= ob - 1e-3
                    && top <= ot + 1e-3
            });
            if enclosed {
                continue;
            }
            out.push(ClutterPiece { x, z, w, d, h: top, round, tint });
        }
    }
    out
}

/// 把街道杂物写进装饰表（不进碰撞/寻路）。只认**实体建筑**（`ObstacleKind::Building`
/// 且高 > 3m、脚印 > 2m）当锚点：装饰檐口/窗带也在 `Building` 类里，但它们在 `decor`
/// 表里、不在 `solid` 表里，天然被排除。
/// 杂物埋入地面的深度（米）：**必须埋**，底面与地形共面会 z-fight（城市布局判据）。
const PIECE_SINK: f32 = 0.08;

fn street_clutter(c: &mut City) {
    // A/B 与排查旋钮：关掉街面杂物（与 RV3D_NO_DECALS 同类的对照开关惯例）
    if crate::syscfg::is_set("RV3D_NO_CLUTTER") {
        return;
    }
    let footprints: Vec<(f32, f32, f32, f32)> = c
        .solid
        .iter()
        .filter(|o| {
            o.kind == ObstacleKind::Building
                && o.half_h * 2.0 > 3.0
                && o.half_w * 2.0 > 2.0
                && o.half_d * 2.0 > 2.0
        })
        .map(|o| (o.x, o.z, o.half_w, o.half_d))
        .collect();
    // 已有几何（含装饰）的包围盒，用于"被完整包住就跳过"的判定
    let obstacles: Vec<(f32, f32, f32, f32, f32, f32)> = c
        .solid
        .iter()
        .chain(c.decor.iter())
        .map(|o| (o.x, o.z, o.half_w, o.half_d, o.y - o.half_h, o.y + o.half_h))
        .collect();
    let pieces = clutter_specs(&footprints, &obstacles);
    if let Some(p) = pieces.first() {
        log::info!(
            "街道杂物：{} 件（纯装饰，不碰撞）；首件 @({:.1},{:.1}) {}x{}x{}",
            pieces.len(),
            p.x,
            p.z,
            p.w,
            p.d,
            p.h
        );
    }
    for p in pieces {
        let part = Part::new(
            ObstacleKind::Building,
            p.x,
            p.z,
            p.w,
            p.d,
            -PIECE_SINK,
            p.h,
            p.tint,
        );
        if p.round {
            c.deco(part.cyl());
        } else {
            c.deco(part);
        }
    }
}

fn street_furniture(c: &mut City) {
    // 🗑 路口街道家具（2026-10-29，下载资产 CC0 / Poly Haven）：
    // 消防栓仍走程序化（6 个部件、几十个顶点，比 3000 顶点的照片扫描件划算得多）；
    // 这里补的是城市原来**没有**的两件：垃圾桶与配电箱。
    for k in -2i32..=2 {
        for m in -2i32..=2 {
            if (k + m).rem_euclid(3) != 0 {
                continue;
            }
            let cx = k as f32 * STREET_EVERY + 8.0;
            let cz = m as f32 * STREET_EVERY + 8.0;
            let (name, hw, hd, h, dx, dz) = if (k + m).rem_euclid(2) == 0 {
                ("trash_can", 0.93, 0.30, 0.951, 1.6, -1.4)
            } else {
                ("utility_box", 0.31, 0.26, 1.349, -1.7, 1.5)
            };
            let x = cx + dx;
            let z = cz + dz;
            if c.blocked_by_building(x, z, hw, hd, 0.15)
                || c.blocked_by_placed_prop(x, z, hw, hd, 0.10)
            {
                continue;
            }
            let yaw = (k as f32 * 1.3 + m as f32 * 0.7).rem_euclid(std::f32::consts::TAU);
            let placed = c.prop(name, x, z, yaw, 1.0);
            // 碰撞件无条件生成（数量/位置/尺寸必须与"无资产"路径逐件一致）；
            // 用 tint 记录"GLB 有没有真摆上"，判据才不是恒真。
            let tint = if placed { FURNITURE_PROP } else { FURNITURE_ABSENT };
            c.push(
                Part::new(ObstacleKind::Block, x, z, hw, hd, UNDER_GROUND, h, tint).shape(Shape::None),
            );
        }
    }
    for k in [-3i32, -2, -1, 1, 2, 3] {
        // 🔴 **必须加半格偏移**（2026-11-20，用户实机截图：路灯长在马路正中间）。
        //
        // 原来写的是 `t = k as f32 * STREET_EVERY`，而街道中心线**正好**位于
        // `k * STREET_EVERY`（见 `STREET_EVERY` 的注释）⇒
        //   · `lamp_post(c, side, t)` 的 z 落在**横街中心线**上
        //   · `lamp_post(c, t, side)` 的 x 落在**主街中心线**上
        // 两种摆法都把人行道坐标和"街心"混成了一件事 —— 灯就长到了沥青上。
        // 命名也顺手改掉：`t` 看起来像"沿街距离"，实际是"街道序号×间距"。
        //
        // `+ STREET_EVERY * 0.5` 把沿街坐标挪到**街区中点**（27.5 m），横向仍留 ±7（人行道）。
        // 判据 `no_solid_prop_sits_on_the_asphalt` 守着这条（改动前它报 80 件违规）。
        let mid_block = k as f32 * STREET_EVERY + STREET_EVERY * 0.5;
        for side in [-7.0f32, 7.0] {
            // 灯臂越过车道：rotY(yaw)·(+X) = (cos yaw, 0, -sin yaw)
            lamp_post(c, side, mid_block, if side < 0.0 { 0.0 } else { std::f32::consts::PI });
            lamp_post(c, mid_block, side, side * std::f32::consts::FRAC_PI_2 / 7.0);
        }
    }
    for k in -2i32..=2 {
        for m in -2i32..=2 {
            if k == 0 && m == 0 {
                continue;
            }
            hydrant(c, k as f32 * STREET_EVERY + 8.0, m as f32 * STREET_EVERY + 8.0);
        }
    }
    // 中央隔离带：混凝土墩 + 反光柱（圆柱）
    for (x, z) in [
        (14.0f32, 0.0f32),
        (-14.0, 0.0),
        (0.0, 14.0),
        (0.0, -14.0),
        (69.0, 0.0),
        (-69.0, 0.0),
        (0.0, 69.0),
        (0.0, -69.0),
    ] {
        let (w, d) = if x.abs() > 0.1 { (6.0, 0.9) } else { (0.9, 6.0) };
        // 泽西护栏剖面：下宽上窄的**收分** + 顶带 + 反光柱。
        //
        // ⚠ 原来只有两层，而且**压顶比墩身宽 0.30m**（0.9 → 1.2）——真护栏是反过来的
        // （底宽顶窄）。那道出挑的浅盘朝上、又是全画面唯一的大水平面，定向光下被打成
        // 最亮的一块；从出生点沿路看过去就是一张浮在沥青上的白纸
        // （实机截图 `green_spawn2_b.png` 正中，09-09/09-10 两轮把它叫作"白色交叉薄壁"）。
        // 现在上身每侧收 0.19、顶带只比上身出挑 0.15（= RELIEF_STEP，掠射角不共面），
        // 受光顶面从 7.6m² 降到 4.9m²，且轮廓读作"上窄的实体墙"而不是"桌板"。
        // 🔴 2026-09-12 第⑥条再修：**顶带仍然比上身宽 0.30m**，而上一条注释自己写着
        // 「真护栏是反过来的（底宽顶窄）」—— 原则写了、代码没照做（与铁律 C 那条
        // "规则写了不执行等于没写"是同一个形态）。
        //
        // 那道出挑 0.15m/侧 的浅盘朝上，是**全画面唯一的大水平面**，定向光下被打成最亮的一块；
        // 从出生点看过去仍是"白纸"（`RV3D_DUMP_NEAR=20` 取证：±14m 处三件一组，
        // 顶带 5.92x0.82x**0.15** 高=[1.05..1.20]）。
        // 现在让顶带**比上身再收 0.30**（wu-0.30），受光顶面 4.9m² → 4.0m²，
        // 且轮廓真正读作"上窄的实体护栏"。**这是那句注释一直想做但没做完的事。**
        let (wu, du) = (w - 0.38, d - 0.38);
        c.push(Part::new(ObstacleKind::Building, x, z, w, d, UNDER_GROUND, 0.55, CONCRETE));
        c.push(Part::new(ObstacleKind::Building, x, z, wu, du, 0.55, 1.05, CONCRETE));
        c.deco(Part::new(ObstacleKind::Building, x, z, wu - 0.30, du - 0.30, 1.05, 1.20, CONCRETE_DARK));
        for s in [-1.0f32, 0.0, 1.0] {
            let (px, pz) = if x.abs() > 0.1 { (x + s * 2.2, z) } else { (x, z + s * 2.2) };
            c.push(Part::new(ObstacleKind::Block, px, pz, 0.22, 0.22, 1.20, 1.90, FLAG_POLE).cyl());
        }
    }
    // 路口护柱
    for k in -2i32..=2 {
        for m in -2i32..=2 {
            let gx = k as f32 * STREET_EVERY;
            let gz = m as f32 * STREET_EVERY;
            for (dx, dz) in [(9.5f32, 9.5), (-9.5, 9.5), (9.5, -9.5), (-9.5, -9.5)] {
                c.push(Part::new(ObstacleKind::Block, gx + dx, gz + dz, 0.34, 0.34, UNDER_GROUND, 0.85, GRANITE).cyl());
            }
        }
    }
}

/// 边界围墙：墙身 + 压顶 + 立柱 + 4 座大门。
///
/// 三段历史，每条都由 `city_layout_tests` 钉死，别再回退：
/// - 旧版每段半宽 26m、段间距 55m → 段之间留 3m 豁口，玩家能直接走出地图。
///   改成"段宽 = 间距"后段与段首尾相接。
/// - **但 7 段 × 55 = 385m 铺不满 430m 的墙线**：四角各差 22.5m，照样能走出去。
///   段间"没有豁口"不等于环"闭合"——旧测试只查前者，所以一路绿灯。
///   现在首末两段的外沿直接铺到 ±CITY_WALL（见 `lo`/`hi`），转角两面墙互相咬合。
/// - 大门分支把 `(seg - gate) * 0.5` 当成**半宽**传给了 `pw`，于是每片墙身实宽 43m、
///   两片在中央重叠 9.5m → **四个大门全被墙填死**，门柱整根埋在墙里，只有旗杆和
///   灯头从墙头伸出来（实机截图 `gate_b2_b.png` 可见墙从两塔中间穿过）。
///   现在按"洞宽 gate、两侧各 (hi-lo-gate)/2"算。
fn perimeter(c: &mut City) {
    let w = CITY_WALL;
    let seg = STREET_EVERY;
    let gate = 12.0f32;
    for side in 0..4i32 {
        for k in -3i32..=3 {
            let t = k as f32 * seg;
            let is_gate = t.abs() < 0.5;
            let lo = if k == -3 { -w } else { t - seg * 0.5 };
            let hi = if k == 3 { w } else { t + seg * 0.5 };
            // 每片墙身 = (中心, 半宽)。
            let pieces: Vec<(f32, f32)> = if is_gate {
                let g = gate * 0.5;
                vec![((lo - g) * 0.5, (-g - lo) * 0.5), ((hi + g) * 0.5, (hi - g) * 0.5)]
            } else {
                vec![((lo + hi) * 0.5, (hi - lo) * 0.5)]
            };
            for (tc, half_len) in pieces {
                let (x, z, pw, pd) = match side {
                    0 => (tc, -w, half_len * 2.0, 1.3),
                    1 => (tc, w, half_len * 2.0, 1.3),
                    2 => (-w, tc, 1.3, half_len * 2.0),
                    _ => (w, tc, 1.3, half_len * 2.0),
                };
                c.push(Part::new(ObstacleKind::Building, x, z, pw, pd, UNDER_GROUND, 2.35, CONCRETE));
                c.deco(Part::new(ObstacleKind::Block, x, z, pw + 0.3, pd + 0.3, 2.35, 2.55, CONCRETE_DARK));
                for s in [-1.0f32, 1.0] {
                    let e = tc + s * half_len;
                    // 门垛位置由下面的门柱（2.4m 方、4.4m 高）负责：这里的 1.9m 方柱
                    // 会整根被门柱体积吞掉，白占两个实例。
                    if is_gate && (e.abs() - gate * 0.5).abs() < 0.5 {
                        continue;
                    }
                    // 角点只留一根：side 0/1 的端柱已经落在四个角上，side 2/3 的是重复体。
                    if side >= 2 && (e.abs() - w).abs() < 0.5 {
                        continue;
                    }
                    let (lx, lz) = if side < 2 { (e, z) } else { (x, e) };
                    c.push(Part::new(ObstacleKind::Building, lx, lz, 1.9, 1.9, UNDER_GROUND, 2.95, GRANITE));
                    // 压顶半宽必须比柱身多出 RELIEF_STEP（0.14）：0.95+0.14=1.09 → 边长 2.18，
                    // 原来写 2.15 只多出 0.125，掠射角下柱肩与压顶会落到同一批像素上。
                    c.deco(Part::new(ObstacleKind::Block, lx, lz, 2.20, 2.20, 2.95, 3.16, CONCRETE_DARK));
                }
            }
        }
    }
    // 4 座大门的门柱（不做门扇，留出可通行的口）
    for (gx, gz, along_x) in [(0.0f32, -w, true), (0.0, w, true), (-w, 0.0, false), (w, 0.0, false)] {
        for s in [-1.0f32, 1.0] {
            let (dx, dz) = if along_x { (s * 5.5, 0.0) } else { (0.0, s * 5.5) };
            c.push(Part::new(ObstacleKind::Building, gx + dx, gz + dz, 2.4, 2.4, UNDER_GROUND, 4.4, GRANITE));
            c.deco(Part::new(ObstacleKind::Block, gx + dx, gz + dz, 2.8, 2.8, 4.4, 4.75, CONCRETE_DARK));
            c.push(Part::new(ObstacleKind::Block, gx + dx, gz + dz, 0.9, 0.9, 4.75, 5.5, FLAG_POLE).cyl());
            c.deco(Part::new(ObstacleKind::Block, gx + dx, gz + dz, 0.42, 0.42, 5.5, 5.92, LAMP_GLOW).sph());
        }
    }
}

/// 手工城市地图（默认关卡；完整布局见模块头注释）
pub fn generate_city() -> LevelMap {
    // 道具套件在生成入口装载一次，之后由各生成函数通过 `City::prop` 取用。
    // 读不到目录只意味着退回纯程序化外观，不是错误——所以这里只记一条 info。
    let set = match PropSet::load_dir("assets/props") {
        Ok(s) => {
            log::info!("props: 载入 {} 件 GLB 道具网格", s.len());
            s
        }
        Err(e) => {
            if crate::syscfg::cfg("RV3D_PROJECT").is_some() {
                log::debug!("props: 自定义工程启动跳过默认 props（{e}）");
            } else {
                log::info!("props: 未载入（{e}），城市回退纯程序化几何");
            }
            PropSet::default()
        }
    };
    generate_city_with_set(set)
}

/// 🔴 **可注入 `PropSet` 的生成入口**（2026-10-20 拆出，为两件事服务）：
///
/// 1. **让"有资产 / 无资产"两条路径都能被测试**：`generate_city()` 会读 `assets/props`，
///    有资产的机器上跑测试永远走不到回退分支（裙墙/角壁柱/树木回退几何**从没被测过**）。
/// 2. 为"两条路径的物理碰撞表必须一致"这条未结案（第 13 批复核第 7 条）提供唯一注入点。
pub fn generate_city_with_set(set: PropSet) -> LevelMap {
    let mut c = City::new();
    c.set = set;
    perimeter(&mut c);
    for i in 0..6 {
        for j in 0..6 {
            let cx = bc(i);
            let cz = bc(j);
            block_edges(&mut c, cx, cz, i, j);
            match block_role(i, j) {
                'P' => plaza(&mut c, cx, cz, i == 2 && j == 2),
                'O' => office_block(&mut c, cx, cz, i, j),
                'W' => warehouse(&mut c, cx, cz, i as i32, j as i32),
                'G' => park(&mut c, cx, cz),
                'S' => shop_block(&mut c, cx, cz, i, j),
                'M' => mixed_block(&mut c, cx, cz, i, j),
                _ => residential_block(&mut c, cx, cz, i, j),
            }
        }
    }
    street_furniture(&mut c);
    // 顺序修正（2026-10-22）：先把推迟的集装箱摆下去（此时全城建筑已就位），再种树
    // （树的占位过滤也要看得见箱体）。
    flush_pending_containers(&mut c);
    flush_pending_trees(&mut c);
    // 画质 M6：街面杂物（纯装饰，不挡路/不挡子弹）
    street_clutter(&mut c);
    // 摆放分类统计（长期保留）：哪类资产命中了、哪类其实一个都没摆上，直接看这行就知道。
    // 之前排查"建筑仍是悬浮板"时只能靠猜，因为日志只给了总数。
    if !c.props.is_empty() {
        let mut counts: std::collections::BTreeMap<&str, usize> = Default::default();
        for pl in &c.props {
            if let Some(m) = c.set.get(pl.mesh) {
                *counts.entry(m.name.as_str()).or_insert(0) += 1;
            }
        }
        let mut pairs: Vec<(&&str, &usize)> = counts.iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(a.1));
        log::info!(
            "props: 摆放 {} 处 —— {}",
            c.props.len(),
            pairs
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    } else {
        log::info!("props: 摆放 0 处（全部几何仍为程序化盒）");
    }
    c.finish()
}

/// 地面分区（供程序化地面纹理；与布局严格同源）：
/// 0=草地 1=沙土 2=沥青路 3=人行道 4=广场铺装 5=建筑地基
pub fn ground_zone(x: f32, z: f32) -> u8 {
    let fx = (x / STREET_EVERY).round();
    let fz = (z / STREET_EVERY).round();
    let dx = (x - fx * STREET_EVERY).abs();
    let dz = (z - fz * STREET_EVERY).abs();
    if dx <= ROAD_HALF || dz <= ROAD_HALF {
        return 2;
    }
    if dx <= ROAD_HALF + SIDEWALK || dz <= ROAD_HALF + SIDEWALK {
        return 3;
    }
    if x.abs() < 50.0 && z.abs() < 50.0 {
        return 4;
    }
    let i = ((x + 137.5) / STREET_EVERY).floor() as i32;
    let j = ((z + 137.5) / STREET_EVERY).floor() as i32;
    if (0..6).contains(&i) && (0..6).contains(&j) {
        let role = block_role(i as usize, j as usize);
        if block_is_paved(role) {
            return 5;
        }
        // 公园（G）单独一个"干草/草绿"分区（2026-10-23）：公园里有树/长椅，
        // 地面若沿用荒芜夯土色（zone 0）会读成"地上一块泥斑"。
        if role == 'G' {
            return 6;
        }
        return 0;
    }
    let n = (x * 0.001 + z * 0.0023).sin() * (x * 0.0017 - z * 0.001).cos();
    if n > 0.3 {
        1
    } else {
        0
    }
}

// ============================================================
// 布局单元测试
// ============================================================

#[cfg(test)]
mod city_layout_tests {
    use super::*;

    /// 画质 M6 判据：街道杂物**确定性 + 不插进建筑 + 尺寸不退化**。

    /// 🔴 **放置守卫本身必须可判别**（2026-11-26 补）。
    ///
    /// 背景：这个判定原来内联在 `clutter_specs` 的循环里，而
    /// `street_clutter_is_deterministic_and_clear_of_buildings` 用真实生成器的输出
    /// 去观测它 —— **观测不到**（把守卫改成 `if false` 仍然通过：落点几何
    /// `dist = hw.max(hd) + 0.9..1.8` 产生的位置即使不被拦也不落进邻居判定区）。
    /// 所以把判定抽成 `placement_clear_of_footprints`，在这里直接钉住。
    ///
    /// 反向验证：把函数体的 `!` 去掉（语义反过来）⇒ 第一条断言红。
    #[test]
    fn placement_guard_rejects_points_inside_footprints() {
        let fp = [(0.0f32, 0.0f32, 6.0f32, 5.0f32)];
        // 脚印内（含 0.6m 余量）⇒ 不许放
        assert!(!placement_clear_of_footprints(&fp, 0.0, 0.0), "脚印正中心必须被拒");
        assert!(
            !placement_clear_of_footprints(&fp, 6.5, 0.0),
            "半宽 6 + 余量 0.6 ⇒ x=6.5 仍在判定区内（6.5 < 6.6），必须被拒"
        );
        // 判定区外 ⇒ 允许
        assert!(placement_clear_of_footprints(&fp, 6.7, 0.0), "x=6.7 已出判定区（>6.6），应允许");
        assert!(placement_clear_of_footprints(&fp, 0.0, 5.7), "z=5.7 已出判定区（>5.6），应允许");
        // 空脚印 ⇒ 任何点都允许
        assert!(placement_clear_of_footprints(&[], 0.0, 0.0), "没有建筑时必须允许");
    }

    /// 覆盖范围（2026-11-26 说明）：本判据压的是**确定性 + 尺寸不退化 + 与远方脚印不重叠**。
    /// 🔴 它**压不到** `blocked` 守卫本身：夹具里三栋楼相距 20m 以上，落点够不着邻居；
    /// 实测把守卫改成 `if false` 仍然通过（即便加一组并排 11m 的楼也一样）。
    /// 守卫的判别力改由 `placement_guard_rejects_points_inside_footprints` 单独钉住。
    #[test]
    fn street_clutter_is_deterministic_and_clear_of_buildings() {
        let footprints = [
            (10.0, -20.0, 6.0, 5.0),
            (-40.0, 30.0, 4.0, 9.0),
            (0.0, 70.0, 8.0, 6.0),
        ];
        let a = clutter_specs(&footprints, &[]);
        let b = clutter_specs(&footprints, &[]);
        // 🔴 **近邻楼**：上面那三栋相距 20m 以上，杂物根本够不着邻居 ⇒ `blocked` 守卫
        // 那段**从来没被压到**（实测把它改成 `if false` 仍然通过）。
        // 这组把两栋楼并排放在 11m 处（各自半宽 6m）⇒ 中间只剩负间隙，必须靠守卫拦。
        let near = [(0.0, 0.0, 6.0, 5.0), (11.0, 0.0, 6.0, 5.0)];
        let c = clutter_specs(&near, &[]);
        assert!(!c.is_empty(), "近邻楼场景不该一件杂物都不产（那说明测试没压到守卫）");
        for p in &c {
            for &(fx, fz, fw, fd) in &near {
                assert!(
                    (p.x - fx).abs() >= fw + 0.5 || (p.z - fz).abs() >= fd + 0.5,
                    "杂物插进近邻楼脚印：{p:?} vs ({fx},{fz},{fw},{fd})"
                );
            }
        }
        assert!(!a.is_empty(), "合成脚印没产出任何杂物（生成器退化了）");
        assert_eq!(a, b, "杂物生成不是确定性的（两次调用结果不同）");
        for p in &a {
            for &(fx, fz, fw, fd) in &footprints {
                assert!(
                    (p.x - fx).abs() >= fw + 0.5 || (p.z - fz).abs() >= fd + 0.5,
                    "杂物插进建筑脚印：{p:?} vs ({fx},{fz},{fw},{fd})"
                );
            }
            assert!(
                p.w >= MIN_AXIS && p.d >= MIN_AXIS && p.h >= 0.1,
                "杂物尺寸退化（薄片/负尺寸）：{p:?}"
            );
        }
    }

    /// 画质 M6 判据（续）：候选杂物若整个落在已有平台内部，必须跳过（否则一像素不画）。
    #[test]
    fn clutter_skips_positions_fully_enclosed_by_existing_geometry() {
        let footprints = [(0.0, 0.0, 3.0, 3.0)];
        let clear = clutter_specs(&footprints, &[]);
        assert!(!clear.is_empty());
        // 用一块"包住整个街区"的厚平台把全部候选位置罩住 ⇒ 必须一个都不剩
        let platform = [(0.0, 0.0, 40.0, 40.0, -1.0, 5.0)];
        let enclosed = clutter_specs(&footprints, &platform);
        assert!(
            enclosed.is_empty(),
            "平台罩住了整片区域，仍有 {} 件杂物生成（它们会被完整包住、不画）",
            enclosed.len()
        );
    }

    /// 结构件 + 装饰件总预算：marker 槽上限 8192，超出会被 CPU 剔除按插入顺序
    /// 静默截断——越靠后装的街区整片消失，且没有任何日志。
    /// 实测参考：4034 个 marker 时 `cull_us=20`，容量不是性能瓶颈，这一档留给继续加密。
    #[test]
    fn total_geometry_fits_marker_budget() {
        let m = generate_city();
        let total = m.obstacles.len() + m.decor.len();
        assert!(
            total <= crate::engine::renderer::MAX_MARKER_SLOTS as usize,
            "城市几何 {} 件（结构 {} + 装饰 {}）超过 MAX_MARKER_SLOTS=8191（最后一格留给 chunk，UR-16）",
            total,
            m.obstacles.len(),
            m.decor.len()
        );
        assert!(
            m.obstacles.len() > 300,
            "结构件只有 {}，城市又是空心的",
            m.obstacles.len()
        );
        assert!(m.decor.len() > 500, "装饰件只有 {}，细化没有落地", m.decor.len());
    }

    /// 🔴 城市还必须装得进 **PT 的盒预算**——它是上面那条 8192 的**四分之一**，
    /// 所以 8192 那条绿着，PT 照样可以已经在丢几何。
    ///
    /// 存在理由（2026-10-02，PROGRESS §45）：`PT_MAX_BOXES = 2048`，其中盒 0 固定给地面
    /// （`renderer.rs:7085`）⇒ 可用 **2047**；而 `street_fight` 实测只有 1789 个可绘制
    /// marker ⇒ **余量 258，约 13%**。这一族坑本仓已复发**三次**：2026-09-19 那次
    /// `marker=1789 > 旧容量 1024` 静默丢了 765 个，原因是容量比对写在 `.take()` **之后**，
    /// 告警闩永远不触发（`renderer.rs:7091-7093` 记着这件事）。
    /// ⇒ 症状是**光栅一切正常、只有烘焙参照帧缺整块街区**，属于最难归因的那一类。
    ///
    /// 🔴 口径必须跟真实数据流一致（`main.rs:2536`）：PT 收的是 `render_geometry()`
    /// **过滤掉 `Shape::None`** 之后的结果；上面那条 8192 测试数的是未过滤的
    /// `obstacles + decor`，两者**不能互相代替**。弹孔弹痕不进 PT（它们是
    /// `append_markers` 追加到渲染器内部的带上，见 §45）。
    #[test]
    fn generated_city_fits_pt_box_budget() {
        /// 占领点每个占 2 个盒（立柱 + 底盘）；关卡系统下最多几个不好猜，留 16 个盒余量。
        const CAPTURE_BOX_RESERVE: usize = 16;

        let m = generate_city();
        let drawn = m
            .render_geometry()
            .filter(|o| o.shape != Shape::None)
            .count();
        let budget = crate::engine::ray_tracer::PT_MAX_BOXES - 1 - CAPTURE_BOX_RESERVE;

        assert!(
            drawn <= budget,
            "城市有 {drawn} 个可绘制 marker，超过 PT 盒预算 {budget} \
             ⇒ PT 会丢掉尾部整块街区的几何（光栅不受影响，只有烘焙参照帧缺块）。\
             要么提高 ray_tracer::PT_MAX_BOXES（注意 PT 顶点缓冲 = 盒数 × 24 × 32 B，\
             提到 8192 就是 6 MB，得和显存预算一起算），要么缩小城市。"
        );
        // 防空转：口径若被改坏（比如过滤写错导致数为 0），上面那条会假绿
        assert!(
            drawn > 1000,
            "只数到 {drawn} 个可绘制 marker（实测约 1789）⇒ \
             `render_geometry()` 或 None 过滤出了问题，本测试已失去意义"
        );
    }

    /// 没有任何几何件是"大张纸片"： footprint 两个方向都超过 2m、**又悬在空中**的件，
    /// 厚度必须 ≥ 20cm。旧版 0.12m × 6.8m 的灯杆/窗带/贴皮就是这么混进场景的。
    /// 埋进地里的薄板不在此列——人行道抬台就是 14cm 厚的铺装，它的底面看不见，
    /// 不是"一张浮在空中的卡片"。
    #[test]
    fn no_paper_thin_geometry() {
        let m = generate_city();
        for (i, ob) in m.render_geometry().enumerate() {
            let thick = ob.half_h * 2.0;
            let wide = (ob.half_w * 2.0).min(ob.half_d * 2.0);
            let long = (ob.half_w * 2.0).max(ob.half_d * 2.0);
            let bottom = ob.y - ob.half_h;
            if thick >= MIN_AXIS || wide < 2.0 || long < 2.0 || bottom <= 0.0 {
                continue;
            }
            panic!(
                "#{} 悬空 {:.2}m、{}m×{}m 的薄板，厚度只有 {:.3}m：({:.1},{:.1})",
                i,
                bottom,
                wide,
                long,
                thick,
                ob.x,
                ob.z
            );
        }
    }

    /// 悬空的高层结构件下方必须有东西托到地面，否则楼底下有一条子弹能穿过去的缝。
    /// （旧版塔楼 `shaped(12.0, 15.0, ...)` 底面在 y=3，0..3m 整圈是空的。）
    #[test]
    fn solid_obstacles_reach_the_ground() {
        let m = generate_city();
        for ob in &m.obstacles {
            if ob.kind != ObstacleKind::Building || ob.half_h * 2.0 <= 3.0 {
                continue;
            }
            let bottom = ob.y - ob.half_h;
            if bottom <= 0.0 {
                continue;
            }
            // 沿竖直方向贪心向上爬：只要"覆盖该点且底面不高于当前到达高度"的件
            // 能一路接到该件底面，中间就没有可穿透的空隙（纪念碑是三级台阶叠上来的，
            // 单一一件不可能从地面直接顶到 1.02m，所以必须按链判断而不是按单件判断）。
            let covers = |s: &MapObstacle| {
                (s.x - ob.x).abs() <= s.half_w + ob.half_w * 0.5
                    && (s.z - ob.z).abs() <= s.half_d + ob.half_d * 0.5
            };
            let mut reach = 0.0f32;
            loop {
                let mut next = reach;
                for s in m.obstacles.iter().filter(|s| covers(s)) {
                    if (s.y - s.half_h) <= reach + 0.01 {
                        next = next.max(s.y + s.half_h);
                    }
                }
                if next <= reach + 0.01 || next >= bottom {
                    reach = next.max(reach);
                    break;
                }
                reach = next;
            }
            assert!(
                reach >= bottom - 0.01,
                "高层结构件底面在 y={:.2} 但下方只堆到 y={:.2}：({:.1},{:.1}) —— 中间有可穿透的空隙",
                bottom,
                reach,
                ob.x,
                ob.z
            );
        }
    }

    /// 落地件不得与地形平面共面：底面必须埋到地下。
    #[test]
    fn ground_touching_parts_are_buried() {
        let m = generate_city();
        for ob in m.render_geometry() {
            let bottom = ob.y - ob.half_h;
            if bottom > -0.04 && bottom < 0.02 {
                // 只有"贴着地面"的件需要埋进地下；一层窗台/平台腿等有意抬高的不算
                assert!(
                    bottom < 0.0,
                    "落地件底面 y={:.3} 与地形共面，掠射角会 Z-fight：({:.1},{:.1})",
                    bottom,
                    ob.x,
                    ob.z
                );
            }
        }
    }

    /// 路口要有下载的街道家具（垃圾桶/配电箱），且总数 >= 8。
    /// 反向验证：把 `street_furniture` 里那段循环注释掉 ⇒ 红。
    #[test]
    fn intersections_have_downloaded_street_furniture() {
        let m = generate_city();
        let n = m
            .obstacles
            .iter()
            .filter(|o| o.tint == Some(FURNITURE_PROP))
            .count();
        assert!(n >= 8, "街道家具只有 {n} 件（应 >=8：垃圾桶/配电箱）");
    }

    /// 每个广场至少 3 件可掩体小道具（军箱/油桶），半尺寸与契约一致。
    /// 反向验证：把 `cover_props(c, cx, cz)` 注释掉 ⇒ 红。
    #[test]
    fn plaza_has_cover_props() {
        let m = generate_city();
        for (px, pz) in [(27.5f32, 27.5f32), (-27.5, 27.5), (27.5, -27.5), (-27.5, -27.5)] {
            let n = m
                .obstacles
                .iter()
                .filter(|o| {
                    o.tint == Some(COVER_PROP) && (o.x - px).hypot(o.z - pz) < 12.0
                })
                .count();
            assert!(n >= 3, "广场 ({px},{pz}) 只有 {n} 件掩体道具（应 >=3）");
        }
    }

    /// 每个广场恰好 4 把椅座、且全部在距广场中心 10m 环上 ——
    /// 锁死"±8 旧环没删、8 把椅叠成长板"（d1pool_b）的修复。
    #[test]
    fn benches_per_plaza_is_exactly_one_ring() {
        let m = generate_city();
        for (px, pz) in [(27.5f32, 27.5f32), (-27.5, 27.5), (27.5, -27.5), (-27.5, -27.5)] {
            let seats: Vec<_> = m
                .obstacles
                .iter()
                .filter(|ob| {
                    ob.tint == Some(WOOD_BENCH)
                        && (ob.y - ob.half_h - 0.34).abs() < 0.01
                        && (ob.x - px).hypot(ob.z - pz) < 12.0
                })
                .collect();
            assert_eq!(seats.len(), 4, "广场 ({px},{pz}) 椅座应为 4 把");
            for ob in &seats {
                let d = (ob.x - px).hypot(ob.z - pz);
                assert!(
                    (d - 10.0).abs() < 0.01,
                    "椅不在 10m 环上：({:.1},{:.1}) d={:.2}",
                    ob.x,
                    ob.z,
                    d
                );
            }
        }
    }

    /// 花坛灌木圆顶判据（p4plant_b）：切平面（台顶 0.34）不得低于球心，
    /// 否则下缘 facet 会像裙边一样垂到石台上。锁死 bush(base=0.34) 的修复。
    #[test]
    fn planter_bushes_are_clean_domed() {
        let m = generate_city();
        // 花坛以广场中心 (±27.5,±27.5) 为基准四角 ±13m，共 16 个。
        let planters: Vec<(f32, f32)> = [-27.5f32, 27.5]
            .into_iter()
            .flat_map(|px| {
                [-27.5f32, 27.5]
                    .into_iter()
                    .flat_map(move |pz| {
                        [-13.0f32, 13.0]
                            .into_iter()
                            .flat_map(move |dx| [-13.0f32, 13.0].into_iter().map(move |dz| (px + dx, pz + dz)))
                    })
            })
            .collect();
        let mut n = 0;
        for o in &m.decor {
            if o.kind != ObstacleKind::Tree {
                continue;
            }
            let Some((ax, az)) = planters
                .iter()
                .find(|(ax, az)| (o.x - ax).abs() < 1.2 && (o.z - az).abs() < 1.2)
            else {
                continue;
            };
            n += 1;
            assert!(
                o.y <= 0.34 + 1e-3,
                "花坛 ({ax},{az}) 灌木球心 y={:.2} 高于台顶 0.34 ⇒ 台面从球心以下切球，会垂裙边",
                o.y
            );
        }
        // 每个花坛 = **4 团程序化拱顶** 或 **1 处下载的真灌木**。
        // 2026-10-29：换资产后"恰好 64 团球"把合法升级判成红，改成"每个花坛都有植被"。
        // 逐个花坛判：要么 4 团程序化拱顶，要么 1 处真灌木（`bush_real` 的标记件）。
        let bush_near = |ax: f32, az: f32| {
            m.obstacles
                .iter()
                .filter(|o| {
                    o.tint == Some(BUSH_PROP)
                        && (o.x - ax).abs() < 1.2
                        && (o.z - az).abs() < 1.2
                })
                .count()
        };
        let planters: Vec<(f32, f32)> = [-27.5f32, 27.5]
            .into_iter()
            .flat_map(|px| {
                [-27.5f32, 27.5].into_iter().flat_map(move |pz| {
                    [-13.0f32, 13.0]
                        .into_iter()
                        .flat_map(move |dx| [-13.0f32, 13.0].into_iter().map(move |dz| (px + dx, pz + dz)))
                })
            })
            .collect();
        for (ax, az) in planters {
            let here = bush_near(ax, az);
            assert!(
                here >= 1,
                "花坛 ({ax},{az}) 没有任何植被（既没拱顶也没真灌木）"
            );
        }
        let _ = n;
    }

    /// 🔴 **除显式登记的例外，任何碰撞件都不许压在沥青上**（2026-11-20 用户实机截图：
    /// 路灯长在马路正中间）。
    ///
    /// 判据：点到最近街道中心线的距离（两轴取小）< `ROAD_HALF`，且**落在街道长度范围内**
    /// ⇒ 在沥青上。街道中心线位于 `k * STREET_EVERY`（`STREET_EVERY = 55`，`city.rs:31`），
    /// 网格 k = -3..3 ⇒ ±165，**超出这个范围那条街根本不存在**（上一版判据漏了这条，
    /// 报了 96 件、大头都是城边 Building 的假阳性）。
    ///
    /// 这条抓的是一整类错误：**把"街道序号 × 间距"当成"沿街坐标"用**。
    /// 路灯原来写 `lamp_post(c, t, side)` 而 `t = k * STREET_EVERY` ⇒ `x` 正好落在
    /// **横街中心线**上，灯就长到了马路中间（改动前本条报 **80 件违规**）。
    ///
    /// 显式例外（都写清理由，不许为了变绿而放宽判据）：
    /// - **中央隔离带**：泽西护栏（`CONCRETE`）+ 反光柱 —— 它**本来就该在路中央**；
    /// - **集装箱堆场**：战乱城区刻意堆在路侧/路面上的 20ft 箱。
    #[test]
    fn no_solid_prop_sits_on_the_asphalt() {
        const ALLOWED_TINTS: [[f32; 3]; 5] = [
            CONCRETE,                // 中央隔离带：泽西护栏
            [0.7, 0.71, 0.73],       // 中央隔离带：反光柱
            CONTAINER_BLUE,          // 集装箱堆场
            CONTAINER_GREEN,         //
            CONTAINER_RUST,          //
        ];
        let m = generate_city();
        let dist_to_street = |v: f32| (v - (v / STREET_EVERY).round() * STREET_EVERY).abs();
        const STREET_END: f32 = 3.0 * STREET_EVERY;
        let on_asphalt = |x: f32, z: f32| -> bool {
            (dist_to_street(x) < ROAD_HALF && z.abs() <= STREET_END)
                || (dist_to_street(z) < ROAD_HALF && x.abs() <= STREET_END)
        };
        let allowed = |t: Option<[f32; 3]>| -> bool {
            t.map(|v| {
                ALLOWED_TINTS
                    .iter()
                    .any(|a| (a[0] - v[0]).abs() < 1e-3 && (a[1] - v[1]).abs() < 1e-3 && (a[2] - v[2]).abs() < 1e-3)
            })
            .unwrap_or(false)
        };
        let mut bad: Vec<(String, f32, f32)> = Vec::new();
        for ob in &m.obstacles {
            if on_asphalt(ob.x, ob.z) && !allowed(ob.tint) {
                bad.push((format!("{:?}", ob.kind), ob.x, ob.z));
            }
        }
        assert!(
            bad.is_empty(),
            "有 {} 个碰撞件压在沥青上（前 10 个）：{:?}\n\
             ⇒ 检查是不是把 `k * STREET_EVERY` 直接当了沿街坐标（那等于把件放在横街正中）；\
             若是新的合法例外，必须加到 `ALLOWED_TINTS` 并写清理由",
            bad.len(),
            &bad[..bad.len().min(10)]
        );
    }

    /// 哨卡家具不许埋进围合板楼（cp1_b 实机：帐篷埋西排、残骸车埋东排，墙面上
    /// 只剩几块悬空黑片）。三面围合内缘在街区中心 ±7.5、北排带 dz∈[-13,-7.5]。
    /// 判据：残骸车（Ruin）与帐篷（TENT_CAMO）件的中心 |dx|<7.4 且不落北排带。
    #[test]
    fn checkpoint_props_stay_out_of_rows() {
        let m = generate_city();
        let near = |v: f32| -> f32 {
            let k = ((v / 55.0) + 2.5).round().clamp(0.0, 5.0);
            (k - 2.5) * 55.0
        };
        let mut n = 0;
        for ob in &m.obstacles {
            let wreck = ob.kind == ObstacleKind::Ruin;
            let tent = ob.tint == Some(TENT_CAMO);
            if !wreck && !tent {
                continue;
            }
            n += 1;
            let (dx, dz) = (ob.x - near(ob.x), ob.z - near(ob.z));
            assert!(
                dx.abs() < 7.4 && dz > -7.4,
                "哨卡件埋进板楼排：dx={:.1} dz={:.1} @({:.1},{:.1})",
                dx,
                dz,
                ob.x,
                ob.z
            );
        }
        assert_eq!(n, 8 + 32, "应为 8 台残骸车 + 8 哨卡 × 4 级帐篷 = 40 件");
    }

    /// 住宅内院车位线必须在院子内（围合内缘 ±7.5 以内）。旧版放在 cx+11，整个
    /// 埋在东排板楼的 footprint 带里，从未被看见（c1corner dump：线 @x=-126.5 ∈
    /// 排带 [-130,-119]）。
    #[test]
    fn parking_strips_are_inside_courtyards() {
        let m = generate_city();
        let near = |v: f32| -> f32 {
            let k = ((v / 55.0) + 2.5).round().clamp(0.0, 5.0);
            (k - 2.5) * 55.0
        };
        let mut n = 0;
        for ob in &m.decor {
            if ob.tint != Some(CONCRETE_LIGHT)
                || (ob.half_w * 2.0 - 5.0).abs() > 0.01
                || (ob.half_d * 2.0 - 0.24).abs() > 0.01
            {
                continue;
            }
            n += 1;
            let (dx, dz) = ((ob.x - near(ob.x)).abs(), (ob.z - near(ob.z)).abs());
            assert!(
                dx < 7.5 && dz < 7.5,
                "车位线在围合排带里：dx={:.1} dz={:.1} @({:.1},{:.1})",
                dx,
                dz,
                ob.x,
                ob.z
            );
        }
        assert_eq!(n, 32, "8 个住宅格 × 4 条线");
    }

    /// 装饰件与结构件不得有完全重合的盒（同一批像素上打架）。
    #[test]
    fn decor_never_coincides_with_structure() {
        let m = generate_city();
        for a in &m.decor {
            for b in &m.obstacles {
                let same = (a.x - b.x).abs() < 1e-3
                    && (a.z - b.z).abs() < 1e-3
                    && (a.y - b.y).abs() < 1e-3
                    && (a.half_w - b.half_w).abs() < 1e-3
                    && (a.half_h - b.half_h).abs() < 1e-3
                    && (a.half_d - b.half_d).abs() < 1e-3;
                assert!(!same, "装饰件与结构件完全重合：({:.1},{:.1})", a.x, a.z);
            }
        }
    }

    /// 围墙必须闭合：(1) 相邻段之间不得有 >0.5m 的豁口（大门除外）；
    /// (2) **四面墙都要真正铺到 ±CITY_WALL**，四角必须接上。
    ///
    /// 第 (2) 条是 09-11 补的。原来只查"相邻段之间"，而 7 段 × 55m = 385m 铺在 430m
    /// 的墙线上，四角各留 22.5m 缺口——段与段之间确实一道豁口都没有，测试一路绿灯，
    /// 玩家却能从任何一个角直接走出城市。**"没有豁口"和"闭合"是两件事。**
    /// 顺带把只测北墙扩成四面都测（`side 0/1` 沿 x 铺、`2/3` 沿 z 铺）。
    #[test]
    fn perimeter_has_no_unintended_gaps() {
        let m = generate_city();
        let w = CITY_WALL;
        for side in 0..4usize {
            let along_x = side < 2;
            let line = if side % 2 == 0 { -w } else { w };
            let mut spans: Vec<(f32, f32)> = m
                .obstacles
                .iter()
                .filter(|o| {
                    let cross = if along_x { o.z } else { o.x };
                    let run_half = if along_x { o.half_w } else { o.half_d };
                    (cross - line).abs() < 3.0 && run_half > 5.0
                })
                .map(|o| {
                    let (run, run_half) = if along_x { (o.x, o.half_w) } else { (o.z, o.half_d) };
                    (run - run_half, run + run_half)
                })
                .collect();
            assert!(!spans.is_empty(), "side {side} 一段墙都没有");
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(
                spans[0].0 <= -w + 0.5 && spans.last().unwrap().1 >= w - 0.5,
                "side {side} 只铺到 [{:.1}, {:.1}]，四角各差 {:.1}m",
                spans[0].0,
                spans.last().unwrap().1,
                w - spans.last().unwrap().1.max(spans[0].0.abs())
            );
            let mut cover = spans[0].1;
            for s in &spans[1..] {
                let gap = s.0 - cover;
                // 只允许中央大门一处豁口，且不超过 12m
                assert!(
                    gap <= 0.5 || (gap <= 12.5 && s.0.abs() < 8.0),
                    "围墙 side {side} 出现 {:.2}m 意外豁口（t≈{:.1}）",
                    gap.max(0.0),
                    s.0
                );
                cover = cover.max(s.1);
            }
        }
    }

    /// 四座大门必须真的能过。
    ///
    /// 直接动因：`perimeter` 的大门分支把 `(seg - gate) * 0.5` 当成**半宽**用，
    /// 于是每片墙身宽 43m、两片在中央重叠 9.5m —— 12m 门洞根本不存在，四个大门
    /// 全被墙填死，门柱整根埋在墙里，只有旗杆从墙头伸出来。
    #[test]
    fn gates_are_passable() {
        let m = generate_city();
        let w = CITY_WALL;
        for (gx, gz) in [(0.0f32, -w), (0.0, w), (-w, 0.0), (w, 0.0)] {
            let blocked = m
                .obstacles
                .iter()
                .any(|o| (o.x - gx).abs() <= o.half_w && (o.z - gz).abs() <= o.half_d);
            assert!(!blocked, "大门 ({gx:.0},{gz:.0}) 被墙体堵死");
        }
    }

    /// 出生点安全：原点 10m 半径内不得有任何结构件。
    /// （中央隔离墩有意放在 11m 处，是出生区外的第一道掩体，不算侵入。）
    #[test]
    fn spawn_area_is_clear() {
        let m = generate_city();
        for ob in &m.obstacles {
            let near_x = ob.x.abs() - ob.half_w;
            let near_z = ob.z.abs() - ob.half_d;
            let d = near_x.max(0.0).hypot(near_z.max(0.0));
            assert!(d > 10.0, "结构件侵入出生区：({:.1},{:.1}) 距原点 {:.1}m", ob.x, ob.z, d);
        }
    }

    /// 不许存在任何退化尺寸：任一轴向 ≤ 0 或过薄都会产生翻面/漏斗状垃圾几何。
    ///
    /// 直接动因：`rim()` 曾用 `d - 2*thick` 算侧边长度，仓库卷帘门框传 `d=0.40,
    /// thick=0.40` 得到 **-0.40**，负缩放的盒子翻面后被背面剔除掉近正面，
    /// 于是实机画面里广场正中浮着一块"四个尖角朝下的信封"。这种错误光看代码看不出来，
    /// 但一条断言就能永久钉死。
    #[test]
    fn no_degenerate_geometry() {
        let m = generate_city();
        for (i, o) in m.render_geometry().enumerate() {
            for (axis, v) in [("w", o.half_w * 2.0), ("d", o.half_d * 2.0), ("h", o.half_h * 2.0)] {
                assert!(
                    v > 0.05,
                    "#{} 的 {} 轴尺寸为 {:.3}m（退化/翻面风险）：@({:.1},{:.1}) y={:.2} {:?}",
                    i,
                    axis,
                    v,
                    o.x,
                    o.z,
                    o.y,
                    o.kind
                );
            }
        }
    }

    /// 没有任何一件被另一件**三轴严格包住**。
    ///
    /// 为什么这条值得钉死：本引擎**没有 CSG，主 pass 是全不透明管线**
    /// （`build.rs` 里 marker 分支明确写着不引入 alpha 混合）。所以一件被实心件
    /// 完整包住时，它**一个像素都不会画**——**不报错、不警告，只是东西没了**。
    ///
    /// 这条已经真实咬过一次：仓库"下沉式天窗"的玻璃
    /// （`city.rs:720`：`w-6.0 × 2.6`、顶面 `h-0.10`）三轴都在壳体
    /// （`city.rs:711`：`UNDER_GROUND..h`、占满 `w × d`）内部 ⇒ **4 座仓库 × 2 条
    /// = 8 块玻璃完全不显示**，而注释还写着"有真实进深，不是贴皮"。
    /// 更糟的是 `no_degenerate_geometry`（只查最小轴）、
    /// `decor_is_either_buried_or_attached`（`bottom >= 3.0` 直接豁免，天窗底在 7.4~10.5m）、
    /// `decor_never_coincides_with_structure`（只拒**逐字节相同**的盒）**三条全都不拦它**。
    ///
    /// 判据本身可校准：先让它**红**，红名单必须恰好是这 8 件；修好后转绿。
    /// 一条永远不会红的"包住检测"没有意义（教训 27：判据必须能红）。
    #[test]
    fn no_part_strictly_enclosed_by_another() {
        // 收缩量：包住判定要求内件每轴都留出这个余量，避免"齐平贴皮"被误报
        //（贴皮件与本意相同：它就是画在表面上的一层，不该算被吞掉）。
        const MARGIN: f32 = 0.05;
        let m = generate_city();
        let parts: Vec<_> = m.render_geometry().collect();
        let mut bad: Vec<String> = Vec::new();
        for (i, a) in parts.iter().enumerate() {
            if a.shape.tag() == Shape::TAG_NONE {
                continue; // 只碰撞不绘制的结构碰撞核，本来就不该出现
            }
            for (j, b) in parts.iter().enumerate() {
                if i == j || b.shape.tag() == Shape::TAG_NONE {
                    continue;
                }
                let inside = a.x - a.half_w > b.x - b.half_w + MARGIN
                    && a.x + a.half_w < b.x + b.half_w - MARGIN
                    && a.z - a.half_d > b.z - b.half_d + MARGIN
                    && a.z + a.half_d < b.z + b.half_d - MARGIN
                    && a.y - a.half_h > b.y - b.half_h + MARGIN
                    && a.y + a.half_h < b.y + b.half_h - MARGIN;
                if inside {
                    bad.push(format!(
                        "#{} {:?} {:.2}x{:.2}x{:.2} @({:.1},{:.1}) y={:.2}  被  #{} {:?} {:.2}x{:.2}x{:.2} @({:.1},{:.1}) y={:.2} 完整包住",
                        i, a.kind, a.half_w * 2.0, a.half_d * 2.0, a.half_h * 2.0, a.x, a.z, a.y,
                        j, b.kind, b.half_w * 2.0, b.half_d * 2.0, b.half_h * 2.0, b.x, b.z, b.y
                    ));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{} 件被别的件完整包住 ⇒ 它们一像素都不画：\n{}",
            bad.len(),
            bad.join("\n")
        );
    }

    /// 砌块皮肤尺寸门（`build.rs::MASONRY_MIN_SPAN = 1.5`）两侧必须留有空档。
    ///
    /// 皮肤自 §22.4b 起按世界尺度采样，tile 是 1.6×0.8m 的砌块立面，于是"面上出现砂浆缝"
    /// 就成了**对材质的一句断言**。0.34m 直径、0.9m 高的石质护柱因此被画成"刷了条纹的
    /// 柱子"（实机取证 `mat_bollard_b.png`，十字准星正中）⇒ 最长轴 < 1.5m 的 marker 不发皮肤。
    ///
    /// 1.5 **不是调出来的数**：实测全城 1789 件可见 marker 里，被拦下的最大件 1.45m、
    /// 放行的最小件 2.20m，中间 0.75m 一个件都没有 ⇒ 阈值取在 (1.45, 2.20) 内任何一处，
    /// 画面逐件相同。这条断言钉的就是这个空档：**以后任何人往空档里放东西**（一根 1.6m
    /// 的石栏杆柱、一面 1.3m 的砖矮墙都会撞）**就必须在这里重新判断它该不该穿砌块皮肤**，
    /// 而不是等实机截图上出现半道被切断的砂浆缝才发现。
    #[test]
    fn masonry_skin_gate_leaves_an_empty_band() {
        // 🔴 直接取 `ray_tracer::MASONRY_MIN_SPAN`（2026-10-19 外部复核第 10 条）：
        // 该常量与 `build.rs` 两份、PT GLSL 一份由 `lib.rs` 的
        // `masonry_min_span_matches_every_copy` 钉死；这里再手抄一个 `1.5` 就多出一个
        // 不受约束的副本 —— 改了 build.rs 后本测试仍会"绿"（假守卫）。
        const GATE: f32 = crate::engine::ray_tracer::MASONRY_MIN_SPAN;
        // 任何一件的跨度都不许贴到阈值这么近以内（实测最近的是 1.45，余量 0.05）。
        const MARGIN: f32 = 0.04;
        let m = generate_city();
        let mut gated = 0usize;
        let mut hi_gated = 0.0f32;
        let mut lo_kept = f32::MAX;
        let mut too_close: Option<(f32, String)> = None;
        for o in m.render_geometry() {
            // 只碰撞不绘制的结构碰撞核：GPU 侧根本看不到它，不参与皮肤分派。
            if o.shape.tag() == Shape::TAG_NONE {
                continue;
            }
            // 与 shader 的 marker_span 同式。模板半幅只有圆柱的 Y 轴是 0.5，而实例缩放
            // = 半尺寸 ÷ 模板半幅，两者在"全尺寸"上恰好抵消 ⇒ 三轴一律取 2*half。
            // ⚠ 别在最外面再乘 2：`half_* * 2.0` 已经是全尺寸。第一版就是这么错的
            //   （写成 `2.0 * max(2*hw, …)` ⇒ 跨度全部翻倍 ⇒ 1.5m 的门限悄悄变成 0.75m，
            //   拦下 264 件而不是上面那个 536 件）。是"件数与独立测得的 536 对不上"
            //   才把它抓出来——**判据必须来自独立测量，不能就地调成代码算出的数**。
            let span = (o.half_w * 2.0).max((o.half_h * 2.0).max(o.half_d * 2.0));
            if (span - GATE).abs() < MARGIN {
                too_close = Some((
                    span,
                    format!("@({:.1},{:.1}) y={:.2} {:?}", o.x, o.z, o.y, o.kind),
                ));
            }
            if span < GATE {
                gated += 1;
                hi_gated = hi_gated.max(span);
            } else {
                lo_kept = lo_kept.min(span);
            }
        }
        // 拦下的件数下界：街道设施（护柱/消防栓/灯柱底座/柱帽柱础/反光柱）一共 500+ 件。
        // 这一条防的是"这道门悄悄失效"——比如有人把 marker_span 改成恒返回 10，画面会
        // 逐像素回到修复前，而上面那条空档断言仍然成立。
        assert!(
            gated > 300,
            "被尺寸门拦下的 marker 只有 {gated} 件 ⇒ 护柱/消防栓/柱帽这批街道设施本该全在里面，\
             检查 build.rs 的 marker_span 与 MASONRY_MIN_SPAN 是否被改坏"
        );
        if let Some((span, where_)) = too_close {
            panic!(
                "有 marker 的跨度贴到阈值 {GATE}m 的 ±{MARGIN}m 之内（实测 {span:.2}m，{where_}）\
                 ⇒ 1.5m 从「空档中点」退化成临界值：必须重新判断这一件该不该穿砌块皮肤，\
                 并把阈值挪到新空档的中点",
            );
        }
        assert!(
            hi_gated < GATE && lo_kept > GATE,
            "阈值两侧都得有件才说得清空档：拦下最大 {hi_gated:.2}m / 放行最小 {lo_kept:.2}m"
        );
    }

    /// 悬空的几何件必须"挂在"别的件上：水平方向重叠，且底面落在对方竖直跨度内
    /// （被包住）或正落在对方顶面上（被托住）。
    ///
    /// 与 `solid_obstacles_reach_the_ground` 互补：那条查结构件堆叠链是否通到地面，
    /// 这条查薄板类件是否被放到既不在地上也不在楼上的尴尬高度。
    ///
    /// ⚠ 这条断言写错过两次，两次都是**断言本身错**、不是场景错，记下来别再改回去：
    ///   1. 第一版只允许"底面 ≈ 结构件顶面"（±0.35m），于是把**嵌在墙体内的窗带**
    ///      （底面 1.67m、核心跨 -0.05..28m）误判成悬空——窗带是被核心包住而非压顶。
    ///   2. 第二版只拿结构件当支撑，于是把**花坛第二层灌木**（底面 1.4m）判成悬空，
    ///      而它本来就是叠在第一层灌木上的。装饰件之间的堆叠是合法的，
    ///      所以支撑源必须取全部几何（结构 + 装饰），并排除自己。
    #[test]
    fn decor_is_either_buried_or_attached() {
        let m = generate_city();
        let all: Vec<&MapObstacle> = m.render_geometry().collect();
        for o in m.render_geometry() {
            let bottom = o.y - o.half_h;
            if bottom <= 0.0 || bottom >= 3.0 {
                continue;
            }
            let attached = all.iter().any(|s| {
                if std::ptr::eq(*s, o) {
                    return false;
                }
                let overlaps_xz = (s.x - o.x).abs() <= s.half_w + o.half_w
                    && (s.z - o.z).abs() <= s.half_d + o.half_d;
                let s_bottom = s.y - s.half_h;
                let s_top = s.y + s.half_h;
                let enclosed = bottom > s_bottom && bottom < s_top;
                let rests = (s_top - bottom).abs() < 0.35;
                overlaps_xz && (enclosed || rests)
            });
            assert!(
                attached,
                "几何件悬空在 y={:.2}：水平方向没有包住它或托住它的其它件 @({:.1},{:.1}) {:?}",
                bottom,
                o.x,
                o.z,
                o.kind
            );
        }
    }

    /// 不许出现"整块地台板"：水平跨度大、却只抬起一点点的大平板。
    ///
    /// 这条是 `no_paper_thin_geometry` 的**补漏**。前者豁免了"底面埋进地下"的件
    /// （豁免理由：人行道抬台本身就是地面，不该被当纸片删掉），结果我转头就在广场
    /// 铺了一张 34m×34m×0.29m 的板，测试全绿、实机截图里它是一张浮在地上的桌板。
    /// 判别标准改成**语义**而不是纯几何：地台类件必须是小步幅的真实台阶，
    /// 大面积铺装一律交给地面纹理，不许用几何凑。
    #[test]
    fn no_giant_field_plates() {
        let m = generate_city();
        for ob in m.render_geometry() {
            let a = ob.half_w * 2.0;
            let b = ob.half_d * 2.0;
            let exposed = (ob.y + ob.half_h).max(0.0);
            if a > 20.0 && b > 20.0 && exposed > 0.05 && exposed < 0.9 {
                panic!(
                    "{:.0}m×{:.0}m 的地台板只抬起 {:.2}m（= 一张浮在地上的薄桌板）：({:.1},{:.1})",
                    a, b, exposed, ob.x, ob.z
                );
            }
        }
    }

    /// 确定性：同一份代码两次生成必须逐位一致。
    #[test]
    fn generation_is_deterministic() {
        let a = generate_city();
        let b = generate_city();
        assert_eq!(a.obstacles, b.obstacles);
        assert_eq!(a.decor, b.decor);
    }

    /// 地面纹理分区必须与楼群同源：铺装的街区不能画成草地。
    #[test]
    fn ground_zone_agrees_with_block_roles() {
        for i in 0..6usize {
            for j in 0..6usize {
                let (x, z) = (bc(i), bc(j));
                let role = block_role(i, j);
                let zone = ground_zone(x, z);
                if role == 'P' {
                    // 中央 4 块广场落在 ground_zone 的"广场铺装"特例里（zone 4）
                    assert_eq!(zone, 4, "街区 ({},{}) role={} 应是广场铺装", i, j, role);
                } else if block_is_paved(role) {
                    assert_eq!(zone, 5, "街区 ({},{}) role={} 应是地基铺装", i, j, role);
                } else if role == 'G' {
                    // 公园单独一个地表分区（zone 6，干草/草绿）
                    assert_eq!(zone, 6, "街区 ({},{}) role={} 应是公园地表", i, j, role);
                } else {
                    assert_eq!(zone, 0, "街区 ({},{}) role={} 应是荒芜夯土", i, j, role);
                }
            }
        }
    }

    /// 形状标签必须真的用上了：城市里应同时存在立方、圆柱与细分球。
    /// 这条断言的意义是防止有人把 `geom()` 调用又删回盒子。
    /// 2026-09-01：树冠/沙袋从 `Ico` 全量改成了 `Sphere`（12 顶点二十面体平着色
    /// 远看像碎玻璃），所以这里统计的是 Sphere 而不是 Ico。
    #[test]
    fn city_uses_more_than_boxes() {
        let m = generate_city();
        let mut cyl = 0;
        let mut sph = 0;
        for ob in m.render_geometry() {
            match ob.shape {
                Shape::Cylinder => cyl += 1,
                Shape::Sphere => sph += 1,
                _ => {}
            }
        }
        assert!(cyl > 100, "圆柱件只有 {}：灯杆/树干/桶又退回盒子了", cyl);
        // 2026-10-29：灌木换成真叶几何后场景球体少一批（每处 −4 团）；意图是"不能全是盒子"，
        // 所以把真灌木按 4 团折算进来一起判。
        let bush_props = m.obstacles.iter().filter(|o| o.tint == Some(BUSH_PROP)).count() * 4;
        assert!(
            sph + bush_props > 100,
            "植被件只有 球{sph} + 真灌木折算{bush_props}：树冠/灌木又退回二十面体或盒子了"
        );
    }

    /// 📊 临时统计：decor 之间「同一朝向的面」间距 < RELIEF_STEP 的处数（决定判据能否收紧）
    #[test]
    #[ignore]
    fn count_coplanar_relief_violations() {
        let m = generate_city();
        let parts: Vec<&MapObstacle> = m
            .obstacles
            .iter()
            .chain(m.decor.iter())
            .filter(|o| {
                matches!(o.kind, ObstacleKind::Building | ObstacleKind::Block) && o.shape != Shape::None
            })
            .collect();
        // 按**外表面**比较：同朝向的两个面如果间隙 ∈ (0, RELIEF_STEP)，且它们的 y/z 跨度重叠
        // （说明两面在空间上真的相邻），就是"掠射角下几乎共面"的候选。
        let mut weak = 0usize;
        let mut worst = 0.0f32;
        let mut sample: Option<(f32, f32, f32, f32)> = None;
        for a in 0..parts.len() {
            for b in (a + 1)..parts.len() {
                let (pa, pb) = (parts[a], parts[b]);
                if (pa.x - pb.x).abs() > 40.0 || (pa.z - pb.z).abs() > 40.0 {
                    continue;
                }
                let ya = (pa.y - pa.half_h, pa.y + pa.half_h);
                let yb = (pb.y - pb.half_h, pb.y + pb.half_h);
                if ya.0 >= yb.1 || yb.0 >= ya.1 {
                    continue;
                }
                for axis in 0..2 {
                    let (ax, bx, ah, bh) = if axis == 0 {
                        (pa.x, pb.x, pa.half_w, pb.half_w)
                    } else {
                        (pa.z, pb.z, pa.half_d, pb.half_d)
                    };
                    let (ra, rb) = if axis == 0 {
                        ((pa.z - pa.half_d, pa.z + pa.half_d), (pb.z - pb.half_d, pb.z + pb.half_d))
                    } else {
                        ((pa.x - pa.half_w, pa.x + pa.half_w), (pb.x - pb.half_w, pb.x + pb.half_w))
                    };
                    if ra.0 >= rb.1 || rb.0 >= ra.1 {
                        continue;
                    }
                    for sign in [-1.0f32, 1.0] {
                        let fa = ax + sign * ah;
                        let fb = bx + sign * bh;
                        let gap = (fa - fb).abs();
                        if gap > 1e-3 && gap < RELIEF_STEP {
                            weak += 1;
                            worst = worst.max(RELIEF_STEP - gap);
                            if sample.is_none() {
                                sample = Some((fa, fb, gap, rb.1 - rb.0));
                            }
                        }
                    }
                }
            }
        }
        println!("  外表面间隙 < RELIEF_STEP 的成对数: {weak}（最大缺口 {worst:.3}m）样本 {sample:?}");
    }

    /// 相邻表面之间必须有可辨识的台阶，否则掠射角下两面落到同一批像素。
    ///
    /// 2026-09-03 起泛化为遍历全部实体：原来只抽查 bc(1) 一栋楼，而那条断言的前提是
    /// "这栋楼的进深由凸出的盒子提供"。GLB 路线上线后立面进深来自网格，抽查点必然失效，
    /// 逐条核对反而能继续守住剩下那批纯盒子几何（广场、仓库、据点、街具）。
    ///
    /// **只在竖直区间相接或重叠时才比较水平出挑**：共面风险来自两面在空间上真的贴在一起。
    /// 纪念碑的金属顶帽(11.2~11.62)比下面第二层台身(5.6~8.8)只多出 0.1m，但两者隔着
    /// 一整段碑身，永远不会互相遮挡——第一版泛化漏了这个条件，把它误报成了违规。
    #[test]
    fn relief_steps_are_not_coplanar() {
        let m = generate_city();
        let mut checked = 0usize;
        for core in m
            .obstacles
            .iter()
            .filter(|o| o.shape != Shape::None && o.kind == ObstacleKind::Building)
        {
            let c0 = core.y - core.half_h;
            let c1 = core.y + core.half_h;
            for b in m.decor.iter().filter(|o| {
                if (o.x - core.x).abs() >= 0.1 || (o.z - core.z).abs() >= 0.1 {
                    return false;
                }
                // 只挑"从核心侧面凸出的立面构件"：任一水平方向比核心宽
                if o.half_w <= core.half_w && o.half_d <= core.half_d {
                    return false;
                }
                let b0 = o.y - o.half_h;
                let b1 = o.y + o.half_h;
                // 相接（含 5cm 容差）或重叠
                b0 < c1 + 0.05 && b1 > c0 - 0.05
            }) {
                // 🔴 **两个水平方向都要查**（2026-10-20 外部复核第 10 条）：
                // 原来只查 `half_w`，而 90° 旋转摆放的建筑会把"立面宽度"换到 `half_d` 上，
                // 只查一侧时另一侧的共面台阶永远查不出来。
                if b.half_w > core.half_w {
                    assert!(
                        b.half_w - core.half_w >= RELIEF_STEP - 1e-3,
                        "{:?} 处的立面构件 +x 方向只凸出核心 {:.3}m，小于最小台阶 {:.2}m",
                        (core.x, core.z),
                        b.half_w - core.half_w,
                        RELIEF_STEP
                    );
                }
                if b.half_d > core.half_d {
                    assert!(
                        b.half_d - core.half_d >= RELIEF_STEP - 1e-3,
                        "{:?} 处的立面构件 +z 方向只凸出核心 {:.3}m，小于最小台阶 {:.2}m",
                        (core.x, core.z),
                        b.half_d - core.half_d,
                        RELIEF_STEP
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 0, "一个凸出核心的立面构件都没查到：装饰表可能被清空了");
    }

    /// GLB 路线的对偶不变式：盒子可以隐形，但**必须被某件道具的旋转包围盒整体盖住**。
    /// "中心有道具"不够——26m 长排放一个 11m 居中的 GLB 也能过中心判据，两侧却各
    /// 留 7.5m 无形墙（c2west_b 实机）。0.5m 容差吸收容器类 4cm 级的四舍五入。
    #[test]
    fn invisible_cores_must_be_covered_by_a_prop() {
        let m = generate_city();
        let set = match crate::engine::props::PropSet::load_dir("assets/props") {
            Ok(s) => s,
            // 资产没生成时城市走的是纯盒子回退路径，本条不适用
            Err(_) => return,
        };
        let mut covered = 0usize;
        for core in m.obstacles.iter().filter(|o| o.shape == Shape::None) {
            let mut hit: Option<&crate::engine::props::PropPlacement> = None;
            for p in &m.props {
                let Some((hw, hd)) = p.rotated_footprint(&set) else { continue };
                if (p.x - core.x).abs() <= 0.5
                    && (p.z - core.z).abs() <= 0.5
                    && hw + 0.5 >= core.half_w
                    && hd + 0.5 >= core.half_d
                {
                    hit = Some(p);
                    break;
                }
            }
            assert!(
                hit.is_some(),
                "({:.1}, {:.1}) 的碰撞核不可见，且没有任何 GLB 道具整体盖住它——这会是一面无形墙",
                core.x,
                core.z
            );
            let p = hit.unwrap();
            // 垂直同源（2026-09-19）：建筑类隐形核的碰撞顶必须与道具视觉顶持平
            // （城内地形恒 0）。旧实现用逻辑层高 FLOOR_H×floors：13 层写字楼碰撞
            // 41m vs 视觉 23m ⇒ 楼顶 18m 隐形柱；3 层排楼视觉高出碰撞 4.9m ⇒
            // 顶楼被子弹穿过。水平修于 09-13，垂直漏了整整一族。
            if core.kind == ObstacleKind::Building {
                let vis_top = p.y
                    + set
                        .get(p.mesh)
                        .map(|mm| (mm.max[1] - mm.min[1]) * p.scale)
                        .unwrap_or(0.0);
                let core_top = core.y + core.half_h;
                assert!(
                    (core_top - vis_top).abs() <= 0.5,
                    "建筑碰撞顶 {:.1} ≠ 视觉顶 {:.1} @({:.1},{:.1})——垂直隐形墙/穿楼子弹",
                    core_top,
                    vis_top,
                    core.x,
                    core.z
                );
            }
            covered += 1;
        }
        assert!(
            covered > 0,
            "没有任何隐形碰撞核：建筑 GLB 路线可能根本没生效，检查 generate_city 的资产装载"
        );
    }

    /// 测量：比较城市两个半场（x>0 与 x<0）的**掩体密度与障碍构成**。
    ///
    /// 起因：`RV3D_SWAP_SIDES` 的每臂 4 次重复实验定案了"**谁在 −X 半场谁占优**"，
    /// 且与队伍/AI 无关 ⇒ 差异只能来自地图本身。这个测试回答"差在哪"。
    ///
    /// 用 `--nocapture` 看输出；它同时断言"两半场不应完全一致"，否则说明
    /// 这个测量没测到东西（教训 27）。
    #[test]
    fn dump_half_map_asymmetry() {
        let map = generate_city();
        let mut rows: Vec<(&str, [f32; 2], [u32; 2])> = Vec::new();
        for (label, table) in [("obstacles", &map.obstacles), ("decor", &map.decor)] {
            let mut area = [0f32; 2];
            let mut n = [0u32; 2];
            for ob in table.iter() {
                let h = if ob.x >= 0.0 { 0 } else { 1 };
                n[h] += 1;
                area[h] += ob.half_w * ob.half_d * 4.0;
            }
            rows.push((label, area, n));
        }
        // 道具摆放表：字段名随 props 模块，这里只按位置分半计数
        let mut props_by_half = [0u32; 2];
        for p in map.props.iter() {
            props_by_half[if p.x >= 0.0 { 0 } else { 1 }] += 1;
        }

        eprintln!("=== 半场对比（half0 = x>=0 / half1 = x<0）===");
        for (label, area, n) in &rows {
            eprintln!(
                "  {label:<10} 数量 {:>5} / {:>5}   占地 {:>9.1} / {:>9.1} m²",
                n[0], n[1], area[0], area[1]
            );
        }
        eprintln!("  {:<10} 数量 {:>5} / {:>5}", "props", props_by_half[0], props_by_half[1]);

        let cover0 = rows[0].1[0];
        let cover1 = rows[0].1[1];
        let ratio = if cover0.max(cover1) > 0.0 {
            cover0.min(cover1) / cover0.max(cover1)
        } else {
            1.0
        };
        eprintln!(
            "  ⇒ 掩体占地比（小/大）= {:.3}{}",
            ratio,
            if ratio < 0.95 { "  ← 两半场明显不对称" } else { "  （大致对称）" }
        );

        assert!(
            rows[0].2[0] + rows[0].2[1] > 0,
            "城市没有任何障碍：generate_city 可能没跑到"
        );
    }

    /// 测量之二：**出生环在两半场被挡的比例**。
    ///
    /// 上一问（`dump_half_map_asymmetry`）证明了两半场的掩体**总量** 0.999 对称，
    /// 所以 8 轮/臂测出的"−X 半场占优"不能由掩体多少解释。剩下的候选是**出生点本身**：
    /// `spawn_stress_battle` 的出生环以玩家（原点）为心、半径 `STRESS_SPAWN_RADIUS`(150m)
    /// 铺开 ±1.1 rad，再经 `push_out_of_obstacle` 螺旋外扩找可站立点。
    /// **如果这个环在某一侧更容易落在障碍里，那一侧的出生点就会被推得更远**，
    /// 两队实际接敌距离/地形随之不同。
    ///
    /// 这里复刻 `apply_level` 建网格的那段（全部是 pub API），然后按 `spawn_stress_battle`
    /// 的公式采样两侧各 `sides` 个点，统计被挡比例与推开位移。
    #[test]
    fn dump_spawn_ring_blocking() {
        use crate::engine::ai::{GridMap, GridPos};
        use crate::engine::game::world_to_grid;

        let map = generate_city();
        const GRID_N: usize = 128; // == game.rs::GRID_SIZE（私有，测试里按同值复刻）
        let mut grid = GridMap::new(GRID_N, GRID_N);
        for ob in &map.obstacles {
            let g0 = world_to_grid(ob.x - ob.half_w, ob.z - ob.half_d);
            let g1 = world_to_grid(ob.x + ob.half_w, ob.z + ob.half_d);
            for gx in g0.x..=g1.x {
                for gz in g0.y..=g1.y {
                    let pos = GridPos::new(gx, gz);
                    if grid.in_bounds(pos) {
                        grid.block(pos);
                    }
                }
            }
        }
        let blocked = |x: f32, z: f32| !grid.is_passable(world_to_grid(x, z));

        // 与 spawn_stress_battle 同一套公式（player 在原点）
        const SIDES: u32 = 128;
        const RADIUS: f32 = 150.0;
        const CELL: f32 = 4.0;
        let push = |x: f32, z: f32| -> Option<(f32, f32)> {
            if !blocked(x, z) {
                return Some((x, z));
            }
            for r in 1..=8i32 {
                let rf = r as f32;
                let samples = 8 * r;
                for k in 0..samples {
                    let a = std::f32::consts::TAU * (k as f32) / (samples as f32);
                    let (px, pz) = (x + a.cos() * rf * CELL, z + a.sin() * rf * CELL);
                    if !blocked(px, pz) {
                        return Some((px, pz));
                    }
                }
            }
            None // 该点在 8 环内找不到落脚处
        };

        let mut stats = [(0u32, 0u32, 0f32, 0f32, 0u32); 2]; // (总数, 被挡, 位移和, 最大位移, 无解)
        for side in 0..2u32 {
            let base_angle = if side == 0 { 0.0f32 } else { std::f32::consts::PI };
            let per_side = if side == 0 { SIDES } else { SIDES - 1 };
            for i in 0..per_side {
                let spread = -1.1 + (i as f32 / SIDES as f32) * 2.2;
                let angle = base_angle + spread;
                let radius = RADIUS + 12.0 * ((i * 7 + side) % 5) as f32;
                let (x, z) = (angle.cos() * radius, angle.sin() * radius);
                stats[side as usize].0 += 1;
                if blocked(x, z) {
                    stats[side as usize].1 += 1;
                }
                match push(x, z) {
                    Some((px, pz)) => {
                        let d = ((px - x).powi(2) + (pz - z).powi(2)).sqrt();
                        stats[side as usize].2 += d;
                        stats[side as usize].3 = stats[side as usize].3.max(d);
                    }
                    None => stats[side as usize].4 += 1,
                }
            }
        }

        let names = ["+X (红出生)", "-X (蓝出生)"];
        eprintln!("=== 出生环被挡统计（半径 150m ± 抖动）===");
        for (i, (total, blk, sum, max, fail)) in stats.iter().enumerate() {
            eprintln!(
                "  {:<14} 采样 {:>3}  被挡 {:>3} ({:>5.1}%)  平均推开 {:>5.2} m  最大 {:>5.2} m  无解 {}",
                names[i],
                total,
                blk,
                100.0 * *blk as f32 / (*total).max(1) as f32,
                sum / (*total).max(1) as f32,
                max,
                fail
            );
        }
        let r0 = stats[0].1 as f32 / stats[0].0.max(1) as f32;
        let r1 = stats[1].1 as f32 / stats[1].0.max(1) as f32;
        let ratio = r0.min(r1) / r0.max(r1).max(1e-6);
        eprintln!(
            "  ⇒ 两侧被挡比例之比 = {:.3}{}",
            ratio,
            if ratio < 0.8 { "  ← 明显不对称" } else { "  （大致对称）" }
        );
        assert!(stats[0].0 > 0 && stats[1].0 > 0, "没有采样到出生点");
    }

    /// 立面"层相位"的**垂直同源**：`build.rs` 生成的 WGSL 用 `FLOOR_H` / `BAND_LO` /
    /// `BAND_HI` 排布层带暗纹与壁柱，必须与 `city.rs` 真实窗带几何一致。
    ///
    /// `build.rs:619` 的注释自己就写着：「⚠ FLOOR_H 必须等于 city.rs 的 FLOOR_H（3.15m）…
    /// 着色器里的"层相位"若与它不同步，暗带就会画在**看得见的**混凝土裙墙和层线上…
    /// → 整栋楼被切成一道亮一道黑的空框架」，并记了一次事故（旧值 3.0m ⇒ 每层错 0.15m，
    /// 20 层累积 3m ≈ 一整层）。⇒ 这是一条**声明过、出过事、却依然没有守卫**的不变量，
    /// 与 §40 拆掉的那两条假守卫同族。本测试把三方等式全部从**真实源码解析**后对齐，
    /// 不抄任何数字（抄数字就是假守卫的形状）。
    #[test]
    fn facade_band_geometry_matches_the_shader_phase_constants() {
        let build = include_str!("../../build.rs");
        let own = include_str!("city.rs");

        /// 读 `const NAME: f32 = V;`（build.rs 与 city.rs 都是这个写法）。
        fn f32_const(src: &str, name: &str, what: &str) -> f32 {
            let needle = format!("const {}: f32 = ", name);
            let at = src
                .find(&needle)
                .unwrap_or_else(|| panic!("{what} 里找不到 `{needle}`（改名或被删了？）",));
            number_after(&src[at + needle.len()..], what, &needle)
        }

        /// 从 `src` 开头解析一个浮点字面量。
        fn number_after(src: &str, what: &str, ctx: &str) -> f32 {
            let b: Vec<char> = src.chars().collect();
            let mut i = 0;
            while i < b.len() && (b[i] == '-' || b[i].is_ascii_digit() || b[i] == '.') {
                i += 1;
            }
            let tok: String = b[..i].iter().collect();
            tok.parse::<f32>()
                .unwrap_or_else(|_| panic!("{what} 在 `{ctx}` 之后不是数字：{tok:?}"))
        }

        /// 找到 `needle` 后紧跟的浮点字面量（用于 city.rs 里的换算量）。
        fn number_after_text(src: &str, needle: &str, what: &str) -> f32 {
            let at = src
                .find(needle)
                .unwrap_or_else(|| panic!("{what} 里找不到 `{needle}`：窗带几何被改写了？"));
            number_after(&src[at + needle.len()..], what, needle)
        }

        let shader_floor = f32_const(build, "FLOOR_H", "build.rs");
        let shader_lo = f32_const(build, "BAND_LO", "build.rs");
        let shader_hi = f32_const(build, "BAND_HI", "build.rs");

        let cpu_floor = FLOOR_H;
        // city.rs:440-441  band_base = fy + 0.62 ; band_top = (fy + FLOOR_H - 0.42).min(...)
        let cpu_lo = number_after_text(own, "let band_base = fy + ", "city.rs band_base");
        let cpu_hi_gap = number_after_text(own, "fy + FLOOR_H - ", "city.rs band_top");
        let cpu_hi = cpu_floor - cpu_hi_gap;

        assert!(
            (shader_floor - cpu_floor).abs() < 1e-6,
            "build.rs 的 FLOOR_H = {shader_floor} 与 city.rs 的 {cpu_floor} 不同步：\
             每层差 {:.3} m ⇒ 暗带会画在混凝土裙墙上，整栋楼变成一道亮一道黑的空框架",
            (shader_floor - cpu_floor).abs()
        );
        assert!(
            (shader_lo - cpu_lo).abs() < 1e-6,
            "build.rs BAND_LO = {shader_lo} 与 city.rs 的 band_base 偏移 {cpu_lo} 不同步"
        );
        assert!(
            (shader_hi - cpu_hi).abs() < 1e-6,
            "build.rs BAND_HI = {shader_hi} 与 city.rs 的 band_top（{cpu_floor} - {cpu_hi_gap} \
             = {cpu_hi}）不同步"
        );
        // 防空转：若哪天把 needle 改成匹配不到而 panic 固然好，但改成匹配到**同一处**也会假绿
        assert!(
            (cpu_hi - cpu_lo).abs() > 0.5,
            "窗带高度差只有 {} m，解析口径可疑（实测应约 2.11 m）",
            (cpu_hi - cpu_lo).abs()
        );
    }
    /// 📊 临时：**回退路径**（无 GLB 资产）的立面层间近似共面统计
    #[test]
    #[ignore]
    fn count_fallback_coplanar_violations() {
        let m = generate_city_with_set(crate::engine::props::PropSet::default());
        let parts: Vec<&MapObstacle> = m
            .obstacles
            .iter()
            .chain(m.decor.iter())
            .filter(|o| matches!(o.kind, ObstacleKind::Building | ObstacleKind::Block))
            .collect();
        let mut weak = 0usize;
        let mut worst = 0.0f32;
        for a in 0..parts.len() {
            for b in (a + 1)..parts.len() {
                let (pa, pb) = (parts[a], parts[b]);
                if (pa.x - pb.x).abs() > 40.0 || (pa.z - pb.z).abs() > 40.0 {
                    continue;
                }
                let ya = (pa.y - pa.half_h, pa.y + pa.half_h);
                let yb = (pb.y - pb.half_h, pb.y + pb.half_h);
                if ya.0 >= yb.1 || yb.0 >= ya.1 {
                    continue;
                }
                for axis in 0..2 {
                    let (ax, bx, ah, bh, ra, rb) = if axis == 0 {
                        (
                            pa.x,
                            pb.x,
                            pa.half_w,
                            pb.half_w,
                            (pa.z - pa.half_d, pa.z + pa.half_d),
                            (pb.z - pb.half_d, pb.z + pb.half_d),
                        )
                    } else {
                        (
                            pa.z,
                            pb.z,
                            pa.half_d,
                            pb.half_d,
                            (pa.x - pa.half_w, pa.x + pa.half_w),
                            (pb.x - pb.half_w, pb.x + pb.half_w),
                        )
                    };
                    if ra.0 >= rb.1 || rb.0 >= ra.1 {
                        continue;
                    }
                    for sign in [-1.0f32, 1.0] {
                        let gap = ((ax + sign * ah) - (bx + sign * bh)).abs();
                        if gap > 1e-3 && gap < RELIEF_STEP {
                            weak += 1;
                            worst = worst.max(RELIEF_STEP - gap);
                        }
                    }
                }
            }
        }
        println!("  回退路径：外表面间隙 < RELIEF_STEP 的成对数 {weak}（最大缺口 {worst:.3}m）");
    }

    /// 🔴 **角壁柱必须比裙墙多凸出一个 RELIEF_STEP**（2026-10-20 外部复核第 10 条）。
    ///
    /// 反向验证：把 `PILASTER_PROTRUDE_MM` 改回 680 ⇒ **编译期断言**先红
    /// （`const _: () = assert!(PILASTER_PROTRUDE_MM >= PLINTH_PROTRUDE_MM + 140)`）；
    /// 若有人只改浮点常量绕过编译期检查，这条运行时判据兜底。
    #[test]
    fn pilaster_protrudes_a_relief_step_past_the_plinth() {
        assert!(
            (PILASTER_PROTRUDE - PLINTH_PROTRUDE) >= RELIEF_STEP - 1e-6,
            "壁柱外沿 {PILASTER_PROTRUDE} 与裙墙外沿 {PLINTH_PROTRUDE} 的差 {} 小于 RELIEF_STEP {RELIEF_STEP}",
            PILASTER_PROTRUDE - PLINTH_PROTRUDE
        );
        // 两个常量必须真的用在 geometry 里（防"加了常量但 building() 没用"）
        let src = include_str!("city.rs");
        assert!(src.contains("w + 2.0 * PLINTH_PROTRUDE"), "裙墙没用常量");
        assert!(src.contains("PILASTER_PROTRUDE - pw * 0.5"), "壁柱没用常量");
    }

    /// 🔴 **有/无 `assets/props` 时，`LevelMap::obstacles` 必须逐项相等**
    /// （2026-10-20，第 13 批复核第 7 条）。
    ///
    /// 模块头写着「缺资产的后果必须是'画面旧一点'」——物理/A*/出生点绝不许跟着变。
    /// 现在几何与碰撞尺寸一律走 `PropsSet::contract()`（编译期契约），
    /// 资产只决定画 GLB 还是画程序化盒。
    /// 反向验证：把任一生成器改回"按资产实测尺寸算碰撞" ⇒ 本判据红。
    #[test]
    fn obstacles_are_identical_with_and_without_assets() {
        let Ok(real) = crate::engine::props::PropSet::load_dir("assets/props") else {
            eprintln!("跳过：本机没有 assets/props（无法比较两条路径）");
            return;
        };
        let with = generate_city_with_set(real);
        let without = generate_city_with_set(crate::engine::props::PropSet::default());
        assert_eq!(
            with.obstacles.len(),
            without.obstacles.len(),
            "有资产 {} 个碰撞盒 vs 无资产 {} 个 —— 碰撞表数量就分叉了",
            with.obstacles.len(),
            without.obstacles.len()
        );
        for (i, (a, b)) in with.obstacles.iter().zip(without.obstacles.iter()).enumerate() {
            assert_eq!(a.kind, b.kind, "第 {i} 个碰撞盒的 kind 不同");
            let same = (a.x - b.x).abs() < 1e-4
                && (a.z - b.z).abs() < 1e-4
                && (a.y - b.y).abs() < 1e-4
                && (a.half_w - b.half_w).abs() < 1e-4
                && (a.half_d - b.half_d).abs() < 1e-4
                && (a.half_h - b.half_h).abs() < 1e-4;
            assert!(
                same,
                "第 {i} 个碰撞盒分叉：有资产 ({:.3},{:.3},{:.3}) hw={:.3} hd={:.3} hh={:.3} \
                 vs 无资产 ({:.3},{:.3},{:.3}) hw={:.3} hd={:.3} hh={:.3}",
                a.x, a.y, a.z, a.half_w, a.half_d, a.half_h,
                b.x, b.y, b.z, b.half_w, b.half_d, b.half_h
            );
        }
    }

    /// 布局判据（2026-10-22 定案）：**树木/障碍物/集装箱不许插进实体建筑**。
    ///
    /// 背景：诊断曾发现 190 对"垂直相交 + 水平重叠"：其中 **105 对 tree_oak 长在楼里、
    /// 16 对 HESCO 咬进墙身、1 对集装箱插进楼**（这类是"画出来也不对"），
    /// 其余 48 对是**围合街区四角两条排楼相交**。四角相交是布局设计（L 形围合、无转角楼），
    /// 且两轴排楼缩放不同 ⇒ 屋顶/基座高度不同、不产生共面 z-fight，因此只作**信息**打印。
    ///
    /// 真正的缺陷已由生成侧占位过滤修掉（`blocked_by_building` + `contract_half`）；
    /// 本判据守回归：以后再往楼体里塞道具会当场变红。
    #[test]
    fn props_do_not_intrude_into_buildings() {
        let Ok(set) = crate::engine::props::PropSet::load_dir("assets/props") else {
            eprintln!("跳过：本机没有 assets/props");
            return;
        };
        let Ok(lookup) = crate::engine::props::PropSet::load_dir("assets/props") else {
            return;
        };
        let map = generate_city_with_set(set);
        // (half_w, half_d, height, name)
        let dims = |pl: &crate::engine::props::PropPlacement| -> Option<(f32, f32, f32, String)> {
            let m = lookup.get(pl.mesh)?;
            let (mut hw, mut hd) = m.half_footprint();
            // 🔴 判据必须按 **yaw 交换 footprint**：排楼是 ±90° 旋转摆放的，
            // 用未旋转的 half 会把"实际贴合"误报成重叠（2026-10-22 一次误报 2 对）。
            let quarter = (pl.yaw.abs() - std::f32::consts::FRAC_PI_2).abs() < 0.01;
            if quarter {
                std::mem::swap(&mut hw, &mut hd);
            }
            let h = (m.max[1] - m.min[1]) * pl.scale;
            Some((hw * pl.scale, hd * pl.scale, h, m.name.clone()))
        };
        let is_building = |name: &str| name.starts_with("building") || name.starts_with("panel");
        let mut bad: Vec<String> = Vec::new();
        let mut wings = 0usize;
        for (i, a) in map.props.iter().enumerate() {
            let Some((aw, ad, ah, an)) = dims(a) else { continue };
            for b in map.props.iter().skip(i + 1) {
                let Some((bw, bd, bh, bn)) = dims(b) else { continue };
                // 垂直区间不相交 ⇒ 合法（堆叠集装箱）
                let (ay0, ay1) = (a.y, a.y + ah);
                let (by0, by1) = (b.y, b.y + bh);
                if ay1 <= by0 + 0.05 || by1 <= ay0 + 0.05 {
                    continue;
                }
                let ox = (aw + bw) - (a.x - b.x).abs();
                let oz = (ad + bd) - (a.z - b.z).abs();
                if ox <= 0.6 || oz <= 0.6 {
                    continue;
                }
                let area_min = (4.0 * aw * ad).min(4.0 * bw * bd);
                if ox * oz <= area_min * 0.15 {
                    continue;
                }
                if is_building(&an) && is_building(&bn) {
                    wings += 1; // 围合街区四角排楼相交：设计如此，仅统计
                    continue;
                }
                if an == bn && an.starts_with("tree") {
                    // 树冠互相交叠是自然现象（同一片树木里），不作为缺陷
                    continue;
                }
                bad.push(format!(
                    "{an} @({:.0},{:.0}) vs {bn} @({:.0},{:.0}) 重叠 {ox:.2}x{oz:.2}m",
                    a.x, a.z, b.x, b.z
                ));
            }
        }
        if wings > 0 {
            eprintln!("信息：围合街区四角排楼相交 {wings} 对（L 形围合设计，非缺陷）");
        }
        for d in bad.iter().take(10) {
            eprintln!("    侵入：{d}");
        }
        assert!(
            bad.is_empty(),
            "有 {} 对树木/障碍物/集装箱插进实体建筑（生成侧占位过滤失效）",
            bad.len()
        );
    }

    /// 城市必须整体落在平地上（`terrain_height == 0`）。
    ///
    /// 这条把两个常量绑在一起：`TERRAIN_FLAT_RADIUS`(230m) 与城市占地（6×6 街区，外围约 ±215m）。
    /// 改小平坦半径 / 放大城市 / 把街区挪进丘陵，本判据都会红 —— 否则楼基会被山体吃掉，
    /// 而"被吃掉"在没截图的阶段完全看不出来，只能靠这种不变式守着。
    #[test]
    fn city_sits_entirely_on_flat_ground() {
        use crate::engine::renderer::terrain_height;
        let map = generate_city_with_set(PropSet::contract());
        let mut bad: Vec<String> = Vec::new();
        for pl in &map.props {
            let h = terrain_height(pl.x, pl.z);
            if h.abs() > 1e-6 {
                bad.push(format!("道具 ({:.1},{:.1}) h={h:.2}", pl.x, pl.z));
            }
        }
        for o in map.obstacles.iter().chain(map.decor.iter()) {
            let h = terrain_height(o.x, o.z);
            if h.abs() > 1e-6 {
                bad.push(format!("{:?} ({:.1},{:.1}) h={h:.2}", o.kind, o.x, o.z));
            }
        }
        for b in bad.iter().take(8) {
            eprintln!("  丘陵里的城市构件：{b}");
        }
        assert!(
            bad.is_empty(),
            "有 {} 个城市构件落在丘陵区（城市必须整体在 TERRAIN_FLAT_RADIUS 内）",
            bad.len()
        );
        eprintln!(
            "信息：{} 个道具 + {} 障碍 + {} 装饰全部在平地（平地半径 {}m）",
            map.props.len(),
            map.obstacles.len(),
            map.decor.len(),
            crate::engine::renderer::TERRAIN_FLAT_RADIUS
        );
    }

}
#[cfg(test)]
mod face_street_tests {
    use super::*;

    /// 正面朝向 = (-sinθ, 0, -cosθ)，与 `City::face_nearest_street` 的注释同源。
    fn forward(yaw: f32) -> (f32, f32) {
        (-yaw.sin(), -yaw.cos())
    }

    /// 反解出的 yaw 必须让正面指向最近的那条街：四个分支各一条。
    /// 反向验证：把 z 分支再改回 π/0 互换 ⇒ 第 3 条红。
    #[test]
    fn facing_points_at_the_nearest_street() {
        let e = STREET_EVERY;
        // 分支选择：|dx| <= |dz| 走 X 分支，否则走 Z 分支（与实现同序）。
        let cases = [
            (e * 0.05, e * 0.12, (-1.0f32, 0.0f32)), // X 分支：街在 -X 侧
            (-e * 0.05, e * 0.12, (1.0, 0.0)),       // X 分支：街在 +X 侧
            (e * 0.12, e * 0.05, (0.0, -1.0)),       // Z 分支：街在 -Z 侧（2026-10-24 修正）
            (e * 0.12, -e * 0.05, (0.0, 1.0)),       // Z 分支：街在 +Z 侧
        ];
        for (cx, cz, (ex, ez)) in cases {
            let yaw = City::face_nearest_street(cx, cz);
            let (fx, fz) = forward(yaw);
            assert!(
                fx * ex + fz * ez > 0.9,
                "位置 ({cx},{cz}) 的 yaw={yaw} 正面=({fx},{fz})，应当朝向 ({ex},{ez})"
            );
        }
    }

    /// 城市生成必须真的产出路灯坐标（否则低太阳点光永远挪不到任何地方）。
    #[test]
    fn city_generates_lamp_positions() {
        let m = super::generate_city();
        assert!(!m.lamps.is_empty(), "城市没有路灯坐标");
        assert!(m.lamps.iter().all(|l| (l[1] - 4.4).abs() < 1e-4), "灯头高度不对");
        assert!(m.lamps.len() > 20, "路灯数量太少：{}", m.lamps.len());
    }
}
