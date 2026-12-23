//! HwmonCollector：纯 Rust 直读 /sys/class/hwmon 与 /sys/class/thermal。
//!
//! 设计要点（任务书 §3.2/§3.3）：
//! - 不引入 libsensors FFI；sysfs 温度/风扇/电压统一为毫单位，按 hwmon
//!   文档换算为标准单位（m°C → °C、mV → V、µW → W、mA → A、µJ → J）。
//! - 每 30 个采样周期（约 30s）重扫描一次目录，以发现用户新加载的驱动
//!   （如手动 sensors-detect 后出现的 nct6775/it87）。
//! - ACPI 热区恒定 25000/27000 m°C 视为固件占位假值，标记 placeholder
//!   并排除高温告警。
//! - 无任何可读传感器时 available=false，UI 显示"未检测到传感器"。
//! - 主进程不执行 modprobe/sensors-detect/rdmsr（红线）。

use std::fs;
use std::path::{Path, PathBuf};

use crate::core::metric::{MetricPoint, MetricSource, SensorKind, SensorSnapshot, Snapshot};

/// 每多少个采样周期重扫描一次目录
const RESCAN_EVERY_TICKS: u32 = 30;

/// 固件占位假值（m°C）——银河麒麟/AMI 固件常见恒定值
const PLACEHOLDER_MC_VALUES: [i64; 2] = [25000, 27000];

/// 一个已登记的传感器文件
#[derive(Debug, Clone)]
struct SensorFile {
    id: String,
    label: String,
    chip: String,
    kind: SensorKind,
    path: PathBuf,
    crit: Option<f64>,
    max: Option<f64>,
    /// 来自 ACPI thermal 的占位假值标记
    placeholder: bool,
}

/// hwmon + thermal 采集器（可注入根目录便于测试）
pub struct HwmonCollector {
    sys_root: PathBuf,
    enabled: bool,
    items: Vec<SensorFile>,
    ticks_since_scan: u32,
    scan_error: bool,
}

impl Default for HwmonCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl HwmonCollector {
    pub fn new() -> Self {
        Self {
            sys_root: PathBuf::from("/"),
            enabled: true,
            items: Vec::new(),
            ticks_since_scan: RESCAN_EVERY_TICKS, // 首轮立即扫描
            scan_error: false,
        }
    }

    pub fn with_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.sys_root = root.into();
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 扫描 hwmon 与 thermal 目录，构建传感器文件清单
    fn scan(&mut self) {
        self.items.clear();
        let hwmon_dir = self.sys_root.join("sys/class/hwmon");
        let thermal_dir = self.sys_root.join("sys/class/thermal");

        if let Ok(entries) = fs::read_dir(&hwmon_dir) {
            let mut dirs: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.starts_with("hwmon") && n[5..].parse::<u32>().is_ok()
                    })
                })
                .collect();
            dirs.sort();
            for dir in dirs {
                self.scan_hwmon_chip(&dir);
            }
        } else {
            self.scan_error = true;
        }

        if let Ok(entries) = fs::read_dir(&thermal_dir) {
            let mut zones: Vec<PathBuf> = entries
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name().is_some_and(|n| {
                        let n = n.to_string_lossy();
                        n.starts_with("thermal_zone")
                            && n["thermal_zone".len()..].parse::<u32>().is_ok()
                    })
                })
                .collect();
            zones.sort();
            for zone in zones {
                self.scan_thermal_zone(&zone);
            }
        }

        // 最后一层兜底（mission-center magpie 口径）：直接扫平台设备目录。
        // 部分内核驱动只向 hwmon class 注册 1 个实例（如 zhaoxin_cputemp
        // 每核一个 platform 设备但 hwmon 仅暴露首个），导致传感器页缺项。
        self.scan_platform_devices();
    }

    /// 扫描 /sys/devices/platform/* 下的 *_input 传感器（canonical 去重：
    /// 已被 hwmon class 或 device 回退覆盖的路径跳过）
    fn scan_platform_devices(&mut self) {
        let platform_dir = self.sys_root.join("sys/devices/platform");
        let Ok(entries) = fs::read_dir(&platform_dir) else {
            return;
        };
        // 已覆盖路径集合（canonicalize 失败时退回原路径比较）
        let known: std::collections::HashSet<PathBuf> = self
            .items
            .iter()
            .map(|i| i.path.canonicalize().unwrap_or_else(|_| i.path.clone()))
            .collect();

        let mut devs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        devs.sort();
        for dev in devs {
            let Some(dev_name) = dev.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            // chip 名 = 设备名去掉 ".N" 实例后缀（如 zhaoxin_cputemp.3）
            let chip = dev_name
                .rsplit_once('.')
                .filter(|(_, s)| s.chars().all(|c| c.is_ascii_digit()))
                .map(|(base, _)| base.to_string())
                .unwrap_or_else(|| dev_name.clone());
            let before = self.items.len();
            self.scan_input_files(&dev, &chip, &dev_name);
            // 只处理本轮新增段：canonical 路径已被 hwmon 覆盖的丢弃，
            // 其余修正 id 前缀为 platform.*（不动 hwmon 段，避免误删）
            let known_ref = &known;
            let mut j = before;
            while j < self.items.len() {
                let canon = self.items[j]
                    .path
                    .canonicalize()
                    .unwrap_or_else(|_| self.items[j].path.clone());
                if known_ref.contains(&canon) {
                    self.items.remove(j);
                } else {
                    self.items[j].id = format!("platform.{}", self.items[j].id);
                    j += 1;
                }
            }
        }
    }

    /// 扫描单个 hwmonN 芯片目录
    fn scan_hwmon_chip(&mut self, dir: &Path) {
        let chip = fs::read_to_string(dir.join("name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "unknown".to_string());
        let dir_name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        let before = self.items.len();
        self.scan_input_files(dir, &chip, &dir_name);

        // 兼容非标准布局：部分驱动（如麒麟内核 zhaoxin_cputemp 3.0.0）把
        // tempN_input 等属性挂在平台设备目录（/sys/devices/platform/X/），
        // hwmonN/ 下只有 name 与 device 符号链接。此时回退扫描 device 指向的
        // 目录（标准驱动不会走到这一步，因为 hwmonN 已有属性）。
        if self.items.len() == before {
            let device_dir = dir.join("device");
            if device_dir.is_dir() {
                self.scan_input_files(&device_dir, &chip, &dir_name);
            }
        }
    }

    /// 扫描一个目录下的 *_input 传感器文件
    fn scan_input_files(&mut self, dir: &Path, chip: &str, dir_name: &str) {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return,
        };
        let mut names: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_string_lossy().into_owned().into())
            .collect();
        names.sort();

        for name in names {
            // 匹配 temp1_input / fan2_input / in0_input / power1_input /
            // curr1_input / energy1_input
            let Some((prefix, idx)) = split_sensor_input(&name) else {
                continue;
            };
            let Some(kind) = SensorKind::from_hwmon_prefix(prefix) else {
                continue;
            };
            let input_path = dir.join(&name);
            let label_file = dir.join(format!("{prefix}{idx}_label"));
            let label = fs::read_to_string(&label_file)
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| match kind {
                    SensorKind::Temperature => format!("temp{idx}"),
                    SensorKind::Fan => format!("fan{idx}"),
                    SensorKind::Voltage => format!("in{idx}"),
                    SensorKind::Power => format!("power{idx}"),
                    SensorKind::Current => format!("curr{idx}"),
                    SensorKind::Energy => format!("energy{idx}"),
                });

            let (crit, max) = match kind {
                SensorKind::Temperature => (
                    read_optional_mc(&dir.join(format!("{prefix}{idx}_crit"))),
                    read_optional_mc(&dir.join(format!("{prefix}{idx}_max"))),
                ),
                _ => (None, None),
            };

            self.items.push(SensorFile {
                id: format!("{dir_name}.{chip}.{prefix}{idx}"),
                label,
                chip: chip.to_string(),
                kind,
                path: input_path,
                crit,
                max,
                placeholder: false,
            });
        }
    }

    /// 扫描单个 thermal_zoneN（ACPI 兜底路径）
    fn scan_thermal_zone(&mut self, zone: &Path) {
        let type_path = zone.join("type");
        let temp_path = zone.join("temp");
        if !temp_path.is_file() {
            return;
        }
        let ztype = fs::read_to_string(&type_path)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "thermal".to_string());
        let zone_name = zone
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        // 读 trip_point_N_temp/trip_point_N_type（btop 口径）：
        // critical → 临界温度，high → 建议阈值
        let mut crit = None;
        let mut high = None;
        for i in 0..32u32 {
            let tp = zone.join(format!("trip_point_{i}_temp"));
            if !tp.is_file() {
                break;
            }
            let Ok(ttype) = fs::read_to_string(zone.join(format!("trip_point_{i}_type"))) else {
                continue;
            };
            let val = fs::read_to_string(&tp)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .map(|v| v as f64 / 1000.0);
            match ttype.trim() {
                "critical" => crit = val.or(crit),
                "high" => high = val.or(high),
                _ => {}
            }
        }

        self.items.push(SensorFile {
            id: format!("{zone_name}.{ztype}"),
            label: ztype.clone(),
            chip: "thermal".to_string(),
            kind: SensorKind::Temperature,
            path: temp_path,
            crit,
            max: high,
            placeholder: false,
        });
    }

    /// 读取单个文件的毫单位原始值
    fn read_raw(path: &Path) -> Option<i64> {
        let s = fs::read_to_string(path).ok()?;
        s.trim().parse::<i64>().ok()
    }
}

impl MetricSource for HwmonCollector {
    fn name(&self) -> &'static str {
        "hwmon"
    }

    fn enabled(&self) -> bool {
        self.enabled
    }

    fn sample_into(&mut self, snap: &mut Snapshot) {
        // 周期性重扫描（首轮也在此触发）
        if self.ticks_since_scan >= RESCAN_EVERY_TICKS {
            self.scan();
            self.ticks_since_scan = 0;
        }
        self.ticks_since_scan += 1;

        let mut points = Vec::with_capacity(self.items.len());
        for item in &self.items {
            let Some(raw) = Self::read_raw(&item.path) else {
                continue;
            };
            let (value, placeholder) = convert_value(item.kind, raw);
            let placeholder = placeholder || item.placeholder;
            points.push(MetricPoint {
                id: item.id.clone(),
                label: item.label.clone(),
                chip: item.chip.clone(),
                kind: item.kind,
                value,
                crit: item.crit,
                max: item.max,
                placeholder,
            });
        }

        let available = !points.is_empty();
        snap.sensors = SensorSnapshot {
            points,
            available,
            degraded: self.scan_error,
        };
    }
}

/// 把 "temp1_input" 拆成 ("temp", 1)；仅接受 *_input 结尾
fn split_sensor_input(name: &str) -> Option<(&str, u32)> {
    let stem = name.strip_suffix("_input")?;
    // 前缀是非数字部分，末尾是数字索引
    let pos = stem.rfind(|c: char| !c.is_ascii_digit())?;
    let (prefix, idx) = stem.split_at(pos + 1);
    let idx: u32 = idx.parse().ok()?;
    Some((prefix, idx))
}

/// 读取可选的毫单位阈值文件
fn read_optional_mc(path: &Path) -> Option<f64> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .map(|v| v as f64 / 1000.0)
}

/// 原始毫单位 → 标准单位； ACPI 热区温度的 25000/27000 视为占位假值
fn convert_value(kind: SensorKind, raw: i64) -> (f64, bool) {
    match kind {
        SensorKind::Temperature => {
            let placeholder = PLACEHOLDER_MC_VALUES.contains(&raw);
            (raw as f64 / 1000.0, placeholder)
        }
        SensorKind::Fan => (raw as f64, false),
        SensorKind::Voltage => (raw as f64 / 1000.0, false),
        SensorKind::Power => (raw as f64 / 1_000_000.0, false),
        SensorKind::Current => (raw as f64 / 1000.0, false),
        SensorKind::Energy => (raw as f64 / 1_000_000.0, false),
    }
}

/// 供测试：从指定根目录扫描（公开封装）
pub fn scan_points_from_root(root: &Path) -> Vec<MetricPoint> {
    let mut collector = HwmonCollector::new().with_enabled(true).with_root(root);
    let mut snap = Snapshot::default();
    collector.sample_into(&mut snap);
    snap.sensors.points
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn mkfile(p: &Path, content: &str) {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    #[test]
    fn test_split_sensor_input() {
        assert_eq!(split_sensor_input("temp1_input"), Some(("temp", 1)));
        assert_eq!(split_sensor_input("fan2_input"), Some(("fan", 2)));
        assert_eq!(split_sensor_input("in0_input"), Some(("in", 0)));
        assert_eq!(split_sensor_input("power12_input"), Some(("power", 12)));
        assert_eq!(split_sensor_input("curr1_input"), Some(("curr", 1)));
        assert_eq!(split_sensor_input("temp1_label"), None);
        assert_eq!(split_sensor_input("temp1_crit"), None);
        assert_eq!(split_sensor_input("name"), None);
        assert_eq!(split_sensor_input("update_interval"), None);
    }

    #[test]
    fn test_convert_value() {
        // 温度：m°C → °C
        let (v, ph) = convert_value(SensorKind::Temperature, 52000);
        assert!((v - 52.0).abs() < 1e-9);
        assert!(!ph);
        // 占位假值
        let (v, ph) = convert_value(SensorKind::Temperature, 25000);
        assert!((v - 25.0).abs() < 1e-9);
        assert!(ph);
        let (_, ph) = convert_value(SensorKind::Temperature, 27000);
        assert!(ph);
        // 风扇：原始 RPM
        let (v, _) = convert_value(SensorKind::Fan, 1200);
        assert!((v - 1200.0).abs() < 1e-9);
        // 电压：mV → V
        let (v, _) = convert_value(SensorKind::Voltage, 3300);
        assert!((v - 3.3).abs() < 1e-9);
        // 功率：µW → W
        let (v, _) = convert_value(SensorKind::Power, 1_500_000);
        assert!((v - 1.5).abs() < 1e-9);
    }

    #[test]
    fn test_scan_hwmon_fixture() {
        let root = std::env::temp_dir().join(format!("sysmon_test_hwmon_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        // hwmon0: zhaoxin_cputemp，无 label 文件 → 用默认名 temp1
        mkfile(
            &root.join("sys/class/hwmon/hwmon0/name"),
            "zhaoxin_cputemp\n",
        );
        mkfile(&root.join("sys/class/hwmon/hwmon0/temp1_input"), "52000\n");
        mkfile(&root.join("sys/class/hwmon/hwmon0/temp1_crit"), "120000\n");
        mkfile(&root.join("sys/class/hwmon/hwmon0/temp1_max"), "100000\n");
        // hwmon1: nct6775，带 label 与风扇/电压
        mkfile(&root.join("sys/class/hwmon/hwmon1/name"), "nct6775\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/temp1_input"), "45000\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/temp1_label"), "SYSTIN\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/fan1_input"), "1350\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/fan1_label"), "CPU Fan\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/in0_input"), "1136\n");
        mkfile(&root.join("sys/class/hwmon/hwmon1/in0_label"), "Vcore\n");
        // 非传感器文件应被忽略
        mkfile(
            &root.join("sys/class/hwmon/hwmon1/update_interval"),
            "1000\n",
        );
        // thermal_zone0：占位假值 + trip_point 阈值
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/type"),
            "acpitz\n",
        );
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/temp"),
            "27000\n",
        );
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/trip_point_0_temp"),
            "105000\n",
        );
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/trip_point_0_type"),
            "critical\n",
        );
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/trip_point_1_temp"),
            "85000\n",
        );
        mkfile(
            &root.join("sys/class/thermal/thermal_zone0/trip_point_1_type"),
            "high\n",
        );

        let points = scan_points_from_root(&root);
        let find = |id: &str| points.iter().find(|p| p.id == id).cloned();

        let t0 = find("hwmon0.zhaoxin_cputemp.temp1").expect("hwmon0 temp1");
        assert!((t0.value - 52.0).abs() < 1e-9);
        assert_eq!(t0.label, "temp1");
        assert_eq!(t0.crit, Some(120.0));
        assert_eq!(t0.max, Some(100.0));

        let t1 = find("hwmon1.nct6775.temp1").expect("hwmon1 temp1");
        assert_eq!(t1.label, "SYSTIN");
        assert!((t1.value - 45.0).abs() < 1e-9);

        let fan = find("hwmon1.nct6775.fan1").expect("fan1");
        assert_eq!(fan.label, "CPU Fan");
        assert_eq!(fan.kind, SensorKind::Fan);
        assert!((fan.value - 1350.0).abs() < 1e-9);

        let volt = find("hwmon1.nct6775.in0").expect("in0");
        assert_eq!(volt.label, "Vcore");
        assert_eq!(volt.kind, SensorKind::Voltage);
        assert!((volt.value - 1.136).abs() < 1e-9);

        let tz = find("thermal_zone0.acpitz").expect("thermal");
        assert!(tz.placeholder);
        assert_eq!(tz.crit, Some(105.0), "critical trip_point → crit");
        assert_eq!(tz.max, Some(85.0), "high trip_point → max");

        assert_eq!(points.len(), 5);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_no_sensors_degrades() {
        let root = std::env::temp_dir().join(format!("sysmon_test_empty_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("sys/class")).unwrap();
        let points = scan_points_from_root(&root);
        assert!(points.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn test_scan_hwmon_device_dir_fallback() {
        // 模拟麒麟内核 zhaoxin_cputemp 3.0.0 布局：属性在平台设备目录，
        // hwmonN/ 下只有 name 与 device 符号链接
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("sysmon_test_devdir_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        mkfile(
            &root.join("sys/class/hwmon/hwmon0/name"),
            "zhaoxin_cputemp\n",
        );

        let platform = root.join("sys/devices/platform/zhaoxin_cputemp.0");
        mkfile(&platform.join("temp1_input"), "61000\n");
        mkfile(&platform.join("temp1_crit"), "120000\n");
        mkfile(&platform.join("temp1_max"), "100000\n");
        mkfile(&platform.join("temp1_label"), "Core 0\n");
        symlink(&platform, root.join("sys/class/hwmon/hwmon0/device")).unwrap();

        let points = scan_points_from_root(&root);
        assert_eq!(points.len(), 1, "应通过 device 目录回退扫到 1 个点");
        let p = &points[0];
        assert_eq!(p.id, "hwmon0.zhaoxin_cputemp.temp1");
        assert_eq!(p.label, "Core 0");
        assert!((p.value - 61.0).abs() < 1e-9);
        assert_eq!(p.crit, Some(120.0));
        assert_eq!(p.max, Some(100.0));
        let _ = fs::remove_dir_all(&root);
    }
}
