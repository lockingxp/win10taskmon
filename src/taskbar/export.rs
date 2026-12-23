//! 主程序侧数据导出：每个采样 tick 把摘要写为 JSON，供任务栏面板读取。
//!
//! 口径与 TrafficMonitor 一致：字节计数差分速率（bps）、百分比整数位；
//! 原子写（.tmp + rename）保证面板不会读到半截 JSON。

use crate::core::metric::Snapshot;
use std::io::Write;
use std::path::PathBuf;

/// 数据文件路径：<runtime_dir>/taskbar.json
pub fn data_path() -> PathBuf {
    super::runtime_dir().join("taskbar.json")
}

/// 导出摘要。失败静默（面板只显示 0/上次值，不影响主程序）。
pub fn write_summary(snap: &Snapshot) {
    let dir = super::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);

    let mem_used = snap.memory.total_bytes.saturating_sub(snap.memory.available_bytes);
    let mem_pct = if snap.memory.total_bytes > 0 {
        mem_used as f64 * 100.0 / snap.memory.total_bytes as f64
    } else {
        0.0
    };
    let swap_pct = if snap.memory.swap_total_bytes > 0 {
        (snap.memory.swap_total_bytes - snap.memory.swap_free_bytes) as f64 * 100.0
            / snap.memory.swap_total_bytes as f64
    } else {
        0.0
    };
    // 磁盘活动取主盘（is_system）或第一块
    let disk_pct = snap
        .disks
        .iter()
        .find(|d| d.is_system)
        .or_else(|| snap.disks.first())
        .map(|d| d.activity_pct as f64)
        .unwrap_or(0.0);

    let json = format!(
        concat!(
            "{{\"ts\":{},\"cpu\":{:.1},\"mem_pct\":{:.1},\"swap_pct\":{:.1},",
            "\"rx_bps\":{:.0},\"tx_bps\":{:.0},\"disk_pct\":{:.1}}}"
        ),
        snap.timestamp_ms,
        snap.cpu.overall.total,
        mem_pct,
        swap_pct,
        snap.network.rx_bps,
        snap.network.tx_bps,
        disk_pct,
    );

    let path = data_path();
    let tmp = dir.join("taskbar.json.tmp");
    if let Ok(mut f) = std::fs::File::create(&tmp) {
        if f.write_all(json.as_bytes()).is_ok() && f.sync_all().is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_path_uses_runtime_dir() {
        let p = data_path();
        assert!(p.ends_with("taskbar.json"));
        // 目录不含字面 /run/win10taskmon（普通用户无权写）
        assert!(!p.starts_with("/run/win10taskmon"));
    }
}
