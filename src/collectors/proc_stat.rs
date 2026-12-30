//! ProcStatCollector：/proc 采集（必选，零内核依赖）。
//!
//! 覆盖：CPU 每核 user/kernel 分离、内存、磁盘速率、网络速率、进程列表。
//! 差分算法依据 kernel.org `Documentation/filesystems/proc.html`：
//! - 用户时间 = Δ(user + nice) / Δtotal
//! - 内核时间 = Δ(system + irq + softirq + steal) / Δtotal
//! - 空闲     = Δ(idle + iowait)，iowait 计入空闲（贴近 Win10）
//! - guest/guest_nice 已含在 user/nice 内，不重复累加
//! - Δtotal <= 0 跳过；首次采样只建基线
//!
//! 口径与 Win10 任务管理器等价（100% = 整机全部逻辑核满载）：
//! - 整体 CPU / 每核 CPU 由 /proc/stat 差分直接得出（聚合行本身即全机口径）
//! - 进程 CPU：自研 /proc/<pid>/stat 单次解析，进程 ΔCPU 时间 / 全机 Δ total
//!   （占满 1 核 = 100/N%，整机满载 = 100%），见 `win10_process_cpu`

use crate::i18n::t;
use std::collections::HashMap;

use procfs::CurrentSI;

use crate::core::metric::{
    CoreUsage, CpuSnapshot, MemorySnapshot, MetricSource, NetworkSnapshot, ProcessRow, Snapshot,
};

/// /proc/stat 单核时间片（tick）
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuTicks {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
}

impl CpuTicks {
    fn total(&self) -> u64 {
        self.user
            + self.nice
            + self.system
            + self.idle
            + self.iowait
            + self.irq
            + self.softirq
            + self.steal
    }

    fn from_procfs(t: &procfs::CpuTime) -> Self {
        Self {
            user: t.user,
            nice: t.nice,
            system: t.system,
            idle: t.idle,
            iowait: t.iowait.unwrap_or(0),
            irq: t.irq.unwrap_or(0),
            softirq: t.softirq.unwrap_or(0),
            steal: t.steal.unwrap_or(0),
        }
    }
}

/// 每核占用差分（通用算法，依据 procfs 文档字段语义）
pub fn core_usage_delta(prev: &CpuTicks, cur: &CpuTicks) -> Option<CoreUsage> {
    let d_total = cur.total().saturating_sub(prev.total());
    if d_total == 0 {
        return None;
    }
    let d_user = (cur.user + cur.nice).saturating_sub(prev.user + prev.nice);
    let d_kernel = (cur.system + cur.irq + cur.softirq + cur.steal)
        .saturating_sub(prev.system + prev.irq + prev.softirq + prev.steal);
    let scale = d_total as f32 / 100.0;
    let user = d_user as f32 / scale;
    let kernel = d_kernel as f32 / scale;
    Some(CoreUsage {
        user,
        kernel,
        total: user + kernel,
    })
}

/// 进程 CPU 占用率（Win10 任务管理器口径：整机全部逻辑核满载 = 100%）。
///
/// - `proc_delta_ticks`：进程在一个采样周期内消耗的 CPU 时间（utime+stime 差分，单位 USER_HZ tick）
/// - `global_delta_ticks`：同期全机所有核的 CPU 时间总和差分（/proc/stat 聚合行差分）
/// - 占满 1 个核时 `proc_delta ≈ global_delta / 逻辑核数`，显示 `100 / 逻辑核数`%
///   （8 核机约 12.5%）；占满全部核显示 100%。与 Win10 语义等价，单进程上限 100%。
pub fn win10_process_cpu(proc_delta_ticks: u64, global_delta_ticks: u64) -> f32 {
    if global_delta_ticks == 0 {
        return 0.0;
    }
    (proc_delta_ticks as f32 / global_delta_ticks as f32 * 100.0).clamp(0.0, 100.0)
}

/// 单个进程的差分基线（按 pid 保存，starttime 变化视为 PID 复用重新建基线）
#[derive(Clone, Copy, Default)]
struct ProcBaseline {
    starttime: u64,
    cpu_ticks: u64,
    uid: Option<u32>,
    io_bytes: u64,
}

/// 解析 /proc/<pid>/stat：comm 可能含空格/括号，须以最后一个 ')' 切分。
/// 返回 (comm, ppid, utime, stime, starttime, rss_pages)
pub(crate) fn parse_proc_stat(text: &str) -> Option<(String, u32, u64, u64, u64, u64)> {
    let rparen = text.rfind(')')?;
    let lparen = text.find('(')?;
    let comm = text[lparen + 1..rparen].to_string();
    let rest = &text[rparen + 1..];
    // rest[0] = state(3), rest[1] = ppid(4), ..., rest[11] = utime(14),
    // rest[12] = stime(15), rest[19] = starttime(22), rest[21] = rss(24)
    let f: Vec<&str> = rest.split_whitespace().collect();
    if f.len() < 22 {
        return None;
    }
    let ppid = f[1].parse().ok()?;
    let utime = f[11].parse().ok()?;
    let stime = f[12].parse().ok()?;
    let starttime = f[19].parse().ok()?;
    let rss = f[21].parse().ok()?;
    Some((comm, ppid, utime, stime, starttime, rss))
}

/// 读 /proc/<pid>/status 的真实 UID（仅新进程读一次并缓存）
fn read_proc_uid(pid: u32) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

/// 读 /proc/<pid>/io 的 read_bytes + write_bytes（读不到返回 None）
fn read_proc_io(pid: u32) -> Option<u64> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    let mut total = 0u64;
    let mut found = false;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("read_bytes:") {
            total += rest.trim().parse::<u64>().ok()?;
            found = true;
        } else if let Some(rest) = line.strip_prefix("write_bytes:") {
            total += rest.trim().parse::<u64>().ok()?;
            found = true;
        }
    }
    found.then_some(total)
}

/// CPU 静态元数据（型号/核数/虚拟化/缓存/插槽，开机后不变，采集器内缓存）
#[derive(Debug, Clone, Default)]
struct CpuMeta {
    model: String,
    physical_cores: usize,
    sockets: usize,
    virtualization: bool,
    virt_type: String,
    is_vm: bool,
    base_speed_mhz: Option<f32>,
    cpufreq_driver: String,
    cpufreq_governor: String,
    l1_cache_kb: Option<u64>,
    l2_cache_kb: Option<u64>,
    l3_cache_kb: Option<u64>,
    max_speed_mhz: Option<f32>,
}

/// 读取 /sys/devices/system/cpu/cpu0/cache/index* 的分级缓存（KB）。
/// 返回 (每核 L1d+L1i, 每核 L2, 共享 L3)
fn read_sysfs_caches_kb() -> (Option<u64>, Option<u64>, Option<u64>) {
    let (mut l1, mut l2, mut l3) = (None, None, None);
    for i in 0..8 {
        let base = format!("/sys/devices/system/cpu/cpu0/cache/index{i}");
        let Ok(level) = std::fs::read_to_string(format!("{base}/level")) else {
            break;
        };
        let Ok(size) = std::fs::read_to_string(format!("{base}/size")) else {
            break;
        };
        // sysfs 形如 "32K" 或 "32768K"，统一转 KB
        let kb = size
            .trim()
            .trim_end_matches(['K', 'k'])
            .trim()
            .parse::<u64>()
            .ok();
        let Some(kb) = kb else { continue };
        match level.trim() {
            "1" => l1 = Some(l1.unwrap_or(0) + kb),
            "2" => l2 = Some(kb),
            "3" => l3 = Some(kb),
            _ => {}
        }
    }
    (l1, l2, l3)
}

/// 解析 /proc/cpuinfo + sysfs 一次性元数据
fn parse_cpu_meta(max_freq_khz: Option<f32>) -> CpuMeta {
    let mut meta = CpuMeta {
        max_speed_mhz: max_freq_khz.map(|k| k / 1000.0),
        ..CpuMeta::default()
    };
    let Ok(info) = std::fs::read_to_string("/proc/cpuinfo") else {
        return meta;
    };
    let mut core_ids: Vec<(String, String)> = Vec::new();
    let mut cur_physical = String::new();
    let mut sockets: std::collections::HashSet<String> = Default::default();
    let mut flags: Vec<&str> = Vec::new();
    for line in info.lines() {
        if let Some(v) = line.strip_prefix("model name") {
            if meta.model.is_empty() {
                // 行格式为 "model name\t: ZHAOXIN ..."，先去空白再去冒号
                meta.model = v.trim().trim_start_matches(':').trim().to_string();
            }
        } else if let Some(v) = line.strip_prefix("cache size") {
            // 形如 "32768 KB"；仅作为 L3 的 sysfs 不可用时的回退
            if meta.l3_cache_kb.is_none() {
                let kb = v
                    .trim()
                    .trim_start_matches(':')
                    .trim()
                    .trim_end_matches("KB")
                    .trim()
                    .parse::<u64>()
                    .ok();
                meta.l3_cache_kb = kb;
            }
        } else if let Some(v) = line.strip_prefix("flags") {
            if flags.is_empty() {
                flags = v.trim_start_matches(':').split_whitespace().collect();
            }
            if !meta.virtualization {
                meta.virtualization = v
                    .trim_start_matches(':')
                    .split_whitespace()
                    .any(|f| matches!(f, "svm" | "vmx" | "vhm"));
            }
        } else if let Some(v) = line.strip_prefix("physical id") {
            cur_physical = v.trim_start_matches(':').trim().to_string();
            if !cur_physical.is_empty() {
                sockets.insert(cur_physical.clone());
            }
        } else if let Some(v) = line.strip_prefix("core id") {
            core_ids.push((
                cur_physical.clone(),
                v.trim_start_matches(':').trim().to_string(),
            ));
        }
    }
    meta.physical_cores = if core_ids.is_empty() {
        info.matches("processor\t").count().max(1)
    } else {
        core_ids
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    };
    meta.sockets = sockets.len().max(1);
    // 虚拟化技术名与虚拟机检测（Mission Center 口径）
    if flags.contains(&"vmx") {
        meta.virt_type = "Intel VT-x".to_string();
    } else if flags.contains(&"svm") {
        meta.virt_type = "AMD-V".to_string();
    } else if flags.contains(&"vhm") {
        meta.virt_type = "兆芯 VHM".to_string();
    }
    meta.is_vm = flags.contains(&"hypervisor") || {
        // DMI 厂商识别（QEMU/VMware/KVM 等）
        let vendor = std::fs::read_to_string("/sys/devices/virtual/dmi/id/sys_vendor")
            .unwrap_or_default();
        ["qemu", "vmware", "kvm", "virtualbox", "microsoft corporation", "xen"]
            .iter()
            .any(|s| vendor.to_ascii_lowercase().contains(s))
    };
    // 基本速度：型号内标称频率 "@ 1.80GHz" → cpufreq base_frequency → cpuinfo_max_freq
    if meta.base_speed_mhz.is_none() {
        if let Some(at) = meta.model.find("@") {
            let s = meta.model[at + 1..].trim().trim_end_matches("GHz").trim();
            if let Ok(ghz) = s.parse::<f32>() {
                meta.base_speed_mhz = Some(ghz * 1000.0);
            }
        }
    }
    if meta.base_speed_mhz.is_none() {
        meta.base_speed_mhz = std::fs::read_to_string(
            "/sys/devices/system/cpu/cpu0/cpufreq/base_frequency",
        )
        .ok()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .map(|k| k / 1000.0);
    }
    // 兜底：cpuinfo_max_freq（部分平台如兆芯无 base_frequency 节点）
    if meta.base_speed_mhz.is_none() {
        meta.base_speed_mhz = std::fs::read_to_string(
            "/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq",
        )
        .ok()
        .and_then(|s| s.trim().parse::<f32>().ok())
        .map(|k| k / 1000.0);
    }
    // cpufreq 驱动与调节器（Linux 增项）
    for (key, slot) in [
        ("scaling_driver", &mut meta.cpufreq_driver),
        ("scaling_governor", &mut meta.cpufreq_governor),
    ] {
        *slot = std::fs::read_to_string(format!(
            "/sys/devices/system/cpu/cpu0/cpufreq/{key}"
        ))
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    }
    // 真机 Win10 口径：L1/L2 显示每核容量 × 物理核数，L3 为共享总量
    let (l1, l2, l3) = read_sysfs_caches_kb();
    if let Some(l1) = l1 {
        meta.l1_cache_kb = Some(l1 * meta.physical_cores as u64);
    }
    if let Some(l2) = l2 {
        meta.l2_cache_kb = Some(l2 * meta.physical_cores as u64);
    }
    if let Some(l3) = l3 {
        meta.l3_cache_kb = Some(l3);
    }
    meta
}

/// 全系统打开文件描述符总数（Win10“句柄”的 Linux 近似口径）
pub fn read_fd_count() -> usize {
    let mut count = 0usize;
    let Ok(pids) = std::fs::read_dir("/proc") else {
        return 0;
    };
    for p in pids.filter_map(|e| e.ok()) {
        let name = p.file_name();
        let name = name.to_string_lossy();
        if !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Ok(fds) = std::fs::read_dir(p.path().join("fd")) {
            count += fds.count();
        }
    }
    count
}

#[derive(Debug, Clone, Copy, Default)]
struct DiskTicks {
    read_sectors: u64,
    write_sectors: u64,
    /// 设备忙时间（毫秒，/proc/diskstats 第 13 个字段 ms_io）
    io_ticks_ms: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct NetTicks {
    rx_bytes: u64,
    tx_bytes: u64,
}

/// 单盘静态元数据（型号/序列/类型/接口/容量/显示名，插盘后不变）
#[derive(Debug, Clone, Default)]
struct DiskMeta {
    model: String,
    serial: String,
    kind: String,
    interface: String,
    total_bytes: u64,
    label: String,
}

/// DMI 内存规格（type 17 表聚合）
#[derive(Debug, Clone, Default)]
pub struct DmiMemInfo {
    pub speed_mhz: Option<u32>,
    pub slots_used: u8,
    pub slots_total: u8,
    pub form_factor: String,
    pub installed_bytes: u64,
}

/// 以 root 身份启动时（如文件菜单「以超级用户身份运行」拉起的提权实例），
/// 自动把 `dmidecode -t memory -q` 结果缓存到 /var/lib/win10taskmon/dmi_memory.txt，
/// 供后续普通权限实例读取（内存页的速度 / 已使用插槽 / 外形规格）。
/// 非 root、缓存已有效或 dmidecode 不可用时静默跳过，不影响 GUI 启动。
pub fn ensure_dmi_cache_if_root() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let cache = std::path::Path::new("/var/lib/win10taskmon/dmi_memory.txt");
    if let Ok(text) = std::fs::read_to_string(cache) {
        if parse_dmidecode_memory(&text).slots_total > 0 {
            return;
        }
    }
    let Ok(out) = std::process::Command::new("dmidecode")
        .args(["-t", "memory", "-q"])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    if parse_dmidecode_memory(&text).slots_total == 0 {
        return;
    }
    if let Some(dir) = cache.parent() {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
    }
    let _ = std::fs::write(cache, text.as_bytes());
}

/// 设备名 → 基础盘名（nvme0n1p3 → nvme0n1，sda1 → sda）
fn base_disk_name(dev: &str) -> String {
    let name = dev.rsplit('/').next().unwrap_or(dev);
    let trimmed = name.trim_end_matches(|c: char| c.is_ascii_digit());
    trimmed.strip_suffix('p').unwrap_or(trimmed).to_string()
}

/// 读取 DMI 内存规格：sysfs 裸表（零依赖）→ dmidecode → sudo -n →
/// 安装期缓存（deb postinst 以 root 导出）→ lshw 回退
fn read_dmi_memory() -> DmiMemInfo {
    if let Ok(data) = std::fs::read("/sys/firmware/dmi/tables/DMI") {
        let info = parse_smbios_memory(&data);
        if info.slots_total > 0 {
            return info;
        }
    }
    for argv in [
        vec!["dmidecode", "-t", "memory", "-q"],
        vec!["sudo", "-n", "dmidecode", "-t", "memory", "-q"],
    ] {
        if let Ok(out) = std::process::Command::new(argv[0]).args(&argv[1..]).output() {
            if out.status.success() {
                let info = parse_dmidecode_memory(&String::from_utf8_lossy(&out.stdout));
                if info.slots_total > 0 {
                    return info;
                }
            }
        }
    }
    // root 权限导出的 dmidecode 文本缓存（deb postinst 或「以超级用户身份运行」
    // 的提权实例自动创建）：运行时普通权限即可读取，无需打扰用户授权
    if let Ok(text) = std::fs::read_to_string("/var/lib/win10taskmon/dmi_memory.txt") {
        let info = parse_dmidecode_memory(&text);
        if info.slots_total > 0 {
            return info;
        }
    }
    // lshw 仅能回退安装总量（无 root 时无 DIMM 明细）
    let mut info = DmiMemInfo::default();
    if let Ok(out) = std::process::Command::new("lshw").args(["-class", "memory"]).output() {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some(rest) = line.trim().strip_prefix("size:") {
                    if let Some(b) = parse_dmi_size_str(rest.trim()) {
                        info.installed_bytes = b;
                    }
                }
            }
        }
    }
    info
}

/// 解析 /sys/firmware/dmi/tables/DMI 裸表中的 type 17（内存设备）结构
fn parse_smbios_memory(data: &[u8]) -> DmiMemInfo {
    let mut info = DmiMemInfo::default();
    let mut off = 0usize;
    while off + 4 <= data.len() {
        let stype = data[off];
        let len = data[off + 1] as usize;
        if stype == 127 {
            break;
        }
        if len < 4 || off + len > data.len() {
            break;
        }
        if stype == 17 && len >= 0x15 {
            let size_raw = u16::from_le_bytes([data[off + 0x0B], data[off + 0x0C]]);
            let mut speed = u16::from_le_bytes([data[off + 0x14], data[off + 0x15]]) as u32;
            // 配置速率（SMBIOS 2.7+，偏移 0x1F）优先于标称速率
            if len >= 0x21 {
                let cfg = u16::from_le_bytes([data[off + 0x1F], data[off + 0x20]]) as u32;
                if cfg > 0 {
                    speed = cfg;
                }
            }
            let ff = data[off + 0x0D];
            info.slots_total = info.slots_total.saturating_add(1);
            // bit15=无效；bit14=值以 MB 为单位；否则 KB
            if size_raw != 0 && size_raw & 0x8000 == 0 {
                info.slots_used = info.slots_used.saturating_add(1);
                let bytes = if size_raw & 0x4000 != 0 {
                    (size_raw & 0x3FFF) as u64 * 1024 * 1024
                } else {
                    size_raw as u64 * 1024
                };
                info.installed_bytes += bytes;
            }
            if info.speed_mhz.is_none() && speed > 0 {
                info.speed_mhz = Some(speed);
            }
            if info.form_factor.is_empty() {
                info.form_factor = match ff {
                    0x08 => "DIMM",
                    0x0D => "SO-DIMM",
                    _ => "",
                }
                .to_string();
            }
        }
        // 跳过字符串区（两个连续 NUL 结束）
        let mut p = off + len;
        while p + 1 < data.len() && !(data[p] == 0 && data[p + 1] == 0) {
            p += 1;
        }
        off = p + 2;
    }
    info
}

/// 解析 dmidecode -t memory -q 文本
fn parse_dmidecode_memory(text: &str) -> DmiMemInfo {
    let mut info = DmiMemInfo::default();
    let mut in_device = false;
    let mut counted = false;
    for line in text.lines() {
        let l = line.trim();
        if l == "Memory Device" {
            in_device = true;
            counted = false;
            continue;
        }
        if !in_device {
            continue;
        }
        if let Some(v) = l.strip_prefix("Size:") {
            counted = true;
            info.slots_total = info.slots_total.saturating_add(1);
            let v = v.trim();
            if v != "No Module Installed" && !v.is_empty() && v != "0" {
                info.slots_used = info.slots_used.saturating_add(1);
                if let Some(b) = parse_dmi_size_str(v) {
                    info.installed_bytes += b;
                }
            }
        } else if let Some(v) = l.strip_prefix("Configured Memory Speed:") {
            if let Some(m) = parse_dmi_speed_str(v) {
                info.speed_mhz = Some(m);
            }
        } else if info.speed_mhz.is_none() {
            if let Some(v) = l.strip_prefix("Speed:") {
                info.speed_mhz = parse_dmi_speed_str(v.trim());
            }
        } else if let Some(v) = l.strip_prefix("Form Factor:") {
            let v = v.trim();
            if info.form_factor.is_empty() && (v == "DIMM" || v == "SO-DIMM") {
                info.form_factor = v.to_string();
            }
        }
        let _ = counted;
    }
    info
}

/// "8192 MB" / "8 GB" / "512 KiB" → 字节
fn parse_dmi_size_str(s: &str) -> Option<u64> {
    let (num, unit) = s.trim().split_once(' ')?;
    let n: f64 = num.parse().ok()?;
    let mult = match unit.trim().to_ascii_uppercase().as_str() {
        "KB" | "KIB" => 1024.0,
        "MB" | "MIB" => 1024.0 * 1024.0,
        "GB" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "TB" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mult) as u64)
}

/// "3200 MT/s" / "2666 MHz" → 3200
fn parse_dmi_speed_str(s: &str) -> Option<u32> {
    s.split_whitespace()
        .next()
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|v| *v > 0)
}

/// ProcStat 采集器
pub struct ProcStatCollector {
    /// 进程差分基线（pid → ProcBaseline），自研 /proc 解析替代 sysinfo 重采集
    prev_procs: HashMap<u32, ProcBaseline>,
    /// 系统页大小（字节），用于 rss 页 → 字节
    page_size: u64,
    prev_total: Option<CpuTicks>,
    prev_cores: Vec<CpuTicks>,
    /// 每盘上一轮 tick（键 = 设备名，支持热插）
    prev_disk: HashMap<String, DiskTicks>,
    prev_net: Option<NetTicks>,
    prev_ts_ms: Option<u64>,
    /// 是否启用进程采集（默认 true）
    processes_enabled: bool,
    /// CPU 静态元数据（懒加载缓存）
    cpu_meta: Option<CpuMeta>,
    /// 每盘静态元数据（懒加载缓存）
    disk_meta: HashMap<String, DiskMeta>,
    /// 各类型盘计数器（SSD/HDD/USB 的编号）
    kind_counts: HashMap<String, usize>,
    /// DMI 内存规格（懒加载缓存）
    mem_dmi: Option<DmiMemInfo>,
    /// 全系统 fd 总数（遍历 /proc/<pid>/fd 较重，降频更新）
    fd_count_cache: usize,
    /// 网卡硬件全名（lspci 子进程很重，按接口名缓存）
    nic_name_cache: Option<(String, String)>,
    /// 采样轮次（用于低频项节流）
    tick_count: u32,
}

impl Default for ProcStatCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcStatCollector {
    pub fn new() -> Self {
        Self {
            prev_procs: HashMap::new(),
            page_size: unsafe { libc::sysconf(libc::_SC_PAGESIZE) as u64 }.max(4096),
            prev_total: None,
            prev_cores: Vec::new(),
            prev_disk: HashMap::new(),
            prev_net: None,
            prev_ts_ms: None,
            processes_enabled: true,
            cpu_meta: None,
            disk_meta: HashMap::new(),
            kind_counts: HashMap::new(),
            mem_dmi: None,
            fd_count_cache: 0,
            nic_name_cache: None,
            tick_count: 0,
        }
    }

    pub fn with_processes(mut self, enabled: bool) -> Self {
        self.processes_enabled = enabled;
        self
    }

    /// 读取 /proc/stat（经 procfs crate）
    fn read_stat(&self) -> Option<(CpuTicks, Vec<CpuTicks>)> {
        let stats = procfs::KernelStats::current().ok()?;
        let total = CpuTicks::from_procfs(&stats.total);
        let cores: Vec<CpuTicks> = stats.cpu_time.iter().map(CpuTicks::from_procfs).collect();
        Some((total, cores))
    }

    /// 每核频率：优先 scaling_cur_freq（kHz），回退 /proc/cpuinfo "cpu MHz"
    fn read_freqs_mhz(core_count: usize) -> Vec<Option<f32>> {
        let mut freqs = Vec::with_capacity(core_count);
        let mut sysfs_ok = true;
        for i in 0..core_count {
            let p = format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq");
            match std::fs::read_to_string(&p) {
                Ok(s) => {
                    let khz: f32 = s.trim().parse().unwrap_or(0.0);
                    freqs.push(if khz > 0.0 { Some(khz / 1000.0) } else { None });
                }
                Err(_) => {
                    sysfs_ok = false;
                    freqs.push(None);
                }
            }
        }
        if !sysfs_ok {
            // 回退：/proc/cpuinfo 的 "cpu MHz" 行（x86）
            if let Ok(info) = std::fs::read_to_string("/proc/cpuinfo") {
                let mut idx = 0;
                for line in info.lines() {
                    if let Some(mhz) = line.strip_prefix("cpu MHz") {
                        if let Some(v) = mhz.trim_start().strip_prefix(':') {
                            if idx < core_count {
                                let v: f32 = v.trim().parse().unwrap_or(0.0);
                                if v > 0.0 {
                                    freqs[idx] = Some(v);
                                }
                                idx += 1;
                            }
                        }
                    }
                }
            }
        }
        freqs
    }

    fn read_meminfo() -> MemorySnapshot {
        match std::fs::read_to_string("/proc/meminfo") {
            Ok(text) => parse_meminfo(&text),
            Err(_) => MemorySnapshot::default(),
        }
    }

    /// 枚举 /sys/block 物理盘并差分（支持 USB 热插增减）；
    /// 根分区承载盘标记为系统盘并附加分区用量信息
    fn read_disks(&mut self, dt: Option<f64>) -> Vec<crate::core::metric::DiskSnapshot> {
        let mut ticks: Vec<(String, DiskTicks)> = Vec::new();
        if let Ok(text) = std::fs::read_to_string("/proc/diskstats") {
            for line in text.lines() {
                if let Some((name, r, w, io)) = parse_diskstats_line(line) {
                    // 只收整盘（nvme0n1/sda），排除分区（nvme0n1p3/sda1 无
                    // /sys/block 顶层条目）与虚拟设备
                    if is_physical_disk(&name)
                        && std::path::Path::new(&format!("/sys/block/{name}")).exists()
                    {
                        ticks.push((name, DiskTicks { read_sectors: r, write_sectors: w, io_ticks_ms: io }));
                    }
                }
            }
        }

        let root_disk = Self::read_root_disk_name();

        let mut out = Vec::new();
        for (name, t) in &ticks {
            let meta = self.disk_meta(name);
            let (read_bps, write_bps, act) = match (self.prev_disk.get(name), dt) {
                (Some(prev), Some(dt)) if dt > 0.0 => {
                    let rb = t.read_sectors.saturating_sub(prev.read_sectors) as f64 * 512.0 / dt;
                    let wb =
                        t.write_sectors.saturating_sub(prev.write_sectors) as f64 * 512.0 / dt;
                    let act = (t.io_ticks_ms.saturating_sub(prev.io_ticks_ms) as f64
                        / (dt * 1000.0)
                        * 100.0) as f32;
                    (rb, wb, act.clamp(0.0, 100.0))
                }
                _ => (0.0, 0.0, 0.0),
            };
            let is_system = !root_disk.is_empty() && root_disk == *name;
            // 每个物理盘各自聚合其已挂载分区的文件系统/用量，页面文件按所属盘匹配
            let (filesystem, used, free) = Self::read_disk_usage(name);
            let page_file = Self::read_disk_page_file(name);
            out.push(crate::core::metric::DiskSnapshot {
                name: name.clone(),
                label: meta.label.clone(),
                kind: meta.kind.clone(),
                model: meta.model.clone(),
                serial: meta.serial.clone(),
                interface: meta.interface.clone(),
                total_bytes: meta.total_bytes,
                read_bps,
                write_bps,
                activity_pct: act,
                is_system,
                filesystem,
                used_bytes: used,
                free_bytes: free,
                page_file,
                temp_c: Self::read_disk_temp(name),
            });
        }
        self.prev_disk = ticks.iter().cloned().collect();
        // 稳定排序：nvme 在前，侧栏顺序固定
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    /// 读取（并缓存）单盘静态元数据
    fn disk_meta(&mut self, name: &str) -> DiskMeta {
        if let Some(m) = self.disk_meta.get(name) {
            return m.clone();
        }
        let mut m = Self::build_disk_meta(name);
        // 显示名：SSD 0 / HDD 0 / USB 0（用户指定命名口径）
        let idx = self.kind_counts.entry(m.kind.clone()).or_insert(0);
        m.label = format!("{} {}", m.kind, idx);
        *idx += 1;
        self.disk_meta.insert(name.to_string(), m.clone());
        m
    }

    /// 从 sysfs 组装单盘元数据
    fn build_disk_meta(name: &str) -> DiskMeta {
        let base = format!("/sys/block/{name}");
        let model = std::fs::read_to_string(format!("{base}/device/model"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let serial = std::fs::read_to_string(format!("{base}/device/serial"))
            .map(|s| s.trim().to_string())
            .ok()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                // SATA 无 serial 文件时回退 wwid 末段（内嵌序列号）
                std::fs::read_to_string(format!("{base}/device/wwid"))
                    .ok()
                    .and_then(|s| s.split_whitespace().last().map(String::from))
            })
            .unwrap_or_default();
        let removable = std::fs::read_to_string(format!("{base}/removable"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false);
        let rotational = std::fs::read_to_string(format!("{base}/queue/rotational"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false);
        let (kind, interface) = if removable {
            ("USB", "USB")
        } else if name.starts_with("nvme") {
            ("SSD", "NVMe")
        } else if rotational {
            ("HDD", "SATA")
        } else {
            ("SSD", "SATA")
        };
        let total_bytes = std::fs::read_to_string(format!("{base}/size"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|sectors| sectors.saturating_mul(512))
            .unwrap_or(0);
        DiskMeta {
            model: if model.is_empty() {
                name.to_string()
            } else {
                model
            },
            serial,
            kind: kind.to_string(),
            interface: interface.to_string(),
            total_bytes,
            label: String::new(),
        }
    }

    /// /proc/net/dev：排除 lo；同时返回主接口名
    fn read_net_ticks() -> (NetTicks, Option<String>) {
        let mut t = NetTicks::default();
        let mut iface = None;
        if let Ok(text) = std::fs::read_to_string("/proc/net/dev") {
            for line in text.lines().skip(2) {
                if let Some((name, rx, tx)) = parse_netdev_line(line) {
                    if name != "lo" {
                        if iface.is_none() {
                            iface = Some(name.clone());
                        }
                        t.rx_bytes += rx;
                        t.tx_bytes += tx;
                    }
                }
            }
        }
        (t, iface)
    }

    /// /proc/uptime 首字段（秒）
    fn read_uptime() -> f64 {
        std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .unwrap_or(0.0)
    }

    /// 根分区承载的物理盘设备名（/dev/nvme0n1p3 → nvme0n1）；UUID 挂载返回空
    fn read_root_disk_name() -> String {
        let src = std::fs::read_to_string("/proc/self/mounts")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find(|l| l.split_whitespace().nth(1) == Some("/"))
                    .and_then(|l| l.split_whitespace().next().map(String::from))
            })
            .unwrap_or_default();
        if !src.starts_with("/dev/") {
            return String::new();
        }
        base_disk_name(src.trim_start_matches("/dev/"))
    }

    /// 按物理盘名聚合其所有已挂载分区的文件系统类型与用量（statvfs）。
    /// 同一分区被 bind/多挂载点重复引用时按 source 去重，避免重复累加。
    /// 返回（文件系统, 已用字节, 可用字节）；无挂载分区时返回空。
    fn read_disk_usage(disk: &str) -> (String, u64, u64) {
        let mut seen_dev = std::collections::HashSet::new();
        let mut fs = String::new();
        let mut used_total = 0u64;
        let mut free_total = 0u64;
        if let Ok(text) = std::fs::read_to_string("/proc/self/mounts") {
            for line in text.lines() {
                let mut it = line.split_whitespace();
                let (Some(src), Some(mp), Some(fstype)) = (it.next(), it.next(), it.next()) else {
                    continue;
                };
                if !src.starts_with("/dev/") || base_disk_name(src) != disk {
                    continue;
                }
                if !seen_dev.insert(src.to_string()) {
                    continue;
                }
                if fs.is_empty() {
                    fs = fstype.to_string();
                }
                unsafe {
                    let mut st: libc::statvfs = std::mem::zeroed();
                    if let Ok(c_mp) = std::ffi::CString::new(mp) {
                        if libc::statvfs(c_mp.as_ptr(), &mut st) == 0 {
                            let fr = st.f_frsize as u64;
                            let total = st.f_blocks as u64 * fr;
                            let free = st.f_bavail as u64 * fr;
                            let used = total.saturating_sub(st.f_bfree as u64 * fr);
                            used_total = used_total.saturating_add(used);
                            free_total = free_total.saturating_add(free);
                        }
                    }
                }
            }
        }
        (fs, used_total, free_total)
    }

    /// 属于指定物理盘的交换分区设备（/proc/swaps 中 type=partition 的项）
    fn read_disk_page_file(disk: &str) -> String {
        let Ok(text) = std::fs::read_to_string("/proc/swaps") else {
            return String::new();
        };
        for line in text.lines().skip(1) {
            let mut it = line.split_whitespace();
            if let (Some(dev), Some(typ)) = (it.next(), it.next()) {
                if typ == "partition" && base_disk_name(dev) == disk {
                    return dev.to_string();
                }
            }
        }
        String::new()
    }

    /// 接口 IP 地址（getifaddrs）：返回（IPv4, IPv6）
    fn read_iface_addrs(iface: &str) -> (String, String) {
        use std::net::Ipv6Addr;
        if iface.is_empty() {
            return (String::new(), String::new());
        }
        unsafe {
            let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
            if libc::getifaddrs(&mut list) != 0 {
                return (String::new(), String::new());
            }
            let (mut v4, mut v6) = (String::new(), String::new());
            let mut cur = list;
            while !cur.is_null() {
                let fa = &*cur;
                let name = std::ffi::CStr::from_ptr(fa.ifa_name).to_string_lossy();
                if name == iface && !fa.ifa_addr.is_null() {
                    match (*fa.ifa_addr).sa_family as u32 {
                        f if f == libc::AF_INET as u32 => {
                            let sin = fa.ifa_addr as *const libc::sockaddr_in;
                            v4 = ipv4_from_s_addr((*sin).sin_addr.s_addr);
                        }
                        f if f == libc::AF_INET6 as u32 => {
                            let sin = fa.ifa_addr as *const libc::sockaddr_in6;
                            v6 = Ipv6Addr::from((*sin).sin6_addr.s6_addr).to_string();
                        }
                        _ => {}
                    }
                }
                cur = fa.ifa_next;
            }
            libc::freeifaddrs(list);
            (v4, v6)
        }
    }

    /// 连接类型：/proc/net/wireless 含该接口 → Wi-Fi，否则以太网
    fn read_conn_type(iface: &str) -> String {
        if iface.is_empty() {
            return String::new();
        }
        let wifi = std::fs::read_to_string("/proc/net/wireless")
            .map(|t| t.lines().skip(2).any(|l| l.trim_start().starts_with(iface)))
            .unwrap_or(false);
        if wifi {
            "Wi-Fi".to_string()
        } else {
            t("以太网", "Ethernet").to_string()
        }
    }

    /// 网卡硬件名称：PCI 槽位经 lspci 解析出型号全名（Win10 "适配器全名"
    /// 口径，如 "Motorcomm Microelectronics. YT6801 Gigabit Ethernet
    /// Controller"）；解析失败回退驱动名（uevent DRIVER）。
    fn read_nic_name(iface: &str) -> String {
        if iface.is_empty() {
            return String::new();
        }
        let uevent = std::fs::read_to_string(format!("/sys/class/net/{iface}/device/uevent"))
            .unwrap_or_default();
        let mut slot = String::new();
        let mut driver = String::new();
        for line in uevent.lines() {
            if let Some(v) = line.strip_prefix("PCI_SLOT_NAME=") {
                slot = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("DRIVER=") {
                driver = v.trim().to_string();
            }
        }
        if !slot.is_empty() {
            if let Ok(out) = std::process::Command::new("lspci")
                .args(["-s", &slot])
                .output()
            {
                if out.status.success() {
                    let text = String::from_utf8_lossy(&out.stdout);
                    // 形如 "04:00.0 Ethernet controller: <厂商> <型号>"
                    if let Some(pos) = text.find("controller: ") {
                        let name = text[pos + "controller: ".len()..].trim();
                        let name = name
                            .split(" (rev ")
                            .next()
                            .unwrap_or(name)
                            .trim()
                            .to_string();
                        if !name.is_empty() {
                            return name;
                        }
                    }
                }
            }
        }
        driver
    }

    /// Wi-Fi SSID 与频率段（iw dev link；不可读为空）。
    /// 返回（SSID, 频率段描述如 2.4 GHz）
    fn read_wifi_info(iface: &str) -> (String, String) {
        let out = match std::process::Command::new("iw")
            .args(["dev", iface, "link"])
            .output()
        {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
            _ => return (String::new(), String::new()),
        };
        let mut ssid = String::new();
        let mut freq = String::new();
        for line in out.lines() {
            let l = line.trim();
            if let Some(v) = l.strip_prefix("SSID:") {
                ssid = v.trim().to_string();
            } else if let Some(v) = l.strip_prefix("freq:") {
                if let Ok(mhz) = v.trim().parse::<f32>() {
                    freq = if mhz < 3000.0 {
                        "2.4 GHz".to_string()
                    } else if mhz < 6000.0 {
                        "5 GHz".to_string()
                    } else {
                        "6 GHz".to_string()
                    };
                }
            }
        }
        (ssid, freq)
    }

    /// 盘温度（°C，NVMe hwmon 可读时提供）
    fn read_disk_temp(name: &str) -> Option<f32> {
        let dir = format!("/sys/block/{name}/device/hwmon");
        let entries = std::fs::read_dir(&dir).ok()?;
        for e in entries.filter_map(|e| e.ok()) {
            if let Ok(s) = std::fs::read_to_string(e.path().join("temp1_input")) {
                if let Ok(milli) = s.trim().parse::<f32>() {
                    let c = milli / 1000.0;
                    if (0.0..120.0).contains(&c) {
                        return Some(c);
                    }
                }
            }
        }
        None
    }

    /// 接口 sysfs 属性：（链路速率 Mbps, MTU, operstate）
    fn read_iface_sysfs(iface: &str) -> (Option<f32>, Option<u32>, String) {
        let base = format!("/sys/class/net/{iface}");
        let speed = std::fs::read_to_string(format!("{base}/speed"))
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| *v > 0.0);
        let mtu = std::fs::read_to_string(format!("{base}/mtu"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());
        let operstate = std::fs::read_to_string(format!("{base}/operstate"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        (speed, mtu, operstate)
    }

    /// /proc/loadavg 最后一段 "running/total" 中的 total（调度实体数 ≈ 线程数）
    fn read_thread_count() -> usize {
        std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| {
                s.split_whitespace()
                    .nth(3)
                    .and_then(|rt| rt.split('/').nth(1).and_then(|t| t.parse::<usize>().ok()))
            })
            .unwrap_or(0)
    }

    /// 最大频率：/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq（kHz）
    fn read_max_freq_khz() -> Option<f32> {
        std::fs::read_to_string("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq")
            .ok()
            .and_then(|s| s.trim().parse::<f32>().ok())
            .filter(|v| *v > 0.0)
    }

    /// 轻量进程采集：单次读每个 /proc/<pid>/stat（+ 首次读 status/io 并缓存），
    /// 替代 sysinfo 的每进程 4–5 次文件扫描，CPU 从 ~14ms 降到 ~3ms/tick。
    fn sample_processes(&mut self, snap: &mut Snapshot, dt: f64, global_delta_ticks: u64) {
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return;
        };
        let mut rows: Vec<ProcessRow> = Vec::with_capacity(self.prev_procs.len() + 32);
        let mut seen: std::collections::HashSet<u32> =
            std::collections::HashSet::with_capacity(rows.capacity());
        let page_size = self.page_size;

        for entry in entries.flatten() {
            let fname = entry.file_name();
            let name = fname.to_string_lossy();
            if !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(pid) = name.parse::<u32>() else {
                continue;
            };
            let Ok(stat_text) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some((comm, ppid, utime, stime, starttime, rss_pages)) = parse_proc_stat(&stat_text)
            else {
                continue;
            };
            let cpu_ticks = utime.saturating_add(stime);
            let base = self.prev_procs.get(&pid).copied().unwrap_or_default();
            // starttime 相同才做差分；PID 复用或首次出现时基线为 0（首轮 CPU=0）
            let delta = if base.starttime == starttime {
                cpu_ticks.saturating_sub(base.cpu_ticks)
            } else {
                0
            };
            let cpu = win10_process_cpu(delta, global_delta_ticks);

            let uid = if base.uid.is_some() {
                base.uid
            } else {
                read_proc_uid(pid)
            };
            let io_now = read_proc_io(pid);
            let disk_bps = match (dt, io_now, base.io_bytes) {
                (dt, Some(now), prev) if dt > 0.0 && base.io_bytes > 0 => {
                    now.saturating_sub(prev) as f64 / dt
                }
                _ => 0.0,
            };
            self.prev_procs.insert(
                pid,
                ProcBaseline {
                    starttime,
                    cpu_ticks,
                    uid,
                    io_bytes: io_now.unwrap_or(base.io_bytes),
                },
            );
            seen.insert(pid);
            rows.push(ProcessRow {
                pid,
                name: comm,
                ppid,
                uid,
                cpu,
                memory_bytes: rss_pages.saturating_mul(page_size),
                disk_bps,
            });
        }
        // 清理已退出进程基线，避免长期运行内存增长
        self.prev_procs.retain(|pid, _| seen.contains(pid));
        snap.cpu.process_count = rows.len();
        snap.processes = rows;
    }
}

/// 将 `sockaddr_in.sin_addr.s_addr`（网络字节序 u32）转为点分十进制字符串。
///
/// `s_addr` 按大端存放，必须先经 `u32::from_be`（等价 `ntohl`）转为主机序；
/// 否则 `Ipv4Addr::from(u32)` 按主机序的高低字节拆成 a.b.c.d，在小端主机上
/// 会导致四个字节倒序（例如 192.168.137.1 显示为 1.137.168.192）。
fn ipv4_from_s_addr(s_addr: u32) -> String {
    std::net::Ipv4Addr::from(u32::from_be(s_addr)).to_string()
}

impl MetricSource for ProcStatCollector {
    fn name(&self) -> &'static str {
        "proc_stat"
    }

    fn enabled(&self) -> bool {
        true
    }

    fn sample_into(&mut self, snap: &mut Snapshot) {
        let now = crate::core::metric::now_ms();

        // ---- CPU ----
        let mut global_delta_ticks = 0u64;
        if let Some((total, cores)) = self.read_stat() {
            let mut cpu = CpuSnapshot::default();
            if let Some(prev) = self.prev_total {
                global_delta_ticks = total.total().saturating_sub(prev.total());
                if let Some(u) = core_usage_delta(&prev, &total) {
                    cpu.overall = u;
                }
            }
            for (i, cur) in cores.iter().enumerate() {
                let usage = self
                    .prev_cores
                    .get(i)
                    .and_then(|prev| core_usage_delta(prev, cur))
                    .unwrap_or_default();
                cpu.cores.push(usage);
            }
            cpu.freqs_mhz = Self::read_freqs_mhz(cores.len());
            cpu.thread_count = Self::read_thread_count();
            // 全系统 fd 枚举要遍历每个进程的 /proc/<pid>/fd（数毫秒），
            // 句柄总数变化缓慢：每 10 个 tick 刷新一次，其余轮复用缓存
            if self.tick_count.is_multiple_of(10) {
                self.fd_count_cache = read_fd_count();
            }
            cpu.fd_count = self.fd_count_cache;
            let meta = self
                .cpu_meta
                .get_or_insert_with(|| parse_cpu_meta(Self::read_max_freq_khz()));
            cpu.model = meta.model.clone();
            cpu.max_speed_mhz = meta.max_speed_mhz;
            cpu.physical_cores = meta.physical_cores;
            cpu.virtualization = meta.virtualization;
            cpu.virt_type = meta.virt_type.clone();
            cpu.is_vm = meta.is_vm;
            cpu.base_speed_mhz = meta.base_speed_mhz;
            cpu.cpufreq_driver = meta.cpufreq_driver.clone();
            cpu.cpufreq_governor = meta.cpufreq_governor.clone();
            cpu.l1_cache_kb = meta.l1_cache_kb;
            cpu.l2_cache_kb = meta.l2_cache_kb;
            cpu.l3_cache_kb = meta.l3_cache_kb;
            cpu.sockets = meta.sockets;
            cpu.arch = match std::env::consts::ARCH {
                "x86_64" => "x64",
                "aarch64" => "ARM64",
                "loongarch64" => "LoongArch64",
                other => other,
            }
            .to_string();
            snap.cpu = cpu;
            self.prev_total = Some(total);
            self.prev_cores = cores;
        }

        // ---- 内存 ----
        snap.memory = Self::read_meminfo();
        // DMI 内存规格（内存条静态信息，懒加载一次）
        if self.mem_dmi.is_none() {
            self.mem_dmi = Some(read_dmi_memory());
        }
        let dmi = self.mem_dmi.clone().unwrap_or_default();
        snap.memory.speed_mhz = dmi.speed_mhz;
        snap.memory.slots = if dmi.slots_total > 0 {
            Some((dmi.slots_used, dmi.slots_total))
        } else {
            None
        };
        snap.memory.form_factor = dmi.form_factor;
        snap.memory.installed_bytes = if dmi.installed_bytes > 0 {
            Some(dmi.installed_bytes)
        } else {
            None
        };
        snap.uptime_secs = Self::read_uptime();

        // ---- 磁盘 / 网络 ----
        let dt = self
            .prev_ts_ms
            .map(|t0| (now.saturating_sub(t0)) as f64 / 1000.0)
            .filter(|dt| *dt >= 0.2);
        snap.disks = self.read_disks(dt);

        let (net, iface) = Self::read_net_ticks();
        let iface = iface.unwrap_or_default();
        let (link_mbps, mtu, operstate) = if iface.is_empty() {
            (None, None, String::new())
        } else {
            Self::read_iface_sysfs(&iface)
        };
        let (ipv4, ipv6) = Self::read_iface_addrs(&iface);
        let conn_type = Self::read_conn_type(&iface);
        let (ssid, wifi_freq) = if conn_type == "Wi-Fi" {
            Self::read_wifi_info(&iface)
        } else {
            (String::new(), String::new())
        };
        let mac = if iface.is_empty() {
            String::new()
        } else {
            std::fs::read_to_string(format!("/sys/class/net/{iface}/address"))
                .map(|s| s.trim().to_ascii_uppercase())
                .unwrap_or_default()
        };
        // 网卡硬件全名来自 lspci 子进程（~14ms），是静态硬件信息，
        // 按接口名缓存，仅在接口变化时重查
        let nic_name = match self.nic_name_cache.as_ref() {
            Some((cached_iface, cached_name)) if cached_iface == &iface => cached_name.clone(),
            _ => {
                let name = Self::read_nic_name(&iface);
                self.nic_name_cache = Some((iface.clone(), name.clone()));
                name
            }
        };
        let mut net_snap = NetworkSnapshot {
            rx_bps: 0.0,
            tx_bps: 0.0,
            iface: iface.clone(),
            link_mbps,
            mtu,
            operstate,
            ipv4,
            ipv6,
            conn_type,
            ssid,
            mac,
            nic_name,
            wifi_freq,
        };
        if let (Some(dt), Some(prev)) = (dt, self.prev_net) {
            net_snap.rx_bps = net.rx_bytes.saturating_sub(prev.rx_bytes) as f64 / dt;
            net_snap.tx_bps = net.tx_bytes.saturating_sub(prev.tx_bytes) as f64 / dt;
        }
        snap.network = net_snap;
        self.prev_net = Some(net);

        // ---- 进程 ----
        if self.processes_enabled {
            self.sample_processes(snap, dt.unwrap_or(0.0), global_delta_ticks);
        }

        self.prev_ts_ms = Some(now);
        self.tick_count = self.tick_count.wrapping_add(1);
    }
}

/// /proc/meminfo 文本解析
pub fn parse_meminfo(text: &str) -> MemorySnapshot {
    let mut mem = MemorySnapshot::default();
    let get = |key: &str, slot: &mut u64| {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix(key) {
                if let Some(v) = rest.trim_start().strip_suffix(" kB") {
                    *slot = v.trim().parse::<u64>().unwrap_or(0) * 1024;
                    return;
                }
            }
        }
    };
    get("MemTotal:", &mut mem.total_bytes);
    get("MemAvailable:", &mut mem.available_bytes);
    get("SwapTotal:", &mut mem.swap_total_bytes);
    get("SwapFree:", &mut mem.swap_free_bytes);
    get("SwapCached:", &mut mem.swap_cached_bytes);
    get("Committed_AS:", &mut mem.committed_as_bytes);
    get("CommitLimit:", &mut mem.commit_limit_bytes);
    let mut cached = 0u64;
    get("Cached:", &mut cached);
    let mut sreclaim = 0u64;
    get("SReclaimable:", &mut sreclaim);
    mem.cached_bytes = cached + sreclaim;
    // Win10 分页/非分页缓冲池的 Linux 口径对应
    mem.paged_pool_bytes = sreclaim;
    get("SUnreclaim:", &mut mem.nonpaged_pool_bytes);
    mem
}

/// /proc/diskstats 行解析：返回 (设备名, 读扇区数, 写扇区数, 忙时间ms)
pub fn parse_diskstats_line(line: &str) -> Option<(String, u64, u64, u64)> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 13 {
        return None;
    }
    let name = fields[2].to_string();
    let reads: u64 = fields[5].parse().ok()?;
    let writes: u64 = fields[9].parse().ok()?;
    let io_ticks: u64 = fields[12].parse().ok()?;
    Some((name, reads, writes, io_ticks))
}

/// 判断 /proc/diskstats 设备是否为物理盘
pub fn is_physical_disk(name: &str) -> bool {
    name.starts_with("sd")
        || name.starts_with("vd")
        || name.starts_with("nvme")
        || name.starts_with("hd")
        || name.starts_with("mmcblk")
}

/// /proc/net/dev 行解析
pub fn parse_netdev_line(line: &str) -> Option<(String, u64, u64)> {
    let (iface, rest) = line.split_once(':')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if fields.len() < 9 {
        return None;
    }
    Some((
        iface.trim().to_string(),
        fields[0].parse().ok()?,
        fields[8].parse().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_core_usage_delta_full_load() {
        let prev = CpuTicks {
            user: 100,
            nice: 0,
            system: 50,
            idle: 850,
            iowait: 0,
            irq: 0,
            softirq: 0,
            steal: 0,
        };
        // 一个采样周期内全部 100 tick 都是用户时间
        let cur = CpuTicks {
            user: 200,
            nice: 0,
            system: 50,
            idle: 850,
            ..prev
        };
        let u = core_usage_delta(&prev, &cur).unwrap();
        assert!((u.user - 100.0).abs() < 0.01);
        assert!((u.kernel - 0.0).abs() < 0.01);
        assert!((u.total - 100.0).abs() < 0.01);
    }

    #[test]
    fn test_core_usage_delta_mixed() {
        let prev = CpuTicks::default();
        let cur = CpuTicks {
            user: 300,
            nice: 100,
            system: 200,
            idle: 300,
            iowait: 50,
            irq: 20,
            softirq: 30,
            steal: 0,
        };
        let u = core_usage_delta(&prev, &cur).unwrap();
        // total = 1000; user = 400; kernel = 250
        assert!((u.user - 40.0).abs() < 0.01);
        assert!((u.kernel - 25.0).abs() < 0.01);
        assert!((u.total - 65.0).abs() < 0.01);
    }

    #[test]
    fn test_core_usage_delta_zero_total() {
        let prev = CpuTicks::default();
        let u = core_usage_delta(&prev, &CpuTicks::default());
        assert!(u.is_none());
    }

    #[test]
    fn test_win10_process_cpu_semantics() {
        // 8 核机一个周期：全机 Δ=800 tick，占满 1 核的进程 Δ=100 → 12.5%
        assert!((win10_process_cpu(100, 800) - 12.5).abs() < 1e-6);
        // 占满全部 8 核的进程 Δ=800 → 100%
        assert!((win10_process_cpu(800, 800) - 100.0).abs() < 1e-6);
        // 4 核机：全机 Δ=400，占满 1 核 Δ=100 → 25%
        assert!((win10_process_cpu(100, 400) - 25.0).abs() < 1e-6);
        // 单核机：Δ=100 / Δ=100 → 100%
        assert!((win10_process_cpu(100, 100) - 100.0).abs() < 1e-6);
        // 全局差分为 0（首轮）→ 0，不出现除零或 NaN
        assert_eq!(win10_process_cpu(100, 0), 0.0);
        // 越界钳制：进程 Δ 超过全机 Δ 时收敛到 100%
        assert_eq!(win10_process_cpu(1200, 800), 100.0);
    }

    #[test]
    fn test_parse_proc_stat() {
        // comm 含空格与括号的典型 /proc/<pid>/stat 行
        let line = "1234 (my (weird) proc) S 1000 1234 1234 0 -1 4194304 100 0 0 0 250 75 0 0 20 0 1 0 5000 12345678 44 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";
        let (comm, ppid, utime, stime, starttime, rss) = parse_proc_stat(line).unwrap();
        assert_eq!(comm, "my (weird) proc");
        assert_eq!(ppid, 1000);
        assert_eq!(utime, 250);
        assert_eq!(stime, 75);
        assert_eq!(starttime, 5000);
        assert_eq!(rss, 44);
    }

    #[test]
    fn test_meminfo_parse() {
        let text = "MemTotal:       16384000 kB\n\
                    MemFree:         1024000 kB\n\
                    MemAvailable:    7168000 kB\n\
                    SwapTotal:       2097152 kB\n\
                    SwapFree:        1048576 kB\n";
        let mem = parse_meminfo(text);
        assert_eq!(mem.total_bytes, 16384000 * 1024);
        assert_eq!(mem.available_bytes, 7168000 * 1024);
        assert_eq!(mem.used_bytes(), (16384000 - 7168000) * 1024);
        assert_eq!(mem.swap_total_bytes, 2097152 * 1024);
    }

    #[test]
    fn test_diskstats_parse_and_filter() {
        let line = "   8       0 sda 12345 0 987600 10000 6789 0 543210 8000 0 123456 0 0 0 0";
        let (name, r, w, io) = parse_diskstats_line(line).unwrap();
        assert_eq!(name, "sda");
        assert_eq!(r, 987600);
        assert_eq!(w, 543210);
        assert_eq!(io, 123456);
        assert!(is_physical_disk("sda"));
        assert!(is_physical_disk("nvme0n1"));
        assert!(!is_physical_disk("loop0"));
        assert!(!is_physical_disk("dm-0"));
        assert!(!is_physical_disk("zram0"));
        assert!(!is_physical_disk("ram0"));
    }

    #[test]
    fn test_netdev_parse() {
        let line = "  eth0: 123456789  98765    0    0    0     0          0         0  987654321  87654    0    0    0     0       0          0";
        let (name, rx, tx) = parse_netdev_line(line).unwrap();
        assert_eq!(name, "eth0");
        assert_eq!(rx, 123456789);
        assert_eq!(tx, 987654321);
    }

    #[test]
    fn test_ipv4_from_s_addr_network_order() {
        // sockaddr_in.sin_addr.s_addr 在网络字节序内存中依次存放四个八位组；
        // 用 from_ne_bytes 模拟「从该内存按本机字节序读出 u32」的结果。
        for octets in [
            [192, 168, 137, 1],
            [10, 0, 0, 1],
            [127, 0, 0, 1],
            [172, 16, 254, 200],
            [8, 8, 8, 8],
        ] {
            let s_addr = u32::from_ne_bytes(octets);
            let expected = octets
                .iter()
                .map(|b| b.to_string())
                .collect::<Vec<_>>()
                .join(".");
            assert_eq!(ipv4_from_s_addr(s_addr), expected);
        }
    }
}
