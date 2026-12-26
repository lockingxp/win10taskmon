//! win10taskmon 库入口：供集成测试与二进制共用。
//!
//! 平台分层：
//! - **Linux（正式目标）**：`collectors`（/proc、/sys、hwmon）、`clipboard::monitor`
//!   （X11 采集 + 热键）、`taskbar`（X11 贴靠面板）、`tray`（SNI / D-Bus）、
//!   `diagnose` 均按真实系统接口实现；
//! - **Windows（仅本机外观预览）**：同名模块改由 `src/winmock/` 下的模拟数据源
//!   提供，用于在 Win10 真机上对照原生任务管理器打磨界面外观。不采集真实数据。

pub mod clipboard;
pub mod config;
pub mod core;
pub mod i18n;
pub mod ui;

#[cfg(unix)]
pub mod collectors;
#[cfg(windows)]
#[path = "winmock/collectors.rs"]
pub mod collectors;

#[cfg(unix)]
pub mod dbus_wire;

#[cfg(unix)]
pub mod diagnose;
#[cfg(windows)]
#[path = "winmock/diagnose.rs"]
pub mod diagnose;

#[cfg(unix)]
pub mod taskbar;
#[cfg(windows)]
#[path = "winmock/taskbar.rs"]
pub mod taskbar;

#[cfg(unix)]
pub mod tray;
#[cfg(windows)]
#[path = "winmock/tray.rs"]
pub mod tray;

pub mod tray_icon;
