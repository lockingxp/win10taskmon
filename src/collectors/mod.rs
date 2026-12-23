//! 采集层：ProcStatCollector（必选）与 HwmonCollector（可选、可禁用）。

pub mod gpu;
pub mod history;
pub mod hwmon;
pub mod proc_stat;
pub mod services;
pub mod users;

pub use hwmon::HwmonCollector;
pub use proc_stat::ProcStatCollector;

use crate::core::metric::MetricSource;

/// 组装采集源列表（顺序即采样顺序）
pub fn build_sources(enable_hwmon: bool) -> Vec<Box<dyn MetricSource>> {
    vec![
        Box::new(ProcStatCollector::new()),
        Box::new(HwmonCollector::new().with_enabled(enable_hwmon)),
        Box::new(gpu::GpuCollector::new()),
    ]
}
