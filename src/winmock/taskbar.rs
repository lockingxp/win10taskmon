//! Windows 外观预览用任务栏面板占位（仅 `cfg(windows)` 编译）。

use std::path::PathBuf;

/// 运行时目录（预览下用临时目录）
pub fn runtime_dir() -> PathBuf {
    std::env::temp_dir().join("win10taskmon")
}

/// 任务栏信息窗摘要导出（预览构建不产生数据）
pub mod export {
    use crate::core::metric::Snapshot;

    pub fn write_summary(_snap: &Snapshot) {}
}

/// 面板共用常量与字体加载（与 Linux `taskbar::panel` 同名接口）
pub mod panel {
    use iced::Font;

    pub const PANEL_FONT: Font = Font::with_name("Microsoft YaHei UI");

    pub fn load_cjk_font() -> Vec<u8> {
        crate::ui::load_cjk_font()
    }

    /// 预览下无需隐藏任务栏
    pub fn set_taskbar_hidden(_pid: u32) {}
}
