//! 集成冒烟测试：在真实 Linux 环境运行采集器与核心流程。
//!
//! 这些测试只依赖标准 Linux 接口（/proc、/sys），任何 Linux 均可运行；
//! 无传感器的机器会自动跳过传感器断言。

use win10taskmon::collectors::hwmon::scan_points_from_root;
use win10taskmon::collectors::{build_sources, ProcStatCollector};
use win10taskmon::core::metric::{collect_all, MetricSource, Snapshot};
use win10taskmon::core::ring::{stats_of, RingBuffer};
use win10taskmon::ui::process::natural_cmp;

fn sample_twice(collector: &mut ProcStatCollector) -> (Snapshot, Snapshot) {
    let mut s1 = Snapshot::default();
    collector.sample_into(&mut s1);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let mut s2 = Snapshot::default();
    collector.sample_into(&mut s2);
    (s1, s2)
}

#[test]
fn proc_stat_real_sample_is_sane() {
    let mut collector = ProcStatCollector::new();
    let (first, second) = sample_twice(&mut collector);

    // 首轮：建立基线（占用率默认 0），但结构数据必须有效
    assert!(!second.cpu.cores.is_empty(), "至少应识别到一个逻辑处理器");
    assert!(
        second.memory.total_bytes > 0,
        "/proc/meminfo 应可读且 MemTotal > 0"
    );
    assert!(second.cpu.process_count > 0, "进程列表不应为空");
    // 时间戳由驱动层 collect_all 盖戳（见 collect_all_drives_all_sources）

    // 第二轮：差分可用
    let o = second.cpu.overall;
    assert!(
        (0.0..=100.5).contains(&o.total),
        "总体占用率应在 0–100%：{}",
        o.total
    );
    assert!((0.0..=100.5).contains(&o.user));
    assert!((0.0..=100.5).contains(&o.kernel));
    for (i, c) in second.cpu.cores.iter().enumerate() {
        assert!(
            (0.0..=100.5).contains(&c.total),
            "CPU{i} 占用率越界: {}",
            c.total
        );
    }
    // 进程 CPU 与 Win10 口径等价（整机满载 = 100%，占满 1 核 = 100/N%）：
    // 单进程不应超过 100%，所有进程之和与整机利用率同量级不会放大 N 倍
    let proc_cpu_sum: f32 = second.processes.iter().map(|p| p.cpu).sum();
    assert!(
        second.processes.iter().all(|p| (0.0..=100.0).contains(&p.cpu)),
        "单进程 CPU 应落在 0–100%（Win10 全机归一化口径）"
    );
    assert!(
        proc_cpu_sum <= 105.0,
        "进程 CPU 之和不应超过整机满载：{}（整体 {}）",
        proc_cpu_sum,
        o.total
    );
    let _ = first;
}

#[test]
fn collect_all_drives_all_sources() {
    let mut sources = build_sources(true);
    let snap = collect_all(&mut sources);
    assert!(snap.timestamp_ms > 0);
    assert!(!snap.cpu.cores.is_empty());
}

#[test]
fn hwmon_real_scan_if_present() {
    let points = scan_points_from_root(std::path::Path::new("/"));
    if points.is_empty() {
        // 无传感器的机器：跳过（不失败）
        println!("本机无可读传感器，跳过断言");
        return;
    }
    for p in &points {
        assert!(p.value.is_finite(), "{} 值应为有限数: {}", p.id, p.value);
        if p.kind == win10taskmon::core::metric::SensorKind::Temperature && !p.placeholder {
            assert!(
                (-100.0..=250.0).contains(&p.value),
                "{} 温度越界: {} °C",
                p.id,
                p.value
            );
        }
    }
}

#[test]
fn ring_buffer_window_semantics() {
    let mut rb: RingBuffer<f32> = RingBuffer::with_capacity(60);
    for i in 0..100 {
        rb.push(i as f32);
    }
    assert_eq!(rb.len(), 60);
    let v = rb.to_vec();
    assert_eq!(v.first(), Some(&40.0));
    assert_eq!(v.last(), Some(&99.0));
}

#[test]
fn stats_of_window() {
    let mut rb: RingBuffer<f64> = RingBuffer::with_capacity(10);
    for i in 1..=10 {
        rb.push(i as f64);
    }
    let s = stats_of(rb.iter().copied()).unwrap();
    assert_eq!(s.min, 1.0);
    assert_eq!(s.max, 10.0);
    assert_eq!(s.avg, 5.5);
}

#[test]
fn natural_sort_process_names() {
    let mut names = vec!["proc10", "proc2", "chrome", "proc1"];
    names.sort_by(|a, b| natural_cmp(a, b));
    assert_eq!(names, vec!["chrome", "proc1", "proc2", "proc10"]);
}

#[test]
fn config_defaults_are_conservative() {
    let cfg = win10taskmon::config::Config::default();
    assert_eq!(cfg.sample_interval_ms, 1000);
    assert_eq!(cfg.window_points, 60);
    assert!(cfg.enable_hwmon);
    assert!(!cfg.proc_tree, "进程页默认不显示进程树");
    assert_eq!(cfg.startup_page, "processes", "打开时默认页面为进程页");
    assert!((cfg.high_temp_threshold - 90.0).abs() < 1e-9);
}

