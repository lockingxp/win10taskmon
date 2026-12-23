//! 任务栏信息面板独立进程入口。
//!
//! 由主程序「选项 → 任务栏信息窗」或用户手动启动；
//! 单实例（panel.pid 防双开），置顶贴靠任务栏，右键菜单配置显示项。

fn main() -> iced::Result {
    win10taskmon::taskbar::panel::run()
}
