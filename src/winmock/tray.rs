//! Windows 外观预览用托盘占位（仅 `cfg(windows)` 编译）。
//!
//! 预览构建不注册 SNI（Linux D-Bus 专有）；图标位图渲染仍可在本机用于
//! 对照查看（`tray_icon` 模块与平台无关）。

use std::sync::atomic::{AtomicBool, Ordering};

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn start() {
    RUNNING.store(true, Ordering::Release);
}

pub fn stop() {
    RUNNING.store(false, Ordering::Release);
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Acquire)
}

pub fn update_cpu_percent(_percent: f32) {}

pub fn update_mem_percent(_percent: f32) {}
