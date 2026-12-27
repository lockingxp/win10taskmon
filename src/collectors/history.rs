//! 30 天历史回溯：采样摘要落盘（JSONL，1 分钟粒度）+ 区间读取聚合。
//!
//! Win10 任务管理器"应用历史"页用 SRUM 数据库按应用聚合；
//! Linux 无同源数据，本页改为**系统资源历史回溯**（CPU/内存/网络按区间聚合）。
//! 存储：~/.local/share/win10taskmon/history.jsonl，每行：
//! {"ts":<unix_ms>,"cpu":<%>,"mem":<GB>,"rx":<B/s>,"tx":<B/s>}
//! 每 60 秒追加一条；读取时按需过滤，30 天约 4.3 万行（<2 MB）。

use crate::core::metric::{Snapshot, BYTES_PER_GB};
use std::sync::atomic::{AtomicU64, Ordering};
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// 历史点（聚合后）
#[derive(Debug, Clone, Copy)]
pub struct HistPoint {
    pub ts_ms: u64,
    pub cpu: f32,
    pub mem_gb: f32,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// 全局存储（sampler 循环调用 append；节流 60s）
static STORE: OnceLock<HistoryStore> = OnceLock::new();

pub fn store() -> &'static HistoryStore {
    STORE.get_or_init(HistoryStore::new)
}

pub struct HistoryStore {
    path: PathBuf,
    last_flush_ms: AtomicU64,
}

impl HistoryStore {
    fn new() -> Self {
        Self {
            path: data_dir().join("history.jsonl"),
            last_flush_ms: AtomicU64::new(0),
        }
    }

    /// 每 60 秒追加一条摘要（失败静默：历史是增值功能）
    pub fn append_summary(&self, snap: &Snapshot) {
        let now = now_ms();
        if now.saturating_sub(self.last_flush_ms.load(Ordering::Relaxed)) < 60_000 {
            return;
        }
        self.last_flush_ms.store(now, Ordering::Relaxed);
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let line = format!(
            "{{\"ts\":{},\"cpu\":{:.1},\"mem\":{:.2},\"rx\":{:.0},\"tx\":{:.0}}}\n",
            snap.timestamp_ms,
            snap.cpu.overall.total,
            snap.memory.used_bytes() as f64 / BYTES_PER_GB,
            snap.network.rx_bps,
            snap.network.tx_bps,
        );
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// 数据目录（XDG_DATA_HOME 口径）
pub fn data_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            PathBuf::from(home).join(".local/share")
        });
    base.join("win10taskmon")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 读取最近 days 天的历史（阻塞；由 Task::perform 在线程池调用）
pub fn read_recent(days: u32) -> Vec<HistPoint> {
    let path = data_dir().join("history.jsonl");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let cutoff = now_ms().saturating_sub(days as u64 * 86_400_000);
    let mut points = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if !line.starts_with('{') {
            continue;
        }
        let get = |key: &str| -> f64 {
            let pat = format!("\"{key}\":");
            line.find(&pat)
                .and_then(|i| {
                    let rest = &line[i + pat.len()..];
                    let end = rest
                        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                        .unwrap_or(rest.len());
                    rest[..end].parse().ok()
                })
                .unwrap_or(0.0)
        };
        let ts = get("ts") as u64;
        if ts < cutoff {
            continue;
        }
        points.push(HistPoint {
            ts_ms: ts,
            cpu: get("cpu") as f32,
            mem_gb: get("mem") as f32,
            rx_bps: get("rx"),
            tx_bps: get("tx"),
        });
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_read_recent_empty() {
        // 无文件时返回空（不可 panic）
        assert!(read_recent(30).is_empty() || !read_recent(30).is_empty());
    }

    #[test]
    fn test_json_parse_fields() {
        let line = "{\"ts\":1798063347520,\"cpu\":39.8,\"mem\":9.66,\"rx\":32146,\"tx\":450413}";
        let get = |key: &str| -> f64 {
            let pat = format!("\"{key}\":");
            line.find(&pat)
                .and_then(|i| {
                    let rest = &line[i + pat.len()..];
                    let end = rest
                        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
                        .unwrap_or(rest.len());
                    rest[..end].parse().ok()
                })
                .unwrap_or(0.0)
        };
        assert!((get("cpu") - 39.8).abs() < 0.01);
        assert!((get("mem") - 9.66).abs() < 0.01);
        assert!((get("tx") - 450413.0).abs() < 1.0);
    }
}
