//! 剪贴板历史面板进程入口：`clipboard_panel`（win10taskmon 子模块）。

fn main() -> iced::Result {
    win10taskmon::clipboard::panel::run()
}
