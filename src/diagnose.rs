//! `win10taskmon diagnose`：只读诊断子命令（M3，独立于主进程）。
//!
//! 红线：本子命令只读输出，绝不执行 modprobe / sensors-detect / rdmsr；
//! MSR 直读与模块加载仅给出提示，由用户自行决定并在授权前提下手动执行。

use crate::collectors::hwmon;
use crate::collectors::proc_stat::ProcStatCollector;
use crate::core::metric::{MetricPoint, MetricSource};

pub fn run() {
    println!("== win10taskmon 诊断（只读，不修改任何内核状态）==\n");

    let cpu_vendor = print_cpu_identity();
    print_kernel_config(cpu_vendor.clone());
    print_hwmon();
    print_thermal();
    print_lockdown_and_msr();
    print_toolchain();
    print_proc_summary();
    print_hints(cpu_vendor);
}

/// 返回 CPU 厂商字符串（用于条件化提示；非 x86 返回 None）
fn print_cpu_identity() -> Option<String> {
    println!("[CPU 身份]");
    match std::fs::read_to_string("/proc/cpuinfo") {
        Ok(text) => {
            let mut vendor = None;
            let mut family = None;
            let mut model = None;
            let mut name = None;
            for line in text.lines() {
                if line.starts_with("vendor_id") {
                    vendor = line.split(':').nth(1).map(|s| s.trim().to_string());
                } else if line.starts_with("cpu family") {
                    family = line.split(':').nth(1).map(|s| s.trim().to_string());
                } else if line.starts_with("\tmodel\t") || line.starts_with("model\t") {
                    model = line.split(':').nth(1).map(|s| s.trim().to_string());
                } else if line.starts_with("model name") {
                    name = line.split(':').nth(1).map(|s| s.trim().to_string());
                }
            }
            println!(
                "  vendor={}  family={}  model={}  name={}",
                vendor.as_deref().unwrap_or("?"),
                family.as_deref().unwrap_or("?"),
                model.as_deref().unwrap_or("?"),
                name.as_deref().unwrap_or("?")
            );
            if let Some(f) = family.as_deref() {
                if f == "7" {
                    println!("  → Family 7（兆芯/Centaur 系），主线 coretemp 硬性不匹配（仅 Intel Family 6）");
                }
            }
            println!();
            vendor
        }
        Err(e) => {
            println!("  读取 /proc/cpuinfo 失败: {e}");
            println!();
            None
        }
    }
}

fn print_kernel_config(cpu_vendor: Option<String>) {
    println!("[内核与配置]");
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "?".to_string());
    println!("  内核版本: {release}");

    let config_path = format!("/boot/config-{release}");
    match std::fs::read_to_string(&config_path) {
        Ok(text) => {
            let vendor = cpu_vendor.unwrap_or_default();
            let keys: &[&str] = if vendor.contains("CentaurHauls")
                || vendor.contains("  Shanghai  ")
                || vendor.contains("Zhaoxin")
            {
                &["CONFIG_SENSORS_ZHAOXIN_CPUTEMP", "CONFIG_THERMAL_HWMON"]
            } else if vendor.contains("AuthenticAMD") || vendor.contains("HygonGenuine") {
                &["CONFIG_SENSORS_K10TEMP", "CONFIG_THERMAL_HWMON"]
            } else if vendor.contains("GenuineIntel") {
                &[
                    "CONFIG_SENSORS_CORETEMP",
                    "CONFIG_THERMAL_HWMON",
                    "CONFIG_X86_PKG_TEMP_THERMAL",
                ]
            } else {
                &["CONFIG_THERMAL_HWMON"]
            };
            for key in keys {
                let found = text
                    .lines()
                    .find(|l| l.starts_with(&format!("{key}=")))
                    .map(|l| l.to_string());
                match found {
                    Some(line) => println!("  {line}"),
                    None => println!("  {key} 未在内核配置中出现（未编入）"),
                }
            }
        }
        Err(_) => println!("  无法读取 {config_path}（可能无权限或文件不存在）"),
    }
    println!();
}

fn print_hwmon() {
    println!("[/sys/class/hwmon 传感器]");
    let points = hwmon::scan_points_from_root(std::path::Path::new("/"));
    if points.is_empty() {
        println!("  （无可读传感器）");
    } else {
        let mut last_chip = String::new();
        for p in &points {
            if p.chip != last_chip {
                println!("  芯片 [{}]:", p.chip);
                last_chip = p.chip.clone();
            }
            println!("    {}", format_point(p));
        }
        println!("  共 {} 个指标点", points.len());
    }
    println!();
}

fn print_thermal() {
    println!("[/sys/class/thermal 热区]");
    let mut found = false;
    if let Ok(entries) = std::fs::read_dir("/sys/class/thermal") {
        let mut zones: Vec<String> = entries
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_string_lossy().into_owned().into())
            .filter(|n| n.starts_with("thermal_zone"))
            .collect();
        zones.sort();
        for z in zones {
            let t = std::fs::read_to_string(format!("/sys/class/thermal/{z}/type"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            let v = std::fs::read_to_string(format!("/sys/class/thermal/{z}/temp"))
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            found = true;
            let note = if v == "25000" || v == "27000" {
                "  ← 疑似固件占位假值"
            } else {
                ""
            };
            println!("  {z}: type={t} temp={} m°C{note}", v);
        }
    }
    if !found {
        println!("  （无 thermal_zone——ACPI 未导出热区；温度走 hwmon 即可）");
    }
    println!();
}

fn print_lockdown_and_msr() {
    println!("[安全态与 MSR]");
    match std::fs::read_to_string("/sys/kernel/security/lockdown") {
        Ok(s) => println!("  lockdown: {}", s.trim()),
        Err(_) => println!("  lockdown 接口不存在（/sys/kernel/security/lockdown 未挂载或未启用）"),
    }
    let msr_dev = std::path::Path::new("/dev/cpu/0/msr");
    if msr_dev.exists() {
        println!("  /dev/cpu/0/msr 存在（msr 模块已加载）");
    } else {
        println!("  /dev/cpu/0/msr 不存在（msr 模块未加载；如需直读 MSR 0x1423，须 root 手动 modprobe msr）");
    }
    println!();
}

fn print_toolchain() {
    println!("[工具可用性]");
    for tool in ["sensors", "sensors-detect", "rdmsr", "notify-send"] {
        let found = find_in_path(tool);
        println!("  {:<14} {}", tool, if found { "可用" } else { "未找到" });
    }
    println!();
}

fn print_hints(cpu_vendor: Option<String>) {
    println!("[提示]（本程序不代为执行任何内核态操作）");
    let vendor = cpu_vendor.unwrap_or_default();
    let is_zhaoxin = vendor.contains("CentaurHauls")
        || vendor.contains("  Shanghai  ")
        || vendor.contains("Zhaoxin");

    if is_zhaoxin {
        println!("  1. CPU 温度（兆芯平台）：若上方 hwmon 列表出现 zhaoxin_cputemp，每核温度可直接读取；");
        println!("     该驱动读私有 MSR 0x1423（EAX 低 24 位 / 1000 = °C，直接摄氏温度值，非 Intel 0x19C 的 TjMax 差值）。");
        println!("     主线内核不含此驱动（openEuler/openKylin/deepin 等下游内核才有）；主线 coretemp 对兆芯硬性无效。");
    } else if vendor.contains("AuthenticAMD") || vendor.contains("HygonGenuine") {
        println!("  1. CPU 温度（AMD/海光平台）：主线 k10temp 通常开箱即用（注意 Tctl 为非物理温度标度）。");
    } else if vendor.contains("GenuineIntel") {
        println!("  1. CPU 温度（Intel 平台）：主线 coretemp 通常开箱即用。");
    } else {
        println!("  1. CPU 温度：取决于内核是否含对应 hwmon 驱动；ARM/龙芯等平台多走 ACPI thermal 或厂商驱动，");
        println!("     以本清单实测为准，不要按通用教程推断。");
    }
    println!("  2. 风扇/电压：需 root 手动运行 sensors-detect 扫描 Super-I/O（nct6775/it87 等），");
    println!("     加载发行版已签名模块后重扫本清单。猜错驱动存在风扇控制风险，请谨慎。");
    println!("  3. MSR 直读（排障用，临时）：root 下 `modprobe msr && rdmsr -p 0 0x1423`，");
    println!("     用完 `rmmod msr`。Secure Boot + lockdown 开启时 /dev/cpu/*/msr 会被阻断。");
    println!("  4. 上述操作仅限自有或授权设备，并经单位信息化管理部门许可。");
    println!();
}

fn format_point(p: &MetricPoint) -> String {
    let crit = p
        .crit
        .map(|c| format!(" crit={}{}", c, p.kind.unit()))
        .unwrap_or_default();
    let note = if p.placeholder {
        "  ← 占位假值"
    } else {
        ""
    };
    format!(
        "{:<12} {:>10.1} {}{crit}{note}",
        p.label,
        p.value,
        p.kind.unit()
    )
}

fn find_in_path(tool: &str) -> bool {
    let Ok(path) = std::env::var("PATH") else {
        return false;
    };
    path.split(':').any(|dir| {
        let p = std::path::Path::new(dir).join(tool);
        p.is_file()
    })
}

/// 供集成验证：采集两轮 proc_stat 并打印摘要（diagnose 子命令使用）
pub fn print_proc_summary() {
    let mut collector = ProcStatCollector::new();
    let mut snap = crate::core::metric::Snapshot::default();
    collector.sample_into(&mut snap);
    // 间隔 1.1s 再采一轮以获得差分
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut snap2 = crate::core::metric::Snapshot::default();
    collector.sample_into(&mut snap2);
    println!(
        "[进程采样] 进程数={} CPU 总占用={:.1}%（user {:.1}% / kernel {:.1}%）",
        snap2.processes.len(),
        snap2.cpu.overall.total,
        snap2.cpu.overall.user,
        snap2.cpu.overall.kernel
    );
    println!();
}
