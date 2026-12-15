//! HUD 覆盖层模块（立即模式，纯数据驱动，自绘 quad）
//!
//! - `HudState`：HUD 状态（血量/弹药/FPS/小地图占位），由游戏逻辑每帧更新
//! - `HudElement`：纯数据模型，描述一个绘制图元（`Quad` / `Bar` / `Text`）
//! - `layout()`：纯函数，把 `HudState` 展开为渲染 quad 列表（位置/尺寸/颜色）
//! - `layout_elements()`：纯函数，输出元素级数据模型（供测试/调试/自定义拍平）
//! - 内置 5x7 位图字体（ASCII 0x20..=0x7E），`render_text()` 把字符串展开为小 quad
//!   列表，自绘文本，无需任何外部字体或依赖
//! - `handle_event()`：输入透传契约（**仅测试覆盖**；主循环的输入由 `app_events.rs` 直接处理）
//!
//! 本模块仅使用 `std`，不引入外部依赖；如将来需要新依赖，在文件头部按
//! `// DEP: crate = version` 声明。
//! 已接入主循环：HUD 布局/绘制（app_render）、菜单/设置/键位面板（app_events/app_update）；
//! 编辑器的 quad/点阵文本也复用本模块。


/// 2D 颜色（RGBA，分量范围 0.0..=1.0）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const WHITE: Color = Color::new(1.0, 1.0, 1.0, 1.0);
    /// 仅测试用（生产配色不取纯黑）；2026-12-15 清理模块级 dead_code 时收进 `cfg(test)`。
    #[cfg(test)]
    pub const BLACK: Color = Color::new(0.0, 0.0, 0.0, 1.0);
    pub const GREEN: Color = Color::new(0.2, 0.9, 0.3, 1.0);
    pub const YELLOW: Color = Color::new(0.95, 0.8, 0.2, 1.0);
    pub const RED: Color = Color::new(0.9, 0.2, 0.2, 1.0);
    pub const CYAN: Color = Color::new(0.2, 0.8, 0.9, 1.0);
    pub const ORANGE: Color = Color::new(0.95, 0.6, 0.2, 1.0);
}

/// 2D 矩形（屏幕坐标，原点左上角，x 向右 / y 向下，单位为像素）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

/// 一个可渲染的四边形（位置/尺寸/颜色）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub rect: Rect,
    pub color: Color,
    /// 🧊 **磨砂玻璃面板**（2026-09-26）：为真时渲染器会把这块 quad 背后的画面
    /// （上一帧的降采样模糊图）当底色，再叠 `color`——菜单/设置/ESC 面板用它。
    /// 别的 quad 一律 false（默认路径逐字节不变）。
    pub glass: bool,
}

impl Quad {
    pub const fn new(rect: Rect, color: Color) -> Self {
        Self { rect, color, glass: false }
    }

    /// 磨砂玻璃面板（见 `glass` 字段）。**只有菜单/设置这类"压在世界之上"的面板该用**：
    /// 它要渲染器先做一次 `swapchain → 模糊图` 的 blit，整帧代价不低。
    pub const fn glass(rect: Rect, color: Color) -> Self {
        Self { rect, color, glass: true }
    }
}

/// 渲染器 HUD quad 缓冲的容量（**单一真源**，`renderer/device.rs` 用它建 buffer）。
///
/// 🔴 2026-11-20：4096 → 8192。游戏内 HUD 改成四方向描边后实测 **4672** 个 quad
/// （`[prep-diag] HUD quad 数`），4096 会把**小地图与调试行静默截断**
/// —— 告警确实打了，但画面只是"少了东西"，肉眼很难归因。
/// 留 ≈75% 余量给将来的 HUD 增项（决议/连杀播报等）。
/// 判据 `in_game_hud_quads_fit_the_renderer_capacity` 钉住这条余量。
pub const HUD_CAPACITY_QUADS: u32 = 8192;

/// HUD 元素（纯数据模型）
#[derive(Debug, Clone, PartialEq)]
pub enum HudElement {
    /// 实心矩形
    Quad(Quad),
    /// 条形（血条/弹药条等）：`back` 为底色，`fill` 为按 `ratio` 缩放宽度的前景色
    Bar { back: Quad, fill: Quad, ratio: f32 },
    /// 文本：左上角 `(x, y)`，`scale` 为像素缩放（1.0 = 5x7 原始大小）
    Text { text: String, x: f32, y: f32, color: Color, scale: f32 },
    /// 文本 + **暗色投影**：用于**直接叠在世界画面上**的 HUD（游戏内）。
    ///
    /// 🔴 存在理由（2026-11-20 实测）：游戏内 HUD 直接压在世界画面上，而明亮的天空是背景 ——
    /// 1080p 无头截图实测三行文字的 WCAG 对比度只有 **1.35 / 1.38 / 1.53 : 1**
    /// （可读下限 4.5:1，肉眼就是"字浮在明亮的天空上读不清"）。
    /// 加一层偏移 1 像素的暗色投影即可把对比度拉回可读区间，且**不改变"无底板"的观感**。
    /// 菜单/结算界面坐在不透明底板上，不需要投影 ⇒ 那些地方仍用 [`Self::Text`]（省一半 quad）。
    TextWorld { text: String, x: f32, y: f32, color: Color, scale: f32 },
}

impl HudElement {
    /// 把元素拍平为渲染 quad 列表：
    /// - `Quad` → 自身
    /// - `Bar` → 背景 + 按比例宽度的填充，共 2 个 quad
    /// - `Text` → 由 5x7 位图字体展开为若干小 quad
    pub fn to_quads(&self, out: &mut Vec<Quad>) {
        match self {
            HudElement::Quad(q) => out.push(*q),
            HudElement::Bar { back, fill, ratio } => {
                out.push(*back);
                let ratio = ratio.clamp(0.0, 1.0);
                let mut fill_rect = fill.rect;
                fill_rect.w = fill.rect.w * ratio;
                out.push(Quad::new(fill_rect, fill.color));
            }
            HudElement::TextWorld { text, x, y, color, scale } => {
                // **四方向描边**（上/下/左/右各一次），再画正文。
                //
                // 🔴 为什么不是单方向投影（2026-11-20 实测）：先试了"右下偏移 1px"的投影，
                // 局部暗边覆盖率只从 0.7% 升到 78.9%，但**左上边缘仍直接贴着明亮的天空** ——
                // 放大看图里橙色那行依然读不清。四方向才是真正的"描边"：
                // 每一笔的四周都有暗色，与背后是明亮的天空还是夜空无关。
                //
                // 代价：游戏内 HUD 文字 quad ×5。这是**可以接受**的，因为
                // 菜单/结算都走 [`Self::Text`]（不描边、坐在不透明底板上），
                // 只有叠在世界画面上的那十几行文字多花 4 份。
                let off = (*scale * 0.5).max(1.0);
                let shadow = Color::new(0.0, 0.0, 0.0, 0.85 * color.a);
                for (dx, dy) in [(-off, 0.0), (off, 0.0), (0.0, -off), (0.0, off)] {
                    render_text(text, *x + dx, *y + dy, shadow, *scale, out);
                }
                render_text(text, *x, *y, *color, *scale, out);
            }
            HudElement::Text { text, x, y, color, scale } => {
                render_text(text, *x, *y, *color, *scale, out);
            }
        }
    }
}

/// 当前画面（由游戏状态机驱动，HUD 只做纯布局）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HudScreen {
    /// 游戏中：血条/弹药/分数/波次/准星
    #[default]
    Game,
    /// 开始菜单：标题 + 操作提示
    Start,
    /// 死亡结算：分数 + 重开提示
    GameOver,
    /// 设置面板：音量/灵敏度/键位
    Settings,
}

/// 分辨率选项（设置面板 RESOLUTION 行循环切换；索引与 config.rs 持久化的 resolution 对齐）
/// 含 16:10 档位 1280x800：16:10 显示器首次运行默认用它（见 main.rs 默认分辨率选择）
pub const RESOLUTIONS: [(u32, u32); 5] = [
    (1280, 720),
    (1280, 800),
    (1600, 900),
    (1920, 1080),
    (2560, 1600),
];
/// 分辨率显示名（设置面板/日志用，ASCII 大写，位图字体可用）
pub const RESOLUTION_LABELS: [&str; 5] =
    ["1280x720", "1280x800", "1600x900", "1920x1080", "2560x1600"];
/// 画质选项（0=LOW / 1=MEDIUM / 2=HIGH；索引 = config.rs 持久化的 quality）
pub const QUALITY_LABELS: [&str; 3] = ["LOW", "MEDIUM", "HIGH"];

/// 键位绑定动作（枚举顺序 = 设置面板键位行顺序，`selected_action()` 索引映射依赖此顺序）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingAction {
    /// 前进
    Forward,
    /// 后退
    Backward,
    /// 左移
    Left,
    /// 右移
    Right,
    /// 换弹
    Reload,
    /// 开火
    Fire,
    /// 跳跃
    Jump,
    /// 菜单/设置
    Menu,
}

/// 全部键位动作的**顺序唯一真源**：设置面板的键位行顺序 = 本数组顺序。
/// `KeyBindings::action_for` / `HudState::selected_action` / 设置面板绘制都取自这里，
/// 别再各写一份平行数组（写过三份，靠注释同步）。
pub const ALL_ACTIONS: [BindingAction; 8] = [
    BindingAction::Forward,
    BindingAction::Backward,
    BindingAction::Left,
    BindingAction::Right,
    BindingAction::Reload,
    BindingAction::Fire,
    BindingAction::Jump,
    BindingAction::Menu,
];

/// 设置面板行索引的**唯一真源**。行 = 3 个滑条（0 音量 / 1 灵敏度 / 2 音乐）
/// + 2 个循环项（3 分辨率 / 4 画质）+ `ALL_ACTIONS.len()` 个键位行（5..）。
///
/// 🔴 **为什么要收口**（2026-09-26 的真实缺陷）：这些数字原先散在四处各写一遍
/// （`settings_elements` 的绘制、`cycle_settings_selection` 的 `% 13`、`selected_action`
/// 的 `5..=12`、`main.rs::settings_click` 的 `0..7`）—— 结果**绘制画了 8 行键位，
/// 鼠标点击只遍历 7 行，菜单键那一行点不中**，而键盘 Tab 能到（它按 `% 13` 循环）。
/// 两条路径看着都"对"，差别只是一个字面量。
pub const SETTINGS_SLIDER_ROWS: usize = 3;
/// 循环项（分辨率/画质）行数，紧跟在滑条行之后
pub const SETTINGS_DISPLAY_ROWS: usize = 2;
/// 第一个键位行的行号（= 滑条 + 循环项）
pub const SETTINGS_KEY_ROW_BASE: u8 = (SETTINGS_SLIDER_ROWS + SETTINGS_DISPLAY_ROWS) as u8;
/// 面板总行数（Tab 循环的模）
pub const SETTINGS_ROW_COUNT: u8 = SETTINGS_KEY_ROW_BASE + ALL_ACTIONS.len() as u8;
/// 键位行标签（顺序与 `ALL_ACTIONS` 一一对应；用英文动作名会让面板变回全 ASCII，故保留中文）
pub const KEY_ROW_LABELS: [&str; 8] = ["前进", "后退", "左移", "右移", "换弹", "开火", "跳跃", "菜单"];

// 编译期契约：行数必须**派生**自动作表，而不是另一个字面量。
const _: () = assert!(
    SETTINGS_KEY_ROW_BASE as usize == SETTINGS_SLIDER_ROWS + SETTINGS_DISPLAY_ROWS
        && SETTINGS_ROW_COUNT as usize == SETTINGS_KEY_ROW_BASE as usize + ALL_ACTIONS.len(),
    "设置面板行数与动作表脱钩：请改 SETTINGS_* 常量，不要在别处写死行号"
);

/// 设置面板几何（**设计空间**，`ui_scale` 折算由调用方做）。
///
/// 绘制（`settings_elements`）与命中测试（`main.rs::settings_click`）共用同一份几何 ——
/// 旧版两处各算一遍，还留了一句"布局必须与 ui.rs 一致"的注释当契约。注释挡不住漂移。
#[derive(Clone, Copy, Debug)]
pub struct SettingsLayout {
    pub bar_w: f32,
    pub bar_h: f32,
    pub label_w: f32,
    pub row_h: f32,
    pub start_y: f32,
    pub left: f32,
    pub key_start_y: f32,
    pub key_row_h: f32,
}

impl SettingsLayout {
    /// 键位行高（比滑条行矮：8 行要挤在中下部）
    pub const KEY_ROW_H: f32 = 18.0;
    /// 键位列表与循环项之间的空隙
    pub const KEY_LIST_GAP: f32 = 24.0;

    pub fn new(design_w: f32, design_h: f32) -> Self {
        let bar_w = (design_w * 0.32).min(320.0);
        let label_w = 160.0;
        let row_h = 34.0;
        let start_y = design_h * 0.28;
        Self {
            bar_w,
            bar_h: 20.0,
            label_w,
            row_h,
            start_y,
            left: design_w * 0.5 - (label_w + bar_w + 16.0) * 0.5,
            key_start_y: start_y + SETTINGS_KEY_ROW_BASE as f32 * row_h + Self::KEY_LIST_GAP,
            key_row_h: Self::KEY_ROW_H,
        }
    }

    /// 滑条/循环项某一行的顶部 y
    pub fn row_y(&self, row: u8) -> f32 {
        self.start_y + row as f32 * self.row_h
    }

    /// 第 i 个键位行的顶部 y
    pub fn key_row_y(&self, i: usize) -> f32 {
        self.key_start_y + i as f32 * self.key_row_h
    }

    /// 滑条条体的左边界 x（标签右侧）
    pub fn bar_left(&self) -> f32 {
        self.left + self.label_w
    }
}

/// 设置面板命中测试（纯函数，可单测）：返回设计空间 y 落在哪一行。
///
/// 契约：**画出来的每一行都必须点得到**（`0..SETTINGS_ROW_COUNT` 全覆盖），
/// 行号与 `selected_action` / Tab 循环同一套编号。
pub fn settings_row_at(layout: &SettingsLayout, y: f32) -> Option<u8> {
    for i in 0..SETTINGS_SLIDER_ROWS {
        let ry = layout.row_y(i as u8);
        if y >= ry && y <= ry + layout.bar_h {
            return Some(i as u8);
        }
    }
    for i in 0..SETTINGS_DISPLAY_ROWS {
        let row = SETTINGS_SLIDER_ROWS as u8 + i as u8;
        let ry = layout.row_y(row);
        if y >= ry && y <= ry + layout.bar_h {
            return Some(row);
        }
    }
    for i in 0..ALL_ACTIONS.len() {
        let ry = layout.key_row_y(i);
        if y >= ry && y <= ry + layout.key_row_h {
            return Some(SETTINGS_KEY_ROW_BASE + i as u8);
        }
    }
    None
}

/// 键位配置（纯数据，u32 物理键码 = winit 0.30 `KeyCode` 枚举序号，非 USB HID 码）
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyBindings {
    /// 前进键
    pub move_forward: u32,
    /// 后退键
    pub move_backward: u32,
    /// 左移键
    pub move_left: u32,
    /// 右移键
    pub move_right: u32,
    /// 换弹键
    pub reload: u32,
    /// 菜单/设置键
    pub menu: u32,
    /// 开火键（默认 0 = 无键盘开火，用鼠标左键）
    pub fire: u32,
    /// 跳跃键
    pub jump: u32,
}

impl KeyBindings {
    /// 默认键位：W/S/A/D 移动、R 换弹、MENU 键设置、SPACE 开火。
    ///
    /// 键码是 winit 0.30 `KeyCode` 枚举序号（KeyW=41/KeyS=37/KeyA=19/KeyD=22/
    /// KeyR=36/ContextMenu=54/Space=62），不是 USB HID 码；由测试
    /// `winit_keycode_indices_match_table` 锁死，winit 升级导致序号漂移会立刻暴露。
    pub fn defaults() -> Self {
        Self {
            move_forward: 41,  // KeyW
            move_backward: 37, // KeyS
            move_left: 19,     // KeyA
            move_right: 22,    // KeyD
            reload: 36,        // KeyR
            menu: 54,          // ContextMenu（物理菜单键）
            fire: 0,           // 无键盘开火（鼠标左键开火；2026-08-15 Space 改为跳跃）
            jump: 62,          // Space（跳跃）
        }
    }

    /// 动作的默认键码（W/S/A/D 移动、R 换弹、MENU 键设置、SPACE 开火）
    pub fn default_code(action: BindingAction) -> u32 {
        match action {
            BindingAction::Forward => 41,  // KeyW
            BindingAction::Backward => 37, // KeyS
            BindingAction::Left => 19,     // KeyA
            BindingAction::Right => 22,    // KeyD
            BindingAction::Reload => 36,   // KeyR
            BindingAction::Fire => 0,      // 无（鼠标左键开火）
            BindingAction::Jump => 62,     // Space（跳跃）
            BindingAction::Menu => 54,     // ContextMenu
        }
    }

    /// 查询指定动作当前绑定的键码
    pub fn code_for(&self, action: BindingAction) -> u32 {
        match action {
            BindingAction::Forward => self.move_forward,
            BindingAction::Backward => self.move_backward,
            BindingAction::Left => self.move_left,
            BindingAction::Right => self.move_right,
            BindingAction::Reload => self.reload,
            BindingAction::Fire => self.fire,
            BindingAction::Jump => self.jump,
            BindingAction::Menu => self.menu,
        }
    }

    /// 按 `ALL_ACTIONS` 顺序返回第一个绑定该键码的动作（互斥后通常唯一，顺序仅兜底）
    pub fn action_for(&self, code: u32) -> Option<BindingAction> {
        ALL_ACTIONS
            .into_iter()
            .find(|&a| self.code_for(a) == code)
    }

    /// 动作显示名（设置面板/按键提示用，ASCII 大写）
    pub fn action_name(action: BindingAction) -> &'static str {
        match action {
            BindingAction::Forward => "FORWARD",
            BindingAction::Backward => "BACKWARD",
            BindingAction::Left => "LEFT",
            BindingAction::Right => "RIGHT",
            BindingAction::Reload => "RELOAD",
            BindingAction::Fire => "FIRE",
            BindingAction::Jump => "JUMP",
            BindingAction::Menu => "MENU",
        }
    }

    /// 把动作绑定到新键码；同时把其它所有"当前键码 == code"的动作重置回各自默认键码。
    ///
    /// 互斥原因：同一键码同时绑定两个动作时，按下该键会产生歧义行为，
    /// 因此优先保证新绑定生效，冲突动作一律退回默认键位。
    pub fn bind(&mut self, action: BindingAction, code: u32) {
        // 🔴 **先记下本动作原来的键码**：冲突复位时要用它做**交换**
        // （2026-10-15，外部复核指出第 3 条后半，已对着代码确认）。
        let old_code = self.code_for(action);
        let slot = match action {
            BindingAction::Forward => &mut self.move_forward,
            BindingAction::Backward => &mut self.move_backward,
            BindingAction::Left => &mut self.move_left,
            BindingAction::Right => &mut self.move_right,
            BindingAction::Reload => &mut self.reload,
            BindingAction::Fire => &mut self.fire,
            BindingAction::Jump => &mut self.jump,
            BindingAction::Menu => &mut self.menu,
        };
        *slot = code;
        // 冲突处理：把 `code` 让给**本次要绑的动作**，原占用者换到本动作的旧键码上。
        //
        // 🔴 **两处修正**（2026-10-15，外部复核指出第 3 条，已对着代码确认）：
        //
        // **① 遍历 `ALL_ACTIONS`，不要手抄数组。**
        //    原来这里手抄了一份 **7 元素**数组（`Forward..Menu`，**漏了 `Jump`**），
        //    而紧跟其后的 `match other` 却有 **8 个分支**（含 `Jump`）
        //    ⇒ 同一个函数里自相矛盾：`Jump` 分支是**死代码**，
        //    把「跳跃」绑到某个键、再把别的动作绑到同一个键时，`Jump` **不会**被复位
        //    ⇒ 两个动作共用一键。
        //    `ALL_ACTIONS` 的文档本来就写着它是"顺序唯一真源，别再各写一份平行数组"
        //    —— 这就是第 4 份手抄。
        //
        // **② 复位要换成"交换"，不能复位回默认键码。**
        //    原来的做法是把占用者重置为**它自己的默认键码**。但当 `code` 恰好**就是**
        //    那个默认键码时（例：把 `Backward` 绑到 `Forward` 的默认键 `41`），
        //    复位结果还是 `41` ⇒ **两个动作都持有 41**，
        //    而 `action_for(41)` 按 `ALL_ACTIONS` 顺序返回**第一个**命中的 `Forward`
        //    ⇒ **玩家刚绑好的 `Backward` 完全失效**（按键仍走 Forward），
        //    这与本函数注释声明的目标「避免两个动作共用同一键」**直接矛盾**。
        //    ⇒ 改成交换：占用者拿到**本动作原来的键码**，两边都真的生效。
        for other in ALL_ACTIONS {
            if other != action && self.code_for(other) == code {
                // 占用者让出 `code`，换到本动作原来的键码（`old_code`）上
                let target = if Self::default_code(other) == code {
                    old_code
                } else {
                    Self::default_code(other)
                };
                match other {
                    BindingAction::Forward => self.move_forward = target,
                    BindingAction::Backward => self.move_backward = target,
                    BindingAction::Left => self.move_left = target,
                    BindingAction::Right => self.move_right = target,
                    BindingAction::Reload => self.reload = target,
                    BindingAction::Fire => self.fire = target,
                    BindingAction::Jump => self.jump = target,
                    BindingAction::Menu => self.menu = target,
                }
            }
        }
    }

    /// 常见键码 → 显示名（供设置面板文本）；其余回退 `KEY#<code>`
    pub fn label(code: u32) -> String {
        match code {
            // 序号 = winit 0.30 KeyCode 枚举隐式值（0,1,2,...），见 keyboard.rs
            0 => "GRAVE".to_string(),
            1 => "BACKSLASH".to_string(),
            2 => "LBRACKET".to_string(),
            3 => "RBRACKET".to_string(),
            4 => "COMMA".to_string(),
            5..=14 => char::from(b'0' + (code - 5) as u8).to_string(),
            15 => "EQUALS".to_string(),
            16 => "INTL-BS".to_string(),
            19..=44 => char::from(b'A' + (code - 19) as u8).to_string(),
            45 => "MINUS".to_string(),
            46 => "PERIOD".to_string(),
            47 => "APOSTROPHE".to_string(),
            48 => "SEMICOLON".to_string(),
            49 => "SLASH".to_string(),
            50 => "LALT".to_string(),
            51 => "RALT".to_string(),
            52 => "BACKSPACE".to_string(),
            53 => "CAPSLOCK".to_string(),
            54 => "MENU".to_string(),
            55 => "LCTRL".to_string(),
            56 => "RCTRL".to_string(),
            57 => "ENTER".to_string(),
            58 => "LSUPER".to_string(),
            59 => "RSUPER".to_string(),
            60 => "LSHIFT".to_string(),
            61 => "RSHIFT".to_string(),
            62 => "SPACE".to_string(),
            63 => "TAB".to_string(),
            72 => "DELETE".to_string(),
            73 => "END".to_string(),
            74 => "HELP".to_string(),
            75 => "HOME".to_string(),
            76 => "INSERT".to_string(),
            77 => "PAGEDOWN".to_string(),
            78 => "PAGEUP".to_string(),
            79 => "DOWN".to_string(),
            80 => "LEFT".to_string(),
            81 => "RIGHT".to_string(),
            82 => "UP".to_string(),
            83 => "NUMLOCK".to_string(),
            84..=93 => format!("NUM{}", code - 84),
            94 => "NUM+".to_string(),
            99 => "NUM.".to_string(),
            100 => "NUM/".to_string(),
            101 => "NUMENTER".to_string(),
            109 => "NUM*".to_string(),
            113 => "NUM-".to_string(),
            114 => "ESC".to_string(),
            117 => "PRINTSCREEN".to_string(),
            118 => "SCROLLLOCK".to_string(),
            119 => "PAUSE".to_string(),
            159..=170 => format!("F{}", code - 158),
            other => format!("KEY#{}", other),
        }
    }

    /// 保留系统键（设置面板导航/截图/垂直移动/补给），不可作为可重绑定键位
    pub fn is_reserved(code: u32) -> bool {
        // 🔴 **凡是"硬编码处理、不在 `BindingAction` 表里"的键都必须保留**
        // （2026-10-20，第 14 批复核第 5 条）：
        // 这些键在 `lib.rs` 的键盘处理里**先于**绑定表被消费（C/Z/X/Shift 甚至不 return），
        // 一旦允许绑定到它们，按一下会触发两个动作（例：Jump 绑到 C ⇒ 边蹲边跳；
        // Reload 绑到 X ⇒ 换弹同时吃掉一个医疗包）。
        //
        // 既有保留键：KeyE=23 / KeyN=32 / KeyQ=35 / Enter=57 / Tab=63 / Escape=114 / F12=170
        // 新增（硬编码玩法键）：KeyB=20(切火) KeyC=21(蹲) KeyG=25(雷) KeyX=42(药)
        //   KeyZ=44(趴) Slash=49(命令框) ShiftL=60/ShiftR=61(冲刺) F5=163(热重载)
        //   数字键 Digit0..9 = 5..=14（切枪）
        matches!(
            code,
            20 | 21 | 23 | 25 | 32 | 35 | 42 | 44 | 49 | 57 | 60 | 61 | 63 | 114 | 163 | 170
        ) || (5..=14).contains(&code)
    }
}

/// HUD 状态（每帧由游戏逻辑更新，`layout()` 读取它生成绘制命令）
#[derive(Debug, Clone, PartialEq)]
pub struct HudState {
    /// 屏幕宽度（像素）
    pub screen_w: f32,
    /// 屏幕高度（像素）
    pub screen_h: f32,
    /// 当前血量
    pub health: f32,
    /// 血量上限
    pub max_health: f32,
    /// 手电电量 0..1（夜间才显示电量条）
    pub battery: f32,
    /// 是否显示电量条（夜间且电量未满；白天不占画面）
    pub battery_visible: bool,
    /// 当前弹药数
    pub ammo: u32,
    /// 弹匣容量
    pub max_ammo: u32,
    /// 备弹（弹匣外，随换弹补充）
    pub reserve: u32,
    /// 最近一帧 FPS（用于 FPS 文本显示）
    pub fps: f32,
    /// 小地图占位是否显示
    pub minimap_visible: bool,
    /// 当前得分
    pub score: u64,
    /// 当前波次
    pub wave: u32,
    /// 波间倒计时（秒，>0 时顶部显示"下一波"）
    pub countdown: f32,
    /// survive 总波数（0 = 非 survive 规则；game.rs 每帧同步，HUD 显示 "WAVE x/N"）
    pub survive_waves: u32,
    /// 当前画面（游戏/菜单/结算）
    pub screen: HudScreen,
    /// 设置面板是否打开（由 `toggle_settings()` 切换，接入主循环后用于拦截游戏输入）
    pub settings_open: bool,
    /// 音量（0..=1，默认 0.8）
    pub volume: f32,
    /// 音乐音量（0..=1，默认 0.6；独立于总音量，作用于 Mixer 的 Music 通道）
    pub music_volume: f32,
    /// 鼠标灵敏度（0..=1，默认 0.5）
    pub sensitivity: f32,
    /// 分辨率索引（0..=4，对应 5 档 `RESOLUTIONS`；默认按显示器宽高比取 0=1280x720 或 1=1280x800）
    pub resolution_index: u8,
    /// 画质索引（0..=2，对应 QUALITY_LABELS；默认 1 = MEDIUM）
    pub quality_index: u8,
    /// 路径追踪全景渲染开关（2026-08-29：默认 true）
    pub pt_enable: bool,
    /// PT 曝光标定值（`config.rs` 读入、`RV3D_PT_EXPOSURE` 可覆盖；**刻意不进设置面板** ——
    /// 它绑在光栅 tone 曲线上，是标定值不是玩家选项，见 `ray_tracer.rs`）
    pub pt_exposure: f32,
    /// 键位配置（默认 WASD + R + ESC + SPACE）
    pub key_bindings: KeyBindings,
    /// 设置面板当前选中项（0=音量 / 1=灵敏度 / 2=音乐 / 3=分辨率 / 4=画质 / 5..=12=键位，Tab 循环）
    pub settings_selection: u8,
    /// 当前武器名（HUD 弹药行显示，如 "AK-12 风暴 7.62×39mm"）
    pub weapon_name: String,
    /// 是否处于切枪计时（切换期间禁用开火/换弹）
    pub switching: bool,
    /// 手榴弹库存（HUD 显示；0..=2，G 投掷、N 补给）
    pub grenades: u32,
    /// 腰射准星扩散量 0..=1（2026-09-12 第⑤条）：由 `GameState::crosshair_spread()` 每帧写入。
    /// 站起来/冲刺/连发时变大，蹲下/趴下时收拢 —— 让玩家能读出自己的散布状态。
    pub crosshair_spread: f32,
    /// 医疗包库存（HUD 显示；X 键使用）
    pub medkits: u32,
    /// 打药进度 0..=1（>0 时 HUD 提示正在打药）
    pub heal_progress: f32,
    /// 命中标记剩余显示时间（秒，>0 时准星外圈闪一下）
    pub hit_marker_timer: f32,
    /// 是否正在换弹（由游戏逻辑写入）
    pub reloading: bool,
    /// 换弹进度（0..=1）
    pub reload_progress: f32,
    /// 当前关卡（默认 1，由 game.rs 每帧同步）
    pub level: u32,
    /// 正在等待重新绑定的动作（None = 无；Some = 设置面板等待按键）
    pub rebinding: Option<BindingAction>,
    /// 退出确认：ESC 首次按下置位（HUD 提示再按一次退出），任意其它键取消
    pub confirm_quit: bool,
    /// 任务目标进度（已歼灭/目标；0/0 = 未启用），game.rs 每帧同步
    pub objective: (u32, u32),
    /// 占领据点状态（id/归属/进度 0..=1），game.rs 每帧同步；空 = 无据点
    pub capture_points: Vec<(String, Option<crate::engine::ai::Team>, f32)>,
    /// 胜利横幅（任务目标达成时置位；重开/升关/新一轮时由 game.rs 清除）
    pub victory_banner: Option<String>,
    /// 累计运行时间（秒，由 `tick(dt)` 累加，驱动开始菜单闪烁）
    pub elapsed: f32,
    /// 击杀提示（右上角 feed，最多保留 4 条；每帧由 `tick_kill_feed(dt)` 老化）
    pub kill_feed: Vec<KillFeedEntry>,
    /// ESC 菜单是否打开（毛玻璃菜单：退出游戏 / 设置）
    pub esc_menu_open: bool,
    /// ESC 菜单当前选中项（0=退出游戏 1=设置）
    pub esc_menu_selection: u8,
    /// 开镜瞄准中（main.rs 每帧同步；准星收窄、枪模居中提示）
    pub ads: bool,
    /// 小地图单位快照：(x, z, 阵营 0=红方 1=蓝方)；每帧由 game 同步
    pub mm_units: Vec<(f32, f32, u8)>,
    /// 小地图障碍快照：(x, z, half_w, half_d, 种类 0=墙 1=栅栏 2=树 3=建筑 4=废墟)
    pub mm_obstacles: Vec<(f32, f32, f32, f32, u8)>,
    /// 小地图玩家世界位置 (x, z)
    pub mm_player: [f32; 2],
    /// 玩家朝向（弧度，小地图旋转使"前方朝上"）
    pub mm_yaw: f32,
}

/// 击杀提示条目（战地风格右上角 feed）
#[derive(Debug, Clone, PartialEq)]
pub struct KillFeedEntry {
    /// 显示文本（2026-09-15 起为中文，如 `"击杀 蓝方 #12"` / `"红方 击杀 蓝方 #7"` / `"你被击杀了"`）
    ///
    /// 中文能直接渲染是因为 `render_text` 有 CJK 分支（见本文件 `is_cjk` 那一段），
    /// 而不是因为这里改了什么 —— 这条以前是英文，纯粹是 `game.rs` 那边写死了英文串。
    pub text: String,
    /// 已存留秒数（超过 KILL_FEED_DURATION 移除）
    pub age: f32,
}

/// 血条文字缩放
const TEXT_SCALE: f32 = 1.4;

/// 命中标记闪烁时长（秒）
const HIT_MARKER_DURATION: f32 = 0.15;

/// 击杀提示存留时长（秒）
const KILL_FEED_DURATION: f32 = 6.0;

impl HudState {
    /// 创建 HUD 状态（默认满血满弹、FPS 0、显示小地图占位）
    pub fn new(screen_w: f32, screen_h: f32) -> Self {
        Self {
            screen_w,
            screen_h,
            health: 100.0,
            max_health: 100.0,
            battery: 1.0,
            battery_visible: false,
            ammo: 30,
            max_ammo: 30,
            reserve: 120,
            fps: 0.0,
            minimap_visible: true,
            score: 0,
            wave: 1,
            countdown: 0.0,
            survive_waves: 0,
            screen: HudScreen::Game,
            settings_open: false,
            volume: 0.8,
            music_volume: 0.6,
            sensitivity: 0.5,
            resolution_index: 0,
            quality_index: 1,
            pt_enable: true,
            pt_exposure: crate::engine::ray_tracer::PT_EXPOSURE_DEFAULT,
            key_bindings: KeyBindings::defaults(),
            settings_selection: 0,
            weapon_name: "M1 Rifle".to_string(),
            switching: false,
            grenades: 2,
            crosshair_spread: 0.3,
            medkits: 2,
            heal_progress: 0.0,
            hit_marker_timer: 0.0,
            reloading: false,
            reload_progress: 0.0,
            level: 1,
            rebinding: None,
            confirm_quit: false,
            objective: (0, 0),
            capture_points: Vec::new(),
            victory_banner: None,
            elapsed: 0.0,
            kill_feed: Vec::new(),
            esc_menu_open: false,
            esc_menu_selection: 0,
            ads: false,
            mm_units: Vec::new(),
            mm_obstacles: Vec::new(),
            mm_player: [0.0, 0.0],
            mm_yaw: 0.0,
        }
    }

    /// 血量比例（clamp 到 0..=1；`max_health <= 0` 视为 0）
    pub fn health_ratio(&self) -> f32 {
        if self.max_health <= 0.0 {
            0.0
        } else {
            (self.health / self.max_health).clamp(0.0, 1.0)
        }
    }

    /// 弹药比例（clamp 到 0..=1；`max_ammo == 0` 视为 0）
    pub fn ammo_ratio(&self) -> f32 {
        if self.max_ammo == 0 {
            0.0
        } else {
            (self.ammo as f32 / self.max_ammo as f32).clamp(0.0, 1.0)
        }
    }

    /// HUD 分辨率缩放系数：以 1280x800 为设计基准，按实际高度等比放大
    /// （2560x1600 → 2.0，字体/面板/血条等比放大，避免高分辨率下文字过细）
    /// 命令输入框的 y（设计单位）：**底部上方 46**，必须按实际屏幕高度算。
    ///
    /// 🔴 2026-10-20（第 14 批复核第 8 条）：`lib.rs` 原来写死 `800.0` 基准 ——
    /// 屏幕高 720 时 `s = clamp(720/800,1,3) = 1.0` ⇒ `y = 754 > 720`，
    /// 整个命令框画在屏幕外（玩家以为 `/` 键坏了）。
    pub fn command_box_y(screen_h: f32, scale: f32) -> f32 {
        screen_h - 46.0 * scale
    }

    pub fn ui_scale(&self) -> f32 {
        (self.screen_h / 800.0).clamp(1.0, 3.0)
    }

    /// 纯布局函数：按当前画面展开为元素列表（出口统一按分辨率缩放）。
    pub fn layout_elements(&self) -> Vec<HudElement> {
        let mut elems = match self.screen {
            HudScreen::Game => self.game_elements(),
            HudScreen::Start => self.start_menu_elements(),
            HudScreen::GameOver => self.game_over_elements(),
            HudScreen::Settings => self.settings_elements(),
        };
        // ESC 毛玻璃菜单：半透明全屏遮罩 + 两个选项（退出游戏 / 设置），覆盖在任何画面之上
        if self.esc_menu_open {
            self.esc_menu_elements(&mut elems);
        }
        // 统一分辨率缩放：坐标/尺寸/字号全部乘 ui_scale（布局按 1280x800 设计）
        let s = self.ui_scale();
        for e in elems.iter_mut() {
            match e {
                HudElement::Quad(q) => {
                    // 像素对齐：round 到整数物理像素——消除亚像素半覆盖灰边
                    // （像素风字体必须整数对齐才锐利，中英文统一处理）
                    q.rect.x = (q.rect.x * s).round();
                    q.rect.y = (q.rect.y * s).round();
                    q.rect.w = (q.rect.w * s).round().max(1.0);
                    q.rect.h = (q.rect.h * s).round().max(1.0);
                }
                HudElement::Bar { back, fill, ratio } => {
                    let _ = ratio;
                    back.rect.x *= s;
                    back.rect.y *= s;
                    back.rect.w *= s;
                    back.rect.h *= s;
                    fill.rect.x *= s;
                    fill.rect.y *= s;
                    fill.rect.w *= s;
                    fill.rect.h *= s;
                }
                HudElement::Text { x, y, scale, .. }
                | HudElement::TextWorld { x, y, scale, .. } => {
                    *x *= s;
                    *y *= s;
                    *scale *= s;
                }
            }
        }
        elems
    }

    /// ESC 毛玻璃菜单：全屏半透明暗色遮罩（毛玻璃观感）+ 居中面板 + 两个选项
    /// 选中项高亮（Tab 切换 / Enter 确认 / ESC 关闭，由 main.rs 键位处理驱动）
    fn esc_menu_elements(&self, elems: &mut Vec<HudElement>) {
        // 设计基准 1280x800：坐标先用设计空间计算，layout_elements 出口统一乘 ui_scale
        // （不能直接用 screen_w/h —— 那样会双重缩放，血条/准星被推出屏幕）
        let s = self.ui_scale();
        let w = self.screen_w / s;
        let h = self.screen_h / s;
        // 全屏半透明遮罩（模拟毛玻璃暗化背景）
        // 🧊 2026-09-26：**改成真磨砂玻璃**（未结案 #19）—— 渲染器会先把背后的画面
        // 降采样成模糊图，这块 quad 再把它染暗。`RV3D_MENU_GLASS=0` 可回到旧的纯色遮罩。
        elems.push(HudElement::Quad(Quad::glass(
            Rect::new(0.0, 0.0, w, h),
            Color::new(0.02, 0.03, 0.05, 0.55),
        )));
        // 居中面板
        let pw = 380.0;
        let ph = 240.0;
        let px = (w - pw) * 0.5;
        let py = (h - ph) * 0.5;
        elems.push(HudElement::Quad(Quad::new(
            Rect::new(px, py, pw, ph),
            Color::new(0.06, 0.09, 0.12, 0.85),
        )));
        // 标题
        let title = "PAUSED";
        elems.push(HudElement::Text {
            text: title.to_string(),
            x: w * 0.5 - text_width(title, 1.6) * 0.5,
            y: py + 30.0,
            color: Color::CYAN,
            scale: 1.6,
        });
        // 两个选项：0=退出游戏 1=设置（选中项黄底高亮；中文走 8x8 点阵）
        let options = ["退出游戏", "设置"];
        for (i, label) in options.iter().enumerate() {
            let oy = py + 90.0 + i as f32 * 56.0;
            let selected = (i as u8) == self.esc_menu_selection;
            if selected {
                elems.push(HudElement::Quad(Quad::new(
                    Rect::new(px + 60.0, oy - 6.0, pw - 120.0, 34.0),
                    Color::new(0.35, 0.45, 0.55, 0.65),
                )));
            }
            elems.push(HudElement::Text {
                text: label.to_string(),
                x: w * 0.5 - text_width(label, 1.2) * 0.5,
                y: oy,
                color: if selected { Color::YELLOW } else { Color::WHITE },
                scale: 1.2,
            });
        }
        // 操作提示
        let hint = "TAB 切换  |  ENTER 确认  |  ESC 关闭";
        elems.push(HudElement::Text {
            text: hint.to_string(),
            x: w * 0.5 - text_width(hint, 0.7) * 0.5,
            y: py + ph - 26.0,
            color: Color::new(0.6, 0.65, 0.7, 0.9),
            scale: 0.7,
        });
    }

    /// 游戏画面元素：血条/弹药/FPS/小地图 + 分数/波次/倒计时/准星
    ///
    /// 布局规则（左上角原点，像素坐标）：
    /// - 左下角：血条（宽度约屏幕 30%，上限 360px）+ 文字 `HP x/y`
    /// - 血条右侧：弹药条 + 文字 `AMMO x/y`
    /// - 左上角：FPS 文本
    /// - 右上角：小地图占位（半透明底 + 边框 + 中心玩家十字标记）
    fn game_elements(&self) -> Vec<HudElement> {
        let mut elems = Vec::new();
        // 设计基准 1280x800：坐标先用设计空间计算，layout_elements 出口统一乘 ui_scale
        // （不能直接用 screen_w/h —— 那样会双重缩放，血条/准星被推出屏幕）
        let s = self.ui_scale();
        let w = self.screen_w / s;
        let h = self.screen_h / s;
        let margin = 24.0;

        // ---- 血条（左下角）----
        let bar_w = (w * 0.30).min(360.0);
        let bar_h = 22.0;
        let back = Quad::new(
            Rect::new(margin, h - margin - bar_h, bar_w, bar_h),
            Color::new(0.08, 0.08, 0.10, 0.75),
        );
        let fill = Quad::new(
            Rect::new(margin + 3.0, h - margin - bar_h + 3.0, bar_w - 6.0, bar_h - 6.0),
            health_color(self.health_ratio()),
        );
        elems.push(HudElement::Bar {
            back,
            fill,
            ratio: self.health_ratio(),
        });
        elems.push(HudElement::Text {
            text: format!("HP {:.0}/{:.0}", self.health, self.max_health),
            x: margin + 6.0,
            y: h - margin - bar_h + (bar_h - 7.0 * TEXT_SCALE) * 0.5,
            color: Color::WHITE,
            scale: TEXT_SCALE,
        });

        // ---- 弹药条（血条右侧）----
        let ammo_w = bar_w * 0.45;
        let ammo_x = margin + bar_w + 16.0;
        let ammo_back = Quad::new(
            Rect::new(ammo_x, h - margin - bar_h, ammo_w, bar_h),
            Color::new(0.08, 0.08, 0.10, 0.75),
        );
        let ammo_fill = Quad::new(
            Rect::new(ammo_x + 3.0, h - margin - bar_h + 3.0, ammo_w - 6.0, bar_h - 6.0),
            Color::ORANGE,
        );
        elems.push(HudElement::Bar {
            back: ammo_back,
            fill: ammo_fill,
            ratio: self.ammo_ratio(),
        });
          // ---- 手电电量条（弹药条上方，细条；仅夜间未满电时可见）----
          if self.battery_visible {
              let bat_h = 8.0;
              let bat_y = h - margin - bar_h - 6.0 - bat_h;
              let bat_back = Quad::new(
                  Rect::new(ammo_x, bat_y, ammo_w, bat_h),
                  Color::new(0.08, 0.08, 0.10, 0.75),
              );
              let bat_fill = Quad::new(
                  Rect::new(ammo_x + 2.0, bat_y + 2.0, ammo_w - 4.0, bat_h - 4.0),
                  battery_color(self.battery),
              );
              elems.push(HudElement::Bar {
                  back: bat_back,
                  fill: bat_fill,
                  ratio: self.battery.clamp(0.0, 1.0),
              });
          }
        elems.push(HudElement::Text {
            text: format!(
                "{}  AMMO {}/{} +{}  |  GRENADES {}  |  MEDKITS {}{}",
                self.weapon_name,
                self.ammo,
                self.max_ammo,
                self.reserve,
                self.grenades,
                self.medkits,
                if self.heal_progress > 0.0 {
                    format!("  HEALING {:.0}%", self.heal_progress * 100.0)
                } else {
                    String::new()
                }
            ),
            x: ammo_x + 6.0,
            y: h - margin - bar_h + (bar_h - 7.0 * TEXT_SCALE) * 0.5,
            color: Color::WHITE,
            scale: TEXT_SCALE,
        });
        // 切枪计时提示（切换期间禁止开火/换弹）
        if self.switching {
            elems.push(HudElement::Text {
                text: "SWITCHING...".to_string(),
                x: ammo_x + 6.0,
                y: h - margin - bar_h + 26.0,
                color: Color::YELLOW,
                scale: 0.8,
            });
        }

        // ---- 换弹指示（弹药条下方，黄字 + 进度条）----
        if self.reloading {
            let reload_txt = "RELOADING";
            elems.push(HudElement::TextWorld {
                text: reload_txt.to_string(),
                x: ammo_x + (ammo_w - text_width(reload_txt, 1.0)) * 0.5,
                y: h - margin + 2.0,
                color: Color::YELLOW,
                scale: 1.0,
            });
            let pbar_w = ammo_w * 0.7;
            let pbar_h = 5.0;
            let pbar_x = ammo_x + (ammo_w - pbar_w) * 0.5;
            let pbar_y = h - margin + 13.0;
            elems.push(HudElement::Bar {
                back: Quad::new(
                    Rect::new(pbar_x, pbar_y, pbar_w, pbar_h),
                    Color::new(0.10, 0.10, 0.12, 0.85),
                ),
                fill: Quad::new(
                    Rect::new(pbar_x + 1.0, pbar_y + 1.0, pbar_w - 2.0, pbar_h - 2.0),
                    Color::YELLOW,
                ),
                ratio: self.reload_progress.clamp(0.0, 1.0),
            });
        }

        // ---- 占领据点（顶部中央，波次下方）：归属色 + 进度条 ----
        if !self.capture_points.is_empty() {
            let center_x = w * 0.5;
            let pts = &self.capture_points;
            let label_w = 70.0;
            let gap = 16.0;
            let total_w = pts.len() as f32 * label_w + (pts.len().saturating_sub(1)) as f32 * gap;
            let start_x = center_x - total_w * 0.5;
            let y = margin + 42.0;
            for (i, (id, owner, progress)) in pts.iter().enumerate() {
                let x = start_x + i as f32 * (label_w + gap);
                let bar_h = 10.0;
                let back = Quad::new(
                    Rect::new(x, y, label_w, bar_h),
                    Color::new(0.08, 0.08, 0.10, 0.75),
                );
                let fill_color = match owner {
                    Some(crate::engine::ai::Team::Blue) => Color::new(0.08, 0.55, 0.98, 1.0),
                    Some(crate::engine::ai::Team::Red) => Color::new(0.95, 0.12, 0.08, 1.0),
                    None => Color::new(0.45, 0.45, 0.45, 1.0),
                };
                let fill = Quad::new(
                    Rect::new(x + 1.0, y + 1.0, label_w - 2.0, bar_h - 2.0),
                    fill_color,
                );
                elems.push(HudElement::Bar {
                    back,
                    fill,
                    ratio: progress.clamp(0.0, 1.0),
                });
                let owner_txt = match owner {
                    Some(crate::engine::ai::Team::Blue) => "BLUE",
                    Some(crate::engine::ai::Team::Red) => "RED",
                    None => "NONE",
                };
                let id_txt = format!("{}: {}", id, owner_txt);
                let id_w = text_width(&id_txt, 1.0);
                elems.push(HudElement::TextWorld {
                    text: id_txt,
                    x: x + (label_w - id_w) * 0.5,
                    y: y + bar_h + 2.0,
                    color: Color::WHITE,
                    scale: 1.0,
                });
            }
        }

        // ---- FPS（左上角）----
        elems.push(HudElement::TextWorld {
            text: format!("FPS {:.0}", self.fps),
            x: margin,
            y: margin,
            color: Color::CYAN,
            scale: 2.0,
        });



        // ---- 波次/分数（顶部中央）----
        let center_x = w * 0.5;
        let top = margin;
        // survive 规则显示 "WAVE x/N"，普通模式 "WAVE x"
        let wave_txt = if self.survive_waves > 0 {
            format!("WAVE {}/{}", self.wave, self.survive_waves)
        } else {
            format!("WAVE {}", self.wave)
        };
        let wave_x = center_x - text_width(&wave_txt, 1.8) * 0.5;
        elems.push(HudElement::TextWorld {
            text: wave_txt,
            x: wave_x,
            y: top,
            color: Color::WHITE,
            scale: 1.8,
        });
        let score_txt = format!("SCORE {}", self.score);
        let score_x = center_x - text_width(&score_txt, 1.4) * 0.5;
        elems.push(HudElement::TextWorld {
            text: score_txt,
            x: score_x,
            y: top + 20.0,
            color: Color::YELLOW,
            scale: 1.4,
        });
        // ---- 关卡（level 由 game.rs 每帧同步）----
        let level_txt = format!("LEVEL {}", self.level);
        let level_x = center_x - text_width(&level_txt, 1.2) * 0.5;
        elems.push(HudElement::TextWorld {
            text: level_txt,
            x: level_x,
            y: top + 38.0,
            color: Color::WHITE,
            scale: 1.2,
        });
        // ---- 波间倒计时 ----
        if self.countdown > 0.0 {
            let next_txt = format!("WAVE {} IN {:.0}", self.wave + 1, self.countdown.ceil());
            let next_x = center_x - text_width(&next_txt, 1.6) * 0.5;
            elems.push(HudElement::TextWorld {
                text: next_txt,
                x: next_x,
                y: top + 58.0,
                color: Color::CYAN,
                scale: 1.6,
            });
        }
        // ---- 任务目标进度（顶部，波次/倒计时下方）----
        if self.objective.1 > 0 {
            let obj_txt = format!("OBJECTIVE 歼灭敌人 {}/{}", self.objective.0, self.objective.1);
            let obj_x = center_x - text_width(&obj_txt, 1.2) * 0.5;
            elems.push(HudElement::TextWorld {
                text: obj_txt,
                x: obj_x,
                y: top + 78.0,
                color: Color::WHITE,
                scale: 1.2,
            });
        }
        // ---- 胜利横幅（任务目标达成，居中）----
        if let Some(banner) = &self.victory_banner {
            let bw = text_width(banner, 2.4);
            elems.push(HudElement::TextWorld {
                text: banner.clone(),
                x: center_x - bw * 0.5,
                y: h * 0.35,
                color: Color::GREEN,
                scale: 2.4,
            });
        }
        // ---- 准星（屏幕中心）：腰射 = 扩散十字；开镜 = 极小中心瞄准点 ----
        // 2026-08-19：开镜隐藏十字，但保留 3px 中心红点——弹道=屏幕中心，
        // 机瞄为视觉参考；若完全无瞄准点，玩家凭机瞄瞄准会与弹道偏差（打不中）。
        let cx = w * 0.5;
        let cy = h * 0.5;
        if self.ads {
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - 1.5, cy - 1.5, 3.0, 3.0),
                Color::new(1.0, 0.2, 0.2, 0.9),
            )));
        } else {
            // 腰射：扩散十字。**半长随 spread 张开**（2026-09-12 第⑤条）——
            // 原来固定 8px，玩家读不出移动/姿态/连发带来的散布变化。
            // 0.08（趴下最稳）→ 10.4px，1.0（冲刺+连发）→ 24.0px。
            let half = 8.0 * (0.6 + self.crosshair_spread * 1.4);
            let half_minor = half * 0.1875; // 短边固定为长边的 3/16（= 原 3px / 16px）
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - half, cy - half_minor * 0.5, half * 2.0, half_minor),
                Color::WHITE,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - half_minor * 0.5, cy - half, half_minor, half * 2.0),
                Color::WHITE,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - 1.5, cy - 1.5, 3.0, 3.0),
                Color::RED,
            )));
        }

        // ---- 命中标记（准星外圈四个短臂，闪一下）----
        if self.hit_marker_timer > 0.0 {
            let arm_len = 7.0;
            let thick = 3.0;
            let radius = 14.0;
            let hit = Color::RED;
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - radius - arm_len, cy - thick * 0.5, arm_len, thick),
                hit,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx + radius, cy - thick * 0.5, arm_len, thick),
                hit,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - thick * 0.5, cy - radius - arm_len, thick, arm_len),
                hit,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - thick * 0.5, cy + radius, thick, arm_len),
                hit,
            )));
        }

        // ---- 小地图（右上角，玩家朝上旋转；实时显示地形/障碍/红蓝单位）----
        if self.minimap_visible {
            let size = 200.0;
            let mm_x = w - margin - size;
            let mm_y = margin;
            let border = 2.0;
            // 边框
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(mm_x - border, mm_y - border, size + border * 2.0, border),
                Color::new(0.85, 0.9, 0.95, 0.9),
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(mm_x - border, mm_y + size, size + border * 2.0, border),
                Color::new(0.85, 0.9, 0.95, 0.9),
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(mm_x - border, mm_y, border, size),
                Color::new(0.85, 0.9, 0.95, 0.9),
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(mm_x + size, mm_y, border, size),
                Color::new(0.85, 0.9, 0.95, 0.9),
            )));
            // 底色（深色半透明）
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(mm_x, mm_y, size, size),
                Color::new(0.10, 0.14, 0.17, 0.82),
            )));
            let cx = mm_x + size * 0.5;
            let cy = mm_y + size * 0.5;
            // 旋转投影：世界范围 500m（±250，地图边界）→ size px
            // 前方（水平）= (-sin yaw, -cos yaw)（yaw=0 朝 -Z），右 = (cos yaw, -sin yaw)
            // 世界偏移 (dx, dz) → 屏幕偏移 (sx, sy)：前方朝屏幕上方（-y）
            let world = 500.0;
            let scale = size / world;
            let (sin_y, cos_y) = (self.mm_yaw.sin(), self.mm_yaw.cos());
            let proj = |dx: f32, dz: f32| -> (f32, f32) {
                (
                    (dx * cos_y - dz * sin_y) * scale,
                    (dx * sin_y + dz * cos_y) * scale,
                )
            };
            let inside = |sx: f32, sy: f32| {
                sx.abs() < size * 0.5 - 4.0 && sy.abs() < size * 0.5 - 4.0
            };
            // 地形高度灰度（16×16 网格，31.25m/格）：格中心投影 + 轴对齐方块近似
            let grid = 16u32;
            let cell = size / grid as f32;
            for gi in 0..grid {
                for gj in 0..grid {
                    let gx = -250.0 + (gi as f32 + 0.5) * (500.0 / grid as f32);
                    let gz = -250.0 + (gj as f32 + 0.5) * (500.0 / grid as f32);
                    let (sx, sy) = proj(gx - self.mm_player[0], gz - self.mm_player[1]);
                    if !inside(sx, sy) {
                        continue;
                    }
                    let h = crate::engine::renderer::terrain_height_at(gx, gz);
                    // 高度 -5..35m → 亮度 0.14..0.52（低处深、高处亮）
                    let k = ((h + 5.0) / 40.0).clamp(0.0, 1.0);
                    let lum = 0.14 + 0.38 * k;
                    let gsz = cell + 0.7; // 少量重叠补偿旋转间隙
                    elems.push(HudElement::Quad(Quad::new(
                        Rect::new(cx + sx - gsz * 0.5, cy + sy - gsz * 0.5, gsz, gsz),
                        Color::new(lum, lum * 1.03, lum * 1.08, 0.9),
                    )));
                }
            }
            // 障碍物：按种类配色的小矩形（中心投影 + 轴对齐近似）
            let obs_colors: [[f32; 4]; 6] = [
                [0.72, 0.72, 0.78, 0.95], // 0 墙（灰白）
                [0.55, 0.50, 0.60, 0.95], // 1 大块（紫灰）
                [0.62, 0.45, 0.30, 0.95], // 2 栅栏（棕）
                [0.25, 0.55, 0.25, 0.95], // 3 树（绿）
                [0.45, 0.48, 0.55, 0.95], // 4 建筑（深灰蓝）
                [0.60, 0.45, 0.32, 0.95], // 5 废墟（褐）
            ];
            for &(ox, oz, hw, hd, kind) in &self.mm_obstacles {
                let (sx, sy) = proj(ox - self.mm_player[0], oz - self.mm_player[1]);
                if !inside(sx, sy) {
                    continue;
                }
                let bw = (hw * 2.0 * scale).clamp(3.0, 14.0);
                let bd = (hd * 2.0 * scale).clamp(3.0, 14.0);
                let c = obs_colors[(kind as usize).min(5)];
                elems.push(HudElement::Quad(Quad::new(
                    Rect::new(cx + sx - bw * 0.5, cy + sy - bd * 0.5, bw, bd),
                    Color::new(c[0], c[1], c[2], c[3]),
                )));
            }
            // 单位：红方/蓝方小点
            let unit_colors = [
                [0.98, 0.16, 0.10, 0.92], // 红方
                [0.10, 0.42, 0.98, 0.92], // 蓝方
            ];
            let dot = 3.6;
            for &(ux, uz, team) in &self.mm_units {
                let (sx, sy) = proj(ux - self.mm_player[0], uz - self.mm_player[1]);
                if !inside(sx, sy) {
                    continue;
                }
                let c = unit_colors[(team as usize).min(1)];
                elems.push(HudElement::Quad(Quad::new(
                    Rect::new(cx + sx - dot * 0.5, cy + sy - dot * 0.5, dot, dot),
                    Color::new(c[0], c[1], c[2], c[3]),
                )));
            }
            // 中心玩家十字 + 比例尺
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - 9.0, cy - 1.6, 18.0, 3.2),
                Color::CYAN,
            )));
            elems.push(HudElement::Quad(Quad::new(
                Rect::new(cx - 1.6, cy - 9.0, 3.2, 18.0),
                Color::CYAN,
            )));
            elems.push(HudElement::Text {
                text: "500m".to_string(),
                x: mm_x + 6.0,
                y: mm_y + size - 15.0,
                color: Color::new(0.9, 0.95, 1.0, 0.75),
                scale: 0.7,
            });
        }

        // 击杀提示（右上角 feed，战地风格：最新在上，最多 4 条，6 秒消退）
        let feed_x = w - 320.0;
        let mut feed_y = 70.0;
        for e in &self.kill_feed {
            let alpha = (1.0 - (e.age / KILL_FEED_DURATION).clamp(0.0, 1.0)).clamp(0.25, 1.0);
            let color = Color::new(1.0, 0.95, 0.85, alpha);
            elems.push(HudElement::TextWorld {
                text: e.text.clone(),
                x: feed_x - text_width(&e.text, 0.8) * 0.5,
                y: feed_y,
                color,
                scale: 0.8,
            });
            feed_y += 16.0;
        }

        elems
    }

    /// 开始菜单：暗色遮罩 + 标题装饰条 + 操作提示 + 版本行
    fn start_menu_elements(&self) -> Vec<HudElement> {
        let mut elems = Vec::new();
        // 设计基准 1280x800：坐标先用设计空间计算，layout_elements 出口统一乘 ui_scale
        // （不能直接用 screen_w/h —— 那样会双重缩放，血条/准星被推出屏幕）
        let s = self.ui_scale();
        let w = self.screen_w / s;
        let h = self.screen_h / s;
        elems.push(HudElement::Quad(Quad::glass(
            Rect::new(0.0, 0.0, w, h),
            Color::new(0.0, 0.0, 0.0, 0.72),
        )));
        // 标题上下各一条全宽细条（高约 3px，CYAN 半透明 0.5），作为装饰
        let title_y = h * 0.30;
        let title_h = 7.0 * 4.0; // 5x7 字形 7 行 * scale 4.0
        let bar_h = 3.0;
        let bar_color = Color::new(0.2, 0.8, 0.9, 0.5); // CYAN 半透明
        elems.push(HudElement::Quad(Quad::new(
            Rect::new(0.0, title_y - bar_h - 10.0, w, bar_h),
            bar_color,
        )));
        elems.push(HudElement::Quad(Quad::new(
            Rect::new(0.0, title_y + title_h + 10.0, w, bar_h),
            bar_color,
        )));
        let title = "STEEL FRONT";
        elems.push(HudElement::Text {
            text: title.to_string(),
            x: w * 0.5 - text_width(title, 4.0) * 0.5,
            y: title_y,
            color: Color::WHITE,
            scale: 4.0,
        });
        let sub = "A RUST + VULKAN FPS TECH DEMO";
        elems.push(HudElement::Text {
            text: sub.to_string(),
            x: w * 0.5 - text_width(sub, 1.2) * 0.5,
            y: h * 0.30 + 44.0,
            color: Color::CYAN,
            scale: 1.2,
        });
        // 标题区域下方的操作提示
        let ops = "WASD MOVE / MOUSE AIM / LMB FIRE / R RELOAD / TAB CAMERA / MENU KEY: SETTINGS";
        elems.push(HudElement::Text {
            text: ops.to_string(),
            x: w * 0.5 - text_width(ops, 1.0) * 0.5,
            y: h * 0.30 + 68.0,
            color: Color::new(0.8, 0.8, 0.8, 1.0),
            scale: 1.0,
        });
        // "PRESS ANY KEY TO START" 闪烁：由 tick(dt) 累加的 elapsed 驱动，
        // 每 0.5 秒在 1.0（亮）与 0.35（暗）之间切换
        let hint = "PRESS ANY KEY TO START";
        let blink_alpha = if (self.elapsed * 2.0) % 2.0 < 1.0 { 1.0 } else { 0.35 };
        elems.push(HudElement::Text {
            text: hint.to_string(),
            x: w * 0.5 - text_width(hint, 2.0) * 0.5,
            y: h * 0.55,
            color: Color::new(0.95, 0.8, 0.2, blink_alpha),
            scale: 2.0,
        });
        let ctrl1 = "WASD MOVE   SPACE / LMB FIRE   TAB CAMERA";
        let ctrl2 = "R / ENTER RESTART (GAME OVER)   ESC QUIT (PRESS AGAIN)";
        let gray = Color::new(0.6, 0.6, 0.6, 1.0);
        elems.push(HudElement::Text {
            text: ctrl1.to_string(),
            x: w * 0.5 - text_width(ctrl1, 1.0) * 0.5,
            y: h * 0.62,
            color: gray,
            scale: 1.0,
        });
        elems.push(HudElement::Text {
            text: ctrl2.to_string(),
            x: w * 0.5 - text_width(ctrl2, 1.0) * 0.5,
            y: h * 0.62 + 16.0,
            color: gray,
            scale: 1.0,
        });
        // 底部版本行（ASCII）
        let version = "V0.3 WAVE-DEFENSE TECH DEMO";
        elems.push(HudElement::Text {
            text: version.to_string(),
            x: w * 0.5 - text_width(version, 1.0) * 0.5,
            y: h * 0.90,
            color: gray,
            scale: 1.0,
        });
        elems
    }

    /// 死亡结算：暗色遮罩 + 分数/波次 + 重开提示
    fn game_over_elements(&self) -> Vec<HudElement> {
        let mut elems = Vec::new();
        // 设计基准 1280x800：坐标先用设计空间计算，layout_elements 出口统一乘 ui_scale
        // （不能直接用 screen_w/h —— 那样会双重缩放，血条/准星被推出屏幕）
        let s = self.ui_scale();
        let w = self.screen_w / s;
        let h = self.screen_h / s;
        elems.push(HudElement::Quad(Quad::new(
            Rect::new(0.0, 0.0, w, h),
            Color::new(0.08, 0.08, 0.10, 0.72),
        )));
        let title = "GAME OVER";
        elems.push(HudElement::Text {
            text: title.to_string(),
            x: w * 0.5 - text_width(title, 4.0) * 0.5,
            y: h * 0.30,
            color: Color::RED,
            scale: 4.0,
        });
        let score_txt = format!("SCORE {}", self.score);
        let score_x = w * 0.5 - text_width(&score_txt, 2.0) * 0.5;
        elems.push(HudElement::Text {
            text: score_txt,
            x: score_x,
            y: h * 0.45,
            color: Color::WHITE,
            scale: 2.0,
        });
        let wave_txt = format!("WAVE {}", self.wave);
        let wave_x = w * 0.5 - text_width(&wave_txt, 1.6) * 0.5;
        elems.push(HudElement::Text {
            text: wave_txt,
            x: wave_x,
            y: h * 0.45 + 30.0,
            color: Color::CYAN,
            scale: 1.6,
        });
        let hint = "PRESS R / ENTER TO RESTART";
        elems.push(HudElement::Text {
            text: hint.to_string(),
            x: w * 0.5 - text_width(hint, 1.8) * 0.5,
            y: h * 0.62,
            color: Color::YELLOW,
            scale: 1.8,
        });

        elems
    }

    /// 设置面板：半透明底 + 标题 + 音量/灵敏度条 + 分辨率/画质行 + 键位列表 + 操作提示
    ///
    /// 布局规则（左上角原点，像素坐标）：
    /// - 全屏半透明遮罩
    /// - 顶部中央 `SETTINGS` 标题
    /// - 中部两行：`VOLUME` / `SENSITIVITY` 标签 + 右侧按比例填充的条
    /// - 中部两行：`RESOLUTION` / `QUALITY` 标签 + 右侧当前值文本（Enter 循环切换）
    /// - 中下部键位列表（动作名 + `KeyBindings::label` 键名）
    /// - 底部提示（字体仅 ASCII，意图为：ESC: 返回 / 滚轮: 调整）
    fn settings_elements(&self) -> Vec<HudElement> {
        let mut elems = Vec::new();
        // 设计基准 1280x800：坐标先用设计空间计算，layout_elements 出口统一乘 ui_scale
        // （不能直接用 screen_w/h —— 那样会双重缩放，血条/准星被推出屏幕）
        let s = self.ui_scale();
        let w = self.screen_w / s;
        let h = self.screen_h / s;
        // 半透明底
        elems.push(HudElement::Quad(Quad::glass(
            Rect::new(0.0, 0.0, w, h),
            Color::new(0.0, 0.0, 0.0, 0.60),
        )));
        // 标题
        let title = "设置";
        elems.push(HudElement::Text {
            text: title.to_string(),
            x: w * 0.5 - text_width(title, 3.0) * 0.5,
            y: h * 0.14,
            color: Color::WHITE,
            scale: 3.0,
        });
        // 正在等待按键（rebinding 非 None）：显示 PRESS KEY FOR <NAME> (ESC CANCEL) 提示行
        if let Some(action) = self.rebinding {
            let prompt = format!(
                "PRESS KEY FOR {} (ESC CANCEL)",
                KeyBindings::action_name(action)
            );
            let prompt_x = w * 0.5 - text_width(&prompt, 1.2) * 0.5;
            elems.push(HudElement::Text {
                text: prompt,
                x: prompt_x,
                y: h * 0.14 + 38.0,
                color: Color::YELLOW,
                scale: 1.2,
            });
        }
        // 音量 / 灵敏度条（几何来自 `SettingsLayout`：绘制与命中测试**同一份**，见其注释）
        let layout = SettingsLayout::new(w, h);
        let (bar_w, bar_h, label_w, left) = (
            layout.bar_w,
            layout.bar_h,
            layout.label_w,
            layout.left,
        );
        let rows = [
            ("音量", self.volume, Color::CYAN),
            ("灵敏度", self.sensitivity, Color::ORANGE),
            ("音乐", self.music_volume, Color::GREEN),
        ];
        debug_assert_eq!(rows.len(), SETTINGS_SLIDER_ROWS, "滑条行数与常量脱钩");
        for (i, (name, ratio, color)) in rows.iter().enumerate() {
            let y = layout.row_y(i as u8);
            let selected = (i as u8) == self.settings_selection;
            elems.push(HudElement::Text {
                text: if selected {
                    format!("> {}", name)
                } else {
                    name.to_string()
                },
                x: left,
                y: y + (bar_h - 7.0) * 0.5,
                color: if selected { Color::YELLOW } else { Color::WHITE },
                scale: 1.0,
            });
            let back = Quad::new(
                Rect::new(left + label_w, y, bar_w, bar_h),
                Color::new(0.10, 0.10, 0.12, 0.85),
            );
            let fill = Quad::new(
                Rect::new(left + label_w + 3.0, y + 3.0, bar_w - 6.0, bar_h - 6.0),
                *color,
            );
            elems.push(HudElement::Bar {
                back,
                fill,
                ratio: *ratio,
            });
            let pct = format!("{:.0}%", ratio * 100.0);
            elems.push(HudElement::Text {
                text: pct,
                x: left + label_w + bar_w + 10.0,
                y: y + (bar_h - 7.0) * 0.5,
                color: Color::new(0.7, 0.7, 0.7, 1.0),
                scale: 1.0,
            });
        }
        // 分辨率 / 画质行（右侧显示当前值，Enter 循环切换，与键位行同一套高亮交互）
        // 🔴 两处都是**查表**：`resolution_index` / `quality_index` 是 `pub` 字段，
        // 裸下标一旦越界，设置面板每帧绘制都会 panic（与 `resolution()` 同一类隐患）。
        let display_rows = [
            (
                "分辨率",
                RESOLUTION_LABELS
                    .get(self.resolution_index as usize)
                    .copied()
                    .unwrap_or(RESOLUTION_LABELS[0]),
            ),
            (
                "画质",
                QUALITY_LABELS
                    .get(self.quality_index as usize)
                    .copied()
                    .unwrap_or(QUALITY_LABELS[0]),
            ),
        ];
        for (i, (name, value)) in display_rows.iter().enumerate() {
            let row = SETTINGS_SLIDER_ROWS as u8 + i as u8; // 3=分辨率 4=画质
            let y = layout.row_y(row);
            let selected = row == self.settings_selection;
            elems.push(HudElement::Text {
                text: if selected {
                    format!("> {}", name)
                } else {
                    name.to_string()
                },
                x: left,
                y: y + (bar_h - 7.0) * 0.5,
                color: if selected { Color::YELLOW } else { Color::WHITE },
                scale: 1.0,
            });
            elems.push(HudElement::Text {
                text: value.to_string(),
                x: left + label_w,
                y: y + (bar_h - 7.0) * 0.5,
                color: Color::YELLOW,
                scale: 1.0,
            });
        }
        // 键位列表（顺序 = `ALL_ACTIONS`（唯一真源），与 `selected_action()` 索引映射一致）。
        // 旧版在这里又抄了一份 8 元素平行数组，靠注释保证与 `selected_action` 的顺序一致。
        for (i, action) in ALL_ACTIONS.iter().enumerate() {
            let name = KEY_ROW_LABELS.get(i).copied().unwrap_or("");
            let code = self.key_bindings.code_for(*action);
            let y = layout.key_row_y(i);
            let selected = (SETTINGS_KEY_ROW_BASE + i as u8) == self.settings_selection;
            elems.push(HudElement::Text {
                text: if selected {
                    format!("> {}", name)
                } else {
                    name.to_string()
                },
                x: left + 40.0,
                y,
                color: if selected {
                    Color::YELLOW
                } else {
                    Color::new(0.75, 0.75, 0.75, 1.0)
                },
                scale: 1.0,
            });
            elems.push(HudElement::Text {
                text: KeyBindings::label(code),
                x: left + label_w + 40.0,
                y,
                color: Color::YELLOW,
                scale: 1.0,
            });
        }
        // 底部提示
        let hint = "ESC 返回  |  TAB 选择  |  滚轮 调整  |  ENTER 切换";
        elems.push(HudElement::Text {
            text: hint.to_string(),
            x: w * 0.5 - text_width(hint, 1.2) * 0.5,
            y: h * 0.88,
            color: Color::new(0.6, 0.6, 0.6, 1.0),
            scale: 1.2,
        });
        elems
    }

    /// 纯布局函数：输出渲染可直接消费的 quad 列表（位置/尺寸/颜色）。
    ///
    /// 等价于 `layout_elements()` 后逐个 `to_quads()` 拍平。
    pub fn layout(&self) -> Vec<Quad> {
        let mut out = Vec::new();
        for element in self.layout_elements() {
            element.to_quads(&mut out);
        }
        out
    }

    /// 输入事件透传：HUD 目前是纯显示层，不消费任何输入。
    ///
    /// 始终返回 `false`（不消费），调用方（主循环）应继续把事件交给游戏输入逻辑。
    ///
    /// 仅测试期契约：主循环未接本接口（输入由 `app_events.rs` 直接处理）；2026-12-15 清理模块级
    /// dead_code 时收进 `cfg(test)`（保留它是为了钉住"UI 不消费输入"这条约定）。
    #[cfg(test)]
    pub fn handle_event(&mut self, _event: &UiEvent) -> bool {
        let _ = _event;
        false
    }

    /// 切换设置面板开关
    pub fn toggle_settings(&mut self) {
        self.settings_open = !self.settings_open;
    }

    /// 调整音量（`delta` 为增量，结果 clamp 到 0..=1）
    pub fn adjust_volume(&mut self, delta: f32) {
        self.volume = (self.volume + delta).clamp(0.0, 1.0);
    }

    /// 调整音乐音量（`delta` 为增量，结果 clamp 到 0..=1；独立于总音量）
    pub fn adjust_music_volume(&mut self, delta: f32) {
        self.music_volume = (self.music_volume + delta).clamp(0.0, 1.0);
    }

    /// 调整灵敏度（`delta` 为增量，结果 clamp 到 0..=1）
    pub fn adjust_sensitivity(&mut self, delta: f32) {
        self.sensitivity = (self.sensitivity + delta).clamp(0.0, 1.0);
    }

    /// 循环切换分辨率索引（0=1280x720 → 1=1280x800 → 2=1600x900 → 3=1920x1080 → 4=2560x1600 → 0）
    pub fn cycle_resolution(&mut self) {
        self.resolution_index = (self.resolution_index + 1) % RESOLUTIONS.len() as u8;
    }

    /// 当前分辨率 (宽, 高)（与 config.rs 持久化的 resolution 对齐）
    ///
    /// 🔴 这里是**查表而不是下标**：`resolution_index` 是 `pub` 字段（`main.rs` 直接赋值、
    /// 外部也能写），越界时 `RESOLUTIONS[i]` 会直接 panic（设置面板一开就崩）。
    /// 现在的调用点都用 `position(..).unwrap_or(0)` 夹过，所以**当下不可达**；
    /// 但那是"别人代码里的前置条件"，不该由查表处承担 ⇒ 越界回退到第 0 档并照常出图。
    pub fn resolution(&self) -> (u32, u32) {
        RESOLUTIONS
            .get(self.resolution_index as usize)
            .copied()
            .unwrap_or(RESOLUTIONS[0])
    }

    /// 窗口尺寸变化时同步 HUD 布局基准（16:10 等非 16:9 分辨率下保证 HUD 不错位）
    pub fn set_screen_size(&mut self, w: f32, h: f32) {
        self.screen_w = w;
        self.screen_h = h;
    }

    /// 循环切换画质索引（0=LOW → 1=MEDIUM → 2=HIGH → 0，与 QUALITY_LABELS 对齐）
    pub fn cycle_quality(&mut self) {
        self.quality_index = (self.quality_index + 1) % QUALITY_LABELS.len() as u8;
    }

    /// 开始等待重新绑定指定动作（设置面板进入"等待按键"状态）
    ///
    /// 已接线：设置面板在键位行按 ENTER 时调用（见 `app_events.rs` 的重绑流程）。
    pub fn begin_rebind(&mut self, action: BindingAction) {
        self.rebinding = Some(action);
    }

    /// 当前正在等待重新绑定的动作（无则 None）
    ///
    /// 已接线：等待按键期间由事件循环读取（`app_events.rs`）。
    pub fn rebinding_action(&self) -> Option<BindingAction> {
        self.rebinding
    }

    /// 完成重新绑定：若正在等待按键，则把 `code` 绑定到该动作并返回该动作；否则 None
    ///
    /// 已接线：收到键码后调用（`app_events.rs`）。
    pub fn complete_rebind(&mut self, code: u32) -> Option<BindingAction> {
        let action = self.rebinding?;
        self.key_bindings.bind(action, code);
        self.rebinding = None;
        Some(action)
    }

    /// 取消正在进行的重新绑定（ESC 取消）
    ///
    /// 已接线：等待按键收到 ESC 时调用（`app_events.rs`）。
    pub fn cancel_rebind(&mut self) {
        self.rebinding = None;
    }

    /// 循环切换设置面板选中项（`SETTINGS_ROW_COUNT` 行：0=音量 / 1=灵敏度 / 2=音乐 /
    /// 3=分辨率 / 4=画质 / 5..=键位动作，顺序与 `ALL_ACTIONS` 及设置面板键位行一致）
    pub fn cycle_settings_selection(&mut self) {
        self.settings_selection = (self.settings_selection + 1) % SETTINGS_ROW_COUNT;
    }

    /// 当前选中项（0=音量 / 1=灵敏度 / 2=音乐 / 3=分辨率 / 4=画质 / 5..=键位动作）
    pub fn settings_selection(&self) -> u8 {
        self.settings_selection
    }

    /// 当前选中项对应的键位动作：`settings_selection` 落在键位行区间时返回
    /// 第 (selection - SETTINGS_KEY_ROW_BASE) 个动作（顺序 = `ALL_ACTIONS`），否则 None
    ///
    /// 已接线：设置面板按 ENTER 时决定重绑定哪个动作（`app_events.rs`）。
    pub fn selected_action(&self) -> Option<BindingAction> {
        (SETTINGS_KEY_ROW_BASE..SETTINGS_ROW_COUNT)
            .contains(&self.settings_selection)
            .then(|| ALL_ACTIONS[(self.settings_selection - SETTINGS_KEY_ROW_BASE) as usize])
    }

    /// 显示命中标记（准星外圈闪一下）
    pub fn show_hit_marker(&mut self) {
        self.hit_marker_timer = HIT_MARKER_DURATION;
    }

    /// 每帧推进计时器（`hit_marker_timer` 递减到 0；`elapsed` 累加驱动开始菜单闪烁）
    pub fn tick(&mut self, dt: f32) {
        self.hit_marker_timer = (self.hit_marker_timer - dt).max(0.0);
        self.elapsed += dt;
        // 击杀提示老化：超过时长移除（保留最近 4 条）
        for e in self.kill_feed.iter_mut() {
            e.age += dt;
        }
        self.kill_feed.retain(|e| e.age < KILL_FEED_DURATION);
        while self.kill_feed.len() > 4 {
            self.kill_feed.remove(0);
        }
    }

    /// 追加击杀提示（最新在上：渲染从顶部向下排，超出 4 条挤掉最旧）
    pub fn push_kill(&mut self, text: impl Into<String>) {
        self.kill_feed.insert(0, KillFeedEntry { text: text.into(), age: 0.0 });
        while self.kill_feed.len() > 4 {
            self.kill_feed.pop();
        }
    }
}

/// UI 层输入事件的最小描述（与 winit 类型解耦，保持模块纯 std、可独立单测）。
///
/// 接入时可在主循环把 winit 事件转换为 `UiEvent` 后调用 `HudState::handle_event`。
///
/// 仅测试期契约（与 `handle_event` 同批收进 `cfg(test)`；主循环未接）。
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg(test)]
pub enum UiEvent {
    /// 键盘按键（`code` 为物理键码，`pressed` 为按下/抬起）
    Key { code: u32, pressed: bool },
    /// 鼠标按键
    MouseButton { left: bool, right: bool, pressed: bool },
    /// 鼠标移动（窗口坐标）
    CursorMoved { x: f64, y: f64 },
    /// 滚轮（行增量）
    Scroll { dy: f32 },
    /// 窗口焦点变化
    FocusChanged { focused: bool },
}

/// 根据血量比例返回血条颜色：绿 → 黄 → 红
/// 电量条颜色：满电偏绿、低电转橙红（与血条同一条视觉语义，但色相不同）。
pub fn battery_color(ratio: f32) -> Color {
    let r = ratio.clamp(0.0, 1.0);
    if r > 0.5 {
        Color::new(0.35 + 0.35 * (r - 0.5) * 2.0, 0.85, 0.45, 1.0)
    } else {
        Color::new(1.0, 0.35 + 0.6 * r * 2.0, 0.25, 1.0)
    }
}

pub fn health_color(ratio: f32) -> Color {
    let ratio = ratio.clamp(0.0, 1.0);
    if ratio > 0.5 {
        Color::GREEN
    } else if ratio > 0.25 {
        Color::YELLOW
    } else {
        Color::RED
    }
}

/// 字符网格宽度（列数）
pub const FONT_COLS: usize = 5;
/// 字符网格高度（行数）
pub const FONT_ROWS: usize = 7;
/// 字符间距（像素，未缩放）
pub const FONT_SPACING: f32 = 1.0;

/// 内置 5x7 位图字体：ASCII 0x20..=0x7E，共 95 个字符。
///
/// 每个字符 5 列字节，每字节位 0..=6 对应行 0..=6（位 0 为顶部像素）。
#[rustfmt::skip]
pub const FONT5X7: [[u8; 5]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00], // 32 ' '
    [0x00, 0x00, 0x5F, 0x00, 0x00], // 33 '!'
    [0x00, 0x07, 0x00, 0x07, 0x00], // 34 '"'
    [0x14, 0x7F, 0x14, 0x7F, 0x14], // 35 '#'
    [0x24, 0x2A, 0x7F, 0x2A, 0x12], // 36 '$'
    [0x23, 0x13, 0x08, 0x64, 0x62], // 37 '%'
    [0x36, 0x49, 0x55, 0x22, 0x50], // 38 '&'
    [0x00, 0x05, 0x03, 0x00, 0x00], // 39 '''
    [0x00, 0x1C, 0x22, 0x41, 0x00], // 40 '('
    [0x00, 0x41, 0x22, 0x1C, 0x00], // 41 ')'
    [0x14, 0x08, 0x3E, 0x08, 0x14], // 42 '*'
    [0x08, 0x08, 0x3E, 0x08, 0x08], // 43 '+'
    [0x00, 0x50, 0x30, 0x00, 0x00], // 44 ','
    [0x08, 0x08, 0x08, 0x08, 0x08], // 45 '-'
    [0x00, 0x60, 0x60, 0x00, 0x00], // 46 '.'
    [0x20, 0x10, 0x08, 0x04, 0x02], // 47 '/'
    [0x3E, 0x51, 0x49, 0x45, 0x3E], // 48 '0'
    [0x00, 0x42, 0x7F, 0x40, 0x00], // 49 '1'
    [0x42, 0x61, 0x51, 0x49, 0x46], // 50 '2'
    [0x21, 0x41, 0x45, 0x4B, 0x31], // 51 '3'
    [0x18, 0x14, 0x12, 0x7F, 0x10], // 52 '4'
    [0x27, 0x45, 0x45, 0x45, 0x39], // 53 '5'
    [0x3C, 0x4A, 0x49, 0x49, 0x30], // 54 '6'
    [0x01, 0x71, 0x09, 0x05, 0x03], // 55 '7'
    [0x36, 0x49, 0x49, 0x49, 0x36], // 56 '8'
    [0x06, 0x49, 0x49, 0x29, 0x1E], // 57 '9'
    [0x00, 0x36, 0x36, 0x00, 0x00], // 58 ':'
    [0x00, 0x56, 0x36, 0x00, 0x00], // 59 ';'
    [0x08, 0x14, 0x22, 0x41, 0x00], // 60 '<'
    [0x14, 0x14, 0x14, 0x14, 0x14], // 61 '='
    [0x00, 0x41, 0x22, 0x14, 0x08], // 62 '>'
    [0x02, 0x01, 0x51, 0x09, 0x06], // 63 '?'
    [0x32, 0x49, 0x79, 0x41, 0x3E], // 64 '@'
    [0x7E, 0x11, 0x11, 0x11, 0x7E], // 65 'A'
    [0x7F, 0x49, 0x49, 0x49, 0x36], // 66 'B'
    [0x3E, 0x41, 0x41, 0x41, 0x22], // 67 'C'
    [0x7F, 0x41, 0x41, 0x22, 0x1C], // 68 'D'
    [0x7F, 0x49, 0x49, 0x49, 0x41], // 69 'E'
    [0x7F, 0x09, 0x09, 0x09, 0x01], // 70 'F'
    [0x3E, 0x41, 0x49, 0x49, 0x7A], // 71 'G'
    [0x7F, 0x08, 0x08, 0x08, 0x7F], // 72 'H'
    [0x00, 0x41, 0x7F, 0x41, 0x00], // 73 'I'
    [0x20, 0x40, 0x41, 0x3F, 0x01], // 74 'J'
    [0x7F, 0x08, 0x14, 0x22, 0x41], // 75 'K'
    [0x7F, 0x40, 0x40, 0x40, 0x40], // 76 'L'
    [0x7F, 0x02, 0x0C, 0x02, 0x7F], // 77 'M'
    [0x7F, 0x04, 0x08, 0x10, 0x7F], // 78 'N'
    [0x3E, 0x41, 0x41, 0x41, 0x3E], // 79 'O'
    [0x7F, 0x09, 0x09, 0x09, 0x06], // 80 'P'
    [0x3E, 0x41, 0x51, 0x21, 0x5E], // 81 'Q'
    [0x7F, 0x09, 0x19, 0x29, 0x46], // 82 'R'
    [0x46, 0x49, 0x49, 0x49, 0x31], // 83 'S'
    [0x01, 0x01, 0x7F, 0x01, 0x01], // 84 'T'
    [0x3F, 0x40, 0x40, 0x40, 0x3F], // 85 'U'
    [0x1F, 0x20, 0x40, 0x20, 0x1F], // 86 'V'
    [0x3F, 0x40, 0x38, 0x40, 0x3F], // 87 'W'
    [0x63, 0x14, 0x08, 0x14, 0x63], // 88 'X'
    [0x07, 0x08, 0x70, 0x08, 0x07], // 89 'Y'
    [0x61, 0x51, 0x49, 0x45, 0x43], // 90 'Z'
    [0x00, 0x7F, 0x41, 0x41, 0x00], // 91 '['
    [0x02, 0x04, 0x08, 0x10, 0x20], // 92 '\\'
    [0x00, 0x41, 0x41, 0x7F, 0x00], // 93 ']'
    [0x04, 0x02, 0x01, 0x02, 0x04], // 94 '^'
    [0x40, 0x40, 0x40, 0x40, 0x40], // 95 '_'
    [0x00, 0x01, 0x02, 0x04, 0x00], // 96 '`'
    [0x20, 0x54, 0x54, 0x54, 0x78], // 97 'a'
    [0x7F, 0x48, 0x44, 0x44, 0x38], // 98 'b'
    [0x38, 0x44, 0x44, 0x44, 0x20], // 99 'c'
    [0x38, 0x44, 0x44, 0x48, 0x7F], // 100 'd'
    [0x38, 0x54, 0x54, 0x54, 0x18], // 101 'e'
    [0x08, 0x7E, 0x09, 0x01, 0x02], // 102 'f'
    [0x0C, 0x52, 0x52, 0x52, 0x3E], // 103 'g'
    [0x7F, 0x08, 0x04, 0x04, 0x78], // 104 'h'
    [0x00, 0x44, 0x7D, 0x40, 0x00], // 105 'i'
    [0x20, 0x40, 0x44, 0x3D, 0x00], // 106 'j'
    [0x7F, 0x10, 0x28, 0x44, 0x00], // 107 'k'
    [0x00, 0x41, 0x7F, 0x40, 0x00], // 108 'l'
    [0x7C, 0x04, 0x18, 0x04, 0x78], // 109 'm'
    [0x7C, 0x08, 0x04, 0x04, 0x78], // 110 'n'
    [0x38, 0x44, 0x44, 0x44, 0x38], // 111 'o'
    [0x7C, 0x14, 0x14, 0x14, 0x08], // 112 'p'
    [0x08, 0x14, 0x14, 0x18, 0x7C], // 113 'q'
    [0x7C, 0x08, 0x04, 0x04, 0x08], // 114 'r'
    [0x48, 0x54, 0x54, 0x54, 0x20], // 115 's'
    [0x04, 0x3F, 0x44, 0x40, 0x20], // 116 't'
    [0x3C, 0x40, 0x40, 0x20, 0x7C], // 117 'u'
    [0x1C, 0x20, 0x40, 0x20, 0x1C], // 118 'v'
    [0x3C, 0x40, 0x30, 0x40, 0x3C], // 119 'w'
    [0x44, 0x28, 0x10, 0x28, 0x44], // 120 'x'
    [0x0C, 0x50, 0x50, 0x50, 0x3C], // 121 'y'
    [0x44, 0x64, 0x54, 0x4C, 0x44], // 122 'z'
    [0x00, 0x08, 0x36, 0x41, 0x00], // 123 '{'
    [0x00, 0x00, 0x7F, 0x00, 0x00], // 124 '|'
    [0x00, 0x41, 0x36, 0x08, 0x00], // 125 '}'
    [0x08, 0x08, 0x2A, 0x1C, 0x08], // 126 '~'
];

/// 查询字符字形；非 ASCII 可打印字符一律回退到 `?`
pub fn glyph(ch: char) -> [u8; 5] {
    let code = ch as u32;
    if (0x20..=0x7E).contains(&code) {
        FONT5X7[(code - 0x20) as usize]
    } else {
        FONT5X7[('?' as u32 - 0x20) as usize]
    }
}

/// 中文字形查询（12x12 点阵，行主序每行 u16 低 12 位，bit11=左侧）。
///
/// 🔴 **2026-09-28 修（Linux 适配）**：这里原本按平台分叉 —— Windows 走
/// `engine::font_cjk::glyph`，**非 Windows 无条件返回 `None`**。那个回退是
/// **GDI 光栅化时代的产物**（当时的 `font_cjk` 真的调 `GetGlyphOutline` 逐字生成）。
/// 而 **2026-09-14 换源之后该函数已经是纯查表**（`cjk_glyphs.rs` 是随仓入库的预烘焙点阵，
/// `font_cjk.rs` 的 docstring 明写「查询 O(log n) 二分查找，**跨平台无依赖**」）
/// ⇒ 非 Windows 的回退**没有任何理由**，后果却是**静默**的：Linux 上每一个汉字都渲染成 `?`，
/// 不 panic、不报错、日志里一个字都没有。
///
/// 这条不是孤例：`main.rs` 顶部那条 `#![cfg_attr(not(windows), allow(dead_code))]`
/// 当初给出的理由之一，**正是**"CJK 字形表（`ui.rs::glyph_cjk` 在非 Windows 明确回退成
/// `None`）" ⇒ 一个失效的分支把自己伪装成了"按平台设计"，
/// 连带着把整个非 Windows 平台的 dead-code 警告一起关掉了。
/// 判据 = `cjk_glyphs_are_not_platform_gated`（任意平台都必须能查到'铁'的字形）。
pub fn glyph_cjk(ch: char) -> Option<[u16; 12]> {
    crate::engine::font_cjk::glyph(ch)
}

/// **排版标点 → ASCII 的等价替换**（2026-11-20，用户实机截图报的缺陷）。
///
/// 🔴 症状：`蓝方 获胜（兵力耗尽）— 10 秒后下一轮` 在游戏里显示成
/// `蓝方 获胜（兵力耗尽）? 10 秒后下一轮` —— 破折号变成了问号。
///
/// 机制：`render_text` 只分「CJK」和「其它」两条路，而 `glyph()` 对 **> 0x7E 的码点一律
/// 回退 `'?'`**。`is_cjk_char` 又**不含通用标点区**（U+2010–U+2027 等）⇒
/// 破折号/乘号/间隔号/度数/正负号/箭头这些**排版符号全部渲染成问号**。
///
/// 为什么在这里替换、而不是补字模：字模表是 `tools/extract_cjk_glyphs.py` 生成的，
/// **源字体未入库**（AGENTS 铁律）⇒ 不能为几个符号重建整张表；改文案又治不了下一处。
/// ⇒ 做等价替换：视觉效果与原文一致到什么程度取决于符号，但**绝不会变成问号**。
///
/// 判据：`ui_text_has_no_unrenderable_chars`（含 `char_renders` 与真实横幅文案）。
pub fn typographic_fallback(ch: char) -> Option<char> {
    Some(match ch {
        '\u{2014}' | '\u{2013}' | '\u{2212}' => '-', // — – −
        '\u{00D7}' => 'x',                            // ×
        '\u{00B7}' | '\u{2022}' => '.',              // · •
        '\u{2026}' => '.',                            // …
        '\u{00B0}' => 'o',                            // °
        '\u{00B1}' => '+',                            // ±
        '\u{00B2}' => '2',                            // ²
        '\u{00B5}' => 'u',                            // µ
        '\u{2265}' => '>',                            // ≥
        '\u{2264}' => '<',                            // ≤
        '\u{2248}' => '~',                            // ≈
        '\u{2192}' => '>',                            // →
        '\u{21D2}' => '>',                            // ⇒
        '\u{2190}' => '<',                            // ←
        '\u{2018}' | '\u{2019}' => '\'',            // ‘ ’
        '\u{201C}' | '\u{201D}' => '"',              // “ ”
        '\u{2460}'..='\u{2468}' => {
            // ①..⑨ → 1..9（圈号在 UI 里用作序号）
            char::from_u32('1' as u32 + (ch as u32 - 0x2460)).unwrap_or('?')
        }
        _ => return None,
    })
}

/// 这个字符能否被**画成有意义的东西**（= 不会变成 `?`）。
///
/// 与 `render_text` 的判定**同源**：ASCII 可打印 → 可以；CJK 且字模在表里 → 可以；
/// 否则看 [`typographic_fallback`] 有没有映射。判据用这个函数，而不是另写一套规则。
///
/// 仅测试期契约（2026-12-15：生产文案由 `cjk_cover_check.py` / 字模守门测试覆盖）。
#[cfg(test)]
pub fn char_renders(ch: char) -> bool {
    if (' '..='~').contains(&ch) {
        return true;
    }
    if is_cjk(ch) && glyph_cjk(ch).is_some() {
        return true;
    }
    // 🔴 **回退的"结果"也必须能渲染**，否则"有映射"只是假的保证。
    //
    // 原实现只判 `typographic_fallback(ch).is_some()`：把 `×` 映射成 `U+FFFD`
    // （无字模字符）也照样返回 true ⇒ 判据 `ui_text_has_no_unrenderable_chars`
    // 对这类改动**完全无感**（实测注入后仍通过）。现在要求映射目标**自己**能画出来。
    match typographic_fallback(ch) {
        Some(r) => renders_on_its_own(r),
        None => false,
    }
}

/// 一个字符**不依赖任何回退**就能画出来（ASCII 可打印 / CJK 且有字模）。
///
/// 单独抽出来是为了让 `char_renders` 只需一层：回退链不做递归
/// （映射表里有 `→` 映射到 `->` 这类多字符写法，递归反而容易写出死循环）。
#[cfg(test)]
fn renders_on_its_own(ch: char) -> bool {
    (' '..='~').contains(&ch) || (is_cjk(ch) && glyph_cjk(ch).is_some())
}

/// 一串文案里**会被画成 `?`** 的字符（去重、保序）。空 = 全都能正确显示。
///
/// 存在的理由：`?` 是**静默降级** —— 画面只是多了一个问号，没有任何日志、没有任何测试会红。
/// 把判定做成可调用的函数，判据才能直接问"这段文案有没有问题"。
///
/// 仅测试期契约（2026-12-15：与 `char_renders` 同批收进 `cfg(test)`）。
#[cfg(test)]
pub fn unrenderable_chars(text: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::new();
    for ch in text.chars() {
        if !char_renders(ch) && !out.contains(&ch) {
            out.push(ch);
        }
    }
    out
}

/// 是否中文字符（统一表意/扩展区/全角标点等完整范围，见 font_cjk::is_cjk_char）
///
/// 🔴 同上一条：非 Windows 分支曾经**只覆盖 2 个区间**（统一表意 + CJK 标点），
/// 而 `font_cjk::is_cjk_char` 覆盖 11 个。两者不一致的后果是**宽度算错**：
/// `text_width` 按 `is_cjk` 决定每字 12 格还是 5 格，于是全角标点（`！`、`（`，U+FF00 段）、
/// 假名、扩展 A 区汉字在非 Windows 上被当成半角 ⇒ 文本居中、对齐、换行全部偏移，
/// 而 Windows 上是对的。**宽度与字形必须同源**，所以这里也只留一处判据。
pub fn is_cjk(ch: char) -> bool {
    crate::engine::font_cjk::is_cjk_char(ch)
}

/// 计算字符串的渲染宽度（像素，含字距）。ASCII 每字 FONT_COLS 列，
/// CJK 每字 16 列（16x16 字形），混排按字符分别累加。
pub fn text_width(text: &str, scale: f32) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let mut w = 0.0f32;
    for ch in text.chars() {
        // 🔴 **CJK 的 `cols` 只算"字宽"，不能再含那额外的 1.0 字距**
        // （2026-10-15，外部复核指出第 3 条，已对着代码确认）。
        //
        // `render_text` 两条路径的**每字总步进**（字宽 + 字距）是：
        //   ASCII ⇒ `(FONT_COLS + FONT_SPACING) * scale`            = (5 + 1) = 6.000
        //   CJK   ⇒ `(12.0 * 0.714 + 1.0) * scale`                  = 9.568（那 1.0 就是加宽的字距）
        //
        // 而这里原来把 CJK 写成 `12.0*0.714 + 1.0`，**紧接着又 `+ FONT_SPACING`**
        // ⇒ 汉字每字算成 `9.568 + 1.0 = 10.568`，**每个字多 1.0×scale**。
        // ASCII 那条路是对的（`5 + 1` 与 `render_text` 逐字相等）。
        //
        // ⇒ 后果：所有用 `text_width` 居中的中文标题/按钮/击杀提示**系统性偏左**，
        // 而且偏的量随字数线性增长（"击杀提示"四个字就偏 4 像素×scale）。
        // 所以这里 CJK 只给**字宽** 12×0.714，字距由末尾那个 `+ FONT_SPACING` 提供。
        let cols = if is_cjk(ch) { 12.0 * 0.714 } else { FONT_COLS as f32 };
        w += (cols + FONT_SPACING) * scale;
    }
    w - FONT_SPACING * scale
}

/// 把字符串按位图字体展开为小 quad 列表（自绘文本，无外部依赖）。
///
/// ASCII 走内置 5x7 字体；中文（CJK）走 `engine::font_cjk` 的 12x12 点阵
/// （**仓内预烘焙的 Noto Sans SC 字模，纯查表、无系统字体依赖、无 GDI** ——
/// 旧注释写"Windows GDI 生成"是 2026-09-14 换源之前的说法，已失效）；
/// 字符之间留 `FONT_SPACING` 像素间距。
/// 把 `glyph()` 的 5 列位图按列内上下连续像素合并成竖条 quad 后写出。
///
/// 与原来"每个点亮的像素一个 quad"的写法**覆盖的像素完全相同**（同一套
/// `cx + col*scale, y + row*scale, scale, scale` 格），只是把同列里连续的几格并成一条
/// 高度为 `n*scale` 的竖条 ⇒ 画面逐像素一致、绘制顺序不变，quad 数明显减少。
/// 依据：真机实测整个菜单 HUD 有 3147 个 quad（`[prep-diag]` 的 `HUD quad 数`），
/// 而 HUD 一项在准备段里占 400~990µs。
fn merge_vertical_runs(
    cols: &[u8],
    cx: f32,
    y: f32,
    scale: f32,
    color: Color,
    out: &mut Vec<Quad>,
) {
    for (col, byte) in cols.iter().enumerate() {
        let mut row = 0usize;
        while row < FONT_ROWS {
            if (byte >> row) & 1 == 0 {
                row += 1;
                continue;
            }
            let start = row;
            while row < FONT_ROWS && (byte >> row) & 1 == 1 {
                row += 1;
            }
            out.push(Quad::new(
                Rect::new(
                    cx + col as f32 * scale,
                    y + start as f32 * scale,
                    scale,
                    (row - start) as f32 * scale,
                ),
                color,
            ));
        }
    }
}

pub fn render_text(text: &str, x: f32, y: f32, color: Color, scale: f32, out: &mut Vec<Quad>) {
    let mut cx = x;
    for ch in text.chars() {
        if is_cjk(ch) {
            // 12x12 点阵（**字体已于 2026-09-14 由 SimSun 换成 Noto Sans SC / SIL OFL 1.1** ——
            // 换的理由是授权：SimSun 是专有字体、禁止再分发，而本仓要能对外分发 + 卖商业授权。
            // 现在字模由 `tools/extract_cjk_glyphs.py --font <路径>` 重新生成，
            // 表本身在 `engine/cjk_glyphs.rs`，**只含源码真正用到的码点**
            // （21,486 条 → 1,580 条，2.26 MB → 163 KB，−92.6%）。
            // 那条"覆盖完整简体字集"的旧断言已删 —— 它才是死数据的来源，
            // 现在由 `font_cjk.rs` 断言"覆盖全部用到的码点且不多余"。
            // 每格 cs = scale×0.714（物理 ≈2px 整数格，round 对齐后 12 格 = 24px，
            // 比英文 21px 大 14%——汉字正常比例）；yoff 中线对齐。
            let cs = scale * 0.714;
            let yoff = y - scale * 0.75;
            if let Some(rows) = glyph_cjk(ch) {
                // 🔴 **横向连续像素合并成一条**（2026-10-13）：
                // 原来"每个点亮的像素一个 quad"，一个 12×12 汉字最多 144 个 ——
                // 真机实测整个菜单 HUD 有 **3147 个 quad**（≈680KB/帧），
                // `[prep-diag]` 里 HUD 一项就要 400~990µs。
                // 汉字是竖笔画为主 ⇒ 按行合并后一条覆盖 2~4 格，**覆盖的像素逐格不变、
                // 颜色不变、绘制顺序不变** ⇒ 画面逐像素一致，只是 quad 少了。
                // （不引入纹理/图集：那要动着色器与管线，而本仓对管线改动有明确红线。）
                for (row, byte) in rows.iter().enumerate() {
                    let mut col = 0usize;
                    while col < 12 {
                        if (byte >> (11 - col)) & 1 == 0 {
                            col += 1;
                            continue;
                        }
                        let start = col;
                        while col < 12 && (byte >> (11 - col)) & 1 == 1 {
                            col += 1;
                        }
                        out.push(Quad::new(
                            Rect::new(
                                cx + start as f32 * cs,
                                yoff + row as f32 * cs,
                                (col - start) as f32 * cs,
                                cs,
                            ),
                            color,
                        ));
                    }
                }
            } else {
                // 字模缺失：先试排版标点的等价替换，实在没有才回退 '?'
                let cols = match typographic_fallback(ch) {
                    Some(ascii) => glyph(ascii),
                    None => glyph('?'),
                };
                merge_vertical_runs(&cols, cx, y, scale, color, out);
            }
            // 中文字距比英文多 1 逻辑像素：汉字笔画密，同字距会显得粘连
            cx += (12.0 * 0.714 + 1.0) * scale;
        } else {
            // 🔴 非 ASCII 的**排版标点**先做等价替换（2026-11-20）：`glyph()` 对 >0x7E 的
            // 码点一律回退 `'?'`，破折号/乘号/间隔号因此全变成问号（实机截图确认过）。
            let drawn = if ch.is_ascii() {
                ch
            } else {
                typographic_fallback(ch).unwrap_or(ch)
            };
            let cols = glyph(drawn);
            merge_vertical_runs(&cols, cx, y, scale, color, out);
            cx += (FONT_COLS as f32 + FONT_SPACING) * scale;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

/// 🔴 **`text_width` 的每字步进必须与 `render_text` 的游标步进逐字相等。**
    ///
    /// 存在理由（2026-10-15，外部复核指出第 3 条，已对着代码确认）：
    /// `render_text` 两条路径的每字总步进（字宽 + 字距）分别是
    ///   ASCII ⇒ `(FONT_COLS + FONT_SPACING) * scale`
    ///   CJK   ⇒ `(12.0 * 0.714 + 1.0) * scale`
    /// 而 `text_width` 原来把 CJK 写成 `cols = 12*0.714 + 1.0`、**又 `+ FONT_SPACING`**
    /// ⇒ 汉字每字多算 `1.0 * scale`（ASCII 那条路是对的）。
    /// ⇒ 所有用 `text_width` 居中的中文**系统性偏左**，偏移随字数线性增长。
    ///
    /// ⚠️ 判据用**差分**量步进（`width(两字) - width(一字)`），不用绝对值 ——
    /// 绝对值会把它和末尾那次 `- FONT_SPACING` 的修正也算进去，
    /// 而差分量恰好只留下"每字步进"，正是要与 `render_text` 对齐的那个量。
    #[test]
    fn text_width_per_char_step_matches_render_text() {
        let scale = 1.0f32;
        let ascii_step = (FONT_COLS as f32 + FONT_SPACING) * scale;
        let cjk_step = (12.0 * 0.714 + 1.0) * scale;

        // ASCII：两个字符与一个字符之差 = 一个字符的步进
        let a1 = text_width("A", scale);
        let a2 = text_width("AB", scale);
        assert!(
            (a2 - a1 - ascii_step).abs() < 1e-4,
            "ASCII 每字步进 {} 与 render_text 的 {} 不等",
            a2 - a1,
            ascii_step
        );

        // CJK：这里就是原 bug 的落点
        let c1 = text_width("汉", scale);
        let c2 = text_width("汉汉", scale);
        assert!(
            (c2 - c1 - cjk_step).abs() < 1e-4,
            "CJK 每字步进 {} 与 render_text 的 {} 不等 —— \
             多出来的部分就是被重复计入的字距（`text_width` 里 CJK 的 cols 已经含了那 1.0，\n\
             末尾又 `+ FONT_SPACING` 加了一次）⇒ 中文居中会随字数线性偏左",
            c2 - c1,
            cjk_step
        );

        // 前置自检（教训 27）：确认两条步进确实不同（否则这条判据无区分度）
        assert!(
            (cjk_step - ascii_step).abs() > 1.0,
            "前提不成立：CJK 与 ASCII 的步进应当明显不同"
        );
    }

    fn find_bar(elems: &[HudElement]) -> Option<(&Quad, &Quad, f32)> {
        elems.iter().find_map(|e| match e {
            HudElement::Bar { back, fill, ratio } => Some((back, fill, *ratio)),
            _ => None,
        })
    }

    fn find_text<'a>(elems: &'a [HudElement], needle: &str) -> Option<&'a str> {
        elems.iter().find_map(|e| match e {
            // 两种文本变体都要认：`TextWorld` 只是多画一层描边，**内容完全相同**。
            // （2026-11-20：游戏内 HUD 改成 `TextWorld` 后，只认 `Text` 的旧 helper
            //  让 4 条既有判据误报"找不到文本" —— 是 helper 过时，不是 HUD 没了。）
            HudElement::Text { text, .. } | HudElement::TextWorld { text, .. }
                if text.starts_with(needle) =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
    }

    #[test]
    fn layout_health_bar_ratio() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.health = 75.0;
        hud.max_health = 100.0;
        let elems = hud.layout_elements();
        let (back, fill, ratio) = find_bar(&elems).expect("布局应包含血条 Bar");
        assert!((ratio - 0.75).abs() < 1e-5, "血条比例应为 0.75");
        assert!(
            (fill.rect.w - back.rect.w + 6.0).abs() < 1e-4,
            "填充应内缩 3px 边框"
        );
        assert!(back.rect.x >= 0.0 && back.rect.y + back.rect.h <= hud.screen_h, "血条应在左下角");
        // 拍平后填充宽度 = 内缩宽度 * 比例
        let mut out = Vec::new();
        HudElement::Bar { back: *back, fill: *fill, ratio }
            .to_quads(&mut out);
        assert_eq!(out.len(), 2, "Bar 应展开为背景 + 填充两个 quad");
        assert!((out[1].rect.w - fill.rect.w * ratio).abs() < 1e-4);
    }

    /// 🔴 **`TextWorld` 必须真的把描边画出来**（2026-11-20）。
    ///
    /// 背景：游戏内 HUD 直接压在世界画面上，实测三行文字 WCAG 对比度只有 1.35–1.53:1（字浮在亮色天空上读不清）。
    /// 修法是四方向描边。这条判据钉住"描边确实存在且在最底层"：
    /// ① quad 数恰好是纯 `Text` 的 5 倍（4 份描边 + 1 份正文）；
    /// ② 前 4 组是**暗色**（描边），最后 1 组是正文色；
    /// ③ 描边相对正文有偏移（不是同位置叠 5 遍 —— 那样等于没描边）。
    /// 反向验证：把四方向循环删成空数组 ⇒ ①③ 立刻红。
    #[test]
    fn text_world_draws_outline_behind_the_fill() {
        let text = "AB";
        let (x, y, scale) = (10.0f32, 20.0f32, 2.0f32);
        let fill = Color::YELLOW;
        let mut plain = Vec::new();
        HudElement::Text { text: text.into(), x, y, color: fill, scale }.to_quads(&mut plain);
        let mut out = Vec::new();
        HudElement::TextWorld { text: text.into(), x, y, color: fill, scale }.to_quads(&mut out);
        assert!(!plain.is_empty(), "纯文本必须产生 quad（否则本条恒真）");
        assert_eq!(
            out.len(),
            plain.len() * 5,
            "带描边文本应为 4 份描边 + 1 份正文 = 5 倍 quad（plain {} / world {}）",
            plain.len(),
            out.len()
        );
        // 前 4 份是描边：近黑、且与正文位置不同
        let off = (scale * 0.5).max(1.0);
        for q in out.iter().take(plain.len() * 4) {
            assert!(q.color.r < 0.05 && q.color.g < 0.05 && q.color.b < 0.05, "描边必须是暗色");
        }
        // 最后那份是正文：位置与颜色都要等于纯文本
        let tail = &out[plain.len() * 4..];
        for (a, b) in tail.iter().zip(plain.iter()) {
            assert!((a.rect.x - b.rect.x).abs() < 1e-6 && (a.rect.y - b.rect.y).abs() < 1e-6);
            assert!((a.color.r - b.color.r).abs() < 1e-6 && (a.color.a - b.color.a).abs() < 1e-6);
        }
        // 至少有一份描边与正文不同位（否则等于同位置叠 5 遍）
        let moved = out
            .iter()
            .take(plain.len() * 4)
            .any(|q| (q.rect.x - out[plain.len() * 4].rect.x).abs() > off * 0.5);
        assert!(moved, "描边必须相对正文有偏移，否则等于没描边");
    }

    /// 🔴 **游戏内 HUD 的 quad 数必须装得进渲染器容量，且留余量**（2026-11-20）。
    ///
    /// 这条是那次真实回归的判据：描边把游戏内 HUD 从 ~1200 顶到 **6237**，
    /// 而容量当时是 4096 ⇒ **小地图与调试行被静默截断**（画面只是"少了东西"）。
    /// 现在容量 = `HUD_CAPACITY_QUADS`，这条要求实测 quad 数不超过它的 3/4。
    #[test]
    fn in_game_hud_quads_fit_the_renderer_capacity() {
        let mut hud = HudState::new(1280.0, 800.0);
        hud.screen = HudScreen::Game;
        let elems = hud.layout_elements();
        let mut quads = Vec::new();
        for e in &elems {
            e.to_quads(&mut quads);
        }
        let cap = HUD_CAPACITY_QUADS as usize;
        // 🔴 **测试构造不出真机最坏情形**（2026-11-20 现场教训）：
        // 这里的 `HudState::new` 只有默认字段，小地图点位、小队标记、调试行都由**运行时数据**
        // 驱动 ⇒ 本判据造出来的 HUD 只有 ~几百 quad，容量退回 4096 它**照样绿**。
        // 所以必须把**实测值**也写进判据，否则它保护不了真正发生的那次回归。
        // 实测：1280x800 无头跑，`[prep-diag] HUD quad 数` = 4672（描边版）。
        const MEASURED_WORST_CASE_QUADS: usize = 4672;
        assert!(
            cap > MEASURED_WORST_CASE_QUADS,
            "容量 {cap} 不得低于实测最坏情形 {MEASURED_WORST_CASE_QUADS} \
             —— 否则小地图与调试行会被静默截断（2026-11-20 真实发生过）"
        );
        assert!(
            quads.len() < cap * 3 / 4,
            "游戏内 HUD 用了 {} 个 quad，容量 {}（上限取 3/4 = {}）—— \
             超了就会被静默截断，小地图/调试行会消失",
            quads.len(),
            cap,
            cap * 3 / 4
        );
        assert!(!quads.is_empty(), "HUD 不可能一个 quad 都没有（否则本条恒真）");
    }

    /// 🔴 **UI 文案里不许有"会被画成 `?`"的字符**（2026-11-20，用户实机截图报的缺陷）。
    ///
    /// 症状：`蓝方 获胜（兵力耗尽）— 10 秒后下一轮` 显示成 `……（兵力耗尽）? 10 秒……`。
    /// 根因：`glyph()` 对 >0x7E 的码点一律回退 `'?'`，而 `is_cjk_char` 不含通用标点区
    /// ⇒ 破折号/乘号/间隔号/度数全部变成问号，**静默且无日志**。
    ///
    /// 这条判据直接拿**真实文案**问"有没有问题"，而不是另写一套规则。

    /// 🔴 **回退链的每一环都必须落到"自己能渲染"的字符上**。
    ///
    /// 这条钉的是 `char_renders` 的实现要求（原实现只判"有没有映射"）：
    /// 把 `×` 映射成 emoji 或 `U+FFFD`，旧实现一律返回 true ⇒ 判据无感。
    ///
    /// 反向验证：把 `'\\u{00D7}' => 'x',` 写成 `=> '\\u{1F600}',` ⇒ 这里必红。
    #[test]
    fn fallback_chain_never_points_at_an_unrenderable_char() {
        // 覆盖 `typographic_fallback` 里所有**单项**映射的输入字符
        let ins = [
            '\u{2014}', '\u{2013}', '\u{2212}', '\u{00D7}', '\u{00B7}', '\u{2022}',
            '\u{2026}', '\u{00B0}', '\u{00B1}', '\u{00B2}', '\u{00B5}', '\u{2265}',
            '\u{2264}', '\u{2248}', '\u{2192}', '\u{2460}', '\u{2468}',
        ];
        for ch in ins {
            let Some(r) = typographic_fallback(ch) else {
                continue;
            };
            assert!(
                renders_on_its_own(r),
                "{ch:?} 回退到 {r:?}，但 {r:?} 自己渲染不出来 —— 等于没修"
            );
        }
    }

    /// 反向验证：把 `typographic_fallback` 里 `'\u{2014}'` 那一项删掉 ⇒ 立刻红。
    #[test]
    fn ui_text_has_no_unrenderable_chars() {
        // 真实文案（从源码原位抄下来的，不是编的）
        let cases = [
            "蓝方 获胜（兵力耗尽）— 10 秒后下一轮",
            "红方 获胜（兵力耗尽）— 10 秒后下一轮",
            "平局 获胜（兵力耗尽）— 10 秒后下一轮",
            "AK-12M 风暴 (7.62×39mm) [连发]",
            "OBJECTIVE 消灭敌人 0/128",
            "HP 100/100",
        ];
        for c in cases {
            let bad = unrenderable_chars(c);
            assert!(
                bad.is_empty(),
                "文案「{c}」里有 {} 个字符会被画成 `?`：{bad:?}",
                bad.len()
            );
        }
        // 未知字符仍应回退 '?'（这条保证上一条不是因为"什么都算能渲染"而恒真）
        assert!(
            !char_renders('\u{1F600}'),
            "表情符号没有字模，必须判为不可渲染（否则本判据恒真）"
        );
        // 已覆盖的排版标点逐个验证（不是只测整串）
        for ch in ['—', '–', '−', '×', '·', '…', '°', '±', '²', 'µ', '≥', '≤', '≈', '→', '①', '⑨'] {
            assert!(char_renders(ch), "排版标点 {ch:?} 应当有等价替换，否则会变成问号");
        }
    }

    #[test]
    fn layout_health_ratio_clamped() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.health = 200.0;
        assert_eq!(hud.health_ratio(), 1.0, "超上限应 clamp 到 1");
        hud.health = -5.0;
        assert_eq!(hud.health_ratio(), 0.0, "负数应 clamp 到 0");
        hud.max_health = 0.0;
        assert_eq!(hud.health_ratio(), 0.0, "上限为 0 应视为空");
    }

    #[test]
    fn layout_ammo_bar_and_text() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.ammo = 10;
        hud.max_ammo = 40;
        let elems = hud.layout_elements();
        let bars: Vec<f32> = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Bar { ratio, .. } => Some(*ratio),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 2, "应包含血条和弹药条两个 Bar");
        assert!((bars[1] - 0.25).abs() < 1e-5, "弹药比例应为 10/40 = 0.25");
        let ammo_text = find_text(&elems, "M1 Rifle").expect("应有武器名+AMMO 文本");
        assert!(ammo_text.contains("10/40"), "武器弹药文本应含弹药数字");
        assert!(ammo_text.contains("AMMO"), "应含 AMMO 标记");
        assert!(ammo_text.contains("GRENADES"), "应含手榴弹计数");
    }

    #[test]
    fn layout_has_fps_text() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.fps = 142.5;
        let elems = hud.layout_elements();
        let fps_text = find_text(&elems, "FPS").expect("应有 FPS 文本");
        assert!(fps_text.contains("142"), "FPS 文本应显示帧率: {}", fps_text);
    }

    #[test]
    fn layout_minimap_placeholder() {
        let hud = HudState::new(1280.0, 720.0);
        let elems = hud.layout_elements();
        let quad_count = elems
            .iter()
            .filter(|e| matches!(e, HudElement::Quad(_)))
            .count();
        assert!(quad_count >= 5, "小地图占位应含底色+边框+玩家标记，实际 {}", quad_count);
        // 全部 quad 都应落在屏幕内
        for e in &elems {
            if let HudElement::Quad(q) = e {
                assert!(q.rect.x >= 0.0 && q.rect.y >= 0.0, "quad 应在屏幕内");
                assert!(q.rect.x + q.rect.w <= hud.screen_w + 2.0, "quad 不应超出右边界");
                assert!(q.rect.y + q.rect.h <= hud.screen_h + 2.0, "quad 不应超出下边界");
            }
        }

        let mut hidden = hud.clone();
        hidden.minimap_visible = false;
        let elems2 = hidden.layout_elements();
        assert!(
            !elems2.iter().any(|e| matches!(
                e,
                HudElement::Quad(q) if q.rect.x >= hud.screen_w * 0.5 && q.rect.y < hud.screen_h * 0.5
            )),
            "隐藏小地图后右上角不应有占位 quad"
        );
    }

    /// 小地图单位投影：玩家朝 -Z（yaw=0）时，正前方 100m 红点在中心上方 40px，
    /// 正右方 100m 蓝点在中心右方 40px（scale = 200px / 500m = 0.4）
    #[test]
    fn minimap_unit_projection() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.mm_player = [0.0, 0.0];
        hud.mm_yaw = 0.0;
        hud.mm_units = vec![(0.0, -100.0, 0), (100.0, 0.0, 1), (0.0, 100.0, 0)];
        let elems = hud.layout_elements();
        let quads: Vec<Rect> = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Quad(q) => Some(q.rect),
                _ => None,
            })
            .collect();
        let center = |r: &Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        // 前方红点（像素对齐后 4px 点，中心应在 (1156, 124-40=84)）
        let front = quads
            .iter()
            .find(|r| (center(r).1 - 84.0).abs() < 3.0)
            .expect("应有正前方红点");
        assert!((center(front).0 - 1156.0).abs() < 3.0, "前方点 x 应在中心");
        // 右方蓝点（中心 (1196, 124)）
        let right = quads
            .iter()
            .find(|r| (center(r).0 - 1196.0).abs() < 3.0 && (center(r).1 - 124.0).abs() < 3.0)
            .expect("应有正右方蓝点");
        assert!((right.w - 4.0).abs() < 0.1, "像素对齐后点应为 4px，实际 {}", right.w);
        // 后方红点（中心 (1156, 164)）
        assert!(
            quads
                .iter()
                .any(|r| (center(r).0 - 1156.0).abs() < 3.0 && (center(r).1 - 164.0).abs() < 3.0),
            "应有正后方红点"
        );
    }

    /// 小地图旋转：玩家转向 90°（yaw=π/2）后，世界正前方（-Z）的单位应出现在屏幕右侧
    #[test]
    fn minimap_rotates_with_player_yaw() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.mm_player = [0.0, 0.0];
        hud.mm_yaw = std::f32::consts::FRAC_PI_2;
        hud.mm_units = vec![(0.0, -100.0, 0)];
        let elems = hud.layout_elements();
        let center = |r: &Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let hit = elems.iter().find_map(|e| match e {
            HudElement::Quad(q) if (q.rect.w - 4.0).abs() < 0.1 => Some(center(&q.rect)),
            _ => None,
        });
        let (x, y) = hit.expect("yaw=90° 后前方单位应仍在图上");
        assert!((x - 1196.0).abs() < 3.0, "转向 90° 后单位应到屏幕右方，x={}", x);
        assert!((y - 124.0).abs() < 3.0, "y 应保持中心行，y={}", y);
    }

    /// 障碍种类全部渲染且投影在图上（按投影位置精确定位，排除地形格/单位点）
    #[test]
    fn minimap_obstacles_render_all_kinds() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.mm_player = [0.0, 0.0];
        hud.mm_yaw = 0.0;
        hud.mm_obstacles = vec![
            (50.0, -50.0, 5.0, 5.0, 0), // 墙
            (-50.0, -50.0, 5.0, 5.0, 1), // 大块
            (50.0, 50.0, 5.0, 5.0, 2),   // 栅栏
            (-50.0, 50.0, 5.0, 5.0, 3),  // 树
            (0.0, -120.0, 6.0, 6.0, 4),  // 建筑
            (120.0, 0.0, 6.0, 6.0, 5),   // 废墟
        ];
        let elems = hud.layout_elements();
        let quads: Vec<Rect> = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Quad(q) => Some(q.rect),
                _ => None,
            })
            .collect();
        let center = |r: &Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
        let find_at = |x: f32, y: f32| {
            quads.iter().any(|r| {
                let (cx, cy) = center(r);
                (cx - x).abs() < 2.0 && (cy - y).abs() < 2.0 && r.w <= 6.0 && r.h <= 6.0
            })
        };
        // 投影（scale=0.4）：(50,-50)→(+20,-20) 屏幕 (1176,104)；(-50,-50)→(1136,104)；
        // (50,50)→(1176,144)；(-50,50)→(1136,144)；(0,-120)→(1156,76)；(120,0)→(1204,124)
        for (name, x, y) in [
            ("墙", 1176.0, 104.0),
            ("大块", 1136.0, 104.0),
            ("栅栏", 1176.0, 144.0),
            ("树", 1136.0, 144.0),
            ("建筑", 1156.0, 76.0),
            ("废墟", 1204.0, 124.0),
        ] {
            assert!(find_at(x, y), "{} 障碍应投影到 ({}, {})", name, x, y);
        }
    }

    #[test]
    fn layout_outputs_positive_quads() {
        let hud = HudState::new(1280.0, 720.0);
        let quads = hud.layout();
        assert!(!quads.is_empty(), "layout 应输出 quad 列表");
        for q in &quads {
            assert!(q.rect.w > 0.0 && q.rect.h > 0.0, "所有 quad 应有正尺寸");
        }
    }

    #[test]
    fn bar_element_expands_to_two_quads() {
        let bar = HudElement::Bar {
            back: Quad::new(Rect::new(0.0, 0.0, 100.0, 20.0), Color::BLACK),
            fill: Quad::new(Rect::new(3.0, 3.0, 94.0, 14.0), Color::GREEN),
            ratio: 0.5,
        };
        let mut out = Vec::new();
        bar.to_quads(&mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], bar_back_quad());
        assert!((out[1].rect.w - 94.0 * 0.5).abs() < 1e-4);
    }

    fn bar_back_quad() -> Quad {
        Quad::new(Rect::new(0.0, 0.0, 100.0, 20.0), Color::BLACK)
    }

    #[test]
    fn render_text_empty_has_no_quads() {
        let mut out = Vec::new();
        render_text("", 0.0, 0.0, Color::WHITE, 1.0, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn render_text_space_is_blank() {
        let mut out = Vec::new();
        render_text(" ", 0.0, 0.0, Color::WHITE, 1.0, &mut out);
        assert!(out.is_empty(), "空格字形应为全空");
    }

    /// 把 quad 列表摊成"被覆盖的单位格坐标集合"（scale=1 时每个格就是一个字形像素）。
    fn covered_cells(quads: &[Quad]) -> std::collections::BTreeSet<(i32, i32)> {
        let mut set = std::collections::BTreeSet::new();
        for q in quads {
            let x0 = q.rect.x.round() as i32;
            let y0 = q.rect.y.round() as i32;
            let x1 = (q.rect.x + q.rect.w).round() as i32;
            let y1 = (q.rect.y + q.rect.h).round() as i32;
            for x in x0..x1 {
                for y in y0..y1 {
                    set.insert((x, y));
                }
            }
        }
        set
    }

    /// 🔴 **判据是"覆盖的像素集合"，不是"quad 的个数"**（2026-10-13 改）。
    ///
    /// 旧断言 `out.len() == 置位像素数` 把"每个点亮像素一个 quad"这个**实现细节**
    /// 固化成了契约 —— 于是任何合并优化都会把它撞红，即使画面逐像素完全不变。
    /// 现在按列内上下连续像素合并成竖条，quad 少了但覆盖完全相同；
    /// 下面这条断言比旧的那条**更强**：它直接钉住"渲染出来的像素"。
    #[test]
    fn render_text_a_produces_glyph_pixels() {
        let mut out = Vec::new();
        render_text("A", 10.0, 20.0, Color::GREEN, 1.0, &mut out);
        let glyph_a = &FONT5X7['A' as usize - 0x20];
        let mut expected = std::collections::BTreeSet::new();
        for (col, byte) in glyph_a.iter().enumerate() {
            for row in 0..FONT_ROWS {
                if (byte >> row) & 1 == 1 {
                    expected.insert((10 + col as i32, 20 + row as i32));
                }
            }
        }
        assert_eq!(covered_cells(&out), expected, "覆盖的字形像素必须逐格相同");
        assert!(
            !out.is_empty() && (out.len() as u32) <= expected.len() as u32,
            "合并后 quad 数不得超过置位像素数"
        );
        for q in &out {
            assert!(q.rect.x >= 10.0 && q.rect.x < 10.0 + FONT_COLS as f32, "像素应落在网格内");
            assert!(q.rect.y >= 20.0 && q.rect.y < 20.0 + FONT_ROWS as f32, "像素应落在网格内");
            assert_eq!(q.color, Color::GREEN, "文本 quad 颜色应透传");
        }
    }

    /// 合并必须**真的减少** quad：取一个竖笔画多的字形，quad 数要严格小于置位像素数。
    /// （只断言"覆盖相同"的话，把代码改回逐像素也会全绿 —— 这条用来防止优化被静默退回去去。）
    #[test]
    fn render_text_merges_vertical_runs() {
        let mut out = Vec::new();
        render_text("H", 0.0, 0.0, Color::WHITE, 1.0, &mut out);
        let lit = FONT5X7['H' as usize - 0x20]
            .iter()
            .map(|b| b.count_ones())
            .sum::<u32>();
        assert!(
            (out.len() as u32) < lit,
            "H 有竖笔画，合并后 quad 数 {} 应严格小于置位像素数 {}",
            out.len(),
            lit
        );
    }

    #[test]
    fn render_text_advances_cursor_per_char() {
        // 用 scale=1 让每个格等于 1 单位，便于按整数格比对
        let mut one = Vec::new();
        render_text("!", 0.0, 0.0, Color::WHITE, 1.0, &mut one);
        let mut two = Vec::new();
        render_text("!!", 0.0, 0.0, Color::WHITE, 1.0, &mut two);
        let advance = FONT_COLS as i32 + FONT_SPACING as i32;
        // 第二个字符的覆盖 = 第一个字符的覆盖整体右移 advance 格（且两字符字形相同）
        let first: std::collections::BTreeSet<(i32, i32)> = covered_cells(&one);
        let all = covered_cells(&two);
        let shifted: std::collections::BTreeSet<(i32, i32)> =
            first.iter().map(|(x, y)| (x + advance, *y)).collect();
        let expect: std::collections::BTreeSet<(i32, i32)> = first.union(&shifted).copied().collect();
        assert_eq!(all, expect, "第二个字符应恰好前进一个字符宽度");
    }

    #[test]
    fn text_width_matches_char_advance() {
        assert_eq!(text_width("", 1.0), 0.0);
        assert_eq!(text_width("A", 1.0), 5.0);
        assert_eq!(text_width("AB", 1.0), 11.0);
        assert_eq!(text_width("AB", 2.0), 22.0);
    }

    #[test]
    fn glyph_falls_back_to_question_mark() {
        assert_eq!(glyph('中'), glyph('?'), "非 ASCII 应回退到 '?'");
        assert_eq!(glyph('\u{0}'), glyph('?'));
        assert_eq!(glyph('A')[0], 0x7E, "'A' 首列字形应与字体表一致");
    }

    #[test]
    fn font_table_covers_printable_ascii() {
        assert_eq!(FONT5X7.len(), 95);
        for code in 0x21..=0x7E {
            let lit = FONT5X7[code - 0x20]
                .iter()
                .map(|b| b.count_ones())
                .sum::<u32>();
            assert!(lit > 0, "ASCII {} ('{}') 字形不能为空", code, code as u8 as char);
        }
    }

    /// 🔴 **Linux 适配判据**：中文字模**不是**按平台门控的。
    ///
    /// `glyph_cjk` 曾经在非 Windows 无条件 `return None` —— 那是 `font_cjk` 还在用 GDI
    /// 逐字光栅化时的写法；2026-09-14 换成仓内预烘焙点阵之后，`font_cjk::glyph`
    /// 只是一次二分查找，**跨平台无依赖**。于是那个回退只剩下一个后果：
    /// **非 Windows 上每个汉字都渲染成 `?`，不 panic、不报错、日志里一个字都没有。**
    ///
    /// 本测试在任何平台都必须绿 —— 它红就说明有人又把这条改回按平台分叉了。
    #[test]
    fn cjk_glyphs_are_not_platform_gated() {
        for ch in ['铁', '前', '线'] {
            assert_eq!(
                glyph_cjk(ch),
                crate::engine::font_cjk::glyph(ch),
                "字形查询必须与字模表同源（不得按平台分叉）"
            );
            assert!(glyph_cjk(ch).is_some(), "该字在字模表内，返回 None 即静默降级");
        }
        // 有字模还不够 —— 全零字形会画出一个"空白汉字"，症状同样是"HUD 上少一个字"
        let rows = glyph_cjk('铁').expect("'铁'必须有字模");
        assert!(rows.iter().any(|&r| r != 0), "字形不能是全零");
    }

    /// 宽度必须与字形同源：`ui::is_cjk` 的区间不能比 `font_cjk::is_cjk_char` 窄。
    ///
    /// 旧的非 Windows 分支只覆盖「统一表意 + CJK 标点」两个区间（11 个里的 2 个），
    /// 而 `text_width` 靠 `is_cjk` 决定每字 12 格还是 5 格 ⇒ 全角标点、假名、
    /// 扩展 A 区汉字被当成半角 ⇒ **居中/对齐/换行整片偏移**，且只在非 Windows 上错。
    /// 这里故意取**跨区间**的字，每一个都对应一条会被漏掉的区间。
    #[test]
    fn cjk_width_ranges_match_the_glyph_table() {
        // 统一表意 / 全角形式 / CJK 标点 —— 三个不同区间
        for ch in ['铁', '！', '（', '，'] {
            assert_eq!(
                is_cjk(ch),
                crate::engine::font_cjk::is_cjk_char(ch),
                "'{}'的宽度判据必须与字形表同一套区间",
                ch
            );
            assert!(is_cjk(ch), "'{}'是宽字符，漏判会让 text_width 少算一半", ch);
        }
        assert!(!is_cjk('A'), "ASCII 是半角");
        assert!(!is_cjk(' '), "空格是半角");
    }

    #[test]
    fn health_color_thresholds() {
        assert_eq!(health_color(0.9), Color::GREEN);
        assert_eq!(health_color(0.4), Color::YELLOW);
        assert_eq!(health_color(0.1), Color::RED);
        assert_eq!(health_color(-1.0), Color::RED, "负值应 clamp");
        assert_eq!(health_color(2.0), Color::GREEN, "超值应 clamp");
    }

    #[test]
    fn key_bindings_defaults_and_labels() {
        let kb = KeyBindings::defaults();
        assert_eq!(kb.move_forward, 41, "W");
        assert_eq!(kb.move_backward, 37, "S");
        assert_eq!(kb.move_left, 19, "A");
        assert_eq!(kb.move_right, 22, "D");
        assert_eq!(kb.reload, 36, "R");
        assert_eq!(kb.menu, 54, "MENU");
        assert_eq!(kb.fire, 0, "FIRE 无键盘默认（鼠标左键开火）");
        assert_eq!(kb.jump, 62, "JUMP=SPACE");
        // label 映射
        assert_eq!(KeyBindings::label(41), "W");
        assert_eq!(KeyBindings::label(37), "S");
        assert_eq!(KeyBindings::label(19), "A");
        assert_eq!(KeyBindings::label(22), "D");
        assert_eq!(KeyBindings::label(36), "R");
        assert_eq!(KeyBindings::label(114), "ESC");
        assert_eq!(KeyBindings::label(62), "SPACE");
        assert_eq!(KeyBindings::label(6), "1");
        assert_eq!(KeyBindings::label(159), "F1");
        assert_eq!(KeyBindings::label(60), "LSHIFT");
        assert_eq!(KeyBindings::label(999), "KEY#999", "未知键码应回退");
    }

    #[test]
    fn winit_keycode_indices_match_table() {
        // winit 0.30 `KeyCode` 是无显式判别值的枚举（隐式 0,1,2,...），键位表按此序号填写；
        // 若 winit 升级导致序号漂移，此测试立刻失败，防止再出现"W 开设置"类错位。
        use winit::keyboard::KeyCode;
        assert_eq!(KeyCode::KeyA as u32, 19);
        assert_eq!(KeyCode::KeyD as u32, 22);
        assert_eq!(KeyCode::KeyE as u32, 23);
        assert_eq!(KeyCode::KeyN as u32, 32);
        assert_eq!(KeyCode::KeyQ as u32, 35);
        assert_eq!(KeyCode::KeyR as u32, 36);
        assert_eq!(KeyCode::KeyS as u32, 37);
        assert_eq!(KeyCode::KeyW as u32, 41);
        assert_eq!(KeyCode::Space as u32, 62);
        assert_eq!(KeyCode::ContextMenu as u32, 54);
        assert_eq!(KeyCode::Escape as u32, 114);
        assert_eq!(KeyCode::Enter as u32, 57);
        assert_eq!(KeyCode::Tab as u32, 63);
        assert_eq!(KeyCode::F12 as u32, 170);
        assert!(KeyBindings::is_reserved(114), "ESC 应保留");
        assert!(KeyBindings::is_reserved(63), "TAB 应保留");
        assert!(!KeyBindings::is_reserved(41), "W 不应是保留键");
    }

    #[test]
    fn settings_toggle_and_elements() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert!(!hud.settings_open, "初始应关闭设置面板");
        hud.toggle_settings();
        assert!(hud.settings_open, "toggle 后应打开");
        hud.toggle_settings();
        assert!(!hud.settings_open, "再 toggle 应关闭");

        hud.screen = HudScreen::Settings;
        let elems = hud.settings_elements();
        assert!(!elems.is_empty(), "设置面板元素不应为空");
        assert!(
            find_text(&elems, "设置").is_some(),
            "应有 SETTINGS 标题"
        );
        let bars: Vec<f32> = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Bar { ratio, .. } => Some(*ratio),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 3, "应有音量+灵敏度+音乐三个条");
        assert!((bars[0] - 0.8).abs() < 1e-5, "音量条应反映默认音量");
        assert!((bars[1] - 0.5).abs() < 1e-5, "灵敏度条应反映默认灵敏度");
        assert!((bars[2] - 0.6).abs() < 1e-5, "音乐条应反映默认音乐音量");
        // 键位列表含默认键名
        let texts: String = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(texts.contains("W"), "键位列表应含 FORWARD 键名 W: {}", texts);
        assert!(
            texts.contains("SPACE"),
            "键位列表应含 JUMP 键名 SPACE（2026-08-15 起 Space=跳跃，开火=鼠标左键）: {}",
            texts
        );
        // layout_elements 在 Settings 画面应走 settings_elements
        let via_layout = hud.layout_elements();
        assert!(
            find_text(&via_layout, "设置").is_some(),
            "Settings 画面应输出设置面板"
        );
    }

    #[test]
    fn adjust_volume_sensitivity_clamps() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert!((hud.volume - 0.8).abs() < 1e-5);
        assert!((hud.sensitivity - 0.5).abs() < 1e-5);
        hud.adjust_volume(0.3);
        assert!((hud.volume - 1.0).abs() < 1e-5, "音量上限 1.0");
        hud.adjust_volume(-2.0);
        assert!((hud.volume - 0.0).abs() < 1e-5, "音量下限 0.0");
        hud.adjust_sensitivity(1.0);
        assert!((hud.sensitivity - 1.0).abs() < 1e-5, "灵敏度上限 1.0");
        hud.adjust_sensitivity(-5.0);
        assert!((hud.sensitivity - 0.0).abs() < 1e-5, "灵敏度下限 0.0");
        hud.adjust_sensitivity(0.2);
        assert!((hud.sensitivity - 0.2).abs() < 1e-5, "正常增量应生效");
    }

    #[test]
    fn hit_marker_shows_and_decays() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.hit_marker_timer, 0.0);
        let base = hud.layout_elements().len();
        hud.show_hit_marker();
        assert!(hud.hit_marker_timer > 0.0, "show_hit_marker 应启动计时");
        let with_marker = hud.layout_elements().len();
        assert!(
            with_marker > base,
            "命中标记应增加元素（{} -> {}）",
            base,
            with_marker
        );
        hud.tick(0.05);
        assert!(hud.hit_marker_timer > 0.0, "部分衰减后仍应 > 0");
        hud.tick(10.0);
        assert_eq!(hud.hit_marker_timer, 0.0, "tick 后应衰减到 0");
        assert_eq!(
            hud.layout_elements().len(),
            base,
            "计时归零后应恢复原元素数"
        );
    }

    #[test]
    fn reloading_indicator_shown() {
        let mut hud = HudState::new(1280.0, 720.0);
        let base = hud.layout_elements();
        assert!(
            find_text(&base, "RELOADING").is_none(),
            "非换弹时不应有 RELOADING 文本"
        );
        hud.reloading = true;
        hud.reload_progress = 0.5;
        let elems = hud.layout_elements();
        assert!(
            find_text(&elems, "RELOADING").is_some(),
            "换弹时应显示 RELOADING 文本"
        );
        let bars: Vec<f32> = elems
            .iter()
            .filter_map(|e| match e {
                HudElement::Bar { ratio, .. } => Some(*ratio),
                _ => None,
            })
            .collect();
        assert_eq!(bars.len(), 3, "换弹时应有 血条+弹药条+换弹进度 三个 Bar");
        assert!((bars[2] - 0.5).abs() < 1e-5, "换弹进度比例应透传");
    }

    #[test]
    fn binding_action_codes_names_and_lookup() {
        assert_eq!(KeyBindings::default_code(BindingAction::Forward), 41);
        assert_eq!(KeyBindings::default_code(BindingAction::Backward), 37);
        assert_eq!(KeyBindings::default_code(BindingAction::Left), 19);
        assert_eq!(KeyBindings::default_code(BindingAction::Right), 22);
        assert_eq!(KeyBindings::default_code(BindingAction::Reload), 36);
        assert_eq!(KeyBindings::default_code(BindingAction::Menu), 54);
        assert_eq!(KeyBindings::default_code(BindingAction::Fire), 0, "FIRE 无键盘默认");
        assert_eq!(KeyBindings::default_code(BindingAction::Jump), 62, "JUMP=SPACE");
        assert_eq!(KeyBindings::action_name(BindingAction::Forward), "FORWARD");
        assert_eq!(KeyBindings::action_name(BindingAction::Backward), "BACKWARD");
        assert_eq!(KeyBindings::action_name(BindingAction::Left), "LEFT");
        assert_eq!(KeyBindings::action_name(BindingAction::Right), "RIGHT");
        assert_eq!(KeyBindings::action_name(BindingAction::Reload), "RELOAD");
        assert_eq!(KeyBindings::action_name(BindingAction::Fire), "FIRE");
        assert_eq!(KeyBindings::action_name(BindingAction::Menu), "MENU");
        let kb = KeyBindings::defaults();
        assert_eq!(kb.code_for(BindingAction::Forward), 41);
        assert_eq!(kb.code_for(BindingAction::Menu), 54);
        assert_eq!(kb.action_for(41), Some(BindingAction::Forward));
        assert_eq!(kb.action_for(37), Some(BindingAction::Backward));
        assert_eq!(kb.action_for(62), Some(BindingAction::Jump));
        assert_eq!(kb.action_for(54), Some(BindingAction::Menu));
        assert_eq!(kb.action_for(999), None, "未绑定键码应返回 None");
    }

    #[test]
    fn bind_is_mutually_exclusive_with_default_reset() {
        let mut kb = KeyBindings::defaults();
        // 🔴 **断言的是契约，不是某一条实现路径**（2026-10-15 改写）：
        // 这条测试原来把「复位回默认键码」固化了，而那个做法在
        // 「新键码 == 占用者的默认键码」时会**让两个动作共用一个键**
        // （把 BACKWARD 绑到 W：FORWARD 复位后**还是** W ⇒ 两条都持有 41，
        //  而 `action_for(41)` 按 `ALL_ACTIONS` 顺序返回 FORWARD
        //  ⇒ **玩家刚绑的 BACKWARD 完全失效**，与 `bind` 注释声明的目标直接矛盾）。
        // ⇒ 现在只断言两条不变式：**新绑定必须生效** + **不许两个动作共用一键**。
        let assert_no_shared_keys = |kb: &KeyBindings, ctx: &str| {
            for (i, a) in ALL_ACTIONS.iter().enumerate() {
                for b in ALL_ACTIONS.iter().skip(i + 1) {
                    assert_ne!(
                        kb.code_for(*a),
                        kb.code_for(*b),
                        "{ctx}: {:?} 与 {:?} 共用了键码 {}",
                        a,
                        b,
                        kb.code_for(*a)
                    );
                }
            }
        };

        // 把 BACKWARD 绑到 W(41)（FORWARD 的默认键码）⇒ 两边都必须真的生效
        kb.bind(BindingAction::Backward, 41);
        assert_eq!(
            kb.action_for(41),
            Some(BindingAction::Backward),
            "刚绑的 BACKWARD 没拿到 W ⇒ 玩家的绑定被静默吞掉了"
        );
        assert_ne!(
            kb.code_for(BindingAction::Forward),
            41,
            "FORWARD 还占着 W ⇒ 与 BACKWARD 共用一键（`bind` 注释声明的目标正是避免这个）"
        );
        assert_eq!(
            kb.action_for(kb.code_for(BindingAction::Forward)),
            Some(BindingAction::Forward),
            "FORWARD 换到的键必须真的归它"
        );
        assert_no_shared_keys(&kb, "绑 BACKWARD=W 之后");

        // 把 FORWARD 绑到 SPACE(62)（JUMP 的默认键码）—— 这一档同时覆盖
        // 「手抄数组漏了 Jump」那个 bug（漏掉时 JUMP 不会被换走 ⇒ 与 FORWARD 共用 62）
        kb.bind(BindingAction::Forward, 62);
        assert_eq!(
            kb.action_for(62),
            Some(BindingAction::Forward),
            "刚绑的 FORWARD 没拿到 SPACE"
        );
        assert_ne!(
            kb.code_for(BindingAction::Jump),
            62,
            "JUMP 还占着 SPACE ⇒ 冲突检查漏掉了 Jump（原来是手抄数组少一个元素造成的）"
        );
        assert_no_shared_keys(&kb, "绑 FORWARD=SPACE 之后");

        // 未冲突动作不受影响
        assert_eq!(kb.code_for(BindingAction::Right), 22, "RIGHT 应保持 D");
        assert_eq!(kb.code_for(BindingAction::Reload), 36, "RELOAD 应保持 R");
    }

    #[test]
    fn rebind_begin_complete_cancel_flow() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.rebinding, None);
        assert_eq!(hud.rebinding_action(), None);
        assert_eq!(hud.complete_rebind(30), None, "无 rebinding 时完成应返回 None");
        // begin → complete
        hud.begin_rebind(BindingAction::Fire);
        assert_eq!(hud.rebinding_action(), Some(BindingAction::Fire));
        assert_eq!(hud.complete_rebind(30), Some(BindingAction::Fire), "完成应返回动作");
        assert_eq!(hud.rebinding, None, "完成后应清除 rebinding");
        assert_eq!(hud.key_bindings.code_for(BindingAction::Fire), 30, "FIRE 应改为 1");
        // begin → cancel
        hud.begin_rebind(BindingAction::Menu);
        hud.cancel_rebind();
        assert_eq!(hud.rebinding, None, "取消后应清除 rebinding");
        assert_eq!(hud.key_bindings.code_for(BindingAction::Menu), 54, "取消不应改键");
        // 再次 begin 且 complete 时冲突处理
        //
        // 🔴 断言改写成**契约**（2026-10-15）：原来断言 `code_for(Menu) == 54`，
        // 那正是「两个动作共用 54」的旧行为（`action_for(54)` 会返回顺序靠前的
        // Forward，于是刚绑的 Forward 生效、Menu 被静默吞掉 —— 反之亦然）。
        // 现在断言的是两件真正必要的事：**新绑定生效** + **不许共用一键**。
        hud.begin_rebind(BindingAction::Forward);
        assert_eq!(hud.complete_rebind(54), Some(BindingAction::Forward));
        assert_eq!(
            hud.key_bindings.action_for(54),
            Some(BindingAction::Forward),
            "刚绑的 FORWARD 没拿到 ContextMenu 键"
        );
        assert_ne!(
            hud.key_bindings.code_for(BindingAction::Menu),
            54,
            "MENU 还占着 54 ⇒ 与 FORWARD 共用一键（`bind` 声明的目标正是避免这个）"
        );
        assert_eq!(
            hud.key_bindings.action_for(hud.key_bindings.code_for(BindingAction::Menu)),
            Some(BindingAction::Menu),
            "MENU 换到的键必须真的归它"
        );
    }

    #[test]
    fn start_menu_hint_blinks_by_elapsed() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Start;
        let hint_alpha = |hud: &HudState| {
            hud.layout_elements()
                .iter()
                .find_map(|e| match e {
                    HudElement::Text { text, color, .. }
                        if text == "PRESS ANY KEY TO START" =>
                    {
                        Some(color.a)
                    }
                    _ => None,
                })
                .expect("开始菜单应有提示行")
        };
        hud.elapsed = 0.0; // (0.0*2)%2.0 = 0.0 < 1.0 → 亮
        let bright = hint_alpha(&hud);
        hud.elapsed = 0.6; // (0.6*2)%2.0 = 1.2 >= 1.0 → 暗
        let dim = hint_alpha(&hud);
        assert!((bright - 1.0).abs() < 1e-5, "前半周期应全亮，实际 {}", bright);
        assert!((dim - 0.35).abs() < 1e-5, "后半周期应 0.35，实际 {}", dim);
        assert!((bright - dim).abs() > 0.5, "两个时刻 alpha 应不同");
        // tick(dt) 驱动 elapsed 累加（闪烁时钟来源）
        hud.elapsed = 0.0;
        hud.tick(0.5);
        assert!((hud.elapsed - 0.5).abs() < 1e-5, "tick 应累加 elapsed");
    }

    #[test]
    fn selected_action_maps_settings_selection() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.selected_action(), None, "0=音量，非键位动作");
        hud.settings_selection = 1;
        assert_eq!(hud.selected_action(), None, "1=灵敏度，非键位动作");
        hud.settings_selection = 2;
        assert_eq!(hud.selected_action(), None, "2=音乐，非键位动作");
        hud.settings_selection = 3;
        assert_eq!(hud.selected_action(), None, "3=分辨率，非键位动作");
        hud.settings_selection = 4;
        assert_eq!(hud.selected_action(), None, "4=画质，非键位动作");
        let expected = [
            BindingAction::Forward,
            BindingAction::Backward,
            BindingAction::Left,
            BindingAction::Right,
            BindingAction::Reload,
            BindingAction::Fire,
            BindingAction::Jump,
            BindingAction::Menu,
        ];
        for (i, action) in expected.iter().enumerate() {
            hud.settings_selection = 5 + i as u8;
            assert_eq!(
                hud.selected_action(),
                Some(*action),
                "选中 5+{} 应对应 {:?}",
                i,
                action
            );
        }
        hud.settings_selection = 13;
        assert_eq!(hud.selected_action(), None, "越界应返回 None");
    }

    /// 判据：**画出来的每一行都必须点得到**（`settings_row_at` 覆盖 `0..SETTINGS_ROW_COUNT`）。
    ///
    /// 依据（2026-09-26 的真实缺陷）：主面板画了 8 行键位，鼠标点击循环却只遍历 7 行
    /// ⇒ **菜单键那一行点不中**，而键盘 Tab（按 `% SETTINGS_ROW_COUNT` 循环）能到那一行。
    /// 两条路径各写一份行号 = 迟早差一个数字，这条测试把"覆盖"变成契约。
    #[test]
    fn every_drawn_settings_row_is_clickable() {
        // 设计空间按 ui.rs 的实际算法取（1280x720 与 2560x1600 两个尺寸都过一遍）
        for (w, h) in [(1280.0f32, 720.0f32), (2560.0, 1600.0)] {
            let layout = SettingsLayout::new(w, h);
            for row in 0..SETTINGS_ROW_COUNT {
                let y = if row < SETTINGS_KEY_ROW_BASE {
                    layout.row_y(row) + layout.bar_h * 0.5
                } else {
                    layout.key_row_y((row - SETTINGS_KEY_ROW_BASE) as usize) + layout.key_row_h * 0.5
                };
                assert_eq!(
                    settings_row_at(&layout, y),
                    Some(row),
                    "行 {row} 画出来了就必须点得到（{}x{}）",
                    w,
                    h
                );
            }
            // 最后一行键位下方的空白不该命中任何行（否则"点空白"会选中最后一项）
            let below = layout.key_row_y(ALL_ACTIONS.len() - 1) + layout.key_row_h * 2.0;
            assert_eq!(settings_row_at(&layout, below), None);
        }
    }

    /// 判据：行数/基址**派生自动作表**，不是各写一遍的字面量。
    /// 谁把 `ALL_ACTIONS` 加减一项而忘了改别的，这条会红。
    #[test]
    fn settings_row_constants_derive_from_the_action_table() {
        assert_eq!(ALL_ACTIONS.len(), 8, "键位动作数量变了要同步全部行号");
        assert_eq!(
            SETTINGS_KEY_ROW_BASE as usize,
            SETTINGS_SLIDER_ROWS + SETTINGS_DISPLAY_ROWS
        );
        assert_eq!(
            SETTINGS_ROW_COUNT as usize,
            SETTINGS_KEY_ROW_BASE as usize + ALL_ACTIONS.len()
        );
        assert_eq!(
            KEY_ROW_LABELS.len(),
            ALL_ACTIONS.len(),
            "键位行标签数必须等于动作数（少一个就是一行没有名字）"
        );
        // 每个键位行的行号都必须落在选中区间里，否则点得到却选不中
        for i in 0..ALL_ACTIONS.len() {
            let row = SETTINGS_KEY_ROW_BASE + i as u8;
            assert!(row < SETTINGS_ROW_COUNT, "键位行 {row} 越出总行数");
            let mut hud = HudState::new(1280.0, 720.0);
            hud.settings_selection = row;
            assert_eq!(hud.selected_action(), Some(ALL_ACTIONS[i]));
        }
    }

    #[test]
    fn cycle_settings_selection_wraps_13_rows() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.settings_selection(), 0);
        // 循环一圈的期望序列由常量推出来（写死 13 项的话，加一行设置就又得改测试）
        let expected: Vec<u8> = (1..SETTINGS_ROW_COUNT).chain(std::iter::once(0)).collect();
        for want in expected {
            hud.cycle_settings_selection();
            assert_eq!(hud.settings_selection(), want);
        }
    }

    #[test]
    fn level_defaults_to_one() {
        let hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.level, 1, "默认关卡应为 1");
    }

    #[test]
    fn game_hud_shows_level() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.level = 3;
        let elems = hud.layout_elements();
        let level_text = find_text(&elems, "LEVEL").expect("游戏 HUD 应显示 LEVEL 行");
        assert!(level_text.contains("3"), "LEVEL 文本应含关卡: {}", level_text);
    }

    #[test]
    fn settings_key_rows_selectable() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Settings;
        hud.settings_selection = 7; // 5+2 → LEFT(左移)
        let elems = hud.settings_elements();
        assert!(find_text(&elems, "> 左移").is_some(), "选中键位行应有 '> ' 前缀");
        assert!(
            find_text(&elems, "> 前进").is_none(),
            "未选中键位行不应有前缀"
        );
        let selected_color = elems.iter().find_map(|e| match e {
            HudElement::Text { text, color, .. } if text == "> 左移" => Some(*color),
            _ => None,
        });
        assert_eq!(selected_color, Some(Color::YELLOW), "选中行应高亮为 YELLOW");
    }

    #[test]
    fn settings_shows_rebind_prompt() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Settings;
        hud.begin_rebind(BindingAction::Fire);
        let elems = hud.settings_elements();
        assert!(
            find_text(&elems, "PRESS KEY FOR FIRE (ESC CANCEL)").is_some(),
            "等待按键时应显示 PRESS KEY FOR FIRE (ESC CANCEL)"
        );
        // 无 rebinding 时不应显示按键提示
        hud.cancel_rebind();
        let elems = hud.settings_elements();
        assert!(
            find_text(&elems, "PRESS KEY FOR").is_none(),
            "无 rebinding 时不应显示按键提示"
        );
    }

    #[test]
    fn settings_hint_lists_rebind_controls() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Settings;
        let elems = hud.settings_elements();
        assert!(
            find_text(&elems, "ESC 返回").is_some(),
            "底部提示应说明调整入口"
        );
    }

    #[test]
    fn settings_defaults_resolution_and_quality() {
        let hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.resolution_index, 0, "默认分辨率索引应为 0");
        assert_eq!(hud.resolution(), (1280, 720), "默认分辨率应为 1280x720");
        assert_eq!(hud.quality_index, 1, "默认画质应为 MEDIUM");
    }

    /// 越界的 `resolution_index` 必须**回退**而不是 panic ——
    /// 它是 `pub` 字段（`main.rs` 与外部都能直接赋值），查表处不该依赖调用方的前置条件。
    /// 本测试在改成查表之前会 panic（index out of bounds），改完返回第 0 档。
    #[test]
    fn resolution_index_out_of_range_falls_back() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.resolution_index = 200; // 远超 RESOLUTIONS.len()
        assert_eq!(
            hud.resolution(),
            RESOLUTIONS[0],
            "越界索引应回退到第 0 档，而不是 panic"
        );
        hud.quality_index = 200;
        // 设置面板的"显示行"构建路径：越界时同样必须能画出这一帧
        let quads = hud.settings_elements();
        assert!(!quads.is_empty(), "越界索引下设置面板仍应能构建出元素");
    }

    #[test]
    fn resolution_cycles_five_options() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.resolution(), (1280, 720));
        hud.cycle_resolution();
        assert_eq!(hud.resolution(), (1280, 800), "1280x720 → 1280x800（16:10 档）");
        hud.cycle_resolution();
        assert_eq!(hud.resolution(), (1600, 900), "1280x800 → 1600x900");
        hud.cycle_resolution();
        assert_eq!(hud.resolution(), (1920, 1080), "1600x900 → 1920x1080");
        hud.cycle_resolution();
        assert_eq!(hud.resolution(), (2560, 1600), "1920x1080 → 2560x1600（2.5K 原生）");
        hud.cycle_resolution();
        assert_eq!(hud.resolution(), (1280, 720), "循环应回到首项");
    }

    #[test]
    fn quality_cycles_three_options() {
        let mut hud = HudState::new(1280.0, 720.0);
        assert_eq!(hud.quality_index, 1, "默认 MEDIUM");
        hud.cycle_quality();
        assert_eq!(hud.quality_index, 2, "MEDIUM → HIGH");
        hud.cycle_quality();
        assert_eq!(hud.quality_index, 0, "HIGH → LOW");
        hud.cycle_quality();
        assert_eq!(hud.quality_index, 1, "LOW → MEDIUM");
    }

    #[test]
    fn settings_shows_resolution_and_quality_rows() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Settings;
        hud.settings_selection = 3; // RESOLUTION 行（0=音量 1=灵敏度 2=音乐 3=分辨率 4=画质）
        let elems = hud.settings_elements();
        assert!(
            find_text(&elems, "> 分辨率").is_some(),
            "选中分辨率行应有 '> ' 前缀"
        );
        assert!(
            find_text(&elems, "1280x720").is_some(),
            "分辨率行应显示当前值"
        );
        assert!(
            find_text(&elems, "MEDIUM").is_some(),
            "画质行应显示当前值 MEDIUM"
        );
        // 切到 QUALITY 行：高亮跟随，分辨率行前缀消失
        hud.settings_selection = 4;
        let elems = hud.settings_elements();
        assert!(
            find_text(&elems, "> 画质").is_some(),
            "选中画质行应有 '> ' 前缀"
        );
        assert!(
            find_text(&elems, "> 分辨率").is_none(),
            "未选中分辨率行不应有前缀"
        );
    }

    #[test]
    fn start_menu_has_controls_hint() {
        let mut hud = HudState::new(1280.0, 720.0);
        hud.screen = HudScreen::Start;
        let elems = hud.layout_elements();
        let ops = "WASD MOVE / MOUSE AIM / LMB FIRE / R RELOAD / TAB CAMERA / MENU KEY: SETTINGS";
        assert!(
            elems.iter().any(|e| matches!(
                e,
                HudElement::Text { text, .. } if text.as_str() == ops
            )),
            "开始菜单标题下方应有操作提示行"
        );
        assert!(
            find_text(&elems, "STEEL FRONT").is_some(),
            "标题文本结构应保留"
        );
    }

    #[test]
    fn handle_event_never_consumes_input() {
        let mut hud = HudState::new(1280.0, 720.0);
        let events = [
            UiEvent::Key { code: 30, pressed: true },
            UiEvent::Key { code: 30, pressed: false },
            UiEvent::MouseButton { left: true, right: false, pressed: true },
            UiEvent::CursorMoved { x: 100.0, y: 200.0 },
            UiEvent::Scroll { dy: -1.0 },
            UiEvent::FocusChanged { focused: false },
        ];
        for e in &events {
            assert!(!hud.handle_event(e), "UI 层不得消费输入: {:?}", e);
        }
    }

    /// ESC 菜单的**绘制矩形**（本文件 `esc_menu_elements`）与**鼠标命中矩形**
    /// （`main.rs::menu_click_hit`）是同一套布局的**两份手写副本**。
    /// `main.rs:2089` 的注释明写「矩形布局必须与 ui.rs `esc_menu_elements` 一致」却没有守卫，
    /// 分叉的后果是"看得见但点不动 / 点得到但看不见高亮" —— 与 §50 那一族同形。
    ///
    /// ⇒ 把两份的布局数逐个**从源码文本**解析后对齐（含两条派生关系：
    /// 第二个选项的 y 必须等于 `base + step`，命中框下沿偏移必须等于 `高 - 上沿偏移`），
    /// 不抄数字。已实测：今天两处**是一致的**（90+56=146、34-6=28）。
    ///
    /// 为什么不做成"两边共用一个函数"的结构修法：那要改鼠标命中路径，
    /// 而本轮显存被外部负载占满、**跑不了图** ⇒ 被钉住的重复优于未经验证的行为改动。
    #[test]
    fn esc_menu_hit_rect_matches_the_drawn_rect() {
        fn body(src: &str, head: &str) -> String {
            let at = src
                .find(head)
                .unwrap_or_else(|| panic!("找不到 `{head}`：函数被改名或删了？"));
            let rest = &src[at..];
            let end = rest[1..]
                .find("\n    fn ")
                .map(|k| k + 1)
                .unwrap_or(rest.len());
            rest[..end].to_string()
        }
        /// 取 `needle` 之后紧跟的第一个数字（跳过空白与括号）。
        fn num(src: &str, needle: &str, what: &str) -> f32 {
            nums(src, needle, what).remove(0)
        }
        fn nums(src: &str, needle: &str, what: &str) -> Vec<f32> {
            let mut out = Vec::new();
            let mut from = 0usize;
            while let Some(rel) = src[from..].find(needle) {
                let rest = &src[from + rel + needle.len()..];
                let b: Vec<char> = rest.chars().take(24).collect();
                let mut i = 0;
                while i < b.len() && (b[i].is_whitespace() || b[i] == '(' || b[i] == '*') {
                    i += 1;
                }
                let start = i;
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == '.') {
                    i += 1;
                }
                let tok: String = b[start..i].iter().collect();
                let v: f32 = tok
                    .parse()
                    .unwrap_or_else(|_| panic!("{what} 在 `{needle}` 之后不是数字：{tok:?}"));
                out.push(v);
                from += rel + needle.len();
            }
            assert!(!out.is_empty(), "{what} 里找不到 `{needle}`：布局被改写，本测试需同步");
            out
        }

        let ui = body(include_str!("ui.rs"), "fn esc_menu_elements");
        // 2026-11-13：`menu_click_hit` 随 `GameApp::new()` 那批方法搬到了 `app_init.rs`
        // ⇒ 只扫 lib.rs 会报"找不到 fn menu_click_hit"。取实际位置。
        let mn = body(include_str!("app_init.rs"), "fn menu_click_hit");

        // 面板尺寸与内缩：两份必须给同样的数
        for (needle, what) in [("let pw = ", "面板宽"), ("let ph = ", "面板高")] {
            let a = num(&ui, needle, "ui.rs");
            let b = num(&mn, needle, "main.rs");
            assert!((a - b).abs() < 1e-6, "{what}分叉：绘制 {a} vs 命中 {b}");
        }
        for (needle, what) in [("px + ", "选项左边内缩"), ("pw - ", "选项宽度扣减")] {
            let a = num(&ui, needle, "ui.rs");
            let b = num(&mn, needle, "main.rs");
            assert!((a - b).abs() < 1e-6, "{what}分叉：绘制 {a} vs 命中 {b}");
        }
        let top = num(&ui, "oy - ", "ui.rs");
        let top_hit = num(&mn, "oy - ", "main.rs");
        assert!(
            (top - top_hit).abs() < 1e-6,
            "选项上沿偏移分叉：绘制 {top} vs 命中 {top_hit}"
        );

        // 派生关系 1：命中框下沿 = 高 - 上沿偏移
        let h = num(&ui, "120.0, ", "ui.rs");
        let bottom_hit = num(&mn, "oy + ", "main.rs");
        assert!(
            ((h - top) - bottom_hit).abs() < 1e-6,
            "命中框下沿 {bottom_hit} 应等于 高 {h} - 上沿 {top} = {}",
            h - top
        );

        // 派生关系 2：命中框逐个列出的 y，必须等于绘制端的 base + i*step
        let base = num(&ui, "let oy = py + ", "ui.rs");
        let step = num(&ui, "i as f32 * ", "ui.rs");
        let ys = nums(&mn, "py + ", "main.rs");
        assert_eq!(ys.len(), 2, "命中检测的选项数变了（今天 2 个）");
        for (i, y) in ys.iter().enumerate() {
            let want = base + i as f32 * step;
            assert!(
                (y - want).abs() < 1e-6,
                "第 {i} 个选项 y 分叉：命中 {y} vs 绘制 {base}+{i}*{step} = {want}"
            );
        }
    }

    /// 🔴 **硬编码处理的功能键必须列入保留键**（2026-10-20，第 14 批复核第 5 条）。
    /// 反向验证：从 `is_reserved` 里删掉任一键 ⇒ 本判据红。
    #[test]
    fn hardcoded_gameplay_keys_are_reserved() {
        use winit::keyboard::KeyCode;
        for (name, k) in [
            ("KeyB", KeyCode::KeyB),
            ("KeyC", KeyCode::KeyC),
            ("KeyG", KeyCode::KeyG),
            ("KeyX", KeyCode::KeyX),
            ("KeyZ", KeyCode::KeyZ),
            ("Slash", KeyCode::Slash),
            ("ShiftLeft", KeyCode::ShiftLeft),
            ("ShiftRight", KeyCode::ShiftRight),
            ("F5", KeyCode::F5),
            ("Digit0", KeyCode::Digit0),
            ("Digit9", KeyCode::Digit9),
        ] {
            assert!(
                KeyBindings::is_reserved(k as u32),
                "{name}({}) 是硬编码玩法键，未列入保留键 ⇒ 绑到它会被双消费",
                k as u32
            );
        }
        // 正对照：普通字母键仍可绑定（别把整张表都保留）
        for k in [KeyCode::KeyW, KeyCode::KeyR, KeyCode::KeyV] {
            assert!(!KeyBindings::is_reserved(k as u32), "{k:?} 不应被保留");
        }
    }

    /// 🔴 **命令输入框必须完整落在屏幕内**（2026-10-20，第 14 批复核第 8 条）。
    /// 反向验证：把 `command_box_y` 改回 `(800.0 - 46.0) * scale` ⇒ 720p 下红。
    #[test]
    fn command_box_stays_inside_the_screen() {
        for (w, h) in [(1280.0f32, 720.0f32), (1280.0, 800.0), (1920.0, 1080.0), (2560.0, 1600.0)] {
            let hud = HudState::new(w, h);
            let s = hud.ui_scale();
            let y = HudState::command_box_y(hud.screen_h, s);
            let h_box = 36.0 * s;
            assert!(
                y >= 0.0 && y + h_box <= hud.screen_h + 1e-3,
                "{w}x{h}: 命令框 y={y}..{} 超出屏幕高度 {}",
                y + h_box,
                hud.screen_h
            );
        }
    }


    /// 电量条只在 `battery_visible` 时加入布局（白天/满电不占画面）。
    /// 反向验证：去掉 `if self.battery_visible` ⇒ 红。
    #[test]
    fn battery_bar_only_when_visible() {
        let mut hud = HudState::new(1280.0, 720.0);
        let bars_hidden = hud
            .layout_elements()
            .iter()
            .filter(|e| matches!(e, HudElement::Bar { .. }))
            .count();
        hud.battery_visible = true;
        hud.battery = 0.4;
        let bars_shown = hud
            .layout_elements()
            .iter()
            .filter(|e| matches!(e, HudElement::Bar { .. }))
            .count();
        assert_eq!(bars_shown, bars_hidden + 1, "可见时应多一条电量条");
    }
}
