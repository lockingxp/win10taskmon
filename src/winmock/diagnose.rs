//! Windows 外观预览用诊断占位（仅 `cfg(windows)` 编译）。

pub fn run() {
    println!("diagnose 仅在 Linux 目标可用（Windows 构建为外观预览）");
}
