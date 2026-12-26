//! 任务栏信息面板独立进程入口。
//!
//! 由主程序「选项 → 任务栏信息窗」或用户手动启动；
//! 单实例（panel.pid 防双开），置顶贴靠任务栏，右键菜单配置显示项。

#[cfg(unix)]
fn main() -> iced::Result {
    win10taskmon::taskbar::panel::run()
}

/// Windows 外观预览构建不包含任务栏贴靠面板（X11 override_redirect 专有）
#[cfg(windows)]
fn main() {
    eprintln!("taskbar_panel 仅在 Linux 目标可用（Windows 构建为外观预览）");
}
