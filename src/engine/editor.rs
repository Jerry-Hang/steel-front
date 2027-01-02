//! 编辑器壳第一步：场景树面板（引擎化 P3b，见 `docs/ENGINE-PLAN.md`）。
//!
//! 用**仓库自己的** immediate-mode quad + 点阵文本管线（`ui.rs`），不引入 egui ——
//! 不新增第三方依赖是硬红线，而 HUD 这条路径已经能画框、画字、支持缩放，够做第一版面板。
//!
//! 现状（P3b/P3h/P3i 起）：场景树 + 检视面板，已含：
//! - 过滤（`F` / `editor.filter`）与滚动（`clamp_scroll` / `tree_window`）；
//! - 多选（Ctrl 加选 / `scene.select_many`）与数值编辑（`InspectorNumericEdit`）；
//! - gizmo 点选与拖拽/旋转/缩放（`EditorDrag`）、撤销重做、`Home` 对准选中。
//! 绘制复用 `ui.rs` 的 quad + 点阵文本（不引 egui）。

use crate::engine::scene::{EntityId, Scene};
use crate::ui::{Color, Quad, Rect};

/// 面板宽度（设计像素，乘 `ui_scale` 后生效）。
const PANEL_W: f32 = 320.0;
/// 面板内边距。
const PAD: f32 = 10.0;
/// 面板**内容区**宽度（逻辑像素）：绘制与资产表头/提示的宽度判定共用这一份。
pub const ASSET_PANEL_INNER_W: f32 = PANEL_W - PAD * 2.0;
/// 行高。
const ROW_H: f32 = 18.0;
/// 每行最多显示多少个实体（超出显示剩余条数）。
const MAX_ROWS: usize = 16;

/// 面板配色（与 HUD 的深色半透明一致，选中用青色靠拢本仓 HUD 强调色）。
const BG: Color = Color::new(0.05, 0.06, 0.09, 0.82);
const ROW_SEL: Color = Color::new(0.10, 0.30, 0.38, 0.95);
const BTN_BG: Color = Color::new(0.14, 0.22, 0.30, 0.95);
const HEAD: Color = Color::new(0.55, 0.85, 1.0, 1.0);
const BODY: Color = Color::new(0.78, 0.80, 0.84, 1.0);
const DIM: Color = Color::new(0.55, 0.57, 0.62, 1.0);

/// 场景树标题行右侧的按键提示文案（单一真源，纯函数便于判据）。
///
/// 三组键与 `key_action_with_mods` 一一对应：TAB 循环 gizmo 模式 / F 切换树过滤 / Del 删除选中。
/// ⚠ 改文案必须同时过 `editor_title_hint_fits_and_names_its_keys` 的宽度断言（面板 320 逻辑像素）。
pub fn editor_hint_text() -> &'static str {
    "TAB模式 F过滤 Del删"
}

/// 按键提示的 x 坐标：紧跟「场景树」标题之后。
/// 放不下（越出面板右边界）返回 0.0，调用方据此跳过绘制。
pub fn title_hint_x(screen_w: f32, ui_scale: f32) -> f32 {
    let s = ui_scale;
    let w = PANEL_W * s;
    let x = (screen_w - w).max(0.0);
    let text_scale = 2.0 * s;
    let x0 = x + PAD * s + crate::ui::text_width("场景树", text_scale) + 10.0 * s;
    let right = x + w - PAD * s;
    if x0 + crate::ui::text_width(editor_hint_text(), text_scale) <= right {
        x0
    } else {
        0.0
    }
}

/// 生成场景树面板的 quad。返回的列表直接 append 到 HUD quad 里。
///
/// `ui_scale` 与 HUD 同源（`HudState::ui_scale()`），保证 720p/1600p 下比例一致。
#[cfg(test)]
pub fn panel_quads(
    scene: &Scene,
    selection: Option<EntityId>,
    filter: TreeFilter,
    scroll: usize,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
) -> Vec<Quad> {
    let single: [EntityId; 1];
    let slice: &[EntityId] = match selection {
        Some(id) => {
            single = [id];
            &single
        }
        None => &[],
    };
    panel_quads_multi(scene, slice, filter, scroll, screen_w, screen_h, ui_scale)
}

/// 切换或替换编辑器的多选集合（纯函数：`Ctrl` 加选点击场景树或视口实体共用）。
pub fn toggle_or_set_selection(
    current: &mut Vec<EntityId>,
    hit: Option<EntityId>,
    additive: bool,
) -> Option<EntityId> {
    if !additive {
        current.clear();
        if let Some(id) = hit {
            current.push(id);
        }
        return hit;
    }
    if let Some(id) = hit {
        if let Some(pos) = current.iter().position(|x| *x == id) {
            current.remove(pos);
        } else {
            current.push(id);
        }
    }
    current.last().copied()
}

/// 支持多选高亮的场景树与检视面板 quad 生成（与单选共用同一份排版）。
#[cfg(test)]
pub fn panel_quads_multi(
    scene: &Scene,
    selections: &[EntityId],
    filter: TreeFilter,
    scroll: usize,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
) -> Vec<Quad> {
    panel_quads_with_edit(
        scene,
        selections,
        filter,
        scroll,
        screen_w,
        screen_h,
        ui_scale,
        None,
    )
}

/// 完整版场景树 + 检视面板 quad 生成（可附带数值直接输入状态）。
#[cfg(test)]
pub fn panel_quads_with_edit(
    scene: &Scene,
    selections: &[EntityId],
    filter: TreeFilter,
    scroll: usize,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
    num_edit: Option<&InspectorNumericEdit>,
) -> Vec<Quad> {
    panel_quads_with_stats(
        scene,
        selections,
        filter,
        scroll,
        screen_w,
        screen_h,
        ui_scale,
        num_edit,
        None,
    )
}

/// 完整版场景树 + 检视面板 quad 生成（兼容旧调用；生产走 `panel_quads_with_stats_and_rows`）。
#[cfg(test)]
pub fn panel_quads_with_stats(
    scene: &Scene,
    selections: &[EntityId],
    filter: TreeFilter,
    scroll: usize,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
    num_edit: Option<&InspectorNumericEdit>,
    stats: Option<&crate::engine::scene::SceneStats>,
) -> Vec<Quad> {
    panel_quads_with_stats_and_rows(
        scene, selections, filter, scroll, screen_w, screen_h, ui_scale, num_edit, stats, &[],
    )
}

/// 同 [`panel_quads_with_stats`]，但把插件扩展行（`PluginRegistry::editor_rows`）追加到检视行之后。
pub fn panel_quads_with_stats_and_rows(
    scene: &Scene,
    selections: &[EntityId],
    filter: TreeFilter,
    scroll: usize,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
    num_edit: Option<&InspectorNumericEdit>,
    stats: Option<&crate::engine::scene::SceneStats>,
    extra_rows: &[String],
) -> Vec<Quad> {
    let primary = selections.first().copied();
    let mut q = Vec::new();
    let s = ui_scale;
    let w = PANEL_W * s;
    let x = (screen_w - w).max(0.0);
    let h = screen_h;
    // 第 56 批（E3 布局）：检视块先算出来（行数 / 顶端）⇒ 树窗口只画它上面的部分，
    // 否则 16 行树会盖到检视块上（选中可编辑实体 + 底部 18 按钮时最明显）。
    let lines = inspector_lines_with_edit_and_extra(scene, primary, num_edit, extra_rows);
    let stats_val = stats
        .copied()
        .unwrap_or_else(|| crate::engine::scene::SceneStats::from_scene(scene));
    let stat_lines = inspector_stats_lines(&stats_val);
    let can_edit_mat = primary
        .is_some_and(|id| scene.is_alive(id) && !scene.is_readonly(id));
    let total_lines = lines.len() + stat_lines.len();
    let raw_base_y = inspector_block_base_y(h, s, total_lines, primary.is_some(), can_edit_mat);
    let max_rows = tree_visible_rows(h, s, total_lines, primary.is_some(), can_edit_mat);
    // 第 62 批（E3 布局）：小窗口放不下树行时树不画（不盖检视块/标题），检视块从树顶开始排。
    let base_y = if max_rows == 0 { tree_rows_top(s) } else { raw_base_y };
    q.push(Quad::new(Rect::new(x, 0.0, w, h), BG));
    // 顶部标题
    let mut y = PAD * s;
    let text_scale = 2.0 * s;
    crate::ui::render_text("场景树", x + PAD * s, y, HEAD, text_scale, &mut q);
    // 第 47 批（E3 编辑器提示）：标题行右侧常驻按键提示（放不下就不画，见 title_hint_x）。
    let hint = editor_hint_text();
    let hint_x = title_hint_x(screen_w, s);
    if hint_x > 0.0 {
        crate::ui::render_text(hint, hint_x, y, DIM, text_scale, &mut q);
    }
    y += ROW_H * s + 2.0 * s;
    // 第 79 批（E3 编辑器提示）：表头走 `tree_header_text`（过滤口径下显示匹配/总数）。
    let header = tree_header_text(scene, filter, selections);
    crate::ui::render_text(
        &header,
        x + PAD * s,
        y,
        DIM,
        text_scale,
        &mut q,
    );
    // 分隔线（用一条很扁的 quad）
    q.push(Quad::new(
        Rect::new(x + PAD * s, y + ROW_H * s + 4.0 * s, w - PAD * 2.0 * s, 1.0 * s),
        DIM,
    ));
    // 🔴 行起点来自 `tree_rows_top`（与命中判定同一份加法）
    y = tree_rows_top(s);

    // 🔴 行序来自 `tree_rows`（与命中判定同一份）
    let rows = tree_rows(scene, filter);
    let total = rows.len();
    let win = if max_rows == 0 {
        0..0
    } else {
        tree_window_n(scroll, total, max_rows)
    };
    let first = win.start;
    let (wstart, wend) = (win.start, win.end);
    for id in rows[wstart..wend].iter().copied() {
        let Ok(local) = scene.local(id) else {
            continue;
        };
        let is_sel = selections.contains(&id);
        if is_sel {
            q.push(Quad::new(
                Rect::new(x + 2.0 * s, y - 3.0 * s, w - 4.0 * s, ROW_H * s),
                ROW_SEL,
            ));
        }
        let t = scene
            .world_matrix(id)
            .map(|m| m.w_axis.truncate())
            .unwrap_or(local.translation);
        let pfx = match scene.parent(id) {
            Ok(Some(p)) => format!("#{}->#{}", scene.index_of(id), scene.index_of(p)),
            _ => format!("#{}", scene.index_of(id)),
        };
        let line = format!("{pfx} {:.1} {:.1} {:.1}", t.x, t.y, t.z);
        crate::ui::render_text(
            &line,
            x + PAD * s,
            y,
            if is_sel { Color::WHITE } else { BODY },
            text_scale,
            &mut q,
        );
        y += ROW_H * s;
    }
    // 滚动提示：上面还有 / 下面还有（两个方向都要说，否则用户不知道能往上翻）
    if first > 0 {
        crate::ui::render_text(
            &format!("↑ 上面还有 {first} 个"),
            x + PAD * s,
            tree_rows_top(s) - ROW_H * s,
            DIM,
            text_scale,
            &mut q,
        );
    }
    if max_rows > 0 && total > wend {
        crate::ui::render_text(
            &format!("↓ 下面还有 {} 个", total - wend),
            x + PAD * s,
            y,
            DIM,
            text_scale,
            &mut q,
        );
    }
    // 底部：检视块（行 / 统计 / 顶端已在上方与 `tree_visible_rows` 同源算好）
    let line_step = if primary.is_some() { 16.0 * s } else { ROW_H * s };
    for (i, line) in lines.iter().enumerate() {
        crate::ui::render_text(
            line,
            x + PAD * s,
            base_y + i as f32 * line_step,
            if i == 0 { HEAD } else { BODY },
            text_scale,
            &mut q,
        );
    }
    for (k, sline) in stat_lines.iter().enumerate() {
        crate::ui::render_text(
            sline,
            x + PAD * s,
            base_y + (lines.len() + k) as f32 * line_step,
            HEAD,
            text_scale,
            &mut q,
        );
    }
    if can_edit_mat {
        let tint = primary
            .and_then(|id| scene.tint_of(id).ok())
            .unwrap_or(crate::engine::scene::DEFAULT_TINT);
        for (kind, r, label) in inspector_buttons_layout(screen_w, screen_h, s) {
            let bg = match kind {
                InspectorButton::CycleTint => Color::new(tint[0], tint[1], tint[2], 0.85),
                _ => BTN_BG,
            };
            let fg = match kind {
                InspectorButton::CycleTint
                    if (tint[0] * 0.3 + tint[1] * 0.59 + tint[2] * 0.11) > 0.6 =>
                {
                    Color::new(0.05, 0.06, 0.09, 1.0)
                }
                _ => Color::WHITE,
            };
            q.push(Quad::new(r, bg));
            crate::ui::render_text(
                label,
                r.x + 6.0 * s,
                r.y + 2.0 * s,
                fg,
                text_scale,
                &mut q,
            );
        }
    }
    q
}





/// 「对准选中实体」的相机参数：返回 `(eye, yaw, pitch)`。
///
/// 语义（与 Unity 的 F 相同）：**保持当前视线方向**，把相机退到实体后方 `dist` 米，
/// 并调整俯仰让实体落在屏幕正中。
///
/// 为什么保持方向而不是"从正上方看"：编辑器里连续对准多个实体时，
/// 方向突然改变会让人失去方位感；保持方向就像"沿着视线走近"。
pub fn focus_params(
    target: glam::Vec3,
    view: &crate::engine::gizmo::ViewInfo,
    dist: f32,
) -> (glam::Vec3, f32, f32) {
    let dist = dist.max(0.1);
    // 方向取当前视线（水平分量 + 垂直分量都保留），退化时朝 -Z 看
    let f = if view.forward.length_squared() > 1e-6 {
        view.forward.normalize()
    } else {
        glam::Vec3::new(0.0, 0.0, -1.0)
    };
    let eye = target - f * dist;
    // 由方向反解 yaw/pitch：引擎约定 forward = (-sin yaw, 0, -cos yaw)，
    // 正的 pitch = 低头（见 AGENTS 铁律 C）。
    let yaw = (-f.x).atan2(-f.z);
    let pitch = f.y.asin().clamp(-1.5, 1.5);
    (eye, yaw, pitch)
}

/// 场景树的过滤口径。
///
/// 为什么需要它：NPC 镜像进场景之后有 200+ 个实体，而树只显示 `MAX_ROWS` 行 ——
/// 默认看到的前 16 行全是不可编辑的镜像，**自己刚放的东西根本看不见**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeFilter {
    /// 全部实体（含只读镜像）。
    All,
    /// 只显示可编辑的（默认）：编辑器的工作对象。
    Editable,
}

impl TreeFilter {
    pub fn parse(s: &str) -> Option<TreeFilter> {
        match s.to_ascii_lowercase().as_str() {
            "all" | "全部" => Some(TreeFilter::All),
            "editable" | "可编辑" => Some(TreeFilter::Editable),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            TreeFilter::All => "all",
            TreeFilter::Editable => "editable",
        }
    }

    /// 循环切换（`F` 键用）。
    pub fn next(self) -> TreeFilter {
        match self {
            TreeFilter::All => TreeFilter::Editable,
            TreeFilter::Editable => TreeFilter::All,
        }
    }
}


/// 场景树的滚动窗口：返回**合法**的起始行（0 ≤ 起始 ≤ `总行数 - MAX_ROWS`）。
///
/// 🔴 夹紧是必须的：过滤口径一变（比如从 257 条切到 2 条），旧的起始行会指向虚空，
/// 面板会**空着**，而用户以为"实体都没了"。窗口函数自己负责夹，不靠调用方记得。
#[cfg(test)]
pub fn clamp_scroll(offset: usize, rows: usize) -> usize {
    clamp_scroll_n(offset, rows, MAX_ROWS)
}

/// 带显式窗口行数的夹取（第 56 批：可见行数要随检视块高度变化，不能再固定 `MAX_ROWS`）。
pub fn clamp_scroll_n(offset: usize, rows: usize, max_rows: usize) -> usize {
    let max_off = rows.saturating_sub(max_rows.max(1));
    offset.min(max_off)
}

/// 当前可见的行区间（半开区间）。
#[cfg(test)]
pub fn tree_window(offset: usize, rows: usize) -> std::ops::Range<usize> {
    tree_window_n(offset, rows, MAX_ROWS)
}

/// 带显式窗口行数的滚动窗口（与 `clamp_scroll_n` 同一份夹取）。
pub fn tree_window_n(offset: usize, rows: usize, max_rows: usize) -> std::ops::Range<usize> {
    let max_rows = max_rows.max(1);
    let off = clamp_scroll_n(offset, rows, max_rows);
    let end = (off + max_rows).min(rows);
    off..end
}

/// 场景树要显示的实体（**顺序即行序**）。
///
/// 🔴 这是"显示哪些、什么顺序"的**唯一来源**：绘制、命中判定、点击选中都调它。
/// 分开写的话，过滤一改就会出现"点第 3 行选中第 5 个"——
/// 而且因为两边各自都"看起来对"，极难定位。
pub fn tree_rows(scene: &Scene, filter: TreeFilter) -> Vec<EntityId> {
    scene
        .iter_alive()
        .filter(|(id, _)| match filter {
            TreeFilter::All => true,
            TreeFilter::Editable => !scene.is_readonly(*id),
        })
        .map(|(id, _)| id)
        .collect()
}

/// **场景树键盘导航**（第 29 批）：在**当前过滤后的可见行**里按 `delta`（±1）移动选中，两端回绕；
/// 没选中（或选中已不在可见行里）时：向下选第一行、向上选最后一行；空列表保持 None。
///
/// 行序取自 `tree_rows`（与绘制/命中同一份）—— 不再各写一份"下一行是谁"。
pub fn step_tree_selection(
    rows: &[EntityId],
    current: Option<EntityId>,
    delta: isize,
) -> Option<EntityId> {
    if rows.is_empty() {
        return None;
    }
    let n = rows.len() as isize;
    let base = current.and_then(|c| rows.iter().position(|&r| r == c));
    let mut idx = match base {
        Some(i) => i as isize + delta,
        None if delta >= 0 => 0,
        None => n - 1,
    };
    if true { // tree_nav_wrap
        idx = idx.rem_euclid(n);
    } else {
        idx = idx.clamp(0, n - 1);
    }
    Some(rows[idx as usize])
}

/// 键盘导航后让选中行滚进视窗：返回**夹紧后**的新滚动起点（`clamp_scroll` 同一份夹紧）。
#[cfg(test)]
pub fn scroll_to_row(offset: usize, row: usize, rows: usize) -> usize {
    scroll_to_row_n(offset, row, rows, MAX_ROWS)
}

/// 带显式窗口行数的滚动跟随（第 56 批；与 `scroll_to_row` 同一语义）。
pub fn scroll_to_row_n(offset: usize, row: usize, rows: usize, max_rows: usize) -> usize {
    let max_rows = max_rows.max(1);
    if row < offset {
        clamp_scroll_n(row, rows, max_rows)
    } else if row >= offset + max_rows {
        clamp_scroll_n(row + 1 - max_rows, rows, max_rows)
    } else {
        clamp_scroll_n(offset, rows, max_rows)
    }
}


/// 光标是否落在右侧面板的横向范围内（滚轮要不要滚树，就看它）。
///
/// 暴露**判断**而不是**常量**：常量一旦被调用方拿去自己算，就又出现"四处各写一份加法"。
pub fn cursor_in_panel(screen_w: f32, ui_scale: f32, px: f32) -> bool {
    let w = PANEL_W * ui_scale;
    let x = (screen_w - w).max(0.0);
    px >= x
}

/// 场景树里**第一行**的从上往下的起点（标题 + 实体数 + 分隔线之后）。
///
/// 与 `panel_quads` 里的排版必须一致 —— 所以两边都调这个函数，而不是各写一遍加法。
pub fn tree_rows_top(ui_scale: f32) -> f32 {
    let s = ui_scale;
    // 标题 1 行 + 实体数 1 行 + 分隔线
    PAD * s + ROW_H * s + 2.0 * s + ROW_H * s + 4.0 * s + 6.0 * s
}

/// 点在场景树上命中**第几个实体**（按 `iter_alive` 的顺序；超出 `MAX_ROWS` 或点在面板外返回 `None`）。
///
/// 用途与资产面板同一个道理：布局与命中必须共用一份，否则"点 A 选中 B"。
pub fn tree_row_at(
    screen_w: f32,
    screen_h: f32,
    rows: usize,
    max_rows: usize,
    ui_scale: f32,
    px: f32,
    py: f32,
) -> Option<usize> {
    let s = ui_scale;
    let w = PANEL_W * s;
    let x = (screen_w - w).max(0.0);
    if px < x || px > x + w || py < 0.0 || py > screen_h {
        return None;
    }
    let top = tree_rows_top(s);
    if py < top {
        return None;
    }
    let row = ((py - top) / (ROW_H * s)).floor();
    if row < 0.0 {
        return None;
    }
    let row = row as usize;
    if row >= rows.min(max_rows) {
        return None;
    }
    Some(row)
}

/// 场景树滚动跟随：选中项在窗口外时把 `tree_scroll` 挪到能看见它的位置
/// （选中行不在 `rows` 里 = 只按 `rows` 长度夹住 offset，保持原位）。
///
/// 第 53 批（E3）：AIPC 选中命令不经过编辑器按键分支，旧实现 `tree_scroll` 只在
/// ↑/↓ 与滚轮里更新 ⇒ 选中窗口外的实体时面板不动，看起来像没选中。
pub fn reveal_tree_selection(
    offset: usize,
    rows: &[EntityId],
    selection: Option<EntityId>,
    max_rows: usize,
) -> usize {
    let Some(id) = selection else {
        return clamp_scroll_n(offset, rows.len(), max_rows);
    };
    match rows.iter().position(|&r| r == id) {
        Some(pos) => scroll_to_row_n(offset, pos, rows.len(), max_rows),
        None => clamp_scroll_n(offset, rows.len(), max_rows),
    }
}

/// 检视块顶端 y（与绘制同源）：`total_lines` = 检视行 + 2 行场景统计。
///
/// 第 56 批（E3 布局）：可编辑选中时底部 18 个按钮占 6 行（`btn_reserve`），
/// 检视行用 16px 行距 ⇒ 检视块会往上长；场景树可见行数必须从它顶上方算，不能再写死 `MAX_ROWS`。
pub fn inspector_block_base_y(
    screen_h: f32,
    ui_scale: f32,
    total_lines: usize,
    has_selection: bool,
    can_edit_mat: bool,
) -> f32 {
    let s = ui_scale;
    let btn_reserve = if can_edit_mat {
        (ROW_H * 6.0 + 36.0) * s
    } else {
        0.0
    };
    let line_step = if has_selection { 16.0 * s } else { ROW_H * s };
    let bottom_y = screen_h - ROW_H * 1.5 * s - btn_reserve;
    bottom_y - total_lines.saturating_sub(1) as f32 * line_step
}

/// 编辑器面板缩放（第 63 批）：HUD 的 `ui_scale` 下限为 1.0（按 800 高设计），窗口高度
/// 低于 553 时编辑器面板（1 行树 + 1 行提示 + 19 行检视块 + 底部 18 按钮）会互相覆盖；
/// 这里按 `screen_h / 553` 等比缩小，预设分辨率（≥720 高）维持原 HUD 缩放不变。
pub fn editor_ui_scale(hud_scale: f32, screen_w: f32, screen_h: f32) -> f32 {
    // 第 72 批（E3 布局）：宽度也要夹（`PANEL_W*s` 不能越出窗口）；高度仍按 553 设计高。
    // 第 76 批：下限从 0.25 降到 0.05——窗口高度 < 138（553*0.25）时 0.25 地板会让检视块
    // 顶到按钮上；0.05 让高度因子一直生效到约 28px 高，同时挡住 0 尺寸窗口的除零。
    let by_h = screen_h / 553.0;
    let by_w = screen_w / PANEL_W;
    hud_scale.min(by_h.min(by_w).max(0.05))
}

/// 场景树可见行数（第 56 批）：树顶到检视块顶之间能放下的行数，再让出 1 行给
/// 「↓ 下面还有」提示；上限 `MAX_ROWS`。绘制、命中、滚动都吃这一份。
/// 第 62 批：连 1 行 + 提示行都放不下（`fit < 2`）时返回 **0**（树不画、行点不中）。
pub fn tree_visible_rows(
    screen_h: f32,
    ui_scale: f32,
    total_inspector_lines: usize,
    has_selection: bool,
    can_edit_mat: bool,
) -> usize {
    let s = ui_scale;
    let top = tree_rows_top(s);
    let base_y =
        inspector_block_base_y(screen_h, s, total_inspector_lines, has_selection, can_edit_mat);
    // +1e-3：恰好在「1 行树 + 提示行」边界时浮点误差会把 fit 算成 1.9999（误判为 0 行）。
    let fit = ((base_y - top) / (ROW_H * s) + 1e-3).floor();
    if fit < 2.0 { return 0; }
    ((fit as usize) - 1).min(MAX_ROWS)
}

/// 第 80 批（E3 撤销/存盘）：交互拖拽的撤销提交——`before` 是开始拖拽前的场景文本，
/// `after` 是松手时的文本；没变 / 没有快照都不记（空拖不占一步），确有变化才 `record(before)`。
/// 返回是否记了一步。与 `run_command` 的整份文本快照撤销同一套格式。
pub fn record_drag_undo(
    undo: &mut crate::engine::undo::UndoStack,
    before: Option<String>,
    after: &str,
) -> bool {
    let Some(before) = before else {
        return false;
    };
    if before == after {
        return false;
    }
    undo.record(before);
    true
}

/// 场景树表头（第 79 批）：不过滤时 `实体 <总数> (all)`；过滤口径下显示
/// `实体 <匹配>/<总数> (<口径>)`（否则用户只看到过滤后的部分行、表头却报全体总数，分不清）。
/// 多选时末尾追加 ` 选<N>`。绘制与判据共用这一份。
pub fn tree_header_text(scene: &Scene, filter: TreeFilter, selections: &[EntityId]) -> String {
    let total = scene.len();
    let matched = tree_rows(scene, filter).len();
    let body = if filter == TreeFilter::All {
        format!("实体 {total} ({})", filter.name())
    } else {
        format!("实体 {matched}/{total} ({})", filter.name())
    };
    if selections.len() > 1 {
        format!("{body} 选{}", selections.len())
    } else {
        body
    }
}

/// 光标是否落在资产面板矩形内（滚轮在资产面板上翻屏用；与点击/绘制共用 `asset_panel_rect`）。
pub fn cursor_in_asset_panel(
    screen_w: f32,
    screen_h: f32,
    line_count: usize,
    ui_scale: f32,
    px: f32,
    py: f32,
) -> bool {
    let r = asset_panel_rect(screen_w, screen_h, line_count, ui_scale);
    r.w > 0.0 && px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h
}

/// 资产面板翻屏（编辑态 `PageUp` / `PageDown` 路由到这里；`delta < 0` 上一屏，否则下一屏）。
///
/// 返回翻完后的屏号。循环/空表语义在 `AssetBrowser` 里（末屏下一屏回第一屏、空表停在 0 屏）。
pub fn step_asset_page(
    browser: &mut crate::engine::asset_browser::AssetBrowser,
    delta: isize,
) -> usize {
    if delta < 0 {
        browser.prev_page();
    } else {
        browser.next_page();
    }
    browser.page()
}

/// 资产面板的矩形（纯函数：绘制与命中判定**共用这一份布局**）。
///
/// 分开写的后果很具体：改了绘制里的一个偏移，命中判定还按旧偏移算 ⇒
/// "点上去没反应"或"点 A 选中 B"，而且看起来像鼠标事件没接上。
pub fn asset_panel_rect(screen_w: f32, screen_h: f32, line_count: usize, ui_scale: f32) -> Rect {
    let s = ui_scale;
    let full = PANEL_W * s;
    // 第 64 批（E3 布局）：窄窗口放不下完整宽（2×面板宽 + 间距）时整块让位（宽 0，不画/不命中），
    // 不再压到右侧面板上。正常宽度位置与旧布局逐位一致。
    let right_limit = (screen_w - full).max(0.0) - PAD * s;
    let w = if right_limit >= full { full } else { 0.0 };
    let x = if w > 0.0 { right_limit - full } else { 0.0 };
    let h = line_count as f32 * ROW_H * s + PAD * 2.0 * s;
    let y0 = (screen_h - h - PAD * s).max(0.0);
    Rect::new(x, y0, w, h)
}

/// 点击落在资产面板的**第几条资产**上（0 = 首条；点表头或面板外返回 `None`）。
///
/// `line_count` 是 `panel_lines()` 的长度（含表头）；第 0 行是表头 ⇒ 不算资产。
pub fn asset_row_at(
    screen_w: f32,
    screen_h: f32,
    line_count: usize,
    ui_scale: f32,
    px: f32,
    py: f32,
) -> Option<usize> {
    if line_count < 2 {
        // 只有表头 = 没有资产可点
        return None;
    }
    let r = asset_panel_rect(screen_w, screen_h, line_count, ui_scale);
    if r.w <= 0.0 {
        return None;
    }
    if px < r.x || px > r.x + r.w || py < r.y || py > r.y + r.h {
        return None;
    }
    let s = ui_scale;
    let row = ((py - r.y - PAD * s) / (ROW_H * s)).floor();
    if row < 0.0 {
        return None;
    }
    let row = row as usize;
    // 第 0 行是表头
    if row == 0 || row >= line_count {
        return None;
    }
    Some(row - 1)
}

/// 把资产列表的文字画到面板**左侧下部**（与右侧场景树分开，两块互不遮挡）。
///
/// 传 `lines` 而不是 `&AssetBrowser`：绘制层不该知道列表内部结构，
/// 这样判据测 `panel_lines`、绘制只负责摆位置，两边不会互相绑死。
pub fn append_asset_lines(
    lines: Vec<String>,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
    q: &mut Vec<Quad>,
) {
    if lines.is_empty() {
        return;
    }
    let s = ui_scale;
    let text_scale = 2.0 * s;
    // 🔴 布局来自 `asset_panel_rect`（与命中判定同一份）
    let r = asset_panel_rect(screen_w, screen_h, lines.len(), ui_scale);
    if r.w <= 0.0 {
        return;
    }
    let (x, y0) = (r.x, r.y);
    // 半透明底：压在场景上要能读清字
    q.push(Quad::new(r, BG));
    for (i, line) in lines.iter().enumerate() {
        crate::ui::render_text(
            line,
            x + PAD * s,
            y0 + PAD * s + i as f32 * ROW_H * s,
            if i == 0 { HEAD } else { BODY },
            text_scale,
            q,
        );
    }
}

/// 像素坐标 → NDC。**winit 的 Y 向下，NDC 的 Y 向上**，所以 y 要翻。
///
/// 这条单独抽出来是因为它是最容易写反的一步，而写反之后"上下颠倒着拖"看起来像
/// gizmo 选轴错了 —— 两者很难区分，所以给它一条自己的判据。
pub fn ndc_from_pixel(x: f32, y: f32, w: f32, h: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0);
    }
    (2.0 * x / w - 1.0, 1.0 - 2.0 * y / h)
}

/// 编辑器正在进行的拖拽（左键按住某个把手）。
///
/// 存的是**起拖时刻**的 `TranslateDrag`（起点参数 + 起点平移）与目标实体；
/// 每次鼠标移动都用它从头算新位置，而不是累加增量 —— 累加会把每帧的数值偏差累积起来。
#[derive(Debug, Clone)]
pub struct EditorDrag {
    pub entity: crate::engine::scene::EntityId,
    /// 这一拖在做的事。**两种模式共用同一个字段名**，因为它们在编辑器里是同一个手势，
    /// 只是 `gizmo_mode` 不同。
    pub kind: DragKind,
    /// 多选拖动：除主项外一起动的其它顶层选中项（第 32 批仅 Translate 同量平移；
    /// 第 38 批起 Rotate / Scale 也填充 —— 绕组枢轴（主项与 extras 世界位置平均）旋转/缩放）。
    pub extras: Vec<DragExtra>,
}

/// 多选拖动里"跟着主选中一起平移"的其它项（第 32 批）。
#[derive(Debug, Clone)]
pub struct DragExtra {
    /// 该项的实体句柄。
    pub entity: crate::engine::scene::EntityId,
    /// 拖动开始时的局部变换（每次 update 都从它 + 位移重算，不累积）。
    pub start_local: crate::engine::scene::Transform,
    /// 拖动开始时该项的**世界位置**。
    pub start_world: glam::Vec3,
    /// 该项上层世界矩阵的逆（拖动期间上层不变）。
    pub parent_inv: glam::Mat4,
    /// 该项上层世界变换的旋转（第 38 批；旋转多选时把主项的世界旋转增量换算回该项的局部空间）。
    pub parent_rot: glam::Quat,
}

/// 多选拖动要一起平移的"顶层其它项"（第 32 批）：
/// 排除主选中本身、主选中/其它候选的子项、只读项、失效项与重复项 ——
/// 子项会随上层一起动，再单独平移就会被**算两次**。
pub fn top_level_drag_targets(
    scene: &Scene,
    primary: EntityId,
    candidates: &[EntityId],
) -> Vec<EntityId> {
    let set: Vec<EntityId> = candidates
        .iter()
        .copied()
        .filter(|&id| id != primary && scene.is_alive(id) && !scene.is_readonly(id))
        .collect();
    let mut out = Vec::new();
    for &id in &set {
        if out.contains(&id) {
            continue;
        }
        let mut skip = false;
        let mut cur = scene.parent(id).ok().flatten();
        let mut guard = 0u32;
        while let Some(p) = cur {
            if p == primary || set.contains(&p) {
                skip = true;
                break;
            }
            guard += 1;
            if guard > 256 {
                break;
            }
            cur = scene.parent(p).ok().flatten();
        }
        if !skip {
            out.push(id);
        }
    }
    out
}

/// 一次拖动的具体形态。
#[derive(Debug, Clone, Copy)]
pub enum DragKind {
    /// 沿轴平移（起点参数 + 起点平移）。
    Translate(crate::engine::gizmo::TranslateDrag),
    /// 绕 Y 旋转：记住起点光标 NDC、起点四元数、起点世界位置与组枢轴（第 38 批），
    /// 之后每帧都从起点重算（与平移同一纪律）；`start_world` 固定，角度映射不随主项移动漂移。
    RotateY {
        start_ndc: (f32, f32),
        start_rotation: glam::Quat,
        start_world: glam::Vec3,
        pivot: glam::Vec3,
    },
    /// 沿轴等比缩放：记住起点缩放、起点世界位置、组枢轴与"这次拖的是哪根轴"，
    /// 之后从起点重算（单选中 pivot == 自身位置 ⇒ 位置不动）。
    Scale {
        drag: crate::engine::gizmo::TranslateDrag,
        start_scale: glam::Vec3,
        start_world: glam::Vec3,
        pivot: glam::Vec3,
    },
}

/// 检视面板要显示的行（**纯函数**，与绘制分离）。
///
/// 分成"取数据"和"画"两件事，是因为"面板上显示的数字对不对"只能在这一层判：
/// quad 画出来之后就没法断言内容了（测试里没法读像素里的字）。
/// 所以判据测这个函数，绘制只负责把字符串摆上去。
///
/// 行序固定：`#id` / `pos x y z` / `parent` / `visible` —— 变化只改内容不改行数，
/// 面板高度才稳定。
/// 编辑态按键能触发的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    /// Tab：循环 gizmo 模式。
    CycleGizmo,
    /// Backspace：撤销。
    Undo,
    /// F5：重做。
    Redo,
    /// Delete：删除选中实体（撤销栈兜底）。
    Delete,
    /// F：切换场景树过滤（全部 / 只看可编辑）。
    CycleFilter,
    /// Home：把相机对准选中实体。
    Focus,
    /// Ctrl+D：复制当前选中实体/子树。
    Duplicate,
    /// Ctrl+C：把当前选中实体/子树写入内部剪贴板。
    Copy,
    /// Ctrl+V：从内部剪贴板粘贴生成新实体/子树。
    Paste,
    /// Up：场景树选中上一行（可见行内回绕）。
    SelectPrev,
    /// Down：场景树选中下一行（可见行内回绕）。
    SelectNext,
    /// Ctrl+S：按上次路径存盘（`project.save` 无参复用 `Scene::project_file`）。
    SaveProject,
    /// Ctrl+O：按上次路径重新载入工程（`project.load` 无参复用 `Scene::project_file`）。
    ReloadProject,
    /// PageUp：资产列表面板翻到上一屏（循环）。
    AssetPrevPage,
    /// PageDown：资产列表面板翻到下一屏（末屏循环回第一屏）。
    AssetNextPage,
}

/// 按键种类（不直接依赖 winit：引擎层不认识 `KeyCode`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Tab,
    Backspace,
    F5,
    Delete,
    F,
    Home,
    D,
    C,
    V,
    Up,
    Down,
    PageUp,
    PageDown,
    S,
    O,
    Other,
}

/// **编辑态按键路由**（带 `Ctrl` 修饰键）：纯函数，决策独立可测。
pub fn key_action_with_mods(
    mode: crate::engine::mode::Mode,
    key: KeyKind,
    ctrl: bool,
    pressed: bool,
) -> Option<KeyAction> {
    // 只认"按下"，不认"抬起"：否则一次按键会触发两次。
    if !pressed || mode != crate::engine::mode::Mode::Edit {
        return None;
    }
    if ctrl {
        return match key {
            KeyKind::D => Some(KeyAction::Duplicate),
            KeyKind::C => Some(KeyAction::Copy),
            KeyKind::V => Some(KeyAction::Paste),
            KeyKind::S => Some(KeyAction::SaveProject),
            KeyKind::O => Some(KeyAction::ReloadProject),
            _ => None,
        };
    }
    match key {
        KeyKind::Tab => Some(KeyAction::CycleGizmo),
        KeyKind::Backspace => Some(KeyAction::Undo),
        KeyKind::F5 => Some(KeyAction::Redo),
        KeyKind::Delete => Some(KeyAction::Delete),
        KeyKind::F => Some(KeyAction::CycleFilter),
        KeyKind::Home => Some(KeyAction::Focus),
        KeyKind::Up => Some(KeyAction::SelectPrev),
        KeyKind::Down => Some(KeyAction::SelectNext),
        KeyKind::PageUp => Some(KeyAction::AssetPrevPage),
        KeyKind::PageDown => Some(KeyAction::AssetNextPage),
        KeyKind::D | KeyKind::C | KeyKind::V | KeyKind::S | KeyKind::O | KeyKind::Other => None,
    }
}

/// **编辑态按键路由**：纯函数，四个输入一个输出。
///
/// 存在的理由（本仓教训：键盘在 headless 下按不了）：
/// 把"按键 → 动作"这段逻辑单独判掉，剩下"事件循环有没有把按键喂进来"才是必须真机验证的。
/// 没有这条，整块按键逻辑只能靠读代码，而"读了就等于做了"是这一晚反复出现的自我说服。
///
/// 返回 `None` 表示**不拦截**：交回给系统键处理（例如 `Tab` 在玩法态要切相机）。
#[cfg(test)]
pub fn key_action(
    mode: crate::engine::mode::Mode,
    key: KeyKind,
    pressed: bool,
) -> Option<KeyAction> {
    key_action_with_mods(mode, key, false, pressed)
}

#[cfg(test)]
pub fn inspector_lines(scene: &Scene, selection: Option<EntityId>) -> Vec<String> {
    inspector_lines_with_edit(scene, selection, None)
}

pub fn inspector_lines_with_edit(
    scene: &Scene,
    selection: Option<EntityId>,
    num_edit: Option<&InspectorNumericEdit>,
) -> Vec<String> {
    let Some(id) = selection else {
        return vec!["未选中".to_string()];
    };
    let Ok(local) = scene.local(id) else {
        return vec!["选中已失效".to_string()];
    };
    let t = local.translation;
    let (yaw, _, _) = local.rotation.to_euler(glam::EulerRot::YXZ);
    let parent = match scene.parent(id) {
        Ok(Some(p)) => format!("#{}", scene.index_of(p)),
        Ok(None) => "-".to_string(),
        Err(_) => "?".to_string(),
    };
    let tint = scene.tint_of(id).unwrap_or(crate::engine::scene::DEFAULT_TINT);
    let em = scene.emissive_of(id).unwrap_or(0.0);
    let sun_line = match scene.sun() {
        Some((azim, elev)) => format!("sun {:.1} {:.1}", azim, elev),
        None => "sun default".to_string(),
    };
    let atlas_line = match scene.atlas_cell_of(id).ok().flatten() {
        Some((c, r)) => {
            let s = scene.uv_scale_of(id).unwrap_or(1.0);
            format!("atlas {c},{r} x{s:.2}")
        }
        None => "atlas -".to_string(),
    };
    let snap_line = format!("snap {}m {}deg", scene.snap_grid(), scene.snap_angle());
    let beh_line = match scene.behavior_of(id) {
        Ok(Some(b)) => {
            let r = scene.behavior_rate_of(id).unwrap_or(1.0);
            format!("beh {b} x{r:.2}")
        }
        _ => "beh -".to_string(),
    };
    let edit_line = match num_edit {
        Some(ed) if ed.active => format!("edit {}: {}_", ed.field.label(), ed.buf),
        Some(ed) => format!("field {} (NUM+/-)", ed.field.label()),
        None => "field X (NUM+/-)".to_string(),
    };
    let anim_line = match scene.anim_of(id) {
        Ok(Some(a)) => format!("anim {} {:.2} x{:.2}", a.clip, a.time, a.speed),
        _ => "anim -".to_string(),
    };
    let scale_line = format!(
        "scale {:.3} {:.3} {:.3}",
        local.scale.x, local.scale.y, local.scale.z
    );
    vec![
        format!("#{}", scene.index_of(id)),
        format!("pos {:.3} {:.3} {:.3}", t.x, t.y, t.z),
        format!("parent {parent}"),
        format!(
            "visible {}",
            if scene.is_visible(id) { "on" } else { "off" }
        ),
        format!("tint {:.2} {:.2} {:.2}", tint[0], tint[1], tint[2]),
        format!("emissive {:.2}", em),
        // 🔴 只读要**写在面板上**：这类实体拖不动、删掉，
        // 不标出来用户只会以为编辑器坏了。
        if scene.is_readonly(id) { "只读镜像" } else { "可编辑" }.to_string(),
        format!("yaw {:.3}", yaw),
        sun_line,
        atlas_line,
        match scene.env() {
            Some(env) => format!(
                "env f{:.2} e{:.2} {:.2},{:.2},{:.2}",
                env.fog_density,
                env.exposure,
                env.sky_tint[0],
                env.sky_tint[1],
                env.sky_tint[2]
            ),
            None => "env default".to_string(),
        },
        snap_line,
        edit_line,
        beh_line,
        anim_line,
        scale_line,
    ]
}

/// 带插件扩展行的检视行（`extra` 来自 `PluginRegistry::editor_rows`，追加在内置行之后）。
pub fn inspector_lines_with_edit_and_extra(
    scene: &Scene,
    selection: Option<EntityId>,
    num_edit: Option<&InspectorNumericEdit>,
    extra: &[String],
) -> Vec<String> {
    let mut lines = inspector_lines_with_edit(scene, selection, num_edit);
    lines.extend(extra.iter().cloned());
    lines
}

fn fmt_compact_stat_count(n: usize) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{}k", n / 1_000)
    } else {
        n.to_string()
    }
}

/// 检视面板底端 2 行场景统计文字（每行控制在 24 字符以内，适配 320px 面板宽度）。
pub fn inspector_stats_lines(stats: &crate::engine::scene::SceneStats) -> [String; 2] {
    [
        format!(
            "stat e{} b{} m{} l{}",
            stats.entities, stats.prop_buckets, stats.material_variants, stats.lights
        ),
        format!(
            "geo v{} i{}",
            fmt_compact_stat_count(stats.vertices),
            fmt_compact_stat_count(stats.indices)
        ),
    ]
}

/// 检视面板可直接数值编辑的变换字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorField {
    PosX,
    PosY,
    PosZ,
    Yaw,
    ScaleX,
    ScaleY,
    ScaleZ,
}

impl InspectorField {
    pub fn next(self) -> Self {
        match self {
            Self::PosX => Self::PosY,
            Self::PosY => Self::PosZ,
            Self::PosZ => Self::Yaw,
            Self::Yaw => Self::ScaleX,
            Self::ScaleX => Self::ScaleY,
            Self::ScaleY => Self::ScaleZ,
            Self::ScaleZ => Self::PosX,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PosX => "X",
            Self::PosY => "Y",
            Self::PosZ => "Z",
            Self::Yaw => "YAW",
            Self::ScaleX => "SX",
            Self::ScaleY => "SY",
            Self::ScaleZ => "SZ",
        }
    }
}

/// 检视面板数值直填缓冲（纯状态；与命令 `scene.set_transform` 对接）。
#[derive(Debug, Clone, PartialEq)]
pub struct InspectorNumericEdit {
    pub active: bool,
    pub field: InspectorField,
    pub buf: String,
    /// 开始编辑时绑定的实体（第 58 批）：选中被 AIPC / 点选换掉后 Enter 不许把旧值写过去。
    pub target: Option<EntityId>,
}

impl Default for InspectorNumericEdit {
    fn default() -> Self {
        Self {
            active: false,
            field: InspectorField::PosX,
            buf: String::new(),
            target: None,
        }
    }
}

impl InspectorNumericEdit {
    pub fn field_value(scene: &Scene, id: EntityId, field: InspectorField) -> Option<f32> {
        let local = scene.local(id).ok()?;
        let (yaw, _, _) = local.rotation.to_euler(glam::EulerRot::YXZ);
        Some(match field {
            InspectorField::PosX => local.translation.x,
            InspectorField::PosY => local.translation.y,
            InspectorField::PosZ => local.translation.z,
            InspectorField::Yaw => yaw,
            InspectorField::ScaleX => local.scale.x,
            InspectorField::ScaleY => local.scale.y,
            InspectorField::ScaleZ => local.scale.z,
        })
    }

    pub fn cycle_and_begin(&mut self, scene: &Scene, selection: Option<EntityId>) {
        self.target = selection;
        if self.active {
            self.field = self.field.next();
        } else {
            self.active = true;
        }
        self.buf = selection
            .and_then(|id| Self::field_value(scene, id, self.field))
            .map(|v| format!("{v:.3}"))
            .unwrap_or_else(|| "0".to_string());
    }

    /// 提交时应当作用的实体：只有**开始编辑时的目标**仍是当前选中才允许
    /// （选中被换掉 ⇒ 返回 None，输入丢弃，防止把 A 的数值写到 B 上）。
    pub fn commit_target(&self, current_selection: Option<EntityId>) -> Option<EntityId> {
        if self.target.is_some() && self.target == current_selection {
            self.target
        } else {
            None
        }
    }

    /// 选中变了就退出数值直填（第 59 批）：输入属于旧实体，面板不该继续显示编辑态。
    /// 返回是否真的取消了（调用方日志/测试用）。
    pub fn cancel_if_selection_changed(
        &mut self,
        prev: Option<EntityId>,
        now: Option<EntityId>,
    ) -> bool {
        if prev != now && self.active {
            self.active = false;
            true
        } else {
            false
        }
    }

    pub fn push_char(&mut self, ch: char) {
        if ch == '-' {
            if self.buf.is_empty() {
                self.buf.push('-');
            }
            return;
        }
        if ch == '.' {
            if !self.buf.contains('.') && self.buf.len() < 12 {
                if self.buf.is_empty() || self.buf == "-" {
                    self.buf.push('0');
                }
                self.buf.push('.');
            }
            return;
        }
        if ch.is_ascii_digit() && self.buf.len() < 12 {
            self.buf.push(ch);
        }
    }

    pub fn pop_char(&mut self) {
        self.buf.pop();
    }
}

pub fn build_set_transform_args_for_field(
    scene: &Scene,
    id: EntityId,
    field: InspectorField,
    value: f32,
) -> Result<Vec<String>, String> {
    if !value.is_finite() {
        return Err("输入数值必须有限".to_string());
    }
    let local = scene.local(id).map_err(|_| "选中实体句柄失效".to_string())?;
    let (mut yaw, _, _) = local.rotation.to_euler(glam::EulerRot::YXZ);
    let mut pos = local.translation;
    let mut scale = local.scale;
    match field {
        InspectorField::PosX => pos.x = value,
        InspectorField::PosY => pos.y = value,
        InspectorField::PosZ => pos.z = value,
        InspectorField::Yaw => yaw = value,
        InspectorField::ScaleX => scale.x = value,
        InspectorField::ScaleY => scale.y = value,
        InspectorField::ScaleZ => scale.z = value,
    }
    let mut out = vec![
        scene.index_of(id).to_string(),
        pos.x.to_string(),
        pos.y.to_string(),
        pos.z.to_string(),
        yaw.to_string(),
    ];
    let scale_field = matches!(
        field,
        InspectorField::ScaleX | InspectorField::ScaleY | InspectorField::ScaleZ
    );
    if scale_field
        && (!scale.x.is_finite()
            || !scale.y.is_finite()
            || !scale.z.is_finite()
            || scale.x <= 0.0
            || scale.y <= 0.0
            || scale.z <= 0.0)
    {
        return Err("缩放必须为正有限数".to_string());
    }
    if true { // inspector_scale_args
        // 缩放字段带 3 个尾参（sx sy sz）走 8 参数形式；位置/朝向字段保持 5 参数（旧调用点零改动）。
        if scale_field {
            out.push(scale.x.to_string());
            out.push(scale.y.to_string());
            out.push(scale.z.to_string());
        }
    }
    Ok(out)
}

pub fn next_grid_snap_preset(cur: f32) -> f32 {
    const PRESETS: [f32; 4] = [0.0, 0.25, 0.5, 1.0];
    let idx = PRESETS
        .iter()
        .position(|p| (*p - cur).abs() < 1e-3)
        .unwrap_or(0);
    PRESETS[(idx + 1) % PRESETS.len()]
}

/// 检视面板底部的属性交互按钮（绘制与命中判定**共用这一份布局**）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorButton {
    StepPosX,
    StepYaw,
    StepSunAzim,
    CycleTint,
    EmissiveUp,
    EmissiveDown,
    CycleParent,
    ClearParent,
    StepAnim,
    CycleAtlas,
    CycleEnv,
    CycleSnap,
    CycleField,
    StepFieldDown,
    StepFieldUp,
    CycleBehavior,
    AnimTimeDown,
    AnimTimeUp,
}

/// 检视面板 `ANIM+` 切换下一 clip（按 GLB 剪辑表循环）。
pub fn next_clip_name(cur: Option<&str>, available: &[&str]) -> String {
    if true { // anim_plus_cycle_clip
        if available.is_empty() {
            return cur.unwrap_or("rigAction").to_string();
        }
        if let Some(c) = cur {
            if let Some(pos) = available.iter().position(|&n| n == c) {
                return available[(pos + 1) % available.len()].to_string();
            }
        }
        available[0].to_string()
    } else {
        cur.unwrap_or(available.first().copied().unwrap_or("rigAction"))
            .to_string()
    }
}

/// 生成 `ANIM+` 按钮提交给 `scene.set_anim` 的 4 个参数 `[id, clip, time, speed]`。
pub fn inspector_anim_plus_args(
    scene: &Scene,
    id: EntityId,
    available_clips: &[&str],
) -> [String; 4] {
    let idx_s = scene.index_of(id).to_string();
    let cur = scene.anim_of(id).ok().flatten();
    let next_clip = next_clip_name(cur.as_ref().map(|a| a.clip.as_str()), available_clips);
    let time_s = cur.as_ref().map(|a| a.time).unwrap_or(0.0).to_string();
    let speed_s = cur.as_ref().map(|a| a.speed).unwrap_or(1.0).to_string();
    [idx_s, next_clip, time_s, speed_s]
}

/// 生成 `T+` / `T-` 按钮提交给 `scene.set_anim` 的 4 个参数 `[id, clip, time, speed]`。
pub fn inspector_anim_time_args(
    scene: &Scene,
    id: EntityId,
    delta: f32,
    default_clip: &str,
) -> [String; 4] {
    let idx_s = scene.index_of(id).to_string();
    let cur = scene.anim_of(id).ok().flatten();
    let clip = cur
        .as_ref()
        .map(|a| a.clip.clone())
        .unwrap_or_else(|| default_clip.to_string());
    let next_t = cur
        .as_ref()
        .map(|a| (a.time + delta).max(0.0))
        .unwrap_or_else(|| delta.max(0.0));
    let speed = cur.as_ref().map(|a| a.speed).unwrap_or(1.0);
    [idx_s, clip, format!("{next_t:.3}"), speed.to_string()]
}

/// 检视面板与 `scene.set_behavior` 共用的行为预设循环表。
pub fn next_behavior_preset(cur: Option<&str>) -> (&'static str, f32) {
    let presets: [&str; 7] = [
        "spin",
        "bob",
        "orbit",
        "orbit_local",
        "pulse_tint",
        "face_camera",
        "none",
    ];
    let next = match cur {
        None => presets[0],
        Some(c) => {
            let idx = presets.iter().position(|&p| p == c).unwrap_or(presets.len() - 1);
            presets[(idx + 1) % presets.len()]
        }
    };
    (next, 1.0)
}

pub fn next_env_preset(
    cur: Option<crate::engine::scene::EnvSettings>,
) -> (&'static str, crate::engine::scene::EnvSettings) {
    let presets = crate::engine::scene::ENV_PRESETS;
    let idx = match cur {
        None => 0,
        Some(c) => presets
            .iter()
            .position(|(_, p)| {
                (p.fog_density - c.fog_density).abs() < 1e-3
                    && (p.exposure - c.exposure).abs() < 1e-3
                    && (p.sky_tint[0] - c.sky_tint[0]).abs() < 1e-3
                    && (p.sky_tint[1] - c.sky_tint[1]).abs() < 1e-3
                    && (p.sky_tint[2] - c.sky_tint[2]).abs() < 1e-3
            })
            .unwrap_or(0),
    };
    presets[(idx + 1) % presets.len()]
}

/// 图集槽位轮换顺序（跳过纯白行 0 起始，首击即可挂上有纹理的 `(1,1)` 格）。
pub const ATLAS_PRESETS: [Option<(u8, u8)>; 6] = [
    None,
    Some((1, 1)),
    Some((2, 1)),
    Some((3, 1)),
    Some((0, 2)),
    Some((3, 2)),
];

pub fn next_atlas_preset(cur: Option<(u8, u8)>) -> Option<(u8, u8)> {
    let idx = ATLAS_PRESETS.iter().position(|p| *p == cur).unwrap_or(0);
    ATLAS_PRESETS[(idx + 1) % ATLAS_PRESETS.len()]
}

/// 材质预设轮换表（面板点击直接通过同一命令表 `scene.set_tint` 写入）。
pub const TINT_PRESETS: [[f32; 3]; 4] = [
    crate::engine::scene::DEFAULT_TINT,
    [1.0, 0.25, 0.08],
    [0.20, 0.90, 0.30],
    [1.0, 0.82, 0.15],
];

/// 下一个颜色预设（按当前值找最近邻再步进 1 格）。
pub fn next_tint_preset(cur: [f32; 3]) -> [f32; 3] {
    let mut best_i = 0usize;
    let mut best_d = f32::MAX;
    for (i, p) in TINT_PRESETS.iter().enumerate() {
        let d = (p[0] - cur[0]).powi(2) + (p[1] - cur[1]).powi(2) + (p[2] - cur[2]).powi(2);
        if d < best_d {
            best_d = d;
            best_i = i;
        }
    }
    TINT_PRESETS[(best_i + 1) % TINT_PRESETS.len()]
}

pub fn inspector_buttons_layout(
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
) -> [(InspectorButton, Rect, &'static str); 18] {
    let s = ui_scale;
    let w = PANEL_W * s;
    let x = (screen_w - w).max(0.0);
    let inner_w = w - PAD * 2.0 * s;
    let gap = 6.0 * s;
    let bw = ((inner_w - gap * 2.0) / 3.0).max(12.0 * s);
    let bh = ROW_H * s;
    let y5 = screen_h - bh - PAD * s;
    let y4 = y5 - bh - gap;
    let y3 = y4 - bh - gap;
    let y2 = y3 - bh - gap;
    let y1 = y2 - bh - gap;
    let y0 = y1 - bh - gap;
    [
        (InspectorButton::StepPosX, Rect::new(x + PAD * s, y0, bw, bh), "X+"),
        (
            InspectorButton::StepYaw,
            Rect::new(x + PAD * s + (bw + gap), y0, bw, bh),
            "YAW+",
        ),
        (
            InspectorButton::StepSunAzim,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y0, bw, bh),
            "SUN+",
        ),
        (InspectorButton::CycleTint, Rect::new(x + PAD * s, y1, bw, bh), "TINT"),
        (
            InspectorButton::EmissiveUp,
            Rect::new(x + PAD * s + (bw + gap), y1, bw, bh),
            "EM+",
        ),
        (
            InspectorButton::EmissiveDown,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y1, bw, bh),
            "EM-",
        ),
        (
            InspectorButton::CycleParent,
            Rect::new(x + PAD * s, y2, bw, bh),
            "PAR+",
        ),
        (
            InspectorButton::ClearParent,
            Rect::new(x + PAD * s + (bw + gap), y2, bw, bh),
            "UNPAR",
        ),
        (
            InspectorButton::StepAnim,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y2, bw, bh),
            "ANIM+",
        ),
        (
            InspectorButton::CycleAtlas,
            Rect::new(x + PAD * s, y3, bw, bh),
            "ATLAS+",
        ),
        (
            InspectorButton::CycleEnv,
            Rect::new(x + PAD * s + (bw + gap), y3, bw, bh),
            "ENV+",
        ),
        (
            InspectorButton::CycleSnap,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y3, bw, bh),
            "SNAP+",
        ),
        (
            InspectorButton::CycleField,
            Rect::new(x + PAD * s, y4, bw, bh),
            "FLD",
        ),
        (
            InspectorButton::StepFieldDown,
            Rect::new(x + PAD * s + (bw + gap), y4, bw, bh),
            "NUM-",
        ),
        (
            InspectorButton::StepFieldUp,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y4, bw, bh),
            "NUM+",
        ),
        (InspectorButton::CycleBehavior, Rect::new(x + PAD * s, y5, bw, bh), "BEH+"),
        (
            InspectorButton::AnimTimeDown,
            Rect::new(x + PAD * s + (bw + gap), y5, bw, bh),
            "T-",
        ),
        (
            InspectorButton::AnimTimeUp,
            Rect::new(x + PAD * s + (bw + gap) * 2.0, y5, bw, bh),
            "T+",
        ),
    ]
}

/// 点中检视面板里的哪个材质按钮；只读或无选中时一律返回 `None`。
pub fn inspector_button_at(
    scene: &Scene,
    selection: Option<EntityId>,
    screen_w: f32,
    screen_h: f32,
    ui_scale: f32,
    px: f32,
    py: f32,
) -> Option<InspectorButton> {
    let id = selection?;
    if !scene.is_alive(id) || scene.is_readonly(id) {
        return None;
    }
    for (kind, r, _) in inspector_buttons_layout(screen_w, screen_h, ui_scale) {
        if px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h {
            return Some(kind);
        }
    }
    None
}

/// 左键按下时的**全部决策**：是否点在实体上？落在哪根把手上？能否起拖？
///
/// 抽成纯函数（不碰 GameApp）有两个理由：
/// 1. 鼠标路径与 AI 接口调的是同一份 —— 不会出现"鼠标能拖、接口拖出来不一样"；
/// 2. 它现在**能被判据覆盖**。之前这段逻辑长在窗口事件里，只能靠真鼠标手测。
///
/// 返回 `(选中项, 拖拽)`：点空白 ⇒ `(None, None)`；点中实体但没落在把手上 ⇒ `(Some, None)`
/// —— 后者是"只选中、不拖"，与 Unity 里点模型体只选中是同一个行为。
pub fn begin_drag(
    scene: &Scene,
    view: &crate::engine::gizmo::ViewInfo,
    ndc: (f32, f32),
    pick_radius: f32,
    mode: crate::engine::gizmo::Mode,
    extras: &[EntityId],
) -> (
    Option<EntityId>,
    Option<EditorDrag>,
) {
    let Some((id, _t)) = view.pick(scene, ndc.0, ndc.1, pick_radius) else {
        return (None, None);
    };
    let Ok(local) = scene.local(id) else {
        return (Some(id), None);
    };
    // 多选拖动（第 32 批 Translate；第 38 批起 Rotate / Scale 也收）：把其它顶层选中项记下来。
    // Translate 同量平移；Rotate / Scale 绕组枢轴（见下面的 pivot）一起转/一起缩。
    let extra_items: Vec<DragExtra> = top_level_drag_targets(scene, id, extras)
        .into_iter()
        .filter_map(|e| {
            let l = scene.local(e).ok()?;
            let pw = match scene.parent(e) {
                Ok(Some(p)) => scene.world_matrix(p).unwrap_or(glam::Mat4::IDENTITY),
                _ => glam::Mat4::IDENTITY,
            };
            let (_, rot, _) = pw.to_scale_rotation_translation();
            Some(DragExtra {
                entity: e,
                start_local: l,
                start_world: pw.transform_point3(l.translation),
                parent_inv: pw.inverse(),
                parent_rot: rot,
            })
        })
        .collect();
    let world_pos = scene
        .world_matrix(id)
        .map(|m| m.w_axis.truncate())
        .unwrap_or(local.translation);
    // 第 38 批：组枢轴 = 主项与其余顶层选中项**世界位置的平均值**（起拖时算一次）。
    // 单选中 pivot == 自身位置 ⇒ 绕自身旋转 / 缩放，位置不动（与旧行为一致）。
    let pivot = {
        let mut acc = world_pos;
        for ex in &extra_items {
            acc += ex.start_world;
        }
        acc / ((extra_items.len() + 1) as f32)
    };
    // 旋转模式：只要点在物体上就开始转
    if mode == crate::engine::gizmo::Mode::Rotate {
        return (
            Some(id),
            Some(EditorDrag {
                entity: id,
                kind: DragKind::RotateY {
                    start_ndc: ndc,
                    start_rotation: local.rotation,
                    start_world: world_pos,
                    pivot,
                },
                extras: extra_items,
            }),
        );
    }
    let Some(axis) = crate::engine::gizmo::pick_axis_at_screen(world_pos, view, ndc.0, ndc.1)
    else {
        return (Some(id), None);
    };
    // 缩放与平移**共用同一套抓把手**（都要抓住某根轴），只是拖出来的东西不同。
    if mode == crate::engine::gizmo::Mode::Scale {
        let (o, d) = crate::engine::gizmo::screen_ray(
            view.eye,
            view.forward,
            view.right,
            view.up,
            view.half_fov_y,
            view.aspect,
            ndc.0,
            ndc.1,
        );
        let Some(drag) = crate::engine::gizmo::TranslateDrag::begin(axis, world_pos, o, d)
        else {
            return (Some(id), None);
        };
        return (
            Some(id),
            Some(EditorDrag {
                entity: id,
                kind: DragKind::Scale {
                    drag,
                    start_scale: local.scale,
                    start_world: world_pos,
                    pivot,
                },
                extras: extra_items,
            }),
        );
    }
    let (o, d) = crate::engine::gizmo::screen_ray(
        view.eye,
        view.forward,
        view.right,
        view.up,
        view.half_fov_y,
        view.aspect,
        ndc.0,
        ndc.1,
    );
    match crate::engine::gizmo::TranslateDrag::begin(axis, world_pos, o, d) {
        Some(drag) => (
            Some(id),
            Some(EditorDrag {
                entity: id,
                kind: DragKind::Translate(drag),
                extras: extra_items,
            }),
        ),
        None => (Some(id), None),
    }
}

/// 拖动中的一步：在世界空间求新位置/朝向再换算回局部写回场景。
pub fn update_drag(
    scene: &mut Scene,
    view: &crate::engine::gizmo::ViewInfo,
    ed: &EditorDrag,
    ndc: (f32, f32),
) -> bool {
    let Ok(local) = scene.local(ed.entity) else {
        return false;
    };
    let parent_world = match scene.parent(ed.entity) {
        Ok(Some(p)) => scene.world_matrix(p).unwrap_or(glam::Mat4::IDENTITY),
        _ => glam::Mat4::IDENTITY,
    };
    match ed.kind {
        DragKind::Translate(drag) => {
            let (o, d) = crate::engine::gizmo::screen_ray(
                view.eye,
                view.forward,
                view.right,
                view.up,
                view.half_fov_y,
                view.aspect,
                ndc.0,
                ndc.1,
            );
            let Some(moved_world) = drag.drag(o, d) else {
                return false;
            };
            let local_raw = parent_world.inverse().transform_point3(moved_world);
            let local_pos = crate::engine::gizmo::snap_vec3(local_raw, scene.snap_grid());
            let snapped_world = parent_world.transform_point3(local_pos);
            let mut ok = scene
                .set_local(
                    ed.entity,
                    crate::engine::scene::Transform {
                        translation: local_pos,
                        ..local
                    },
                )
                .is_ok();
            if true { // multi_drag_extras
                // 第 32 批：多选同量平移（用主项的**吸附后**世界位移；其余项不各自吸附，保持相对位置）。
                let delta = snapped_world - drag.start_translation();
                for ex in &ed.extras {
                    let local_new = ex.parent_inv.transform_point3(ex.start_world + delta);
                    let mut tr = ex.start_local;
                    tr.translation = local_new;
                    if scene.set_local(ex.entity, tr).is_err() {
                        ok = false;
                    }
                }
            }
            ok
        }
        DragKind::Scale { drag, start_scale, start_world, pivot } => {
            let (o, dd) = crate::engine::gizmo::screen_ray(
                view.eye,
                view.forward,
                view.right,
                view.up,
                view.half_fov_y,
                view.aspect,
                ndc.0,
                ndc.1,
            );
            let Some(moved) = drag.drag(o, dd) else {
                return false;
            };
            let delta = (moved - drag.start_translation()).dot(drag.axis().dir());
            let f = crate::engine::gizmo::scale_factor_from_drag(delta);
            // 第 38 批：多选缩放 —— 主项与其余顶层项都**绕组枢轴**按 f 缩放位置，各自 scale 同乘 f。
            // 单选中 pivot == 自身位置 ⇒ 位置不动（与旧行为一致）。
            let main_local = parent_world
                .inverse()
                .transform_point3(pivot + (start_world - pivot) * f);
            let mut ok = scene
                .set_local(
                    ed.entity,
                    crate::engine::scene::Transform {
                        translation: main_local,
                        scale: start_scale * f,
                        ..local
                    },
                )
                .is_ok();
            for ex in &ed.extras {
                let mut tr = ex.start_local;
                tr.scale = ex.start_local.scale * f;
                let nw = pivot + (ex.start_world - pivot) * f;
                tr.translation = ex.parent_inv.transform_point3(nw);
                if scene.set_local(ex.entity, tr).is_err() {
                    ok = false;
                }
            }
            ok
        }
        DragKind::RotateY {
            start_ndc,
            start_rotation,
            start_world,
            pivot,
        } => {
            // 角度映射用**起拖时的世界位置**（第 38 批）：多选绕枢轴转时主项自己会移动，
            // 若每帧都用当前世界位置，拖动中的 NDC→角度会漂移。单选中两者相同，行为不变。
            let Some(d) =
                crate::engine::gizmo::rotate_delta_y(start_world, view, start_ndc, ndc)
            else {
                return false;
            };
            let parent_rot = match scene.parent(ed.entity) {
                Ok(Some(p)) => scene
                    .world_transform(p)
                    .map(|wt| wt.rotation)
                    .unwrap_or(glam::Quat::IDENTITY),
                _ => glam::Quat::IDENTITY,
            };
            let rot_raw = (parent_rot.inverse()
                * glam::Quat::from_rotation_y(d)
                * parent_rot
                * start_rotation)
                .normalize();
            let rot = crate::engine::gizmo::snap_rotation_y(rot_raw, scene.snap_angle());
            // 主项的**已吸附世界旋转增量**：由本地增量换算（parents 各不相同时 extras 用同一个世界增量）。
            let local_delta = start_rotation.inverse() * rot;
            let world_delta = (parent_rot * local_delta * parent_rot.inverse()).normalize();
            let main_local = parent_world
                .inverse()
                .transform_point3(pivot + world_delta * (start_world - pivot));
            let mut ok = scene
                .set_local(
                    ed.entity,
                    crate::engine::scene::Transform {
                        translation: main_local,
                        rotation: rot,
                        ..local
                    },
                )
                .is_ok();
            for ex in &ed.extras {
                let mut tr = ex.start_local;
                let local_d = ex.parent_rot.inverse() * world_delta * ex.parent_rot;
                tr.rotation = (local_d * ex.start_local.rotation).normalize();
                let nw = pivot + world_delta * (ex.start_world - pivot);
                tr.translation = ex.parent_inv.transform_point3(nw);
                if scene.set_local(ex.entity, tr).is_err() {
                    ok = false;
                }
            }
            ok
        }
    }
}

#[cfg(test)]
mod tests {
    /// 🔴 **对准选中实体**：对准之后，实体的投影必须落在屏幕中心附近。
    ///
    /// 这条比"相机参数变没变"强得多：它直接测**用户看到的结果**。
    /// 阈值 1e-3 NDC ≈ 半像素（屏幕宽 1000px 时）。
    ///
    /// 反向验证：把 `eye = target - f * dist` 写成 `eye = target`（相机贴在实体上）⇒ 红。
    #[test]
    fn focus_puts_the_target_at_screen_center() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: glam::Vec3::new(0.0, 1.7, 10.0),
            forward: glam::Vec3::new(0.0, 0.0, -1.0),
            right: glam::Vec3::X,
            up: glam::Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 16.0 / 9.0,
        };
        // 目标偏在一侧、且不在当前视线方向上
        let target = glam::Vec3::new(7.0, 0.5, -3.0);
        let (eye, yaw, pitch) = focus_params(target, &view, 5.0);
        // 用反解出来的 yaw/pitch 重建视角，目标必须居中
        let f = glam::Vec3::new(-yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos());
        let after = crate::engine::gizmo::ViewInfo {
            eye,
            forward: f.normalize(),
            right: f.cross(glam::Vec3::Y).normalize(),
            up: glam::Vec3::ZERO, // 由 `project_to_ndc` 只用 forward/right/up 的正交基重建
            half_fov_y: view.half_fov_y,
            aspect: view.aspect,
        };
        // up 用 right×forward 补齐（与引擎一致）
        let after = crate::engine::gizmo::ViewInfo {
            up: after.right.cross(after.forward).normalize(),
            ..after
        };
        let (nx, ny) = crate::engine::gizmo::project_to_ndc(&after, target).expect("目标应在相机前方");
        assert!(
            nx.abs() < 1e-3 && ny.abs() < 1e-3,
            "对准后目标应在屏幕中心，实际 NDC=({nx:.4},{ny:.4})"
        );
        // 距离必须真的是 dist
        assert!(
            ((target - eye).length() - 5.0).abs() < 1e-3,
            "相机到目标的距离应为 5m，实际 {}",
            (target - eye).length()
        );
    }


    /// 🔴 **滚动窗口必须夹紧**：过滤口径一变（257 条 → 2 条），旧起点会指向虚空，
    /// 面板会空着，而用户以为"实体都没了"。
    ///
    /// 反向验证：把 `clamp_scroll` 改成 `offset`（不夹）⇒ 第二条断言红。
    #[test]
    fn tree_window_clamps_the_scroll_offset() {
        // 行数少于窗口：起点恒为 0
        assert_eq!(clamp_scroll(50, 3), 0);
        assert_eq!(tree_window(50, 3), 0..3);
        // 行数刚好等于窗口
        assert_eq!(clamp_scroll(1, MAX_ROWS), 0);
        // 行数多于窗口：最大起点 = 总数 - 窗口
        let rows = MAX_ROWS + 5;
        assert_eq!(clamp_scroll(0, rows), 0);
        assert_eq!(clamp_scroll(3, rows), 3);
        assert_eq!(clamp_scroll(999, rows), 5, "起点必须夹到 总数-窗口");
        assert_eq!(tree_window(999, rows), 5..rows, "窗口要盖住最后一段");
        // 空表
        assert_eq!(tree_window(7, 0), 0..0);
    }

    /// 🔴 **视觉行号 → 全局行号必须加滚动偏移**：不加的话滚到底再点会点空或点错。
    ///
    /// 反向验证：去掉 `clamp_scroll(...) +` 那一段 ⇒ 第二条断言红。
    #[test]
    fn tree_hit_test_adds_the_scroll_offset() {
        let rows = MAX_ROWS + 5;
        // 视觉第 0 行 + 偏移 5 ⇒ 全局第 5 行
        assert_eq!(clamp_scroll(5, rows) + 0, 5);
        // 视觉第 2 行 + 偏移 5 ⇒ 全局第 7 行
        assert_eq!(clamp_scroll(5, rows) + 2, 7);
        // 偏移越界时按夹紧值算，不会跑出表外
        assert_eq!(clamp_scroll(999, rows) + 2, 7);
    }


    /// 🔴 **场景树过滤**：`Editable` 必须滤掉只读镜像、`All` 全留，且**顺序与 `iter_alive` 一致**。
    ///
    /// 顺序一致是硬要求：绘制、命中、点击都按这个顺序取第 k 行，
    /// 顺序一变就会"点第 3 行选中第 5 个"，而两边各自看都对。
    ///
    /// 反向验证：把 `filter` 判断去掉（永远全留）⇒ 第一条断言红。
    #[test]
    fn tree_rows_respects_the_filter_and_keeps_order() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(None, Transform::IDENTITY);
        let c = s.spawn(None, Transform::IDENTITY);
        s.set_readonly(b, true).unwrap();
        assert_eq!(tree_rows(&s, TreeFilter::All), vec![a, b, c], "All 全留且保序");
        assert_eq!(
            tree_rows(&s, TreeFilter::Editable),
            vec![a, c],
            "Editable 只滤掉只读的，其余保序"
        );
        // 口径切换是可预测的（`F` 键按两下回到原处）
        assert_eq!(TreeFilter::All.next(), TreeFilter::Editable);
        assert_eq!(TreeFilter::Editable.next(), TreeFilter::All);
        for f in [TreeFilter::All, TreeFilter::Editable] {
            assert_eq!(TreeFilter::parse(f.name()), Some(f), "名字与 parse 必须互逆");
        }
    }


    /// 🔴 **场景树命中判定**：第 k 行返回 k；标题区/面板外/超出最大行数返回 None。
    ///
    /// 反向验证：把 `tree_rows_top(s)` 换成 `0.0`（忘了留标题区）⇒ 点标题会选中第 0 行，红。
    #[test]
    fn tree_row_hit_test_skips_the_header() {
        let (sw, sh, s) = (1280.0f32, 720.0f32, 1.0f32);
        let rows = 3usize;
        let w = PANEL_W * s;
        let x = (sw - w).max(0.0);
        let cx = x + w * 0.5;
        let top = tree_rows_top(s);
        // 标题区（行起点之上）不许命中
        assert_eq!(tree_row_at(sw, sh, rows, MAX_ROWS, s, cx, top - 1.0), None);
        // 逐行命中
        for row in 0..rows {
            let cy = top + row as f32 * ROW_H * s + 2.0;
            assert_eq!(
                tree_row_at(sw, sh, rows, MAX_ROWS, s, cx, cy),
                Some(row),
                "第 {row} 行应命中自己"
            );
        }
        // 超出行数（面板空白处）不许命中
        let beyond = top + rows as f32 * ROW_H * s + 2.0;
        assert_eq!(tree_row_at(sw, sh, rows, MAX_ROWS, s, cx, beyond), None);
        // 面板左侧（场景区域）不许命中
        assert_eq!(tree_row_at(sw, sh, rows, MAX_ROWS, s, x - 10.0, top + 2.0), None);
    }



    /// 🔴 **资产面板命中判定**：点第 k 条资产要返回 k，点表头/面板外要返回 None。
    ///
    /// 反向验证：把 `Some(row - 1)` 写成 `Some(row)`（忘了扣表头）⇒ 点第一条会返回 1，红。
    #[test]
    fn asset_row_hit_test_skips_the_header() {
        let (sw, sh, s) = (1280.0f32, 720.0f32, 1.0f32);
        // 表头 + 3 条资产 = 4 行
        let lines = 4usize;
        let r = asset_panel_rect(sw, sh, lines, s);
        // 面板必须落在屏幕内
        assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= sw && r.y + r.h <= sh, "{r:?}");
        // 逐行扫一遍：每一行中点都必须命中对应的资产下标
        for row in 0..lines {
            let cy = r.y + PAD * s + row as f32 * ROW_H * s + ROW_H * s * 0.5;
            let got = asset_row_at(sw, sh, lines, s, r.x + r.w * 0.5, cy);
            if row == 0 {
                assert_eq!(got, None, "点表头不该选中资产");
            } else {
                assert_eq!(got, Some(row - 1), "第 {row} 行应是资产 {}", row - 1);
            }
        }
        // 面板外
        assert_eq!(asset_row_at(sw, sh, lines, s, 1.0, 1.0), None);
        // 只有表头（没有资产）
        assert_eq!(asset_row_at(sw, sh, 1, s, 100.0, 100.0), None);
    }




    use super::*;
    use crate::engine::scene::Transform;
    use glam::Vec3;

    fn scene_with(n: usize) -> Scene {
        let mut s = Scene::new();
        for i in 0..n {
            s.spawn(None, Transform::from_translation(Vec3::new(i as f32, 0.0, 0.0)));
        }
        s
    }

    /// 🔴 检视面板显示的四个字段必须与场景**逐字对应**：
    /// 改了 Transform，面板文字必须跟着变（不是"大概显示了一下"）。
    ///
    /// 反向验证：把 `pos {:.3}` 写成固定字符串 ⇒ 改坐标后文字不变，红。
    #[test]
    fn inspector_lines_reflect_the_actual_transform() {
        let mut s = Scene::new();
        let root = s.spawn(None, Transform::IDENTITY);
        let e = s.spawn(
            Some(root),
            Transform::from_translation(Vec3::new(1.5, -2.0, 3.25)),
        );
        let lines = inspector_lines(&s, Some(e));
        assert_eq!(lines.len(), 16, "行数固定为 16（第 25 批追加 scale 行），面板高度才稳定：{lines:?}");
        assert_eq!(lines[0], format!("#{}", s.index_of(e)));
        assert_eq!(lines[1], "pos 1.500 -2.000 3.250");
        assert_eq!(lines[2], format!("parent #{}", s.index_of(root)));
        assert_eq!(lines[9], "atlas -");
        assert_eq!(lines[10], "env default");
        assert_eq!(lines[11], "snap 0m 0deg");
        assert_eq!(lines[12], "field X (NUM+/-)");
        assert_eq!(lines[13], "beh -");
        assert_eq!(lines[14], "anim -");
        assert_eq!(lines[3], "visible on");
        assert_eq!(lines[4], "tint 0.35 0.85 1.00");
        assert_eq!(lines[5], "emissive 0.00");
        assert_eq!(lines[6], "可编辑", "默认实体应标为可编辑");
        assert_eq!(lines[7], "yaw 0.000");
        assert_eq!(lines[8], "sun default");
        // 改旋转与太阳 ⇒ 文字跟着变
        s.set_local(
            e,
            Transform {
                rotation: glam::Quat::from_rotation_y(1.0),
                ..Transform::IDENTITY
            },
        )
        .unwrap();
        s.set_sun(Some((45.0, 12.5)));
        assert_eq!(inspector_lines(&s, Some(e))[7], "yaw 1.000");
        assert_eq!(inspector_lines(&s, Some(e))[8], "sun 45.0 12.5");
        // 改坐标 ⇒ 文字必须跟着变
        s.set_local(e, Transform::from_translation(Vec3::new(0.0, 0.0, 0.0)))
            .unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[1], "pos 0.000 0.000 0.000");
        // 关掉可见性 ⇒ 文字跟着变
        s.set_visible(e, false).unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[3], "visible off");
        // 改材质 ⇒ 文字跟着变
        s.set_tint(e, [1.0, 0.25, 0.08]).unwrap();
        s.set_emissive(e, 3.5).unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[4], "tint 1.00 0.25 0.08");
        assert_eq!(inspector_lines(&s, Some(e))[5], "emissive 3.50");
        s.set_atlas_cell(e, Some((1, 2)), 2.5).unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[9], "atlas 1,2 x2.50");
        s.set_behavior(e, Some("spin".to_string()), 1.5).unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[13], "beh spin x1.50");
        s.set_anim(
            e,
            Some(crate::engine::scene::AnimState {
                clip: "rigAction".to_string(),
                time: 0.25,
                speed: 1.5,
            }),
        )
        .unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[14], "anim rigAction 0.25 x1.50");
        assert_eq!(lines[15], "scale 1.000 1.000 1.000", "新增 scale 行在末尾（旧索引不动）");
        s.set_local(
            e,
            Transform {
                scale: Vec3::new(1.5, 2.0, 0.5),
                ..Transform::IDENTITY
            },
        )
        .unwrap();
        assert_eq!(inspector_lines(&s, Some(e))[15], "scale 1.500 2.000 0.500");
    }

    #[test]
    fn inspector_buttons_layout_and_hit_test_share_coordinates() {
        let mut s = Scene::new();
        let e = s.spawn(None, Transform::IDENTITY);
        let (sw, sh, sc) = (1280.0, 720.0, 1.0);
        for (want, rect, _) in inspector_buttons_layout(sw, sh, sc) {
            let cx = rect.x + rect.w * 0.5;
            let cy = rect.y + rect.h * 0.5;
            assert_eq!(
                inspector_button_at(&s, Some(e), sw, sh, sc, cx, cy),
                Some(want)
            );
        }
        assert_eq!(inspector_button_at(&s, None, sw, sh, sc, 1000.0, 700.0), None);
        s.set_readonly(e, true).unwrap();
        assert_eq!(
            inspector_button_at(&s, Some(e), sw, sh, sc, 1000.0, 700.0),
            None
        );
    }

    /// 没选中 / 句柄失效时必须给**明确的文字**，不能空着（空面板看不出是没选中还是坏了）。
    #[test]
    fn inspector_lines_are_explicit_when_nothing_is_selected() {
        let mut s = Scene::new();
        assert_eq!(inspector_lines(&s, None), vec!["未选中".to_string()]);
        let e = s.spawn(None, Transform::IDENTITY);
        s.despawn(e).unwrap();
        assert_eq!(inspector_lines(&s, Some(e)), vec!["选中已失效".to_string()]);
    }




    /// 🔴 **编辑态按键路由**：Tab/Backspace/F5 只在编辑态、且只在"按下"时生效。
    ///
    /// 反向验证：把 `if !pressed || mode != Edit` 里的 `!pressed` 去掉 ⇒ 抬起也会触发，红。
    #[test]
    fn key_actions_are_edit_only_and_press_only() {
        use crate::engine::mode::Mode;
        // 编辑态 + 按下 ⇒ 有动作
        assert_eq!(
            key_action(Mode::Edit, KeyKind::Tab, true),
            Some(KeyAction::CycleGizmo)
        );
        assert_eq!(
            key_action(Mode::Edit, KeyKind::Backspace, true),
            Some(KeyAction::Undo)
        );
        assert_eq!(
            key_action(Mode::Edit, KeyKind::F5, true),
            Some(KeyAction::Redo)
        );
        // 抬起 ⇒ 不触发（否则一次按键触发两次）
        assert_eq!(key_action(Mode::Edit, KeyKind::Tab, false), None);
        // 玩法态 ⇒ 完全不拦截（Tab 要留给相机切换）
        for k in [KeyKind::Tab, KeyKind::Backspace, KeyKind::F5] {
            assert_eq!(key_action(Mode::Play, k, true), None, "玩法态不许拦 {k:?}");
        }
        // 其它键 ⇒ 放行
        assert_eq!(key_action(Mode::Edit, KeyKind::Other, true), None);
    }

    /// 🔴 **缩放模式全链路**：抓把手拖 1m ⇒ 缩放翻倍、平移与旋转都不许变。
    ///
    /// 反向验证：把 `scale: start_scale * f` 写成 `scale: start_scale` ⇒ 仍是 1.0，红。
    #[test]
    fn scale_mode_doubles_after_dragging_one_handle() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::new(0.0, 0.0, 5.0),
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let id = s.spawn(None, Transform::from_translation(Vec3::new(0.0, 0.0, 0.0)));
        // 🔴 必须先**点中实体**才会抓把手（`pick_entity` 的半径 0.9m），
        // 所以抓点取把手**中点**（0.5m 处，在半径内），而不是末端 1m 处 —— 后者点不到实体。
        // 我第一版就取在 1m 处，`begin_drag` 直接返回 None。
        let grip = Vec3::new(0.5, 0.0, 0.0);
        let (gx, gy) = crate::engine::gizmo::project_to_ndc(&view, grip).expect("投影");
        let (sel, drag) = begin_drag(&s, &view, (gx, gy), 0.9, crate::engine::gizmo::Mode::Scale, &[]);
        assert_eq!(sel, Some(id));
        let drag = drag.expect("抓中把手就该起拖");
        // 沿 +X 再拖 1m（0.5 → 1.5）：倍率应变 2.0
        let (tx, ty) = crate::engine::gizmo::project_to_ndc(&view, Vec3::new(1.5, 0.0, 0.0))
            .expect("投影");
        assert!(update_drag(&mut s, &view, &drag, (tx, ty)), "必须写回");
        let after = s.local(id).unwrap();
        assert!(
            (after.scale.x - 2.0).abs() < 1e-2,
            "拖一个把手长度应翻倍，实际 {}",
            after.scale.x
        );
        assert!(
            (after.translation - Vec3::ZERO).length() < 1e-6,
            "缩放不许动物体位置：{:?}",
            after.translation
        );
        assert!(
            (after.rotation - glam::Quat::IDENTITY).length() < 1e-6,
            "缩放不许动旋转"
        );
    }

    /// 🔴 **旋转模式的全链路**：按下 → 拖动 → 写回，只改 rotation 不改 translation。
    ///
    /// 反向验证：把 `DragKind::RotateY` 分支写成 `* start_rotation`（忽略增量）⇒ 角度不变，红。
    #[test]
    fn rotate_mode_turns_the_entity_without_moving_it() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::ZERO,
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let id = s.spawn(
            None,
            Transform::from_translation(Vec3::new(0.0, 0.0, -3.0)),
        );
        let (cx, cy) = crate::engine::gizmo::project_to_ndc(&view, Vec3::new(0.0, 0.0, -3.0))
            .expect("投影");
        // 从中心右侧拖到中心上方
        let from = (cx + 0.2, cy);
        let to = (cx, cy + 0.2);
        let (sel, drag) = begin_drag(&s, &view, from, 0.9, crate::engine::gizmo::Mode::Rotate, &[]);
        assert_eq!(sel, Some(id));
        let drag = drag.expect("旋转模式点中物体就该起拖");
        assert!(update_drag(&mut s, &view, &drag, to), "必须写回");
        let after = s.local(id).unwrap();
        let yaw = after.rotation.to_euler(glam::EulerRot::YXZ).0;
        assert!(
            (yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "应转 90°，实际 {}°",
            yaw.to_degrees()
        );
        assert!(
            (after.translation - Vec3::new(0.0, 0.0, -3.0)).length() < 1e-6,
            "旋转不许动物体位置：{:?}",
            after.translation
        );
    }

    /// 🔴 **按下 → 拖动 → 写回** 三段全链路（纯函数层，与鼠标走同一份代码）。
    ///
    /// 相机在原点朝 -Z，实体在 (0,0,-3)；抓住 Y 把手往上拖 0.2 NDC ⇒ 只有 Y 增加。
    ///
    /// 反向验证：把 `update_drag` 里的 `..local` 去掉（只写 translation、丢掉 rot/scale）
    /// ⇒ 第二条断言（旋转必须保住）红。
    #[test]
    fn begin_and_update_drag_move_the_entity_along_the_handle() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::ZERO,
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let id = s.spawn(
            None,
            Transform {
                translation: Vec3::new(0.0, 0.0, -3.0),
                rotation: glam::Quat::from_xyzw(0.0, 0.6, 0.0, 0.8),
                scale: Vec3::splat(2.0),
            },
        );
        // 光标落在 Y 把手（0..1m）中点
        let from = crate::engine::gizmo::project_to_ndc(
            &view,
            Vec3::new(0.0, 0.0, -3.0) + Vec3::Y * 0.5,
        )
        .unwrap();
        let (sel, drag) = begin_drag(&s, &view, from, 0.9, crate::engine::gizmo::Mode::Translate, &[]);
        assert_eq!(sel, Some(id), "应选中该实体");
        let drag = drag.expect("落在把手上必须能起拖");
        // 往上拖
        let to = (from.0, from.1 + 0.2);
        assert!(update_drag(&mut s, &view, &drag, to), "拖动必须写回");
        let after = s.local(id).unwrap();
        assert!(after.translation.y > 0.05, "Y 必须增加：{:?}", after.translation);
        assert!(
            (after.translation.x).abs() < 1e-4 && (after.translation.z + 3.0).abs() < 1e-4,
            "X/Z 不许动：{:?}",
            after.translation
        );
        assert!(
            (after.scale.x - 2.0).abs() < 1e-6 && (after.rotation.w - 0.8).abs() < 1e-6,
            "旋转与缩放必须保住：{:?} / {:?}",
            after.rotation,
            after.scale
        );
    }

    /// 点空白必须**清空选中**且不起拖（否则编辑器里物体再也放不下）。
    #[test]
    fn begin_drag_on_empty_space_clears_selection() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::ZERO,
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        s.spawn(None, Transform::from_translation(Vec3::new(0.0, 0.0, -3.0)));
        let (sel, drag) = begin_drag(&s, &view, (0.9, 0.9), 0.9, crate::engine::gizmo::Mode::Translate, &[]);
        assert_eq!(sel, None, "点空白不该选中任何东西");
        assert!(drag.is_none(), "点空白不该起拖");
    }

    /// 🔴 像素 → NDC 的映射（含 Y 翻转）。四角与中心钉死。
    ///
    /// 反向验证：去掉 `1.0 -`（不翻 Y）⇒ 左上角得 (-1,-1)，红。
    #[test]
    fn ndc_from_pixel_flips_y_and_maps_corners() {
        assert_eq!(ndc_from_pixel(0.0, 0.0, 800.0, 600.0), (-1.0, 1.0));
        assert_eq!(ndc_from_pixel(800.0, 600.0, 800.0, 600.0), (1.0, -1.0));
        assert_eq!(ndc_from_pixel(400.0, 300.0, 800.0, 600.0), (0.0, 0.0));
        // 零尺寸不许除出 inf
        assert_eq!(ndc_from_pixel(10.0, 10.0, 0.0, 0.0), (0.0, 0.0));
    }

    /// 🔴 面板必须**画出选中行**，且只画一行高亮。
    ///
    /// 反向验证：把 `if is_sel` 改成 `if false` ⇒ 高亮 quad 消失，这条红。
    #[test]
    fn editor_panel_highlights_exactly_one_selected_row() {
        let s = scene_with(3);
        let ids: Vec<_> = s.iter_alive().map(|(id, _)| id).collect();
        let q = panel_quads(&s, Some(ids[1]), TreeFilter::All, 0, 1280.0, 720.0, 1.0);
        let sel_rows = q
            .iter()
            .filter(|x| x.color.r == ROW_SEL.r && x.color.g == ROW_SEL.g && x.color.b == ROW_SEL.b)
            .count();
        assert_eq!(sel_rows, 1, "选中行必须且只能高亮一行，实际 {sel_rows}");
    }

    /// 实体的世界坐标必须真的出现在面板里 —— 面板"看得见场景"的最低要求。
    ///
    /// 做法：把 `render_text` 产生的 quad 数量作为代理指标（文本每字符一个 quad），
    /// 比较 1 个实体与 3 个实体的 quad 数：必须随实体数增长。
    /// 反向验证：把行循环改成只画第一行 ⇒ 两者相等，这条红。
    #[test]
    fn editor_panel_draws_a_row_per_entity() {
        // 🔴 **只数"行文本"，不数整块面板**：提示文字里带实体数 `N`，
        // N 的位数变化会让 quad 数跟着变 ⇒ 直接用 `.len()` 比大小测的是**文字长度**，
        // 行循环就算被改成空区间也照样"通过"（实测：改成 `rows[wstart..wstart]` 仍然 NOT-RED）。
        // 隔壁 `editor_panel_bounds_its_rows` 已经因为同一个原因改过一次口径，这条当时漏改。
        let rows_of = |n: usize| {
            panel_quads(&scene_with(n), None, TreeFilter::All, 0, 1280.0, 720.0, 1.0)
                .iter()
                .filter(|q| q.color == BODY || q.color == Color::WHITE)
                .count()
        };
        let a = rows_of(1);
        let b = rows_of(3);
        assert!(b > a, "3 个实体的行文本应比 1 个的多（{a} vs {b}）");
    }

    /// 🔴 超出上限时**不许无限增长**（HUD quad 容量有限）。
    ///
    /// 口径改过一次：原来比的是"MAX_ROWS 条 vs MAX_ROWS+5 条，只许多一行提示"，
    /// 而提示文字里带数字 `N`，N 变长（1 位→2 位→3 位）会让 quad 数跟着变 ⇒
    /// 那条断言测的是**文字长度**，不是"面板有界"。
    /// 现在改成：**超出多少都一样多**（20 条与 200 条的面板必须等大小）。
    ///
    /// 反向验证：去掉 `tree_window` 的窗口裁剪（全画）⇒ 第二条断言红。
    #[test]
    fn editor_panel_is_bounded_regardless_of_entity_count() {
        let base = panel_quads(&scene_with(MAX_ROWS), None, TreeFilter::All, 0, 1280.0, 720.0, 1.0)
            .len();
        let few_more =
            panel_quads(&scene_with(MAX_ROWS + 20), None, TreeFilter::All, 0, 1280.0, 720.0, 1.0)
                .len();
        let lots =
            panel_quads(&scene_with(MAX_ROWS + 200), None, TreeFilter::All, 0, 1280.0, 720.0, 1.0)
                .len();
        // 🔴 口径要说准：提示文字里的 **N 位数不同**（20 vs 200）会让 quad 数差一个字形，
        // 所以不能要求"完全相等"。要测的是**不随实体数增长** ——
        // 若窗口裁剪失效，180 条多出来的行会让差值变成几千。
        let growth = lots.saturating_sub(few_more);
        assert!(
            growth <= 64,
            "从多 20 条到多 200 条，面板只该差一个字形的量（实际差 {growth}：{few_more} → {lots}）"
        );
        assert!(
            lots <= base + 200,
            "面板应只比满屏多一行提示，实际 base={base} lots={lots}"
        );
    }

    #[test]
    fn ctrl_multi_select_toggles_and_highlights_multiple_rows() {
        let s = scene_with(4);
        let ids: Vec<_> = s.iter_alive().map(|(id, _)| id).collect();
        let mut sel = Vec::new();
        assert_eq!(toggle_or_set_selection(&mut sel, Some(ids[0]), false), Some(ids[0]));
        assert_eq!(toggle_or_set_selection(&mut sel, Some(ids[2]), true), Some(ids[2]));
        assert_eq!(toggle_or_set_selection(&mut sel, Some(ids[3]), true), Some(ids[3]));
        assert_eq!(sel, vec![ids[0], ids[2], ids[3]]);
        // Ctrl 点击空白处不能把已有选择集清掉
        assert_eq!(toggle_or_set_selection(&mut sel, None, true), Some(ids[3]));
        assert_eq!(sel.len(), 3);
        let q = panel_quads_multi(&s, &sel, TreeFilter::All, 0, 1280.0, 720.0, 1.0);
        let sel_rows = q
            .iter()
            .filter(|x| x.color.r == ROW_SEL.r && x.color.g == ROW_SEL.g && x.color.b == ROW_SEL.b)
            .count();
        assert_eq!(sel_rows, 3, "多选 3 项应在场景树画出 3 行高亮");
        // 再 Ctrl 点击 #2 应取消其选中
        toggle_or_set_selection(&mut sel, Some(ids[2]), true);
        assert_eq!(sel, vec![ids[0], ids[3]]);
        // 非加选点空白应清空
        assert_eq!(toggle_or_set_selection(&mut sel, None, false), None);
        assert!(sel.is_empty());
    }

    #[test]
    fn key_action_with_mods_routes_ctrl_d_c_v_only_in_edit_mode() {
        use crate::engine::mode::Mode;
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::D, true, true),
            Some(KeyAction::Duplicate)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::C, true, true),
            Some(KeyAction::Copy)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::V, true, true),
            Some(KeyAction::Paste)
        );
        // 未按 Ctrl 或处于 Play 态必须放行
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::D, false, true), None);
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::C, false, true), None);
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::V, false, true), None);
        assert_eq!(key_action_with_mods(Mode::Play, KeyKind::D, true, true), None);
        assert_eq!(key_action_with_mods(Mode::Play, KeyKind::C, true, true), None);
        assert_eq!(key_action_with_mods(Mode::Play, KeyKind::V, true, true), None);
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::D, true, false), None);
    }

    /// 🔴 第 29 批（E3 工具化：场景树键盘导航）：上下键在**当前过滤后的可见行**里移动选中（两端回绕），
    /// 并把滚动窗口跟到选中行；`KeyKind::Up/Down` 只在编辑态路由到 SelectPrev/SelectNext。
    ///
    /// 反向验证：把 `editor.rs` 里 `if true { // tree_nav_wrap` 改成 `if false {` ⇒ 两端不回绕（夹紧），
    /// 「最后一行按 Down 回第一行 / 第一行按 Up 回最后一行」断言红。
    #[test]
    fn tree_keyboard_navigation_steps_wraps_and_scrolls_selected_row() {
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::IDENTITY);
        let b = s.spawn(None, Transform::IDENTITY);
        let c = s.spawn(None, Transform::IDENTITY);
        let rows = vec![a, b, c];
        // 无选中：Down → 第一行；Up → 最后一行
        assert_eq!(step_tree_selection(&rows, None, 1), Some(a));
        assert_eq!(step_tree_selection(&rows, None, -1), Some(c));
        // 中间移动
        assert_eq!(step_tree_selection(&rows, Some(a), 1), Some(b));
        assert_eq!(step_tree_selection(&rows, Some(b), -1), Some(a));
        // 两端回绕
        assert_eq!(step_tree_selection(&rows, Some(c), 1), Some(a), "最后一行 Down 回第一行");
        assert_eq!(step_tree_selection(&rows, Some(a), -1), Some(c), "第一行 Up 回最后一行");
        // 空列表 / 选中不在可见行里
        assert_eq!(step_tree_selection(&[], Some(a), 1), None);
        let other = s.spawn(None, Transform::IDENTITY);
        assert_eq!(
            step_tree_selection(&rows, Some(other), 1),
            Some(a),
            "选中不可见时从第一行开始"
        );
        // 滚动跟随：选中在窗口下方 → 滚到底；在窗口上方 → 滚到选中行；行数少 → 夹紧到 0
        assert_eq!(scroll_to_row(0, 0, 100), 0);
        assert_eq!(scroll_to_row(0, MAX_ROWS + 3, 100), 4);
        assert_eq!(scroll_to_row(20, 2, 100), 2);
        assert_eq!(scroll_to_row(50, 0, 3), 0, "总行数少于窗口时滚动起点夹到 0");
        // 路由：编辑态 Up/Down → SelectPrev/SelectNext；播放态 / 抬起 / Ctrl 修饰 → None
        use crate::engine::mode::Mode;
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::Down, false, true),
            Some(KeyAction::SelectNext)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::Up, false, true),
            Some(KeyAction::SelectPrev)
        );
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::Down, true, true), None);
        assert_eq!(key_action_with_mods(Mode::Play, KeyKind::Down, false, true), None);
        assert_eq!(key_action_with_mods(Mode::Edit, KeyKind::Up, false, false), None);
        // 接线扫描：app_events 把 ArrowUp/ArrowDown 映射进 KeyKind 并处理两个动作
        let ev = include_str!("../app_events.rs");
        assert!(ev.contains("KeyCode::ArrowUp => KeyKind::Up"), "ArrowUp 未映射");
        assert!(ev.contains("KeyCode::ArrowDown => KeyKind::Down"), "ArrowDown 未映射");
        assert!(
            ev.contains("KeyAction::SelectPrev") && ev.contains("KeyAction::SelectNext"),
            "上下键动作未接线"
        );
    }


    /// 🔴 第 32 批（E3 工具化：编辑器多选拖动）：Translate 拖动时其余顶层选中项同量平移
    /// （用主项**吸附后**世界位移、其余项不各自吸附 ⇒ 相对位置保持）；子项不重复平移；
    /// 第 38 批起 Rotate 也收集 extras（组枢轴旋转见下面专属判据）；`top_level_drag_targets`
    /// 排除主项 / 子项 / 只读 / 嵌套。
    ///
    /// 反向验证：把 `editor.rs` 里 `if true { // multi_drag_extras` 改成 `if false {`
    /// ⇒ extras 一个都不动，本判据红。
    #[test]
    fn multi_selection_translate_drag_moves_top_level_extras_by_same_delta() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::new(0.0, 0.0, 5.0),
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::from_translation(Vec3::new(0.0, 0.0, -3.0)));
        let b = s.spawn(None, Transform::from_translation(Vec3::new(2.0, 0.0, -3.0)));
        // 子项放远一点，避免挡住主项的把手点选（pick 半径 0.9）
        let c = s.spawn(Some(a), Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)));
        let d = s.spawn(Some(b), Transform::from_translation(Vec3::new(1.5, 0.0, 0.0)));
        let ro = s.spawn(None, Transform::from_translation(Vec3::new(4.0, 0.0, -3.0)));
        s.set_readonly(ro, true).unwrap();

        let targets = top_level_drag_targets(&s, a, &[a, b, c, d, ro]);
        assert_eq!(targets, vec![b], "只应保留顶层其它项 b：{targets:?}");
        assert!(
            top_level_drag_targets(&s, a, &[b, b]).len() == 1,
            "重复候选要去重"
        );

        let from =
            crate::engine::gizmo::project_to_ndc(&view, Vec3::new(0.0, 0.5, -3.0)).unwrap();
        let (sel, drag) = begin_drag(
            &s,
            &view,
            from,
            0.9,
            crate::engine::gizmo::Mode::Translate,
            &[a, b, c, d, ro],
        );
        assert_eq!(sel, Some(a));
        let drag = drag.expect("落在把手上必须起拖");
        assert_eq!(drag.extras.len(), 1, "extras 应只有 b");
        assert_eq!(drag.extras[0].entity, b);
        let to = (from.0, from.1 + 0.2);
        assert!(update_drag(&mut s, &view, &drag, to));
        let ta = s.local(a).unwrap().translation;
        let tb = s.local(b).unwrap().translation;
        assert!(ta.y > 0.05, "主项要动：{ta:?}");
        assert!(
            (tb.y - ta.y).abs() < 1e-5,
            "b 必须与 a 同量上移：a={ta:?} b={tb:?}"
        );
        assert!((tb.x - 2.0).abs() < 1e-5, "b 的 X 不许动：{tb:?}");
        // 子项 local 不变（随上层走，绝不重复平移）
        assert_eq!(s.local(c).unwrap().translation, Vec3::new(1.5, 0.0, 0.0));
        assert_eq!(s.local(d).unwrap().translation, Vec3::new(1.5, 0.0, 0.0));
        // 幂等：同一目标再 update 一次不累积
        assert!(update_drag(&mut s, &view, &drag, to));
        assert!(
            (s.local(b).unwrap().translation.y - ta.y).abs() < 1e-5,
            "重复 update 不得累积"
        );
        // 第 38 批起 Rotate 也带 extras（组枢轴旋转）
        let pos_a = s.world_matrix(a).unwrap().w_axis.truncate();
        let from2 = crate::engine::gizmo::project_to_ndc(
            &view,
            pos_a + Vec3::new(0.0, 0.5, 0.0),
        )
        .unwrap();
        let before_b = s.local(b).unwrap().translation;
        let (sel2, drag2) = begin_drag(
            &s,
            &view,
            from2,
            0.9,
            crate::engine::gizmo::Mode::Rotate,
            &[a, b],
        );
        assert_eq!(sel2, Some(a));
        let drag2 = drag2.expect("点物体即开始旋转");
        assert_eq!(drag2.extras.len(), 1, "第 38 批起 Rotate 也带 extras");
        // 起拖点在 a 正上方（角度 90°），目标点要**水平偏一点**才有角度增量。
        assert!(update_drag(&mut s, &view, &drag2, (from2.0 + 0.2, from2.1)));
        let yaw_a = s.local(a).unwrap().rotation.to_euler(glam::EulerRot::YXZ).0;
        let yaw_b = s.local(b).unwrap().rotation.to_euler(glam::EulerRot::YXZ).0;
        assert!(
            (yaw_a - yaw_b).abs() < 1e-3,
            "多选旋转两件应同步：a={yaw_a} b={yaw_b}"
        );
        assert_ne!(
            s.local(b).unwrap().translation,
            before_b,
            "组旋转应让 b 绕枢轴公转（不再是原地不动）"
        );
    }


    /// 🔴 第 38 批（E3 工具化：多选 Rotate 组枢轴）：Rotate 拖动时其余顶层选中项绕**组枢轴**
    /// （主项与 extras 起拖时世界位置的平均值）同步旋转 —— 不是各自原地转。
    ///
    /// 反向验证：把 `editor.rs` 里 extras 公转那行
    /// `let nw = pivot + world_delta * (ex.start_world - pivot)`（源码行尾带分号）改成
    /// `let nw = ex.start_world;` ⇒ extras 只原地转、不绕枢轴公转，本判据红。
    #[test]
    fn multi_selection_rotate_drag_orbits_extras_around_group_pivot() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::ZERO,
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::from_translation(Vec3::new(0.0, 0.0, -3.0)));
        let b = s.spawn(None, Transform::from_translation(Vec3::new(2.0, 0.0, -3.0)));
        let (cx, cy) = crate::engine::gizmo::project_to_ndc(&view, Vec3::new(0.0, 0.0, -3.0))
            .expect("投影");
        let (sel, drag) = begin_drag(
            &s,
            &view,
            (cx + 0.2, cy),
            0.9,
            crate::engine::gizmo::Mode::Rotate,
            &[a, b],
        );
        assert_eq!(sel, Some(a));
        let drag = drag.expect("旋转模式点中物体就该起拖");
        assert_eq!(drag.extras.len(), 1, "多选 Rotate 应带上 b");
        assert!(update_drag(&mut s, &view, &drag, (cx, cy + 0.2)), "必须写回");
        let la = s.local(a).unwrap();
        let lb = s.local(b).unwrap();
        let ya = la.rotation.to_euler(glam::EulerRot::YXZ).0;
        let yb = lb.rotation.to_euler(glam::EulerRot::YXZ).0;
        assert!(
            (ya - yb).abs() < 1e-3,
            "a/b 必须转同一角度：{ya} vs {yb}"
        );
        assert!(
            (ya.abs() - std::f32::consts::FRAC_PI_2).abs() < 1e-3,
            "应转 90°，实际 {}°",
            ya.to_degrees()
        );
        // 枢轴 = (1,0,-3)：90° 后 a → (1,0,-2)、b → (1,0,-4)（方向由旋转符号定，这里判中点与公转）
        assert!(
            (la.translation + lb.translation - Vec3::new(2.0, 0.0, -6.0)).length() < 1e-3,
            "两件中点必须仍在枢轴 (1,0,-3)：a={:?} b={:?}",
            la.translation,
            lb.translation
        );
        assert!(
            (la.translation - Vec3::new(0.0, 0.0, -3.0)).length() > 0.5
                && (lb.translation - Vec3::new(2.0, 0.0, -3.0)).length() > 0.5,
            "a/b 都应绕枢轴公转，不是原地：a={:?} b={:?}",
            la.translation,
            lb.translation
        );
    }

    /// 🔴 第 38 批（E3 工具化：多选 Scale 组枢轴）：Scale 拖动时其余顶层选中项绕组枢轴按同一
    /// 倍率缩放位置，且各自 scale 同乘该倍率。
    ///
    /// 反向验证：把 `editor.rs` 里 extras 缩放位置那行
    /// `let nw = pivot + (ex.start_world - pivot) * f`（源码行尾带分号）改成
    /// `let nw = ex.start_world;` ⇒ extras 只变大、位置不绕枢轴缩放，本判据红。
    #[test]
    fn multi_selection_scale_drag_scales_extras_around_group_pivot() {
        let view = crate::engine::gizmo::ViewInfo {
            eye: Vec3::new(0.0, 0.0, 5.0),
            forward: Vec3::new(0.0, 0.0, -1.0),
            right: Vec3::X,
            up: Vec3::Y,
            half_fov_y: std::f32::consts::FRAC_PI_4,
            aspect: 1.0,
        };
        let mut s = Scene::new();
        let a = s.spawn(None, Transform::from_translation(Vec3::ZERO));
        let b = s.spawn(None, Transform::from_translation(Vec3::new(2.0, 0.0, 0.0)));
        let grip = Vec3::new(0.5, 0.0, 0.0);
        let (gx, gy) = crate::engine::gizmo::project_to_ndc(&view, grip).expect("投影");
        let (sel, drag) = begin_drag(
            &s,
            &view,
            (gx, gy),
            0.9,
            crate::engine::gizmo::Mode::Scale,
            &[a, b],
        );
        assert_eq!(sel, Some(a));
        let drag = drag.expect("抓中把手就该起拖");
        assert_eq!(drag.extras.len(), 1, "多选 Scale 应带上 b");
        let (tx, ty) = crate::engine::gizmo::project_to_ndc(&view, Vec3::new(1.5, 0.0, 0.0))
            .expect("投影");
        assert!(update_drag(&mut s, &view, &drag, (tx, ty)), "必须写回");
        let la = s.local(a).unwrap();
        let lb = s.local(b).unwrap();
        assert!(
            (la.scale.x - 2.0).abs() < 1e-2 && (lb.scale.x - 2.0).abs() < 1e-2,
            "两件都应缩放 2 倍：a={:?} b={:?}",
            la.scale,
            lb.scale
        );
        // 枢轴 = (1,0,0)，f=2 ⇒ a → (-1,0,0)、b → (3,0,0)
        assert!(
            (la.translation - Vec3::new(-1.0, 0.0, 0.0)).length() < 1e-2,
            "a 绕枢轴缩放位置错：{:?}",
            la.translation
        );
        assert!(
            (lb.translation - Vec3::new(3.0, 0.0, 0.0)).length() < 1e-2,
            "b 绕枢轴缩放位置错：{:?}",
            lb.translation
        );
    }

    /// 第 47 批（E3 编辑器提示）：标题行按键提示含 TAB/F/Del 三组键、在 720p/1600p 与
    /// 1.0/1.5/2.0 缩放下都放得进面板右边界；面板生产代码真的调用了 `editor_hint_text()`。
    ///
    /// 反向验证：把 `editor_hint_text()` 的文案加长（多塞几组键）⇒ 宽度断言红。
    #[test]
    fn editor_title_hint_fits_and_names_its_keys() {
        let hint = editor_hint_text();
        for key in ["TAB", "F", "Del"] {
            assert!(hint.contains(key), "提示缺按键 {key}：{hint}");
        }
        for scale in [1.0f32, 1.5, 2.0] {
            for sw in [1280.0f32, 2560.0] {
                let x0 = title_hint_x(sw, scale);
                assert!(x0 > 0.0, "提示在 {sw}x{scale} 下放不下（返回 0）");
                let right = (sw - PANEL_W * scale).max(0.0) + PANEL_W * scale - PAD * scale;
                let end = x0 + crate::ui::text_width(hint, 2.0 * scale);
                assert!(
                    end <= right + 0.01,
                    "提示越出面板右边：end={end} right={right}"
                );
            }
        }
        // 接线：生产代码必须真的把提示画进面板（而不只是函数存在）
        // 行尾归一：Windows 检出是 CRLF，不归一 `#[cfg(test)]\nmod ` 切不开（2026-12-29 同步 Linux 回归）
        let src = include_str!("editor.rs").replace("\r\n", "\n");
        let prod = src
            .split("#[cfg(test)]\nmod ")
            .next()
            .unwrap_or("");
        assert!(
            prod.contains("let hint = editor_hint_text();"),
            "面板没有调用 editor_hint_text()（提示函数成了死代码）"
        );
    }
    /// 第 50 批（E3）：资产面板 `PageUp` / `PageDown` 翻屏 —— 键位映射、循环语义与生产接线。
    ///
    /// 反向验证：把 `src/engine/editor.rs` 里 `step_asset_page` 的 `browser.prev_page();`
    /// 改成 `browser.next_page();` ⇒ 上一屏断言红。
    #[test]
    fn editor_asset_page_keys_flip_the_browser_pages() {
        use crate::engine::asset_browser::AssetBrowser;
        use crate::engine::mode::Mode;
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::PageUp, false, true),
            Some(KeyAction::AssetPrevPage)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::PageDown, false, true),
            Some(KeyAction::AssetNextPage)
        );
        assert_eq!(
            key_action_with_mods(Mode::Edit, KeyKind::PageDown, true, true),
            None,
            "Ctrl+PageDown 不抢"
        );
        assert_eq!(
            key_action_with_mods(Mode::Play, KeyKind::PageDown, false, true),
            None,
            "播放态不抢翻屏键"
        );
        let paths: Vec<String> = (0..5)
            .map(|i| format!("assets/props/m{i:02}.glb"))
            .collect();
        let mut b = AssetBrowser::from_paths(paths, 2);
        assert_eq!(b.page(), 0);
        assert_eq!(step_asset_page(&mut b, 1), 1);
        assert_eq!(step_asset_page(&mut b, 1), 2);
        assert_eq!(step_asset_page(&mut b, 1), 0, "末屏下一屏回第一屏");
        assert_eq!(step_asset_page(&mut b, -1), 2, "第一屏上一屏是末屏");
        let ev = include_str!("../app_events.rs");
        assert!(ev.contains("KeyCode::PageUp => KeyKind::PageUp"));
        assert!(ev.contains("KeyCode::PageDown => KeyKind::PageDown"));
        assert!(ev.contains("step_asset_page("), "按键分支必须真调翻屏");
    }

    /// 第 53 批（E3）：`reveal_tree_selection` 让选中项落进可见窗口（AIPC 改选中后场景树跟随）。
    ///
    /// 反向验证：把 `src/engine/editor.rs` 里 `reveal_tree_selection` 的
    /// `Some(pos) => scroll_to_row(offset, pos, rows.len()),` 改成 `Some(_pos) => offset,`
    /// ⇒ 选中窗口外时断言红。
    #[test]
    fn reveal_tree_selection_scrolls_window_to_the_selected_row() {
        let mut scene = crate::engine::scene::Scene::new();
        for _ in 0..40 {
            scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        }
        let rows = tree_rows(&scene, TreeFilter::All);
        assert!(rows.len() >= 40, "夹具应有 40 行以上");
        let far = rows[25];
        assert_eq!(
            reveal_tree_selection(0, &rows, Some(far), MAX_ROWS),
            10,
            "第 26 行应滚到窗口底部（26 - 16 = 10）"
        );
        assert_eq!(
            reveal_tree_selection(10, &rows, Some(far), MAX_ROWS),
            10,
            "已在窗口内不滚"
        );
        assert_eq!(
            reveal_tree_selection(10, &rows, Some(rows[2]), MAX_ROWS),
            2,
            "上方选中要滚回去"
        );
        assert_eq!(reveal_tree_selection(5, &rows, None, MAX_ROWS), 5, "无选中不滚");
        assert_eq!(
            reveal_tree_selection(5, &rows[..20], Some(far), MAX_ROWS),
            4,
            "选中的行不在可见行里时只按行数夹住 offset"
        );
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.matches("self.reveal_tree_selection(prev_selection);")
                .count()
                >= 3,
            "三条写回路径都必须接上滚动跟随"
        );
    }

    /// 第 54 批（E3）：资产面板滚轮命中与点击/绘制共用同一份矩形；编辑态滚轮在资产面板上翻屏
    /// （与 PgUp/PgDn 同一 `step_asset_page`），不再落到相机推拉。
    ///
    /// 反向验证：把 `editor.rs` 里 `cursor_in_asset_panel` 的返回表达式
    /// `px >= r.x && px <= r.x + r.w && py >= r.y && py <= r.y + r.h` 改成 `false`
    /// ⇒ 面板中心点断言红。
    #[test]
    fn asset_panel_wheel_hit_test_shares_the_click_layout() {
        let (sw, sh, sc) = (1280.0, 720.0, 1.0);
        let lines = 5usize;
        let r = asset_panel_rect(sw, sh, lines, sc);
        let cx = r.x + r.w * 0.5;
        let cy = r.y + r.h * 0.5;
        assert!(
            cursor_in_asset_panel(sw, sh, lines, sc, cx, cy),
            "面板中心点必须命中"
        );
        assert!(
            !cursor_in_asset_panel(sw, sh, lines, sc, r.x - 4.0, cy),
            "面板左侧外不算"
        );
        assert!(
            !cursor_in_asset_panel(sw, sh, lines, sc, cx, r.y - 4.0),
            "面板上方外不算"
        );
        assert!(
            !cursor_in_asset_panel(sw, sh, lines, sc, cx, r.y + r.h + 4.0),
            "面板下方外不算"
        );
        assert!(
            !cursor_in_asset_panel(sw, sh, lines, sc, sw - 160.0, cy),
            "右侧场景树区域不是资产面板"
        );
        let ev = include_str!("../app_events.rs");
        assert!(
            ev.contains("cursor_in_asset_panel("),
            "滚轮路径没有接资产面板命中"
        );
        assert!(
            ev.contains("step_asset_page(b, page_delta)"),
            "滚轮路径没有真调翻屏"
        );
    }

    /// 第 55 批（E3）：编辑器按键命令（Ctrl+D / Ctrl+V / 资产面板实例化）走
    /// `run_editor_command` 改选中后也要滚动跟随（与 AIPC 三条路径一致）。
    ///
    /// 反向验证：把 `app_events.rs` 里 `run_editor_command` 的
    /// `self.reveal_tree_selection(prev_selection);` 改成 `// reveal removed` ⇒ 断言红。
    #[test]
    fn editor_key_commands_reveal_their_new_selection() {
        let ev = include_str!("../app_events.rs");
        assert!(
            ev.contains("self.reveal_tree_selection(prev_selection);"),
            "run_editor_command 没接滚动跟随"
        );
        assert!(
            ev.contains("let prev_selection = self.selection;"),
            "run_editor_command 没记下改前的选中"
        );
    }

    /// 第 56 批（E3 布局）：树可见行数随检视块（含插件行 + 底部 18 按钮）动态收缩 ⇒
    /// 树行 + 「↓ 下面还有」提示不再盖到检视块上；绘制/命中/滚动都吃同一份 `tree_visible_rows`。
    ///
    /// 反向验证：把 `editor.rs` 里 `tree_visible_rows` 的
    /// `let usable = (fit.max(1.0) as usize).saturating_sub(1).max(1);` 改成
    /// `let usable = MAX_ROWS;` ⇒ 720p 可编辑选中时断言红（16 行压到检视块上）。
    #[test]
    fn tree_visible_rows_leave_room_for_the_inspector_block() {
        // 可编辑选中 + 1 条插件行（内置 debug.sim）+ 16 条检视行 + 2 条统计 = 19
        let total = 19usize;
        let max_rows = tree_visible_rows(720.0, 1.0, total, true, true);
        assert!(
            max_rows < MAX_ROWS,
            "720p 可编辑选中时不能还是 16 行：{max_rows}"
        );
        let top = tree_rows_top(1.0);
        let base_y = inspector_block_base_y(720.0, 1.0, total, true, true);
        let bottom = top + (max_rows as f32 + 1.0) * ROW_H; // +1 = 「↓ 下面还有」提示行
        assert!(
            bottom <= base_y,
            "树 {max_rows} 行 + 提示行底 {bottom} 盖到检视块顶 {base_y}"
        );
        // 无选中：检视块只剩“未选中”+2 统计 → 16 行仍放得下
        assert_eq!(tree_visible_rows(720.0, 1.0, 3, false, false), MAX_ROWS);
        // 只读选中：按钮不占位 → 16 行仍放得下
        assert_eq!(tree_visible_rows(720.0, 1.0, total, true, false), MAX_ROWS);
        // 2560x1600 / ui_scale=2 也要留出同样余量
        let big = tree_visible_rows(1600.0, 2.0, total, true, true);
        let base_big = inspector_block_base_y(1600.0, 2.0, total, true, true);
        assert!(
            tree_rows_top(2.0) + (big as f32 + 1.0) * ROW_H * 2.0 <= base_big,
            "高分辨率同样不许盖到检视块"
        );
        // 接线：绘制用动态窗口；App 命中/滚动用同一份 helper
        let me = include_str!("editor.rs");
        assert!(me.contains(
            "let max_rows = tree_visible_rows(h, s, total_lines, primary.is_some(), can_edit_mat);"
        ));
        assert!(me.contains("let win = tree_window_n(scroll, total, max_rows);"));
        let win = include_str!("../app_window.rs");
        assert!(win.contains("let max_rows = self.editor_tree_visible_rows();"));
        let upd = include_str!("../app_update.rs");
        assert!(upd.contains("let max_rows = self.editor_tree_visible_rows();"));
    }

    /// 第 58 批（E3）：数值直填绑定“开始编辑时的实体”，选中被 AIPC / 点选换掉后 Enter 不得把
    /// 上一个实体的数值写到新选中上（`commit_target` 返回 None，输入直接丢弃）。
    ///
    /// 反向验证：把 `editor.rs` 里 `commit_target` 的
    /// `if self.target.is_some() && self.target == current_selection {`
    /// 改成 `if self.target.is_some() {` ⇒ 换选中后仍返回旧目标，断言红。
    #[test]
    fn inspector_numeric_edit_commits_only_to_its_target_entity() {
        let mut s = Scene::new();
        let a = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let b = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut ed = InspectorNumericEdit::default();
        assert_eq!(ed.commit_target(Some(a)), None, "没开始编辑时不应有目标");
        ed.cycle_and_begin(&s, Some(a));
        assert_eq!(ed.target, Some(a));
        assert_eq!(ed.commit_target(Some(a)), Some(a), "选中没变→照常提交");
        assert_eq!(ed.commit_target(Some(b)), None, "选中变了→丢弃输入");
        assert_eq!(ed.commit_target(None), None);
        // 重新开始编辑会绑定新选中
        ed.cycle_and_begin(&s, Some(b));
        assert_eq!(ed.commit_target(Some(b)), Some(b));
        let ev = include_str!("../app_events.rs");
        assert!(
            ev.contains("self.inspector_edit.commit_target(self.selection)"),
            "Enter 提交必须走 commit_target"
        );
    }

    /// 第 59 批（E3）：选中变了就取消数值直填（输入属于旧实体；面板不该继续显示编辑态）。
    ///
    /// 反向验证：把 `editor.rs` 里 `cancel_if_selection_changed` 的
    /// `if prev != now && self.active {` 改成 `if false {` ⇒ 换选中后仍 active，断言红。
    #[test]
    fn numeric_edit_cancels_when_selection_changes() {
        let mut s = Scene::new();
        let a = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let b = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let mut ed = InspectorNumericEdit::default();
        ed.cycle_and_begin(&s, Some(a));
        assert!(ed.active);
        assert!(!ed.cancel_if_selection_changed(Some(a), Some(a)), "选中没变不取消");
        assert!(ed.active);
        assert!(ed.cancel_if_selection_changed(Some(a), Some(b)), "换选中要取消");
        assert!(!ed.active);
        ed.cycle_and_begin(&s, Some(b));
        assert!(ed.cancel_if_selection_changed(Some(b), None));
        assert!(!ed.active);
        // 接线：App 的统一选中变化入口必须调它；点选/拖拽/烘焙路径都走 reveal
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.contains(".cancel_if_selection_changed(prev_selection, self.selection)"),
            "统一选中变化入口没取消数值直填"
        );
        let win = include_str!("../app_window.rs");
        assert!(
            win.matches("self.reveal_tree_selection(prev_selection)").count() >= 3,
            "树点击/视图拖拽等直接改选中的入口要走统一跟随"
        );
        let ren = include_str!("../app_render.rs");
        assert!(
            ren.contains("self.reveal_tree_selection(prev_selection)"),
            "烘焙新实体选中要走统一跟随"
        );
    }

    /// 第 60 批（E3 布局）：五档预设分辨率 × 三态（无选中 / 只读选中 / 可编辑选中）下，
    /// 树行+提示、检视文字、底部按钮、资产面板与右侧面板互不覆盖且不越出屏幕（含内置插件行）。
    ///
    /// 反向验证：把 `editor.rs` 里 `inspector_block_base_y` 的 `let btn_reserve = if can_edit_mat {`
    /// 改成 `let btn_reserve = if false {` ⇒ 检视文字压到按钮区，断言红。
    #[test]
    fn editor_panel_layout_stays_inside_presets_at_all_resolutions() {
        let mut s = Scene::new();
        for _ in 0..(MAX_ROWS + 4) {
            s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        }
        let ids: Vec<_> = s.iter_alive().map(|(id, _)| id).collect();
        let extra = ["sim paused x1.00".to_string()];
        for (w, h) in crate::ui::RESOLUTIONS {
            let (sw, sh) = (w as f32, h as f32);
            let scale = (sh / 800.0).clamp(1.0, 3.0);
            for (label, sel_idx, readonly) in [
                ("none", None, false),
                ("readonly", Some(0usize), true),
                ("editable", Some(1usize), false),
            ] {
                s.set_readonly(ids[0], readonly).unwrap();
                let sel = sel_idx.map(|i| ids[i]);
                let lines = inspector_lines_with_edit_and_extra(&s, sel, None, &extra);
                let can_edit_mat = sel.is_some_and(|id| s.is_alive(id) && !s.is_readonly(id));
                let total = lines.len() + 2;
                let base_y = inspector_block_base_y(sh, scale, total, sel.is_some(), can_edit_mat);
                let max_rows = tree_visible_rows(sh, scale, total, sel.is_some(), can_edit_mat);
                let top = tree_rows_top(scale);
                let tree_bottom = top + (max_rows as f32 + 1.0) * ROW_H * scale;
                assert!(
                    tree_bottom <= base_y + 0.5,
                    "{w}x{h} {label}: 树底 {tree_bottom} 盖到检视块 {base_y}"
                );
                let slice: Vec<EntityId> = sel.into_iter().collect();
                let q = panel_quads_with_stats_and_rows(
                    &s, &slice, TreeFilter::All, 0, sw, sh, scale, None, None, &extra,
                );
                assert!(!q.is_empty(), "{w}x{h} {label}: 面板没有 quad");
                assert!(
                    q.iter().all(|x| x.rect.y >= -0.5 && x.rect.y + x.rect.h <= sh + 0.5),
                    "{w}x{h} {label}: 有 quad 越出屏幕上下范围"
                );
                if can_edit_mat {
                    let step = 16.0 * scale;
                    let text_bottom = base_y + (total - 1) as f32 * step + step;
                    let btn_top = inspector_buttons_layout(sw, sh, scale)
                        .iter()
                        .map(|(_, r, _)| r.y)
                        .fold(f32::INFINITY, f32::min);
                    assert!(
                        text_bottom <= btn_top + 0.5,
                        "{w}x{h} {label}: 检视文字底 {text_bottom} 盖按钮顶 {btn_top}"
                    );
                }
                let asset = asset_panel_rect(sw, sh, 9, scale);
                let right_x = (sw - PANEL_W * scale).max(0.0);
                assert!(
                    asset.x + asset.w <= right_x + 0.5,
                    "{w}x{h} {label}: 资产面板压到右侧面板"
                );
            }
        }
    }

    /// 第 61 批（E3）：过滤口径变化（F 键 / AIPC editor.filter）后也要把当前选中滚进窗口
    /// （选中没变、行号变了；旧实现只在选中变化时滚）。
    ///
    /// 反向验证：把 `app_events.rs` 里 F 过滤分支的
    /// `self.scroll_tree_to_selection(); // F-filter-reveal` 改成 `// scroll removed` ⇒ 断言红。
    #[test]
    fn tree_scroll_follows_selection_after_filter_change() {
        let mut s = Scene::new();
        let a = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        for _ in 0..(MAX_ROWS + 8) {
            s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        }
        let b = s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        s.set_readonly(a, true).unwrap();
        let rows_all = tree_rows(&s, TreeFilter::All);
        let rows_edit = tree_rows(&s, TreeFilter::Editable);
        assert!(rows_all.len() > rows_edit.len(), "All 必须多出只读实体");
        assert!(rows_edit.len() > MAX_ROWS, "夹具要溢出窗口");
        let off_edit = reveal_tree_selection(0, &rows_edit, Some(b), MAX_ROWS);
        assert_eq!(off_edit, rows_edit.len() - MAX_ROWS);
        let off_all = reveal_tree_selection(off_edit, &rows_all, Some(b), MAX_ROWS);
        assert_eq!(
            off_all,
            rows_all.len() - MAX_ROWS,
            "切到 All 后应滚到新的末尾位置"
        );
        let ev = include_str!("../app_events.rs");
        assert!(
            ev.contains("self.scroll_tree_to_selection(); // F-filter-reveal"),
            "F 键切过滤后没重新滚动"
        );
        let upd = include_str!("../app_update.rs");
        assert!(
            upd.matches("if self.tree_filter != prev_tree_filter {")
                .count()
                >= 3,
            "AIPC/帧/PLUGIN_CMD 三条写回路径都要在过滤变化后重滚"
        );
        assert!(
            upd.contains("pub(crate) fn scroll_tree_to_selection(&mut self)"),
            "缺少不依赖选中变化的滚动入口"
        );
    }

    /// 第 62 批（E3 布局）：窗口高度连 1 行树 +「下面还有」提示都放不下时，树不画、行点不中，
    /// 检视块从树顶开始排（不盖到树上、不越出屏幕上缘）。
    ///
    /// 反向验证：把 `editor.rs` 里 `tree_visible_rows` 的 `if fit < 2.0 { return 0; }`
    /// 改成 `if false { return 0; }` ⇒ 小窗口下仍返回 ≥1，断言红。
    #[test]
    fn tiny_window_hides_tree_rows_instead_of_overlapping_the_inspector() {
        let mut s = Scene::new();
        for _ in 0..20 {
            s.spawn(None, crate::engine::scene::Transform::IDENTITY);
        }
        let ids: Vec<_> = s.iter_alive().map(|(id, _)| id).collect();
        let (sw, sh, scale) = (640.0f32, 360.0f32, 1.0f32);
        let extra = ["sim paused x1.00".to_string()];
        let total = inspector_lines_with_edit_and_extra(&s, Some(ids[1]), None, &extra).len() + 2;
        assert_eq!(
            tree_visible_rows(sh, scale, total, true, true),
            0,
            "360 高应放不下树行"
        );
        let top = tree_rows_top(scale);
        let x = (sw - PANEL_W * scale) + PANEL_W * scale * 0.5;
        assert_eq!(
            tree_row_at(sw, sh, 20, 0, scale, x, top + 2.0),
            None,
            "没有可见行时树行不许被点中"
        );
        let q = panel_quads_with_stats_and_rows(
            &s,
            &[ids[1]],
            TreeFilter::All,
            0,
            sw,
            sh,
            scale,
            None,
            None,
            &extra,
        );
        assert!(
            q.iter().all(|x| x.color != ROW_SEL),
            "小窗口下不应画树行高亮"
        );
        assert!(
            q.iter().all(|x| x.rect.y >= -0.5),
            "小窗口下不许有 quad 越出屏幕上缘"
        );
        assert!(tree_visible_rows(720.0, 1.0, total, true, true) >= 1);
    }

    /// 第 63 批（E3 布局）：编辑器面板按窗口高度自适应缩放（HUD 的 ui_scale 下限 1.0 会在
    /// 小窗口把面板撑爆）——大屏/预设仍是原缩放，小窗口按 H/553 等比缩小保证面板放得下。
    ///
    /// 反向验证：把 `editor.rs` 里 `editor_ui_scale` 的
    /// `hud_scale.min((screen_h / 553.0).max(0.25))` 改成 `hud_scale` ⇒ 640x360 断言红。
    #[test]
    fn editor_ui_scale_fits_panels_in_small_windows() {
        // 五档预设维持 HUD 缩放
        for (w, h, hud) in [
            (1280.0f32, 720.0f32, 1.0f32),
            (1280.0, 800.0, 1.0),
            (1440.0, 900.0, 1.125),
            (1920.0, 1080.0, 1.35),
            (2560.0, 1600.0, 2.0),
        ] {
            assert_eq!(editor_ui_scale(hud, w, h), hud, "预设 {h} 应维持 HUD 缩放");
        }
        let es = editor_ui_scale(1.0, 640.0, 360.0);
        assert!(
            (es - 360.0 / 553.0).abs() < 1e-6,
            "640x360 应按 H/553 缩到约 0.651：{es}"
        );
        let (sw, sh) = (640.0f32, 360.0f32);
        let total = 19usize;
        let base_y = inspector_block_base_y(sh, es, total, true, true);
        let max_rows = tree_visible_rows(sh, es, total, true, true);
        assert!(max_rows >= 1, "缩放后至少能放 1 行树");
        assert!(
            tree_rows_top(es) + (max_rows as f32 + 1.0) * ROW_H * es <= base_y + 0.5,
            "缩放后树不盖检视块"
        );
        let text_bottom = base_y + (total - 1) as f32 * 16.0 * es + 16.0 * es;
        let btn_top = inspector_buttons_layout(sw, sh, es)
            .iter()
            .map(|(_, r, _)| r.y)
            .fold(f32::INFINITY, f32::min);
        assert!(text_bottom <= btn_top + 0.5, "缩放后检视文字不盖按钮");
        // App 侧编辑器面板调用都走 editor_ui_scale
        let upd = include_str!("../app_update.rs");
        assert!(upd.contains("let sc = crate::engine::editor::editor_ui_scale(raw_sc, sw, sh);"));
        let win = include_str!("../app_window.rs");
        assert!(
            win.matches(
                "crate::engine::editor::editor_ui_scale(self.game.hud.ui_scale(), self.game.hud.screen_w, self.game.hud.screen_h)"
            )
            .count()
                >= 3
        );
        let ev = include_str!("../app_events.rs");
        assert!(ev.contains("crate::engine::editor::editor_ui_scale("));
        let ren = include_str!("../app_render.rs");
        assert!(ren.contains("let scale = crate::engine::editor::editor_ui_scale("));
    }

    /// 第 64 批（E3 布局）：窄窗口下资产面板与右侧面板不重叠——放不下完整 320*s 宽时整块让位
    /// （宽 0：不画、不命中、滚轮不认）；正常宽度位置不变。
    ///
    /// 反向验证：把 `editor.rs` 里 `asset_panel_rect` 的
    /// `let w = if right_limit >= full { full } else { 0.0 };` 改成 `let w = full;`
    /// ⇒ 400x360 下资产面板压到右侧面板，断言红。
    #[test]
    fn asset_panel_yields_when_the_window_is_too_narrow() {
        // 正常：1280x720 @scale1 与原布局一致
        let r = asset_panel_rect(1280.0, 720.0, 9, 1.0);
        assert!((r.x - (1280.0 - 320.0 * 2.0 - 10.0)).abs() < 0.01);
        assert!((r.w - 320.0).abs() < 0.01);
        assert!(r.x + r.w <= 1280.0 - 320.0 + 0.5, "不压右侧面板");
        // 窄：400x360，es≈0.651，完整宽 208 放不下 → 资产面板让位（宽 0）
        let es = editor_ui_scale(1.0, 400.0, 360.0);
        let narrow = asset_panel_rect(400.0, 360.0, 9, es);
        assert_eq!(narrow.w, 0.0, "窄窗口资产面板应让位");
        let lines = 9usize;
        let py = narrow.y + 10.0;
        assert_eq!(
            asset_row_at(400.0, 360.0, lines, es, 5.0, py),
            None,
            "让位后不许命中资产行"
        );
        assert!(
            !cursor_in_asset_panel(400.0, 360.0, lines, es, 5.0, py),
            "让位后滚轮不认资产面板"
        );
        // 刚够宽（2*208.34+6.5≈423.2）仍保留完整面板且不压右侧面板
        let just = asset_panel_rect(430.0, 360.0, 9, es);
        assert!(
            (just.w - 320.0 * es).abs() < 0.01,
            "刚够宽应保留完整资产面板"
        );
        assert!(
            just.x + just.w <= 430.0 - 320.0 * es + 0.5,
            "不压右侧面板"
        );
    }

    /// 第 72 批（E3 布局）：编辑器面板按宽度也自适应缩放——`PANEL_W*s` 不能越出窗口，
    /// 窄窗口下右侧面板/按钮整列会被挤到屏幕外。宽度因子 `screen_w / 320` 与高度因子取小；
    /// 五档预设不受影响（宽度因子远大于 HUD 缩放）。
    ///
    /// 反向验证：把 `editor.rs` 里 `editor_ui_scale` 的 `let by_w = screen_w / PANEL_W;`
    /// 改成 `let by_w = f32::INFINITY;` ⇒ 200x360 断言红。
    #[test]
    fn editor_ui_scale_fits_panels_in_narrow_windows() {
        let (sw, sh) = (200.0f32, 360.0f32);
        let es = editor_ui_scale(1.0, sw, sh);
        assert!((es - 0.625).abs() < 1e-6, "200 宽应缩到 W/320=0.625：{es}");
        let w = PANEL_W * es;
        assert!(w <= sw + 0.01, "右侧面板宽 {w} 越出 {sw} 宽窗口");
        assert!(w > sw - 0.01, "宽度因子应让面板刚好放满窗口");
        let total = 19usize;
        let base_y = inspector_block_base_y(sh, es, total, true, true);
        let max_rows = tree_visible_rows(sh, es, total, true, true);
        assert!(max_rows >= 1, "宽度缩放后仍至少 1 行树：{max_rows}");
        let text_bottom = base_y + (total - 1) as f32 * 16.0 * es + 16.0 * es;
        let mut btn_top = f32::INFINITY;
        for (_, r, _) in inspector_buttons_layout(sw, sh, es) {
            assert!(
                r.x >= -0.01 && r.x + r.w <= sw + 0.01,
                "按钮越出窄窗口：{r:?}"
            );
            btn_top = btn_top.min(r.y);
        }
        assert!(text_bottom <= btn_top + 0.5, "检视文字不盖按钮");
        // 高度够但很窄（320x720）：宽度正好放下（es=1），不会误缩
        assert_eq!(editor_ui_scale(1.0, 320.0, 720.0), 1.0);
        // 五档预设维持原缩放
        for (w, h, hud) in [
            (1280.0f32, 720.0f32, 1.0f32),
            (1280.0, 800.0, 1.0),
            (1440.0, 900.0, 1.125),
            (1920.0, 1080.0, 1.35),
            (2560.0, 1600.0, 2.0),
        ] {
            assert_eq!(editor_ui_scale(hud, w, h), hud, "预设 {w}x{h} 维持原缩放");
        }
    }


    /// 第 76 批（E3 布局）：极小窗口（高度 < 138 = 553*0.25）——旧地板 0.25 会让检视块顶到按钮上；
    /// 下限降到 0.05 后高度因子继续生效，检视文字仍不压按钮、树仍不盖检视块；0 尺寸窗口不除零。
    ///
    /// 反向验证：把 `editor.rs` 里 `editor_ui_scale` 的 `.max(0.05)` 改回 `.max(0.25)`
    /// ⇒ 100 高窗口的缩放断言红。
    #[test]
    fn editor_ui_scale_fits_very_short_windows() {
        let (sw, sh) = (200.0f32, 100.0f32);
        let es = editor_ui_scale(1.0, sw, sh);
        assert!(
            (es - sh / 553.0).abs() < 1e-6,
            "100 高应缩到 H/553≈0.181（不是 0.25 地板）：{es}"
        );
        assert!(PANEL_W * es <= sw + 0.01, "面板宽不该越出 200 宽窗口");
        let total = 19usize;
        let base_y = inspector_block_base_y(sh, es, total, true, true);
        let max_rows = tree_visible_rows(sh, es, total, true, true);
        assert!(
            tree_rows_top(es) + (max_rows as f32 + 1.0) * ROW_H * es <= base_y + 0.5,
            "树不盖检视块（max_rows={max_rows}）"
        );
        let text_bottom = base_y + total as f32 * 16.0 * es;
        let btn_top = inspector_buttons_layout(sw, sh, es)
            .iter()
            .map(|(_, r, _)| r.y)
            .fold(f32::INFINITY, f32::min);
        assert!(
            text_bottom <= btn_top + 0.5,
            "100 高窗口检视文字底 {text_bottom} 压到按钮顶 {btn_top}"
        );
        // 0 尺寸窗口：下限兜住，除以 0 不会进入下游（返回 0.05 而非 0/NaN）
        let z = editor_ui_scale(1.0, 0.0, 0.0);
        assert_eq!(z, 0.05, "0 尺寸窗口应由下限兜住：{z}");
    }


    /// 第 79 批（E3 编辑器提示）：场景树表头在过滤口径下显示「匹配/总数」，不过滤仍只显示总数，
    /// 多选时追加「选N」。
    ///
    /// 反向验证：把 `editor.rs` 里 `tree_header_text` 的 `if filter == TreeFilter::All {`
    /// 改成 `if true {` ⇒ Editable 下表头只报总数，断言红。
    #[test]
    fn tree_header_shows_matched_rows_under_a_filter() {
        let mut scene = Scene::new();
        let n0 = scene.len();
        let a = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let b = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let ro = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        scene.set_readonly(ro, true).expect("标记只读");
        let editable = tree_header_text(&scene, TreeFilter::Editable, &[]);
        assert_eq!(
            editable,
            format!("实体 {}/{} (editable)", n0 + 2, n0 + 3),
            "过滤口径下表头要显示 匹配/总数"
        );
        assert_eq!(
            tree_header_text(&scene, TreeFilter::All, &[]),
            format!("实体 {} (all)", n0 + 3),
            "不过滤时仍只显示总数"
        );
        assert_eq!(
            tree_header_text(&scene, TreeFilter::Editable, &[a, b]),
            format!("实体 {}/{} (editable) 选2", n0 + 2, n0 + 3),
            "多选时追加 选N"
        );
        assert_eq!(
            tree_header_text(&scene, TreeFilter::Editable, &[a]),
            editable,
            "单选不追加 选N"
        );
    }


    /// 第 80 批（E3 撤销/存盘）：交互拖拽直接改 Scene（不走命令表），旧实现没有撤销记录；
    /// 松手提交 `record_drag_undo`：有变化才压一步，空拖/没动不占撤销栈。
    ///
    /// 反向验证：把 `editor.rs` 里 `record_drag_undo` 的 `if before == after {`
    /// 改成 `if false {` ⇒ 空拖也记一步，断言红。
    #[test]
    fn drag_records_one_undo_step_only_when_scene_changed() {
        use crate::engine::undo::UndoStack;
        let mut scene = Scene::new();
        let id = scene.spawn(None, crate::engine::scene::Transform::IDENTITY);
        let before = crate::engine::scene_io::to_toml(&scene).expect("拖拽前快照");
        let mut local = scene.local(id).expect("读局部变换");
        local.translation.x += 2.5;
        scene.set_local(id, local).expect("写回移动后的变换");
        let after = crate::engine::scene_io::to_toml(&scene).expect("拖拽后快照");
        assert_ne!(before, after, "移动后文本应不同");
        let mut undo = UndoStack::new(8);
        assert!(
            record_drag_undo(&mut undo, Some(before.clone()), &after),
            "有变化应记一步"
        );
        assert_eq!(undo.past_len(), 1, "一次拖拽只记一步");
        // 空拖（文本没变）不记
        assert!(
            !record_drag_undo(&mut undo, Some(after.clone()), &after),
            "没动不该记"
        );
        assert_eq!(undo.past_len(), 1, "空拖不占撤销栈");
        // 没有快照（没开始拖 / 非拖拽点击）不记
        assert!(!record_drag_undo(&mut undo, None, &after));
        assert_eq!(undo.past_len(), 1);
        // 撤销恢复的是拖拽前文本
        assert_eq!(undo.undo(after.clone()).as_deref(), Some(before.as_str()));
        // 接线：松手走 finish_editor_drag_undo（app_events），提交走 record_drag_undo（app_window）
        let ev = include_str!("../app_events.rs");
        assert!(
            ev.contains("self.finish_editor_drag_undo();"),
            "松开鼠标要提交拖拽撤销"
        );
        let win = include_str!("../app_window.rs");
        assert!(
            win.contains("crate::engine::editor::record_drag_undo(&mut self.undo, before, &after)"),
            "finish_editor_drag_undo 没调 record_drag_undo"
        );
    }


    /// 第 81 批（E3 撤销/存盘）：失焦 / 光标离开窗口时可能收不到鼠标松开事件，旧实现
    /// `editor_drag` 会挂住（下一次移动继续拖、下一次松手误记撤销）；两处都要结束拖拽。
    ///
    /// 反向验证：把 `app_events.rs` 里 `self.finish_editor_drag_if_active(); // cursor-left-finish`
    /// 这行的调用删掉（只留注释）⇒ CursorLeft 分支的扫描断言红。
    #[test]
    fn editor_drag_finishes_on_focus_loss_and_cursor_leave() {
        let ev = include_str!("../app_events.rs");
        assert_eq!(
            ev.matches("self.finish_editor_drag_if_active();").count(),
            2,
            "失焦与光标离开两处都要结束编辑器拖拽"
        );
        let focus = ev
            .find("WindowEvent::Focused(focused) => {")
            .expect("Focused 分支存在");
        let focus_near: String = ev[focus..].chars().take(600).collect();
        assert!(
            focus_near.contains("self.finish_editor_drag_if_active();"),
            "Focused(false) 分支没结束拖拽"
        );
        let left = ev
            .find("WindowEvent::CursorLeft { .. } => {")
            .expect("CursorLeft 分支存在");
        let left_near: String = ev[left..].chars().take(400).collect();
        assert!(
            left_near.contains("self.finish_editor_drag_if_active();"),
            "CursorLeft 分支没结束拖拽"
        );
        let win = include_str!("../app_window.rs");
        assert!(
            win.contains("pub(crate) fn finish_editor_drag_if_active(&mut self)"),
            "缺少 finish_editor_drag_if_active 方法"
        );
    }


    /// 第 82 批（E3 撤销/存盘）：工程替换（project.load/new）时丢弃进行中的编辑器拖拽与快照——
    /// 旧工程句柄已失效，快照留着会在松手时把旧场景记进新工程的撤销栈。
    ///
    /// 反向验证：把 `app_events.rs` 里编辑器按键路径 `if proj_loaded` 块里的
    /// `self.cancel_editor_drag();` 改成注释 ⇒ 扫描断言红。
    #[test]
    fn project_switch_cancels_editor_drag_and_snapshot() {
        let win = include_str!("../app_window.rs");
        assert!(
            win.contains("pub(crate) fn cancel_editor_drag(&mut self)"),
            "缺少 cancel_editor_drag 方法"
        );
        let upd = include_str!("../app_update.rs");
        assert_eq!(
            upd.matches("self.cancel_editor_drag();").count(),
            3,
            "app_update 三条工程切换路径都要取消编辑器拖拽"
        );
        let ev = include_str!("../app_events.rs");
        assert_eq!(
            ev.matches("self.cancel_editor_drag();").count(),
            1,
            "编辑器按键路径的工程切换也要取消编辑器拖拽"
        );
    }


    /// 第 85 批（E3 撤销/存盘）：选中被 AIPC / 命令（或撤销清选中）换掉时，若编辑器正在拖拽，
    /// `reveal_tree_selection` 要先收尾拖拽（`finish_editor_drag_if_active`），不能继续拖旧实体。
    ///
    /// 反向验证：把 `app_update.rs` 里 `reveal_tree_selection` 的
    /// `self.finish_editor_drag_if_active();` 替换成注释 ⇒ 函数体扫描断言红。
    #[test]
    fn selection_change_finishes_active_editor_drag() {
        let upd = include_str!("../app_update.rs");
        let start = upd
            .find("pub(crate) fn reveal_tree_selection")
            .expect("reveal_tree_selection 存在");
        let near: String = upd[start..].chars().take(900).collect();
        assert!(
            near.contains("self.finish_editor_drag_if_active();"),
            "选中变化路径没有收尾编辑器拖拽"
        );
    }


}
