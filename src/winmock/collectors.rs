//! Windows 外观预览用模拟采集层（仅 `cfg(windows)` 编译）。
//!
//! 不读取任何真实系统数据：按固定节奏生成平滑变化的 CPU / 内存 / 磁盘 /
//! 网络 / GPU / 进程 / 温度快照，使界面在 Win10 本机上能呈现与真机接近的
//! 动态效果，供对照原生任务管理器打磨外观。Linux 正式构建不使用本文件。

use crate::core::metric::*;

/// GPU 信息（字段与 Linux `collectors::gpu::GpuInfo` 保持一致）
pub mod gpu {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum GpuVendor {
        #[default]
        Unknown,
        Zhaoxin,
        Intel,
        Amd,
        Nvidia,
    }

    #[derive(Debug, Clone, Default)]
    pub struct GpuInfo {
        pub name: String,
        pub vendor: GpuVendor,
        pub utilization: Option<f32>,
        pub mem_used_mb: Option<f64>,
        pub mem_total_mb: Option<f64>,
        pub temp_c: Option<f32>,
        pub freq_mhz: Option<u32>,
        pub fan_pct: Option<f32>,
        pub driver_version: Option<String>,
        pub firmware_version: Option<String>,
        pub mem_type: Option<String>,
        pub available: bool,
    }
}

/// 服务页模拟数据
pub mod services {
    use crate::i18n::t;

    #[derive(Debug, Clone)]
    pub struct ServiceRow {
        pub name: String,
        pub description: String,
        pub active: String,
        pub sub: String,
        pub pid: Option<u32>,
    }

    impl ServiceRow {
        pub fn status_text(&self) -> &'static str {
            if self.active == "active" && self.sub != "exited" {
                t("正在运行", "Running")
            } else if self.active == "active" {
                t("已加载", "Loaded")
            } else {
                t("已停止", "Stopped")
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ServiceAction {
        Start,
        Stop,
        Restart,
    }

    impl ServiceAction {
        pub fn verb(self) -> &'static str {
            match self {
                ServiceAction::Start => "start",
                ServiceAction::Stop => "stop",
                ServiceAction::Restart => "restart",
            }
        }
    }

    pub fn systemd_available() -> bool {
        false
    }

    pub fn list_services() -> Vec<ServiceRow> {
        Vec::new()
    }

    impl ServiceAction {
        pub fn exec(self, _unit: &str) -> bool {
            false
        }
    }
}

/// 用户页模拟数据
pub mod users {
    use std::collections::HashMap;

    #[derive(Debug, Clone)]
    pub struct UserSession {
        pub user: String,
        pub tty: String,
        pub login_time: String,
        pub pid: Option<u32>,
        pub from: String,
    }

    pub fn list_sessions() -> Vec<UserSession> {
        vec![UserSession {
            user: "john".into(),
            tty: "tty7".into(),
            login_time: "2026-12-26 08:12".into(),
            pid: Some(1420),
            from: "(:0)".into(),
        }]
    }

    pub fn uid_to_name() -> HashMap<u32, String> {
        let mut m = HashMap::new();
        m.insert(1000, "john".to_string());
        m.insert(0, "root".to_string());
        m
    }
}

/// 历史页模拟数据
pub mod history {
    use crate::core::metric::Snapshot;

    #[derive(Debug, Clone, Copy)]
    pub struct HistPoint {
        pub ts_ms: u64,
        pub cpu: f32,
        pub mem_gb: f32,
        pub rx_bps: f64,
        pub tx_bps: f64,
    }

    pub struct HistoryStore;

    impl HistoryStore {
        pub fn append_summary(&self, _snap: &Snapshot) {}
    }

    pub fn store() -> &'static HistoryStore {
        static S: HistoryStore = HistoryStore;
        &S
    }

    pub fn read_recent(_days: u32) -> Vec<HistPoint> {
        Vec::new()
    }
}

/// 轻量确定性伪随机（xorshift），保证预览画面稳定可复现
fn rnd(seed: u64) -> f32 {
    let mut x = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    (x % 10_000) as f32 / 10_000.0
}

/// 平滑波形：几个不同周期的正弦叠加 + 小幅抖动
fn wave(t: f32, phase: f32, base: f32, amp: f32) -> f32 {
    let s = (t * 0.21 + phase).sin() * 0.55
        + (t * 0.57 + phase * 1.7).sin() * 0.3
        + (t * 1.31 + phase * 0.6).sin() * 0.15;
    base + amp * s
}

#[derive(Default)]
pub struct MockCollector {
    tick: u64,
}

impl MockCollector {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MetricSource for MockCollector {
    fn name(&self) -> &'static str {
        "mock"
    }

    fn enabled(&self) -> bool {
        true
    }

    fn sample_into(&mut self, snap: &mut Snapshot) {
        self.tick += 1;
        let t = self.tick as f32;
        let jitter = |k: u64| (rnd(self.tick * 31 + k) - 0.5) * 2.0;

        // ---- CPU：8 逻辑核 ----
        let cores = 8usize;
        let mut core_usages = Vec::with_capacity(cores);
        let mut freqs = Vec::with_capacity(cores);
        for i in 0..cores {
            let total = (wave(t, i as f32 * 0.9, 26.0 + i as f32 * 2.0, 18.0) + jitter(i as u64 + 1) * 3.0)
                .clamp(1.0, 99.0);
            let kernel = (total * (0.18 + 0.08 * (t * 0.13 + i as f32).sin())).clamp(0.0, total);
            core_usages.push(CoreUsage {
                user: total - kernel,
                kernel,
                total,
            });
            freqs.push(Some(2600.0 + (t * 0.35 + i as f32 * 0.4).sin() * 320.0 + jitter(i as u64 + 40) * 40.0));
        }
        let avg = core_usages.iter().map(|c| c.total).sum::<f32>() / cores as f32;
        let avg_k = core_usages.iter().map(|c| c.kernel).sum::<f32>() / cores as f32;
        snap.cpu.overall = CoreUsage {
            user: avg - avg_k,
            kernel: avg_k,
            total: avg,
        };
        snap.cpu.cores = core_usages;
        snap.cpu.freqs_mhz = freqs;
        snap.cpu.process_count = 213;
        snap.cpu.thread_count = 2486;
        snap.cpu.fd_count = 48_210;
        snap.cpu.model = "Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz".into();
        snap.cpu.max_speed_mhz = Some(3400.0);
        snap.cpu.physical_cores = 4;
        snap.cpu.virtualization = true;
        snap.cpu.virt_type = "Intel VT-x".into();
        snap.cpu.is_vm = false;
        snap.cpu.base_speed_mhz = Some(1800.0);
        snap.cpu.cpufreq_driver = "intel_pstate".into();
        snap.cpu.cpufreq_governor = "powersave".into();
        snap.cpu.l1_cache_kb = Some(256);
        snap.cpu.l2_cache_kb = Some(1024);
        snap.cpu.l3_cache_kb = Some(6144);
        snap.cpu.sockets = 1;
        snap.cpu.arch = "x64".into();

        // ---- 内存：15.9 GB（1024 进制，对齐真机 Win10 显示），约 48% 已用 ----
        let total_mem: u64 = (15.9 * BYTES_PER_GB) as u64;
        let used_frac = 0.48 + (t * 0.03).sin() * 0.015;
        snap.memory.total_bytes = total_mem;
        snap.memory.available_bytes = (total_mem as f64 * (1.0 - used_frac as f64)) as u64;
        snap.memory.swap_total_bytes = (2.0 * BYTES_PER_GB) as u64;
        snap.memory.swap_free_bytes = 1_720_000_000;
        snap.memory.swap_cached_bytes = 60_000_000;
        snap.memory.cached_bytes = 4_260_000_000;
        snap.memory.committed_as_bytes = 9_800_000_000;
        snap.memory.commit_limit_bytes = 19_000_000_000;
        snap.memory.paged_pool_bytes = 920_000_000;
        snap.memory.nonpaged_pool_bytes = 410_000_000;
        snap.memory.speed_mhz = Some(2400);
        snap.memory.slots = Some((2, 2));
        snap.memory.form_factor = "SODIMM".into();
        snap.memory.installed_bytes = Some(16_000_000_000);

        // ---- 磁盘：SSD 系统盘 + HDD 数据盘 ----
        let d0_act = (wave(t, 1.3, 4.0, 5.0)).clamp(0.0, 100.0);
        let d1_act = (wave(t, 4.1, 1.0, 2.0)).clamp(0.0, 100.0);
        snap.disks = vec![
            DiskSnapshot {
                name: "nvme0n1".into(),
                label: crate::i18n::t("磁盘 0 (C: D:)", "Disk 0 (C: D:)").into(),
                kind: "SSD".into(),
                model: "Samsung SSD 970 EVO 500GB".into(),
                serial: "S466NX0M123456".into(),
                interface: "NVMe".into(),
                total_bytes: 512_000_000_000,
                read_bps: (d0_act as f64) * 180_000.0 + 40_000.0,
                write_bps: (d0_act as f64) * 90_000.0 + 12_000.0,
                activity_pct: d0_act,
                is_system: true,
                filesystem: "NTFS".into(),
                used_bytes: 212_000_000_000,
                free_bytes: 262_000_000_000,
                page_file: "C:\\pagefile.sys".into(),
                temp_c: Some(38.0),
            },
            DiskSnapshot {
                name: "sda".into(),
                label: crate::i18n::t("磁盘 1 (E:)", "Disk 1 (E:)").into(),
                kind: "HDD".into(),
                model: "ST1000DM010-2EP102".into(),
                serial: "Z9A1B2C3".into(),
                interface: "SATA".into(),
                total_bytes: 1_000_000_000_000,
                read_bps: (d1_act as f64) * 120_000.0,
                write_bps: (d1_act as f64) * 60_000.0,
                activity_pct: d1_act,
                is_system: false,
                filesystem: "NTFS".into(),
                used_bytes: 512_000_000_000,
                free_bytes: 419_000_000_000,
                page_file: String::new(),
                temp_c: Some(34.0),
            },
        ];

        // ---- 网络：以太网（突发流量）----
        let burst = if (t as u64 / 7) % 4 == 0 { 6.0 } else { 1.0 };
        snap.network = NetworkSnapshot {
            rx_bps: (wave(t, 2.2, 40_000.0, 30_000.0).max(0.0) as f64) * burst,
            tx_bps: (wave(t, 3.3, 12_000.0, 10_000.0).max(0.0) as f64) * burst,
            iface: "vEthernet (Default Switch)".into(),
            link_mbps: Some(1000.0),
            mtu: Some(1500),
            operstate: "up".into(),
            ipv4: "192.168.137.1".into(),
            ipv6: "fe80::a1b2:c3d4:e5f6:1".into(),
            conn_type: crate::i18n::t("以太网", "Ethernet").into(),
            ssid: String::new(),
            mac: "00-15-5D-01-02-03".into(),
            nic_name: "Hyper-V Virtual Ethernet Adapter".into(),
            wifi_freq: String::new(),
        };

        // ---- GPU ----
        let gpu_util = wave(t, 0.7, 8.0, 7.0).clamp(0.0, 100.0);
        snap.gpus = vec![gpu::GpuInfo {
            name: "NVIDIA GeForce 610M".into(),
            vendor: gpu::GpuVendor::Nvidia,
            utilization: Some(gpu_util),
            mem_used_mb: Some(280.0 + (t * 0.2).sin() as f64 * 40.0),
            mem_total_mb: Some(2048.0),
            temp_c: Some(46.0 + (t * 0.1).sin() * 3.0),
            freq_mhz: Some(900),
            fan_pct: Some(30.0 + (t * 0.08).sin() * 6.0),
            driver_version: Some("23.21.13.9135".into()),
            firmware_version: None,
            mem_type: Some("GDDR3".into()),
            available: true,
        }];

        // ---- 运行时长 ----
        snap.uptime_secs = 4.0 * 86400.0 + 19.0 * 3600.0 + 22.0 * 60.0 + 59.0 + t as f64;

        // ---- 进程 ----
        snap.processes = mock_processes(t);

        // ---- 温度：8 核 ----
        let mut points = Vec::new();
        for i in 0..cores {
            points.push(MetricPoint {
                id: format!("hwmon{i}.zhaoxin_cputemp.temp1"),
                label: format!("Core {i}"),
                chip: "zhaoxin_cputemp".into(),
                kind: SensorKind::Temperature,
                value: (52.0 + i as f64 * 1.5 + (t * 0.08 + i as f32).sin() as f64 * 4.0),
                crit: Some(120.0),
                max: Some(100.0),
                placeholder: false,
            });
        }
        snap.sensors = SensorSnapshot {
            points,
            available: true,
            degraded: false,
        };
    }
}

fn mock_processes(t: f32) -> Vec<ProcessRow> {
    // (名称, pid, ppid, uid, CPU 基准%, 内存 MB, 磁盘 KB/s)
    type ProcSpec = (&'static str, u32, u32, Option<u32>, f32, u64, f64);
    const SPEC: &[ProcSpec] = &[
        // —— 应用（当前用户 uid 1000）——
        ("win10taskmon", 4210, 2380, Some(1000), 1.6, 32, 4.0),
        ("firefox", 5120, 2380, Some(1000), 9.5, 860, 120.0),
        ("chrome", 6044, 2380, Some(1000), 4.2, 520, 30.0),
        ("code", 7288, 2380, Some(1000), 2.8, 410, 60.0),
        ("gnome-terminal", 8012, 2380, Some(1000), 0.3, 46, 2.0),
        ("wechat", 8420, 2380, Some(1000), 0.9, 210, 8.0),
        ("dingtalk", 8890, 2380, Some(1000), 0.6, 180, 5.0),
        ("wps", 9120, 2380, Some(1000), 0.4, 150, 12.0),
        ("fcitx5", 2140, 1900, Some(1000), 0.1, 38, 0.0),
        ("nautilus", 2650, 1900, Some(1000), 0.2, 72, 0.0),
        // —— 后台进程（其他用户 / root）——
        ("Xorg", 1180, 1, Some(0), 1.9, 96, 0.0),
        ("ukui-panel", 1912, 1900, Some(0), 0.8, 84, 0.0),
        ("ukui-window-switch", 1930, 1900, Some(0), 0.2, 30, 0.0),
        ("systemd", 1, 0, Some(0), 0.1, 12, 0.0),
        ("systemd-journald", 412, 1, Some(0), 0.3, 28, 18.0),
        ("systemd-udevd", 520, 1, Some(0), 0.0, 10, 0.0),
        ("dbus-daemon", 690, 1, Some(0), 0.1, 8, 0.0),
        ("NetworkManager", 742, 1, Some(0), 0.2, 24, 0.0),
        ("pulseaudio", 1240, 1, Some(1000), 0.3, 22, 0.0),
        ("cupsd", 880, 1, Some(0), 0.0, 6, 0.0),
        ("polkitd", 905, 1, Some(0), 0.1, 14, 0.0),
        ("rsyslogd", 930, 1, Some(0), 0.1, 9, 1.0),
        ("crond", 960, 1, Some(0), 0.0, 4, 0.0),
        ("at-spi2-registryd", 1320, 1, Some(1000), 0.1, 12, 0.0),
        ("gvfsd", 1400, 1, Some(1000), 0.0, 14, 0.0),
        ("tracker-miner-fs", 1520, 1, Some(1000), 0.4, 58, 22.0),
        ("snapd", 990, 1, Some(0), 0.2, 42, 0.0),
        ("containerd", 1020, 1, Some(0), 0.3, 66, 0.0),
        ("dockerd", 1040, 1, Some(0), 0.5, 110, 10.0),
        ("sshd", 860, 1, Some(0), 0.0, 8, 0.0),
        // —— 系统进程（内核线程，ppid = 2）——
        ("kthreadd", 2, 0, None, 0.0, 0, 0.0),
        ("kworker/0:1", 36, 2, None, 0.0, 0, 0.0),
        ("kworker/1:2", 48, 2, None, 0.0, 0, 0.0),
        ("ksoftirqd/0", 12, 2, None, 0.1, 0, 0.0),
        ("migration/0", 8, 2, None, 0.0, 0, 0.0),
        ("rcu_sched", 10, 2, None, 0.1, 0, 0.0),
        ("kswapd0", 92, 2, None, 0.0, 0, 0.0),
        ("kcompactd0", 96, 2, None, 0.0, 0, 0.0),
        ("irq/16-rtc0", 142, 2, None, 0.0, 0, 0.0),
        ("kworker/u16:3", 210, 2, None, 0.0, 0, 0.0),
    ];
    SPEC.iter()
        .enumerate()
        .map(|(i, &(name, pid, ppid, uid, cpu, mem_mb, disk_kb))| {
            let k = i as u64;
            let factor = 0.72 + 0.55 * rnd((t as u64).wrapping_mul(97) + k * 13);
            let cpu_now = if cpu <= 0.0 {
                0.0
            } else {
                (cpu * factor + (rnd((t as u64).wrapping_mul(53) + k) - 0.5) * 0.3).max(0.0)
            };
            ProcessRow {
                pid,
                name: name.to_string(),
                ppid,
                uid,
                cpu: cpu_now,
                memory_bytes: mem_mb * 1024 * 1024,
                disk_bps: if disk_kb > 0.0 {
                    disk_kb * 1024.0 * (0.5 + rnd((t as u64).wrapping_mul(41) + k) as f64)
                } else {
                    0.0
                },
            }
        })
        .collect()
}

/// 组装采集源（预览仅一个模拟源）
pub fn build_sources(_enable_hwmon: bool) -> Vec<Box<dyn MetricSource>> {
    vec![Box::new(MockCollector::new())]
}
