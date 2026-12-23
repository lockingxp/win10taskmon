//! 任务栏信息展示（NetSpeedMonitor / TrafficMonitor 口径，路线 A：置顶贴靠小窗）。
//!
//! 深度调研结论（deep_research/taskbar-info/report.md，2026-12-24）：
//! - Windows 侧 TrafficMonitor 靠 `SetParent` 嵌入任务栏；Linux 无此 API，
//!   全行业退化为"置顶无边框小窗自动贴任务栏"（Win11 兜底口径）。
//! - 数据复用：主程序采集线程每 tick 导出 JSON，面板程序只读文件，
//!   免重复采集（口径与 TrafficMonitor 的 GetIfEntry2 差分一致）。
//!
//! 组成：
//! - [`export`]：主程序侧，把 CPU/内存/Swap/磁盘/网速摘要导出为原子替换的 JSON；
//! - [`panel`]：`win10taskmon-panel` 独立进程，置顶贴靠 UKUI/通用任务栏，
//!   右键菜单配置显示项（网速/CPU/内存/Swap/磁盘）、颜色与刷新间隔。

pub mod export;
pub mod panel;

/// 运行时数据目录（普通用户可写）：优先 XDG_RUNTIME_DIR（/run/user/<uid>），
/// 回退 /tmp 下按 uid 隔离，避免多用户互相覆盖。
pub fn runtime_dir() -> std::path::PathBuf {
    let base = match std::env::var("XDG_RUNTIME_DIR") {
        Ok(v) if !v.is_empty() => std::path::PathBuf::from(v),
        _ => std::path::PathBuf::from(format!("/tmp/win10taskmon-{}", unsafe {
            // getuid() 没有安全约束，libc 已在依赖树中
            libc_getuid()
        })),
    };
    base.join("win10taskmon")
}

unsafe fn libc_getuid() -> u32 {
    // 简单包装，避免面板与主程序各自重复实现
    unsafe extern "C" {
        fn getuid() -> u32;
    }
    unsafe { getuid() }
}

/// 面板配置文件（key = value 风格，与主程序 config.rs 一致，不引 serde）
pub fn panel_config_path() -> std::path::PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            std::path::PathBuf::from(home).join(".config")
        });
    base.join("win10taskmon").join("panel.conf")
}
