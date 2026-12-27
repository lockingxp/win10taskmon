//! 统一指标模型与采集源 trait。
//!
//! 任务书架构要求：两个 Collector 实现同一 `MetricSource` trait，
//! UI 只依赖 trait 与 `Snapshot`，不直接依赖任何采集实现。

/// 传感器类别
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SensorKind {
    Temperature,
    Fan,
    Voltage,
    Power,
    Current,
    Energy,
}

impl SensorKind {
    /// 标准单位（值已由采集层换算）
    pub fn unit(self) -> &'static str {
        match self {
            SensorKind::Temperature => "°C",
            SensorKind::Fan => "RPM",
            SensorKind::Voltage => "V",
            SensorKind::Power => "W",
            SensorKind::Current => "A",
            SensorKind::Energy => "J",
        }
    }

    pub fn from_hwmon_prefix(prefix: &str) -> Option<SensorKind> {
        match prefix {
            "temp" => Some(SensorKind::Temperature),
            "fan" => Some(SensorKind::Fan),
            "in" => Some(SensorKind::Voltage),
            "power" => Some(SensorKind::Power),
            "curr" => Some(SensorKind::Current),
            "energy" => Some(SensorKind::Energy),
            _ => None,
        }
    }
}

/// 统一指标点（传感器页的数据单元）
#[derive(Debug, Clone)]
pub struct MetricPoint {
    /// 全局唯一 id，如 "hwmon3.zhaoxin_cputemp.temp1"
    pub id: String,
    /// 展示名，如 "Core 0"
    pub label: String,
    /// 所属芯片名，如 "zhaoxin_cputemp"
    pub chip: String,
    pub kind: SensorKind,
    /// 当前值（标准单位：°C、RPM、V、W、A、J）
    pub value: f64,
    /// 临界值（温度类，可选）
    pub crit: Option<f64>,
    /// 上限值（温度类，可选）
    pub max: Option<f64>,
    /// 疑似固件占位假值（如恒定 25000/27000 m°C 的 ACPI 热区）
    pub placeholder: bool,
}

/// 每逻辑处理器（或总体）的占用率
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CoreUsage {
    /// 用户时间占比（%），Δ(user + nice) / Δtotal
    pub user: f32,
    /// 内核时间占比（%），Δ(system + irq + softirq + steal) / Δtotal
    pub kernel: f32,
    /// 总占用（%），user + kernel
    pub total: f32,
}

#[derive(Debug, Clone, Default)]
pub struct CpuSnapshot {
    /// 全机总体
    pub overall: CoreUsage,
    /// 每逻辑处理器
    pub cores: Vec<CoreUsage>,
    /// 每核当前频率（MHz），读不到为 None
    pub freqs_mhz: Vec<Option<f32>>,
    /// 进程总数（含内核线程）
    pub process_count: usize,
    /// 调度实体总数（线程，来自 /proc/loadavg）
    pub thread_count: usize,
    /// 全系统打开文件描述符总数（Win10“句柄”的 Linux 对应口径）
    pub fd_count: usize,
    /// CPU 型号（/proc/cpuinfo "model name"）
    pub model: String,
    /// 最大频率（MHz，cpuinfo_max_freq）
    pub max_speed_mhz: Option<f32>,
    /// 物理核心数（unique (package, core id) 对）
    pub physical_cores: usize,
    /// 硬件虚拟化支持（svm/vmx/vhm 任一）
    pub virtualization: bool,
    /// 虚拟化技术名（Intel VT-x / AMD-V / 兆芯 VHM）
    pub virt_type: String,
    /// 是否运行在虚拟机中（hypervisor 标志 / DMI 厂商）
    pub is_vm: bool,
    /// 基本速度（MHz，型号标称频率或 cpufreq base_frequency）
    pub base_speed_mhz: Option<f32>,
    /// cpufreq 驱动（如 intel_pstate / acpi-cpufreq，Linux 增项）
    pub cpufreq_driver: String,
    /// cpufreq 调节器（如 powersave / schedutil，Linux 增项）
    pub cpufreq_governor: String,
    /// L1 缓存总量（KB，每核 L1d+L1i × 物理核数，真机 Win10 口径）
    pub l1_cache_kb: Option<u64>,
    /// L2 缓存总量（KB，每核 L2 × 物理核数）
    pub l2_cache_kb: Option<u64>,
    /// L3 缓存（KB，全处理器共享总量）
    pub l3_cache_kb: Option<u64>,
    /// CPU 插槽数（/proc/cpuinfo physical id 去重数）
    pub sockets: usize,
    /// 体系架构（x64 / ARM64）
    pub arch: String,
}

#[derive(Debug, Clone, Default)]
pub struct MemorySnapshot {
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_free_bytes: u64,
    /// /proc/meminfo SwapCached（换出后仍驻留内存部分，Swap 页详情）
    pub swap_cached_bytes: u64,
    /// 已缓存（Cached + SReclaimable），Win10 "已缓存" 口径的 Linux 对应物
    pub cached_bytes: u64,
    /// Committed_AS（已提交：物理+虚拟内存分配总量）
    pub committed_as_bytes: u64,
    /// CommitLimit（提交上限）
    pub commit_limit_bytes: u64,
    /// 分页缓冲池（SReclaimable，可回收内核分配）
    pub paged_pool_bytes: u64,
    /// 非分页缓冲池（SUnreclaim，不可回收内核分配）
    pub nonpaged_pool_bytes: u64,
    /// 内存条配置速率（MHz/MT/s，DMI type 17）
    pub speed_mhz: Option<u32>,
    /// 内存插槽（已使用/总数，DMI type 17）
    pub slots: Option<(u8, u8)>,
    /// 外形规格（DIMM / SO-DIMM）
    pub form_factor: String,
    /// 物理安装内存（DMI 计算值），用于推算硬件保留内存
    pub installed_bytes: Option<u64>,
}

impl MemorySnapshot {
    /// 已用内存（Win10 口径：Total - Available）
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }
}

/// 单块物理盘快照（每盘一个，Win10 “磁盘 0/1/…” 口径）
#[derive(Debug, Clone, Default)]
pub struct DiskSnapshot {
    /// 设备名（nvme0n1 / sda / sdb）
    pub name: String,
    /// 显示名（SSD 0 / HDD 0 / USB 0）
    pub label: String,
    /// 类型（SSD / HDD / USB）
    pub kind: String,
    /// 硬件型号（/sys/block/*/device/model）
    pub model: String,
    /// 硬件序列号（device/serial 或 wwid，Win10 详细 ID 对应）
    pub serial: String,
    /// 接口类型（NVMe / SATA / USB）
    pub interface: String,
    /// 物理盘总容量（字节）
    pub total_bytes: u64,
    pub read_bps: f64,
    pub write_bps: f64,
    /// 盘活动时间占比（%），/proc/diskstats io_ticks 差分
    pub activity_pct: f32,
    /// 是否系统盘（根分区承载盘）
    pub is_system: bool,
    /// 系统盘分区文件系统类型
    pub filesystem: String,
    /// 系统盘根分区已用容量（statvfs）
    pub used_bytes: u64,
    /// 系统盘根分区可用容量
    pub free_bytes: u64,
    /// 页面文件（交换分区设备，/proc/swaps）
    pub page_file: String,
    /// 盘温度（°C，NVMe hwmon 可读时提供）
    pub temp_c: Option<f32>,
}

#[derive(Debug, Clone, Default)]
pub struct NetworkSnapshot {
    pub rx_bps: f64,
    pub tx_bps: f64,
    /// 主接口名（第一个非 lo 的接口），读不到为空
    pub iface: String,
    /// 链路速率（Mbps，/sys/class/net/<iface>/speed）
    pub link_mbps: Option<f32>,
    /// MTU（/sys/class/net/<iface>/mtu）
    pub mtu: Option<u32>,
    /// 链路状态（up/down，operstate）
    pub operstate: String,
    /// IPv4 地址（getifaddrs）
    pub ipv4: String,
    /// IPv6 地址（链路本地，getifaddrs）
    pub ipv6: String,
    /// 连接类型（以太网 / Wi-Fi）
    pub conn_type: String,
    /// Wi-Fi SSID（不可读为空）
    pub ssid: String,
    /// 硬件地址（MAC）
    pub mac: String,
    /// 网卡硬件名称（lspci 型号名，如 "Motorcomm YT6801 Gigabit Ethernet Controller"；Win10 适配器全名口径）
    pub nic_name: String,
    /// Wi-Fi 频率段（如 2.4 GHz / 5 GHz）
    pub wifi_freq: String,
}

/// 进程行（进程页）
#[derive(Debug, Clone)]
pub struct ProcessRow {
    pub pid: u32,
    pub name: String,
    /// 父进程 PID（用于区分内核线程：kthreadd 的子进程）
    pub ppid: u32,
    /// 实际用户 ID（用于 应用/后台进程 分组），读不到为 None
    pub uid: Option<u32>,
    /// 占全机百分比（100% = 整机满载，与 Win10 任务管理器一致）
    pub cpu: f32,
    pub memory_bytes: u64,
    /// 进程磁盘速率（读+写，字节/秒；由 /proc/<pid>/io 每刷新增量差分）
    pub disk_bps: f64,
}

#[derive(Debug, Clone, Default)]
pub struct SensorSnapshot {
    /// 本轮可读的传感器指标点
    pub points: Vec<MetricPoint>,
    /// 至少一个传感器可读
    pub available: bool,
    /// 扫描/读取发生异常
    pub degraded: bool,
}

/// 一次采样周期内所有采集结果的聚合（采样线程 → UI 线程的统一数据契约）
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub timestamp_ms: u64,
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    /// 每块物理盘一个（侧栏多缩略图，USB 热插自动增减）
    pub disks: Vec<DiskSnapshot>,
    pub network: NetworkSnapshot,
    /// 系统运行时长（秒，/proc/uptime）
    pub uptime_secs: f64,
    pub processes: Vec<ProcessRow>,
    pub sensors: SensorSnapshot,
    /// GPU（检测一次型号，利用率每 tick 尽力读取）
    pub gpus: Vec<crate::collectors::gpu::GpuInfo>,
}

/// 采集源统一 trait。
///
/// 契约：
/// - `sample_into` 只填充自己负责的快照字段；
/// - 实现内部不得 panic 导致整体崩溃——驱动层会对每个源做独立异常捕获；
/// - 任何读取失败都应静默降级（返回部分数据/空数据），不得向上传播错误。
pub trait MetricSource: Send {
    fn name(&self) -> &'static str;

    /// 是否启用（如 enable_hwmon = false 时 HwmonCollector 返回 false）
    fn enabled(&self) -> bool;

    /// 采样并写入快照的对应部分
    fn sample_into(&mut self, snap: &mut Snapshot);
}

/// 当前时间（Unix 毫秒）
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 采集驱动：依次调用所有启用的源，任一源 panic 不影响其它源。
pub fn collect_all(sources: &mut [Box<dyn MetricSource>]) -> Snapshot {
    let mut snap = Snapshot {
        timestamp_ms: now_ms(),
        ..Snapshot::default()
    };
    for source in sources.iter_mut() {
        if !source.enabled() {
            continue;
        }
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            source.sample_into(&mut snap)
        }));
        if res.is_err() {
            // 独立异常捕获：标记传感器降级（若该源是 hwmon）或忽略
            if source.name() == "hwmon" {
                snap.sensors.degraded = true;
            }
        }
    }
    snap
}

/// 1 MB 对应的字节数（1024 进制，即 1 MiB），与 `human_bytes()` 一致。
pub const BYTES_PER_MB: f64 = (1 << 20) as f64;

/// 1 GB 对应的字节数（1024 进制，即 1 GiB）。
///
/// Win10 任务管理器的内存/Swap 容量按 1024 进制计算但标签写 "GB"，
/// 与 `human_bytes()` 一致；不得使用十进制 1e9，否则 16 GiB 内存会
/// 被显示成 16.8 GB，与同页「总容量」自相矛盾。
pub const BYTES_PER_GB: f64 = (1 << 30) as f64;

/// 字节数的人类可读格式（1024 进制，Win10 风格）
pub fn human_bytes(bytes: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{} {}", v as u64, UNITS[i])
    } else {
        format!("{:.1} {}", v, UNITS[i])
    }
}

/// 速率的人类可读格式
pub fn human_bps(bps: f64) -> String {
    format!("{}/s", human_bytes(bps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_human_bytes() {
        assert_eq!(human_bytes(512.0), "512 B");
        assert_eq!(human_bytes(2048.0), "2.0 KB");
        assert_eq!(human_bytes(1536.0 * 1024.0), "1.5 MB");
        assert_eq!(human_bytes(3.2 * 1024.0 * 1024.0 * 1024.0), "3.2 GB");
        // Win10 内存口径：16 GiB 硬件扣保留后约 15.6 GiB，应显示 15.6 GB 而非 16.8 GB
        let mem_total = 15.6 * BYTES_PER_GB;
        assert_eq!(human_bytes(mem_total), format!("{:.1} GB", mem_total / BYTES_PER_GB));
    }

    #[test]
    fn test_collect_all_isolates_panics() {
        struct Good;
        struct Bad;
        impl MetricSource for Good {
            fn name(&self) -> &'static str {
                "good"
            }
            fn enabled(&self) -> bool {
                true
            }
            fn sample_into(&mut self, snap: &mut Snapshot) {
                snap.cpu.overall = CoreUsage {
                    user: 10.0,
                    kernel: 5.0,
                    total: 15.0,
                };
            }
        }
        impl MetricSource for Bad {
            fn name(&self) -> &'static str {
                "hwmon"
            }
            fn enabled(&self) -> bool {
                true
            }
            fn sample_into(&mut self, _snap: &mut Snapshot) {
                panic!("boom");
            }
        }
        let mut sources: Vec<Box<dyn MetricSource>> = vec![Box::new(Good), Box::new(Bad)];
        let snap = collect_all(&mut sources);
        assert!((snap.cpu.overall.total - 15.0).abs() < 1e-6);
        assert!(snap.sensors.degraded);
    }
}
