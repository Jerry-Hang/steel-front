//! 窗口管理模块
//!
//! 使用 winit 0.30 创建和管理游戏窗口。提供：
//! - 窗口创建常量（标题、尺寸）

/// 窗口标题
pub const WINDOW_TITLE: &str = "Steel Front - Vulkan";
/// 窗口宽度（回退尺寸；实际默认按主显示器宽高比，**见 `app_events.rs` 里的窗口创建处**）
///
/// ⚠️ 窗口创建与尺寸决策在 `app_events.rs`（`.with_title(window::WINDOW_TITLE)` 那一段）；
/// `main.rs` 仅薄入口。
/// 这两个常量当前的消费者是 `game/session.rs::HudState::new`（HUD 的初始视口）。
pub const WINDOW_WIDTH: u32 = 1280;
/// 窗口高度（回退尺寸）
pub const WINDOW_HEIGHT: u32 = 720;
