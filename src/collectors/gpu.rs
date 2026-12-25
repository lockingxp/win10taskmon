//! GPU 检测与利用率采集（GPU 页数据源）。
//!
//! # 数据来源与优先级
//!
//! 1. **兆芯（Zhaoxin）核显私有 sysfs**（本机主力路径，零子进程、零依赖）：
//!    `/sys/class/drm/card*/device/sysdbg.0/gpu_dynamic_info` 提供实时
//!    利用率、显存占用/总量、核心频率、芯片温度、风扇转速、驱动/固件/VBIOS
//!    版本；`gpu_static_info` 另提供产品 ID、PCB 号、显存颗粒与类型、接口数量。
//!    该接口由兆芯 KX-7000 驱动（3.3.x）导出，是**本项目实测可用**的
//!    实时 GPU 数据源——此前本机核显只能显示占位说明。
//! 2. **NVIDIA**：`nvidia-smi --query-gpu=...`（独显最准）。子进程较重，
//!    故按 [`NVIDIA_REFRESH_TICKS`] 节流调用。
//! 3. **AMD**：sysfs `gpu_busy_percent` + hwmon `temp1_input`。
//! 4. 型号识别：优先 sysfs `uevent` 的 PCI vendor/device ID 配 `pci.ids`
//!    解析；无 `pci.ids` 时回退 `lspci`（仅在初始化时调用一次）。
//!
//! # 与 GPU-Z / CPU-Z 的关系
//!
//! GPU-Z 是闭源 Windows 工具，其 Windows 版依赖厂商专用内核驱动读取
//! 寄存器；**Linux 版不依赖专用驱动**，走的是公开 sysfs/DRM 路径。
//! 因此其展示的 GPU 字段在 Linux 上大多可获得——本模块实现的正是这部分，
//! 且不引入任何闭源组件。详见 `docs/research-gpu-cpuz-gpuz.md`。

use crate::core::metric::{MetricSource, Snapshot};

/// NVIDIA `nvidia-smi` 的调用间隔（tick 数）。
///
/// 该命令每次约 10~40 ms，是本模块最重的调用；节流到每 5 个 tick 一次，
/// 在 1 Hz 采样下相当于 0.2 Hz，足以支撑托盘/页面的低频刷新。
const NVIDIA_REFRESH_TICKS: u64 = 5;

/// GPU 采集源
pub struct GpuCollector {
    /// 已识别 GPU（型号 + 静态信息）
    gpus: Vec<GpuInfo>,
    /// 采样计数（用于 NVIDIA 节流）
    tick: u64,
    /// 缓存的 NVIDIA 采样结果（节流期内复用）
    nvidia_cache: Option<Vec<GpuInfo>>,
}

impl Default for GpuCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl GpuCollector {
    pub fn new() -> Self {
        Self {
            gpus: detect_gpus(),
            tick: 0,
            nvidia_cache: None,
        }
    }
}

impl MetricSource for GpuCollector {
    fn name(&self) -> &'static str {
        "gpu"
    }

    fn enabled(&self) -> bool {
        !self.gpus.is_empty()
    }

    fn sample_into(&mut self, snap: &mut Snapshot) {
        self.tick += 1;
        let mut gpus = self.gpus.clone();

        // NVIDIA：节流调用 nvidia-smi，结果缓存复用
        if gpus.iter().any(|g| g.vendor == GpuVendor::Nvidia) {
            let need = self.nvidia_cache.is_none()
                || self.tick.is_multiple_of(NVIDIA_REFRESH_TICKS);
            if need {
                self.nvidia_cache = read_nvidia();
            }
            if let Some(cache) = &self.nvidia_cache {
                for (i, g) in gpus.iter_mut().enumerate() {
                    if g.vendor == GpuVendor::Nvidia {
                        if let Some(src) = cache.get(i) {
                            g.utilization = src.utilization;
                            g.mem_used_mb = src.mem_used_mb;
                            g.mem_total_mb = src.mem_total_mb;
                            g.temp_c = src.temp_c;
                        }
                        g.available = g.utilization.is_some() || g.mem_used_mb.is_some();
                    }
                }
            }
        }

        // AMD sysfs 补
        if gpus.iter_mut().any(|g| g.vendor == GpuVendor::Amd && !g.available) {
            if let (Some(util), Some(temp)) = (read_amd_busy(), read_amd_temp()) {
                if let Some(gpu) = gpus.iter_mut().find(|g| g.vendor == GpuVendor::Amd) {
                    gpu.utilization = Some(util);
                    gpu.temp_c = Some(temp);
                    gpu.available = true;
                }
            }
        }

        // 兆芯 / Intel 核显：读私有 sysdbg 接口（本机主力路径）
        for gpu in gpus.iter_mut() {
            if matches!(gpu.vendor, GpuVendor::Zhaoxin | GpuVendor::Intel) {
                if let Some(d) = read_zhaoxin_dynamic() {
                    gpu.utilization = d.utilization;
                    gpu.mem_used_mb = d.mem_used_mb;
                    gpu.mem_total_mb = d.mem_total_mb;
                    gpu.temp_c = d.temp_c;
                    gpu.freq_mhz = d.freq_mhz;
                    gpu.fan_pct = d.fan_pct;
                    gpu.driver_version = d.driver_version;
                    gpu.firmware_version = d.firmware_version;
                    gpu.available = d.utilization.is_some()
                        || d.mem_used_mb.is_some()
                        || d.temp_c.is_some();
                }
            }
        }

        snap.gpus = gpus;
    }
}

/// GPU 厂商类别（决定用哪条采集路径）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GpuVendor {
    /// 未知/其他
    #[default]
    Unknown,
    /// 兆芯核显（KX-7000 等，走 sysdbg 私有接口）
    Zhaoxin,
    /// Intel 核显
    Intel,
    /// AMD（含核显）
    Amd,
    /// NVIDIA
    Nvidia,
}

impl GpuVendor {
    /// 由 PCI vendor ID 判定
    pub fn from_pci_vendor(vendor_id: u16) -> Self {
        match vendor_id {
            0x1ec8 => GpuVendor::Zhaoxin,
            0x8086 => GpuVendor::Intel,
            0x1002 | 0x1022 => GpuVendor::Amd,
            0x10de => GpuVendor::Nvidia,
            _ => GpuVendor::Unknown,
        }
    }
}

/// 单块 GPU 摘要
#[derive(Debug, Clone, Default)]
pub struct GpuInfo {
    /// 显示名
    pub name: String,
    /// 厂商（决定采集路径）
    pub vendor: GpuVendor,
    /// 利用率 %
    pub utilization: Option<f32>,
    /// 已用显存（MB）
    pub mem_used_mb: Option<f64>,
    /// 总显存（MB）
    pub mem_total_mb: Option<f64>,
    /// 温度 °C
    pub temp_c: Option<f32>,
    /// 核心频率 MHz
    pub freq_mhz: Option<u32>,
    /// 风扇转速 %
    pub fan_pct: Option<f32>,
    /// 驱动版本
    pub driver_version: Option<String>,
    /// 固件版本
    pub firmware_version: Option<String>,
    /// 显存类型（如 LPDDR4）
    pub mem_type: Option<String>,
    /// 至少一项利用率/显存可读
    pub available: bool,
}

/// 兆芯 sysdbg 接口解析出的动态信息
#[derive(Debug, Clone, Default)]
pub struct ZhaoxinDynamic {
    pub utilization: Option<f32>,
    pub mem_used_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub temp_c: Option<f32>,
    pub freq_mhz: Option<u32>,
    pub fan_pct: Option<f32>,
    pub driver_version: Option<String>,
    pub firmware_version: Option<String>,
}

/// 解析 `gpu_dynamic_info` 的键值文本。
///
/// 文件形如：
/// ```text
/// [DriverVersion]
/// DriverVersion   3.3.8.113
/// [GPU0]
/// GpuUsage        11
/// VramUsage       439MB
/// ```
/// 解析规则：按节（`[Section]`）分组的 `Key<空格>Value` 对。
fn parse_dynamic_info(text: &str) -> ZhaoxinDynamic {
    let mut d = ZhaoxinDynamic::default();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        // 键与值之间是若干空格（等宽对齐），用首个数字/非空格分界
        let Some((key, value)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "GpuUsage" => d.utilization = value.parse::<f32>().ok(),
            "MemoryUsage" | "VramUsage" => {
                if d.mem_used_mb.is_none() {
                    d.mem_used_mb = parse_mb(value);
                }
            }
            "VramAllocation" => d.mem_total_mb = parse_mb(value),
            "ChipTemperature" => d.temp_c = parse_temperature(value),
            "GpuFrequence" => {
                d.freq_mhz = value
                    .trim_end_matches(|c: char| !c.is_ascii_digit())
                    .parse::<u32>()
                    .ok()
            }
            "FanSpeed" => d.fan_pct = value.trim_end_matches('%').trim().parse::<f32>().ok(),
            "DriverVersion" => d.driver_version = Some(value.to_string()),
            "FirmwareVersion" => d.firmware_version = Some(value.to_string()),
            _ => {}
        }
    }
    d
}

/// 解析 "439MB" / "2048MB" / "2GB" 形式的容量（统一为 MB）
fn parse_mb(value: &str) -> Option<f64> {
    let v = value.trim();
    // 拆成「数字部分」与「单位部分」
    let split = v
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))
        .unwrap_or(v.len());
    let (num, unit) = v.split_at(split);
    let num: f64 = num.trim().parse().ok()?;
    let unit = unit.trim().to_ascii_uppercase();
    Some(match unit.as_str() {
        "GB" => num * 1024.0,
        "KB" => num / 1024.0,
        _ => num,
    })
}

/// 解析 "49℃" / "49C" 形式的温度
fn parse_temperature(value: &str) -> Option<f32> {
    let v = value.trim();
    let num: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-').collect();
    num.parse::<f32>().ok()
}

/// 读取兆芯 GPU 动态信息（`gpu_dynamic_info`）。
///
/// 遍历 `/sys/class/drm/card*/device/sysdbg.0/`，取第一个存在该文件的卡。
pub fn read_zhaoxin_dynamic() -> Option<ZhaoxinDynamic> {
    let path = find_zhaoxin_sysdbg_file("gpu_dynamic_info")?;
    let text = std::fs::read_to_string(path).ok()?;
    Some(parse_dynamic_info(&text))
}

/// 读取兆芯 GPU 静态信息（`gpu_static_info`）中的显存类型等
pub fn read_zhaoxin_mem_type() -> Option<String> {
    let path = find_zhaoxin_sysdbg_file("gpu_static_info")?;
    let text = std::fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once(char::is_whitespace) {
            if k.trim() == "MemoryType" {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

/// 在 `/sys/class/drm/card*/device/sysdbg.0/` 下查找指定文件
fn find_zhaoxin_sysdbg_file(file: &str) -> Option<std::path::PathBuf> {
    let entries = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut cards: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("card") && !n.contains('-'))
                .unwrap_or(false)
        })
        .collect();
    // card0 优先
    cards.sort();
    for card in cards {
        let p = card.join("device/sysdbg.0").join(file);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// 枚举 GPU（型号 + 厂商 + 静态信息）
fn detect_gpus() -> Vec<GpuInfo> {
    // 先按 sysfs 枚举（零子进程）
    let mut gpus = detect_gpus_sysfs();
    if gpus.is_empty() {
        // 回退 lspci（仅初始化时调用一次）
        gpus = detect_names_lspci();
    }
    // 兆芯静态信息补充
    if let Some(t) = read_zhaoxin_mem_type() {
        for g in gpus.iter_mut() {
            if g.vendor == GpuVendor::Zhaoxin {
                g.mem_type = Some(t.clone());
            }
        }
    }
    gpus
}

/// 判断某 DRM card 是否有已连接显示器的输出（cardN-HDMI-A-1/status=connected）。
/// Win10 编号规则：连接显示器的卡排 GPU 0，纯核显/无输出卡排后。
fn card_has_connected_output(card: &std::path::Path) -> bool {
    let Some(card_name) = card.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with(card_name) && name.contains('-') {
            if let Ok(status) = std::fs::read_to_string(entry.path().join("status")) {
                if status.trim() == "connected" {
                    return true;
                }
            }
        }
    }
    false
}

/// 通过 sysfs 枚举 GPU（读 PCI vendor/device ID 与 uevent）
fn detect_gpus_sysfs() -> Vec<GpuInfo> {
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return Vec::new();
    };
    let mut cards: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("card") && !n.contains('-'))
                .unwrap_or(false)
        })
        .collect();
    cards.sort();

    // 记录每张卡是否接有显示器，用于稳定排序：接显示器的卡排 GPU 0
    let mut out: Vec<(bool, GpuInfo)> = Vec::new();
    for card in cards {
        let has_display = card_has_connected_output(&card);
        let dev = card.join("device");
        let vendor_id = read_hex_u16(&dev.join("vendor"));
        let Some(vendor_id) = vendor_id else { continue };
        let device_id = read_hex_u16(&dev.join("device"));
        let vendor = GpuVendor::from_pci_vendor(vendor_id);
        // 仅保留显示类设备（class 0x03xxxx）
        let class = read_hex_u32(&dev.join("class")).unwrap_or(0);
        if class != 0 && (class >> 16) != 0x03 {
            continue;
        }
        let name = lookup_pci_name(vendor_id, device_id)
            .unwrap_or_else(|| format!("GPU {:04x}:{:04x}", vendor_id, device_id.unwrap_or(0)));
        out.push((
            has_display,
            GpuInfo {
                name,
                vendor,
                ..Default::default()
            },
        ));
    }
    // 稳定排序：接显示器的卡在前（GPU 0），未接显示器的核显/独显排后；
    // 同组内维持 card 编号顺序。
    out.sort_by_key(|(priority, _)| std::cmp::Reverse(*priority));
    out.into_iter().map(|(_, g)| g).collect()
}

/// 读 sysfs 中的十六进制数值（`0x1ec8` 形式）
fn read_hex_u16(path: &std::path::Path) -> Option<u16> {
    let text = std::fs::read_to_string(path).ok()?;
    let t = text.trim().trim_start_matches("0x").trim_start_matches("0X");
    u16::from_str_radix(t, 16).ok()
}

/// 读 sysfs 中的十六进制 u32
fn read_hex_u32(path: &std::path::Path) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let t = text.trim().trim_start_matches("0x").trim_start_matches("0X");
    u32::from_str_radix(t, 16).ok()
}

/// 用 `pci.ids` 查询显卡型号全名
fn lookup_pci_name(vendor_id: u16, device_id: Option<u16>) -> Option<String> {
    let device_id = device_id?;
    for ids_path in [
        "/usr/share/hwdata/pci.ids",
        "/usr/share/misc/pci.ids",
        "/usr/share/pci.ids",
    ] {
        let Ok(text) = std::fs::read_to_string(ids_path) else {
            continue;
        };
        let vendor_key = format!("{vendor_id:04x}");
        let device_key = format!("{device_id:04x}");
        let mut in_vendor = false;
        let mut vendor_name = String::new();
        for line in text.lines() {
            if line.starts_with('#') || line.trim().is_empty() {
                continue;
            }
            if !line.starts_with(' ') && !line.starts_with('\t') {
                // 厂商行
                let mut it = line.splitn(2, char::is_whitespace);
                let key = it.next().unwrap_or("").trim();
                if key == vendor_key {
                    in_vendor = true;
                    vendor_name = it.next().unwrap_or("").trim().to_string();
                } else {
                    in_vendor = false;
                }
                continue;
            }
            if in_vendor {
                let trimmed = line.trim();
                let mut it = trimmed.splitn(2, char::is_whitespace);
                let key = it.next().unwrap_or("").trim();
                if key == device_key {
                    let dev = it.next().unwrap_or("").trim();
                    return Some(if vendor_name.is_empty() {
                        dev.to_string()
                    } else {
                        format!("{vendor_name} {dev}")
                    });
                }
            }
        }
    }
    None
}

/// lspci 检测 GPU 型号（回退路径，仅初始化时调用一次）
fn detect_names_lspci() -> Vec<GpuInfo> {
    let Ok(out) = std::process::Command::new("lspci").output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut gpus = Vec::new();
    for line in text.lines().filter(|l| {
        let l = l.to_lowercase();
        l.contains("vga compatible") || l.contains("3d controller") || l.contains("display controller")
    }) {
        // "01:00.0 VGA compatible controller [0300]: NVIDIA Corporation GA106 [GeForce RTX 3060] [10de:2544] (rev a1)"
        let Some(i) = line.find(": ") else { continue };
        let mut name = line[i + 2..].trim().to_string();
        // 剥离尾部 [10de:2544]（vendor:device 编码）与 (rev ax)
        let mut vendor = GpuVendor::Unknown;
        if let Some(k) = name.rfind(" [") {
            if name[k..].contains(':') {
                let id = name[k..].trim_matches(['[', ']']);
                if let Some((v, d)) = id.split_once(':') {
                    if let (Ok(v), Ok(d)) = (
                        u16::from_str_radix(v, 16),
                        u16::from_str_radix(d, 16),
                    ) {
                        vendor = GpuVendor::from_pci_vendor(v);
                        let _ = d;
                    }
                }
                name.truncate(k);
            }
        }
        if let Some(k) = name.find(" (rev") {
            name.truncate(k);
        }
        let name = name.trim().to_string();
        if !name.is_empty() {
            gpus.push(GpuInfo {
                name,
                vendor,
                ..Default::default()
            });
        }
    }
    gpus
}

/// NVIDIA 数据采集（节流调用）
fn read_nvidia() -> Option<Vec<GpuInfo>> {
    let Ok(out) = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu",
            "--format=csv,noheader,nounits",
        ])
        .output()
    else {
        return None;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut list = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(',').map(|s| s.trim()).collect();
        if f.len() < 5 {
            continue;
        }
        list.push(GpuInfo {
            name: f[0].to_string(),
            vendor: GpuVendor::Nvidia,
            utilization: f[1].parse::<f32>().ok(),
            mem_used_mb: f[2].parse::<f64>().ok(),
            mem_total_mb: f[3].parse::<f64>().ok(),
            temp_c: f[4].parse::<f32>().ok(),
            available: true,
            ..Default::default()
        });
    }
    if list.is_empty() {
        None
    } else {
        Some(list)
    }
}

/// AMD gpu_busy_percent（card0）
fn read_amd_busy() -> Option<f32> {
    let base = "/sys/class/drm/card0/device/gpu_busy_percent";
    std::fs::read_to_string(base).ok()?.trim().parse().ok()
}

/// AMD hwmon temp1_input（毫摄氏度）
fn read_amd_temp() -> Option<f32> {
    let base = "/sys/class/drm/card0/device/hwmon";
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let p = entry.path().join("temp1_input");
        if let Ok(text) = std::fs::read_to_string(&p) {
            if let Ok(m) = text.trim().parse::<f32>() {
                return Some(m / 1000.0);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真实 `gpu_dynamic_info` 片段（本机实测）
    const REAL: &str = "[DriverVersion]\n\
        DriverVersion                                   3.3.8.113\n\
        DriverReleaseTime                              2026.03.27\n\
        [Firmware]\n\
        FirmwareVersion                                 v4.3.1.12\n\
        [Pcie & Memory]\n\
        PcieLinkStatus                                  1\n\
        MemoryUsage                                     439MB\n\
        [Power & Temperature]\n\
        GpuFrequence                                    1350MHZ\n\
        BoardTemperature                               NA\n\
        ChipTemperature                                 49℃\n\
        FanSpeed                                        30%\n\
        GpuVoltage                                      NA\n\
        [GPU0]\n\
        GpuUsage                                        11\n\
        VramAllocation                                 2048MB\n\
        VramUsage                                       439MB\n";

    #[test]
    fn test_parse_dynamic_info_real_sample() {
        let d = parse_dynamic_info(REAL);
        assert_eq!(d.utilization, Some(11.0));
        assert_eq!(d.mem_used_mb, Some(439.0));
        assert_eq!(d.mem_total_mb, Some(2048.0));
        assert_eq!(d.temp_c, Some(49.0));
        assert_eq!(d.freq_mhz, Some(1350));
        assert_eq!(d.fan_pct, Some(30.0));
        assert_eq!(d.driver_version.as_deref(), Some("3.3.8.113"));
        assert_eq!(d.firmware_version.as_deref(), Some("v4.3.1.12"));
    }

    #[test]
    fn test_parse_mb_units() {
        assert_eq!(parse_mb("439MB"), Some(439.0));
        assert_eq!(parse_mb("2048MB"), Some(2048.0));
        assert_eq!(parse_mb("2GB"), Some(2048.0));
        assert_eq!(parse_mb("512KB"), Some(0.5));
    }

    #[test]
    fn test_parse_temperature() {
        assert_eq!(parse_temperature("49℃"), Some(49.0));
        assert_eq!(parse_temperature("49C"), Some(49.0));
        assert_eq!(parse_temperature("NA"), None);
    }

    #[test]
    fn test_na_values_are_ignored() {
        let d = parse_dynamic_info("[Power & Temperature]\nBoardTemperature NA\nGpuVoltage NA\n");
        assert_eq!(d.temp_c, None);
    }

    #[test]
    fn test_vendor_from_pci_id() {
        assert_eq!(GpuVendor::from_pci_vendor(0x1ec8), GpuVendor::Zhaoxin);
        assert_eq!(GpuVendor::from_pci_vendor(0x8086), GpuVendor::Intel);
        assert_eq!(GpuVendor::from_pci_vendor(0x1002), GpuVendor::Amd);
        assert_eq!(GpuVendor::from_pci_vendor(0x10de), GpuVendor::Nvidia);
        assert_eq!(GpuVendor::from_pci_vendor(0x1234), GpuVendor::Unknown);
    }

    #[test]
    fn test_parse_lspci_line() {
        let line = "01:00.0 VGA compatible controller [0300]: NVIDIA Corporation GA106 [GeForce RTX 3060 Lite Hash Rate] [10de:2544] (rev a1)";
        let i = line.find(": ").unwrap();
        let mut name = line[i + 2..].trim().to_string();
        if let Some(k) = name.rfind(" [") {
            if name[k..].contains(':') {
                name.truncate(k);
            }
        }
        if let Some(k) = name.find(" (rev") {
            name.truncate(k);
        }
        assert_eq!(name, "NVIDIA Corporation GA106 [GeForce RTX 3060 Lite Hash Rate]");
    }
}

