//! 单核死循环独占检测与进程归因（核心逻辑跨平台可单测）。
//!
//! 报警目标：某个（极少数）逻辑核被一个进程长时间 100% 死循环独占。
//! 明确排除正常高负荷场景：
//! - 多核并行编译/渲染/编码：大量核心同时 ≥90%，或整机利用率 >60%，
//!   这类场景直接不计入死循环持续时长；
//! - 短时突发峰值：需连续满足全部条件达 30 秒才触发；
//! - 进程归因：满 30 秒后不直接猜进程，而是由后台线程对目标逻辑核上的线程做
//!   约 0.6s 双采样（/proc/<pid>/task/<tid>/stat 的 utime+stime 差分），
//!   实测哪个进程/线程真正吃掉了该核 CPU（不阻塞 UI 线程），再触发告警。

use crate::core::metric::ProcessRow;
use std::collections::HashMap;

/// 单核持续满载触发阈值（%）
const CORE_HIGH_PCT: f32 = 95.0;
/// 判定“其它核也在忙”的次高阈值（%），用于统计同时热核数
const PEER_HOT_PCT: f32 = 90.0;
/// 迟滞恢复阈值（%）：核心降到该值以下持续 5s 后解除锁存，可再次报警
const CORE_RECOVER_PCT: f32 = 85.0;
/// 整机总体利用率上限（%）：超过该值视为正常全局高负载，不报
const MAX_OVERALL_PCT: f32 = 60.0;
/// 解除锁存所需的连续低温秒数（毫秒）
const RECOVER_HOLD_MS: u64 = 5_000;
/// 单次时间步长上限（毫秒）：防止休眠唤醒后一次性累加数小时时长
const MAX_STEP_MS: u64 = 3_000;
/// 归因采样结果有效时长（毫秒）
pub const ATTR_CACHE_TTL_MS: u64 = 20_000;

#[derive(Debug, Clone, PartialEq)]
pub struct SpinAlert {
    pub core: usize,
    pub seconds: u64,
    pub pid: Option<u32>,
    pub proc_name: String,
    /// 进程占全机 CPU 百分比（整机口径），归因实测时仅作参考
    pub proc_cpu: f32,
    /// 线程采样实测该进程占用该核的百分比（0-100，% of 单核）；未实测为 None
    pub measured_core_pct: Option<f32>,
    /// 最活跃线程 TID
    pub top_tid: Option<u32>,
    /// 该进程在该核上活跃（>10% 单核）的线程数
    pub threads_on_core: usize,
}

/// 进程归因结果（某核心上主占用户进程）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CoreAttribution {
    pub pid: Option<u32>,
    pub proc_name: String,
    /// 该进程在该核上的实测占用百分比（% of 1 core）
    pub core_pct: f32,
    pub top_tid: Option<u32>,
    pub threads_on_core: usize,
}

/// `CoreSpinMonitor::update` 的输出：触发的告警 + 需要启动后台线程归因的核
#[derive(Debug, Default)]
pub struct SpinStep {
    pub alerts: Vec<SpinAlert>,
    pub need_attribution: Vec<usize>,
}

/// 单核死循环监视器状态机
#[derive(Debug)]
pub struct CoreSpinMonitor {
    /// 触发所需连续时长（毫秒），默认 30_000（30 秒）
    pub sustain_ms: u64,
    streak_ms: Vec<u64>,
    cool_ms: Vec<u64>,
    latched: Vec<bool>,
    last_ms: Option<u64>,
}

impl Default for CoreSpinMonitor {
    fn default() -> Self {
        Self::new(30_000)
    }
}

impl CoreSpinMonitor {
    pub fn new(sustain_ms: u64) -> Self {
        Self {
            sustain_ms,
            streak_ms: Vec::new(),
            cool_ms: Vec::new(),
            latched: Vec::new(),
            last_ms: None,
        }
    }

    /// 清空全部历史状态（开关关闭时调用）
    pub fn reset(&mut self) {
        self.streak_ms.clear();
        self.cool_ms.clear();
        self.latched.clear();
        self.last_ms = None;
    }

    /// 每采样周期调用一次。
    /// `attr`：core 索引 → (完成时间戳 ms, 线程采样归因结果)，未过期才采用。
    pub fn update(
        &mut self,
        core_pct: &[f32],
        overall_pct: f32,
        procs: &[ProcessRow],
        own_pid: u32,
        now_ms: u64,
        attr: &HashMap<usize, (u64, CoreAttribution)>,
    ) -> SpinStep {
        let mut out = SpinStep::default();
        let n = core_pct.len();
        if n == 0 {
            return out;
        }
        let dt = self
            .last_ms
            .map(|last| now_ms.saturating_sub(last).min(MAX_STEP_MS))
            .unwrap_or(1000)
            .max(1);
        self.last_ms = Some(now_ms);

        self.streak_ms.resize(n, 0);
        self.cool_ms.resize(n, 0);
        self.latched.resize(n, false);

        // 正常高负荷判定：同时热核过多（>2 且超过总核数 25%）或整机占用 >60%
        let hot_cores = core_pct.iter().filter(|v| **v >= PEER_HOT_PCT).count();
        let env_high_load =
            overall_pct > MAX_OVERALL_PCT || hot_cores > 2 || hot_cores * 4 > n;

        // 兜底候选进程（仅当线程归因未测到明确单进程时回退使用）
        let share = 100.0 / n as f32;
        let band_lo = share * 0.6;
        let band_hi = share * 2.2;
        let candidate = procs
            .iter()
            .filter(|p| {
                p.pid != own_pid
                    && p.name != "win10taskmon"
                    && p.cpu >= band_lo
                    && p.cpu <= band_hi
            })
            .max_by(|a, b| a.cpu.partial_cmp(&b.cpu).unwrap_or(std::cmp::Ordering::Equal));

        for i in 0..n {
            let c = core_pct[i];
            if c < CORE_RECOVER_PCT {
                self.cool_ms[i] += dt;
                if self.cool_ms[i] >= RECOVER_HOLD_MS {
                    self.latched[i] = false;
                }
            } else {
                self.cool_ms[i] = 0;
            }

            // 注意：满时长但仍在等线程归因结果的核，streak 保持不清零，
            // 归因缓存到达后的下一 tick 即可立即触发告警
            let spin_like = !env_high_load && c >= CORE_HIGH_PCT;
            if spin_like {
                self.streak_ms[i] += dt;
            } else {
                self.streak_ms[i] = 0;
            }

            if self.streak_ms[i] >= self.sustain_ms && !self.latched[i] {
                let fresh_attr = attr
                    .get(&i)
                    .filter(|(ts, _)| now_ms.saturating_sub(*ts) <= ATTR_CACHE_TTL_MS);
                let Some((_, ca)) = fresh_attr else {
                    out.need_attribution.push(i);
                    continue;
                };

                self.latched[i] = true;
                self.streak_ms[i] = 0;
                let seconds = (self.sustain_ms / 1000).max(1);
                if ca.pid.is_some() {
                    out.alerts.push(SpinAlert {
                        core: i,
                        seconds,
                        pid: ca.pid,
                        proc_name: ca.proc_name.clone(),
                        proc_cpu: ca.core_pct * share / 100.0,
                        measured_core_pct: Some(ca.core_pct),
                        top_tid: ca.top_tid,
                        threads_on_core: ca.threads_on_core,
                    });
                } else if let Some(cand) = candidate {
                    out.alerts.push(SpinAlert {
                        core: i,
                        seconds,
                        pid: Some(cand.pid),
                        proc_name: cand.name.clone(),
                        proc_cpu: cand.cpu,
                        measured_core_pct: None,
                        top_tid: None,
                        threads_on_core: 0,
                    });
                }
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// 线程级双采样归因（纯聚合逻辑跨平台可测；/proc 读取仅 Linux）
// ---------------------------------------------------------------------------

/// 单线程时间点采样：(pid, tid, cpu_id, utime+stime jiffies)
pub type ThreadTick = (u32, u32, usize, u64);

/// 解析 `/proc/<pid>/task/<tid>/stat`：返回 (utime+stime jiffies, processor cpu id)。
/// 字段位置：')' 之后第 0 个 token 是第 3 字段 state，
/// utime 为第 14 字段（index 11），stime 第 15（index 12），processor 第 39（index 36）。
pub fn parse_stat_ticks_cpu(content: &str) -> Option<(u64, usize)> {
    let close = content.rfind(')')?;
    let toks: Vec<&str> = content[close + 1..].split_whitespace().collect();
    let utime: u64 = toks.get(11)?.parse().ok()?;
    let stime: u64 = toks.get(12)?.parse().ok()?;
    let cpu: usize = toks.get(36)?.parse().ok()?;
    Some((utime + stime, cpu))
}

/// 纯聚合：对比两次采样，计算 `target_cpu` 上各用户进程的 jiffies 增量并选出主占进程。
/// `names` 仅包含用户进程（cmdline 非空、已排除自身），内核线程不在其中自然被忽略。
pub fn attribute_from_samples(
    s1: &[ThreadTick],
    s2: &[ThreadTick],
    target_cpu: usize,
    own_pid: u32,
    names: &HashMap<u32, String>,
    hz: u64,
    window_secs: f64,
) -> CoreAttribution {
    let mut j2: HashMap<(u32, u32), u64> = HashMap::with_capacity(s2.len());
    for &(pid, tid, _, j) in s2 {
        j2.insert((pid, tid), j);
    }

    // pid -> (total_dj, top_tid, top_tid_dj, active_thread_count)
    let mut per_proc: HashMap<u32, (u64, u32, u64, usize)> = HashMap::new();
    let denom = (hz as f64 * window_secs).max(1.0);

    for &(pid, tid, cpu, j1) in s1 {
        if cpu != target_cpu || pid == own_pid {
            continue;
        }
        if !names.contains_key(&pid) {
            continue; // 内核线程或采样期间已退出的进程
        }
        let Some(&j2v) = j2.get(&(pid, tid)) else {
            continue;
        };
        let dj = j2v.saturating_sub(j1);
        if dj == 0 {
            continue;
        }
        let entry = per_proc.entry(pid).or_insert((0, tid, 0, 0));
        entry.0 += dj;
        if dj > entry.2 {
            entry.2 = dj;
            entry.1 = tid;
        }
        let thread_pct = dj as f64 / denom * 100.0;
        if thread_pct >= 10.0 {
            entry.3 += 1;
        }
    }

    let best = per_proc
        .into_iter()
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then(a.0.cmp(&b.0)));
    let Some((pid, (total_dj, top_tid, _top_dj, active_n))) = best else {
        return CoreAttribution::default();
    };
    let core_pct = (total_dj as f64 / denom * 100.0) as f32;
    // 若最占进程连单核的 40% 都不到，说明是多进程分摊或内核中断占用，不强行归因
    if core_pct < 40.0 {
        return CoreAttribution::default();
    }
    CoreAttribution {
        pid: Some(pid),
        proc_name: names.get(&pid).cloned().unwrap_or_default(),
        core_pct,
        top_tid: Some(top_tid),
        threads_on_core: active_n.max(1),
    }
}

/// Linux：后台线程执行（内部 sleep ~600ms，勿在 UI 线程直接调用）。
/// 采样两次目标核上的线程 jiffies，返回实测主占进程归因。
#[cfg(target_os = "linux")]
pub fn measure_core_attribution(target_cpu: usize, own_pid: u32) -> CoreAttribution {
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    let hz: u64 = if hz > 0 { hz as u64 } else { 100 };

    let t0 = std::time::Instant::now();
    let (s1, names) = sample_threads_on_core(target_cpu, own_pid);
    std::thread::sleep(std::time::Duration::from_millis(600));
    let (s2, _names2) = sample_threads_on_core(target_cpu, own_pid);
    let window = t0.elapsed().as_secs_f64().max(0.2);

    attribute_from_samples(&s1, &s2, target_cpu, own_pid, &names, hz, window)
}

#[cfg(not(target_os = "linux"))]
pub fn measure_core_attribution(_target_cpu: usize, _own_pid: u32) -> CoreAttribution {
    CoreAttribution::default()
}

#[cfg(target_os = "linux")]
fn sample_threads_on_core(target_cpu: usize, own_pid: u32) -> (Vec<ThreadTick>, HashMap<u32, String>) {
    let mut out = Vec::new();
    let mut names = HashMap::new();
    let Ok(procs) = std::fs::read_dir("/proc") else {
        return (out, names);
    };
    for entry in procs.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else { continue };
        let Ok(pid) = name_str.parse::<u32>() else { continue };
        if pid == own_pid {
            continue;
        }
        // 只保留有 cmdline 的用户进程（排除 kthreadd/kworker 等内核线程）
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        if cmdline.iter().all(|b| *b == 0) {
            continue;
        }
        let Ok(task_dir) = std::fs::read_dir(entry.path().join("task")) else {
            continue;
        };
        let mut proc_hit = false;
        for t in task_dir.flatten() {
            let tid: u32 = t.file_name().to_string_lossy().parse().unwrap_or(0);
            let Ok(stat) = std::fs::read_to_string(t.path().join("stat")) else {
                continue;
            };
            if let Some((jiffies, cpu)) = parse_stat_ticks_cpu(&stat) {
                if cpu == target_cpu {
                    out.push((pid, tid, cpu, jiffies));
                    proc_hit = true;
                }
            }
        }
        if proc_hit {
            let pname = std::fs::read_to_string(entry.path().join("comm"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| format!("pid {pid}"));
            names.insert(pid, pname);
        }
    }
    (out, names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, name: &str, cpu: f32) -> ProcessRow {
        ProcessRow {
            pid,
            name: name.to_string(),
            ppid: 1,
            uid: Some(1000),
            cpu,
            memory_bytes: 10_000_000,
            disk_bps: 0.0,
        }
    }

    fn empty_attr() -> HashMap<usize, (u64, CoreAttribution)> {
        HashMap::new()
    }

    fn run_secs(
        mon: &mut CoreSpinMonitor,
        secs: u64,
        cores: &[f32],
        overall: f32,
        procs: &[ProcessRow],
        start_ms: &mut u64,
        attr: &HashMap<usize, (u64, CoreAttribution)>,
    ) -> SpinStep {
        let mut out = SpinStep::default();
        for _ in 0..secs {
            *start_ms += 1000;
            let s = mon.update(cores, overall, procs, 9999, *start_ms, attr);
            out.alerts.extend(s.alerts);
            for c in s.need_attribution {
                if !out.need_attribution.contains(&c) {
                    out.need_attribution.push(c);
                }
            }
        }
        out
    }

    #[test]
    fn spin_requests_attribution_then_alerts_with_measured_thread() {
        let mut mon = CoreSpinMonitor::default();
        let mut t = 0;
        let cores = vec![100.0, 5.0, 3.0, 8.0, 4.0, 2.0, 6.0, 3.0];
        let procs = vec![proc(101, "runaway_loop", 12.6), proc(102, "idle_app", 1.0)];

        let early = run_secs(&mut mon, 20, &cores, 16.5, &procs, &mut t, &empty_attr());
        assert!(early.alerts.is_empty());
        assert!(early.need_attribution.is_empty());

        // 第 21~30 秒：满 30s 后请求归因，但归因未返回前不报警
        let wait = run_secs(&mut mon, 10, &cores, 16.5, &procs, &mut t, &empty_attr());
        assert!(wait.alerts.is_empty());
        assert_eq!(wait.need_attribution, vec![0]);

        // 后台线程归因结果到达：进程是 555（而非带宽猜测的 101），实测占该核 98.5%
        let mut attr = HashMap::new();
        attr.insert(
            0usize,
            (
                t + 1000,
                CoreAttribution {
                    pid: Some(555),
                    proc_name: "true_looper".into(),
                    core_pct: 98.5,
                    top_tid: Some(560),
                    threads_on_core: 1,
                },
            ),
        );
        let fired = mon.update(&cores, 16.5, &procs, 9999, t + 1000, &attr);
        assert_eq!(fired.alerts.len(), 1);
        let a = &fired.alerts[0];
        assert_eq!(a.pid, Some(555), "应优先采用线程级实测归因的 PID，而非猜测值");
        assert_eq!(a.top_tid, Some(560));
        assert_eq!(a.measured_core_pct, Some(98.5));
        assert_eq!(a.threads_on_core, 1);

        // 锁存期内不再触发、也不再重复请求归因
        let again = run_secs(&mut mon, 60, &cores, 16.5, &procs, &mut t, &empty_attr());
        assert!(again.alerts.is_empty());
        assert!(again.need_attribution.is_empty());
    }

    #[test]
    fn excludes_normal_all_core_full_load() {
        let mut mon = CoreSpinMonitor::default();
        let mut t = 0;
        let cores = vec![100.0; 8];
        let procs = vec![proc(201, "blender", 92.0)];
        let out = run_secs(&mut mon, 120, &cores, 100.0, &procs, &mut t, &empty_attr());
        assert!(out.alerts.is_empty());
        assert!(out.need_attribution.is_empty(), "正常满载不应触发归因扫描");
    }

    #[test]
    fn excludes_multi_core_parallel_job_on_subset_of_cores() {
        let mut mon = CoreSpinMonitor::default();
        let mut t = 0;
        let cores = vec![99.0, 98.0, 99.0, 98.0, 3.0, 4.0, 5.0, 3.0];
        let procs = vec![proc(301, "video_encode", 48.0)];
        let out = run_secs(&mut mon, 90, &cores, 50.0, &procs, &mut t, &empty_attr());
        assert!(out.alerts.is_empty());
        assert!(out.need_attribution.is_empty(), "多线程高负荷不应请求归因");
    }

    #[test]
    fn excludes_short_bursts_and_rearms_after_recovery() {
        let mut mon = CoreSpinMonitor::default();
        let mut t = 0;
        let procs = vec![proc(101, "worker", 12.5)];
        let hot = vec![100.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0, 4.0];
        let cool = vec![10.0; 8];
        let mut attr = HashMap::new();

        for _ in 0..3 {
            let s = run_secs(&mut mon, 10, &hot, 17.0, &procs, &mut t, &attr);
            assert!(s.alerts.is_empty());
            run_secs(&mut mon, 2, &cool, 10.0, &procs, &mut t, &attr);
        }
        // 第一次满 30s 触发归因请求，填入归因后触发一次告警
        let s1 = run_secs(&mut mon, 30, &hot, 17.0, &procs, &mut t, &attr);
        assert_eq!(s1.need_attribution, vec![0]);
        t += 1000;
        attr.insert(
            0,
            (
                t,
                CoreAttribution {
                    pid: Some(101),
                    proc_name: "worker".into(),
                    core_pct: 99.0,
                    top_tid: Some(101),
                    threads_on_core: 1,
                },
            ),
        );
        assert_eq!(mon.update(&hot, 17.0, &procs, 9999, t, &attr).alerts.len(), 1);

        // 短暂 1s 低温未满足 5s 迟滞 → 不重复报警
        run_secs(&mut mon, 1, &cool, 10.0, &procs, &mut t, &empty_attr());
        t += 1000;
        assert!(mon.update(&hot, 17.0, &procs, 9999, t, &empty_attr()).need_attribution.is_empty());

        // 充分恢复后再持续满载 30s → 新一轮归因请求
        run_secs(&mut mon, 5, &cool, 10.0, &procs, &mut t, &empty_attr());
        let s2 = run_secs(&mut mon, 30, &hot, 17.0, &procs, &mut t, &empty_attr());
        assert_eq!(s2.need_attribution, vec![0]);
    }

    #[test]
    fn fallback_candidate_when_attribution_finds_no_single_process() {
        let mut mon = CoreSpinMonitor::default();
        let mut t = 0;
        let cores = vec![100.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0, 3.0];
        let procs = vec![proc(101, "loop_proc", 12.5)];
        run_secs(&mut mon, 30, &cores, 15.0, &procs, &mut t, &empty_attr());
        // 归因测得非单一进程（pid None），回退到启发式候选
        let mut attr = HashMap::new();
        t += 1000;
        attr.insert(0, (t, CoreAttribution::default()));
        let fired = mon.update(&cores, 15.0, &procs, 9999, t, &attr);
        assert_eq!(fired.alerts.len(), 1);
        assert_eq!(fired.alerts[0].pid, Some(101));
        assert_eq!(fired.alerts[0].measured_core_pct, None);
    }

    #[test]
    fn parse_stat_handles_spaces_and_parens_in_comm() {
        // 构造 52 字段 stat：字段 1 pid, 2 comm（含空格和括号）, 3 state ...
        let mut s = String::from("1234 (my (weird) prog) S");
        // state 是第 3 字段（')' 后第 0 个 token），补到第 52 字段
        let mut fields = Vec::new();
        for i in 4..=52 {
            let v = match i {
                14 => "150".to_string(), // utime
                15 => "50".to_string(),  // stime
                39 => "7".to_string(),   // processor
                _ => "0".to_string(),
            };
            let _ = i;
            fields.push(v);
        }
        s.push(' ');
        s.push_str(&fields.join(" "));
        assert_eq!(parse_stat_ticks_cpu(&s), Some((200, 7)));
        assert_eq!(parse_stat_ticks_cpu("garbage"), None);
    }

    #[test]
    fn aggregate_attributes_correct_pid_and_skips_kernel_and_other_cores() {
        let mut names = HashMap::new();
        names.insert(101u32, "app_one".to_string());
        names.insert(102u32, "multi_thread".to_string());
        // core 3 上：pid 101 的一个线程在 2s 窗口内用了 190 ticks（95%），
        // pid 102 有两个线程各占 40 ticks；内核线程 pid 9 用了 200 ticks 但不在 names
        let s1 = vec![
            (101, 1001, 3, 1000),
            (102, 2001, 3, 500),
            (102, 2002, 3, 600),
            (9, 9, 3, 800),       // 内核线程忽略
            (101, 1002, 4, 0),    // 别的核忽略
        ];
        let s2 = vec![
            (101, 1001, 3, 1190),
            (102, 2001, 3, 540),
            (102, 2002, 3, 640),
            (9, 9, 3, 1000),
            (101, 1002, 4, 180),
        ];
        let ca = attribute_from_samples(&s1, &s2, 3, 9999, &names, 100, 2.0);
        assert_eq!(ca.pid, Some(101));
        assert_eq!(ca.proc_name, "app_one");
        assert!((ca.core_pct - 95.0).abs() < 0.1);
        assert_eq!(ca.top_tid, Some(1001));
        assert_eq!(ca.threads_on_core, 1);
    }
}
