//! X11 剪贴板监控线程：采集 + Super+V 热键 + 粘回 selection owner。
//!
//! 单线程单 X 连接完成三类职责（事件分发不竞争）：
//! 1. 采集：轮询 CLIPBOARD selection owner，变更时 convert_selection
//!    抓 TARGETS → 选优（UTF8_STRING 文本 / image/png 图片）→ 读属性
//!    （含 INCR 增量传输）；FNV 去重后经 store 落盘；
//! 2. 热键：grab Mod4+V（含大小写/数字/滚动锁 8 种组合），KeyPress 时
//!    呼出/关闭 clipboard_panel 进程（pidfile 判活）；
//! 3. 粘回：面板点击条目后经 paste_cmd.json 通知本线程 → 读 blob →
//!    set_selection_owner 接管 CLIPBOARD（应答 SelectionRequest 提供
//!    原格式数据）→ XTest 直连 libXtst 向焦点窗口注入 Ctrl+V。
//!    （不依赖 xdotool，对标 Python 版 winv 的 x11.inject_ctrl_v）
//!
//! 不依赖 xclip（本机未安装），剪贴板协议全程 x11rb 实现。

use super::{paste_cmd_path, ClipKind};
use crate::clipboard::xtest::XTest;
use crate::taskbar::runtime_dir;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, *};
use x11rb::rust_connection::RustConnection;

/// 线程运行标志（防重复启动）
static MONITOR_RUNNING: AtomicBool = AtomicBool::new(false);
/// 停机标志（设置后线程在下一轮退出）
static MONITOR_STOP: AtomicBool = AtomicBool::new(false);

/// 启动监控线程（幂等：已在运行则忽略）。无 X 环境时线程自行退出。
pub fn start() {
    if MONITOR_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    super::apply_startup_policy();
    MONITOR_STOP.store(false, Ordering::SeqCst);
    std::thread::Builder::new()
        .name("clipboard-monitor".into())
        .spawn(run)
        .ok();
}

/// 停止监控线程（下一轮循环生效，<150ms）
pub fn stop() {
    MONITOR_STOP.store(true, Ordering::SeqCst);
    MONITOR_RUNNING.store(false, Ordering::SeqCst);
}

// ---------------- 面板进程管理（热键与主程序选项共用） ----------------

/// 拉起 clipboard_panel（可执行文件与主程序同目录；开发态 target/debug 同理）。
/// 单实例由面板自身 pidfile 保证，重复启动无副作用。
pub fn spawn_panel() {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };
    let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    for name in super::panel_exe_names() {
        let path = dir.join(name);
        if path.exists() {
            let _ = std::process::Command::new(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            return;
        }
    }
    let _ = std::process::Command::new("win10taskmon-clipboard-panel")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// 关闭 clipboard_panel：读 pidfile、校验进程名后 SIGTERM（防 pid 复用误杀）
pub fn stop_panel() {
    let pid_path = runtime_dir().join("clipboard_panel.pid");
    if let Ok(s) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = s.trim().parse::<i32>() {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim().starts_with("clipboard_panel")
                || comm.trim().starts_with("win10taskmon-clipboard")
            {
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
}

fn panel_alive() -> bool {
    let pid_path = runtime_dir().join("clipboard_panel.pid");
    if let Ok(s) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = s.trim().parse::<i32>() {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim().starts_with("clipboard_panel")
                || comm.trim().starts_with("win10taskmon-clipboard")
            {
                // 僵尸态（Z）：已退出但父进程未收尸，comm 仍在 —— 视为不存活，
                // 否则热键永远走 stop 分支，面板无法再次呼出
                if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                    // stat 格式：pid (comm) state ...；comm 可能含空格，取最后一个 ')' 之后
                    if let Some(state) = stat.rsplit(')').next().map(str::trim)
                    {
                        if state.starts_with('Z') {
                            return false;
                        }
                    }
                }
                return true;
            }
        }
    }
    false
}

/// 收割已退出的子进程（面板由本进程 spawn，SIGTERM 后若不 waitpid
/// 会变成僵尸，占用 pid 且干扰 panel_alive 判活）。每轮循环调用，
/// WNOHANG 无子进程可收时立即返回。
/// 返回是否有子进程被收割——粘回等待面板退出时，可作为即时触发信号，
/// 避免固定轮询粒度造成的额外延迟。
fn reap_children() -> bool {
    unsafe {
        let mut any = false;
        while libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) > 0 {
            any = true;
        }
        any
    }
}

/// 热键行为：面板在 → 关闭；不在 → 呼出
fn toggle_panel() {
    if panel_alive() {
        stop_panel();
    } else {
        spawn_panel();
    }
}

// ---------------- 主循环 ----------------

const POLL_MS: u64 = 120;
/// 粘回活跃期的短轮询粒度：面板退出事件驱动下，用更细粒度降低等待抖动
const POLL_MS_PASTE: u64 = 20;
/// owner 轮询周期（时间驱动 ≈0.6s，避免 socket/事件唤醒加速采集节奏）
const OWNER_POLL_MS: u64 = 600;
/// 主动内容轮询周期（每 N 次 owner 检查无条件 convert TARGETS 抓一次内容，
/// 按内容 hash 去重；N=5 时约 3s 一次）。同一窗口连续复制（如浏览器里
/// 多次 Ctrl+C、UKUI 剪贴板代理窗口）时 owner 不变，仅靠 owner 变化触发
/// 会漏采新内容。
const CONTENT_POLL_ROUNDS: u32 = 5;

/// 抓取中的状态
struct Capture {
    kind: ClipKind,
    /// INCR 增量传输进行中（true = 后续走 PropertyNotify 分段读）
    incr: bool,
    buf: Vec<u8>,
}

/// 粘回触发状态机：接管所有权后，等面板进程退出、焦点回位，再注入 Ctrl+V。
///
/// 旧实现用固定 400ms 盲等，但所有权登记是同步的（实测 +1ms 即完成），
/// 真正需要的只是「面板进程退出 + X 服务器把焦点切回目标窗口」。固定延时
/// 在面板快速退出的场景下是纯空等，叠加 120ms 轮询粒度后粘贴整体被拖到
/// 约 480ms。改为按事件推进：先等面板退出，再做短焦点稳定，典型耗时约
/// 120ms；最坏情况（面板迟迟不退出）仍不超过原 400ms 上限。
enum PastePhase {
    /// 等待面板进程退出（面板写完命令文件后立即 process::exit）
    WaitingPanel,
    /// 面板已退出，等待焦点切回目标窗口（短稳定期）
    Settling,
    /// 已注入，待清除
    Done,
}

/// 粘回触发计时：状态机 + 阶段起点。注入完成后即清空，与 serving 解耦。
struct PasteTrigger {
    phase: PastePhase,
    since: Instant,
}

/// 等待面板退出的上限：超过后强制进入稳定期，避免面板异常时永久卡住
const PASTE_PANEL_WAIT_MS: u64 = 300;
/// 面板退出后的焦点稳定期：对齐参考实现 cliphistd.py 的 60ms 注入前延迟
const PASTE_SETTLE_MS: u64 = 60;
/// 面板退出判定的最小保护期：给 X 服务器处理焦点切换起步的时间
const PASTE_PANEL_MIN_MS: u64 = 25;

/// 临时诊断：环境变量 W10TM_CLIP_DEBUG=1 时打印粘回链路各阶段耗时
fn dbg_clip(msg: &str) {
    if std::env::var_os("W10TM_CLIP_DEBUG").is_some() {
        let ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        eprintln!("[clip-dbg] {msg} @ {ms}ms");
    }
}

/// 我们作为 CLIPBOARD owner 期间持续提供的粘回数据。
///
/// 关键：X11 的 SelectionRequest 是异步的 —— Ctrl+V 注入之后，目标窗口
/// 才发 convert_selection / SelectionRequest 来取数据。因此数据必须保留到
/// 收到 SelectionClear（别的客户端接管了 CLIPBOARD）为止，绝不能随注入一并
/// 清除，否则 on_selection_request 拿到 None 直接返回、不发 SelectionNotify，
/// 请求方会永久阻塞等待剪贴板传输（表现为"粘贴不上屏 + 应用假死"）。
struct ServingPaste {
    data: Vec<u8>,
    kind: ClipKind,
}

/// 粘回所有权守护：某些环境（如微信 Qt 的 "Qt Selection Owner"、UKUI 剪贴板
/// 管理器）会在我们 set_selection_owner 后立刻抢回 CLIPBOARD，抢走后往往应答
/// 空数据，导致 Ctrl+V 粘不上屏。在粘回窗口期（1.5s）内被抢走时有限次夺回，
/// 保证目标窗口发 SelectionRequest 时 owner 仍是我们；超出窗口期则视为用户
/// 主动复制了别的内容，正常释放 serving。
struct OwnershipGuard {
    since: Instant,
    reclaims: u8,
}

/// 粘回窗口期时长：覆盖 400ms 注入延时 + 目标窗口请求应答时间
const OWNERSHIP_WINDOW_MS: u64 = 1500;
/// 最多夺回次数，防止与其他剪贴板管理器陷入无限争夺循环
const OWNERSHIP_MAX_RECLAIMS: u8 = 10;

fn run() {
    // XTest 注入器（直连 libXtst，不依赖 xdotool）
    let xtest = XTest::new();

    let Ok((conn, screen_idx)) = x11rb::connect(None) else {
        // 无 X 环境（纯 Wayland 会话等）：静默退出，开关状态复位
        MONITOR_RUNNING.store(false, Ordering::SeqCst);
        return;
    };
    let conn = conn;
    let screen = &conn.setup().roots[screen_idx];
    let root = screen.root;

    // 1x1 隐身窗口：selection owner / 热键事件 / INCR 属性通知的载体
    let Ok(win) = conn.generate_id() else { return };
    if conn
        .create_window(
            0, // depth：与 parent 一致的默认深度
            win,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_OUTPUT,
            screen.root_visual,
            &CreateWindowAux::new()
                .event_mask(EventMask::KEY_PRESS | EventMask::PROPERTY_CHANGE),
        )
        .is_err()
    {
        return;
    }
    let _ = conn.flush();

    let atom = |name: &[u8]| -> u32 {
        conn.intern_atom(false, name)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| r.atom)
            .unwrap_or(x11rb::NONE)
    };
    let a_clipboard = atom(b"CLIPBOARD");
    let a_targets = atom(b"TARGETS");
    let a_utf8 = atom(b"UTF8_STRING");
    let a_string = atom(b"STRING");
    let a_text = atom(b"TEXT");
    let a_png = atom(b"image/png");
    let a_uri = atom(b"text/uri-list");
    let a_wm_class = atom(b"WM_CLASS");
    let a_incr = atom(b"INCR");
    let a_timestamp = atom(b"TIMESTAMP");
    let a_prop = atom(b"W10TM_CLIP_DATA");
    if a_clipboard == x11rb::NONE || a_targets == x11rb::NONE || a_utf8 == x11rb::NONE {
        MONITOR_RUNNING.store(false, Ordering::SeqCst);
        return;
    }

    // 全局热键（默认 Super+V，可由 clipboard_hotkey 配置；大小写/数字/滚动锁 8 组合全 grab）；
    // ModMask 为 x11rb 新式 bitmask 包装，支持与 u16 的 | 运算。
    // grab 冲突（如 UKUI 自带剪贴板先占）是异步 X 错误，必须 check 才能
    // 观测到；失败时打日志便于排查"热键无响应"
    let hotkey_text = crate::config::Config::load().clipboard_hotkey;
    let (hotkey_mod, hotkey_char) = parse_hotkey(&hotkey_text).unwrap_or((0x40, 'v'));
    let keycode_v = find_keycode(&conn, root, hotkey_char);
    match keycode_v {
        Some(kc) => {
            let mut grabbed = 0usize;
            for &lock in &[0u16, 0x02] {
                for &num in &[0u16, 0x10] {
                    for &scroll in &[0u16, 0x80] {
                        let mask = ModMask::from(hotkey_mod) | lock | num | scroll;
                        let cookie =
                            conn.grab_key(false, root, mask, kc, GrabMode::ASYNC, GrabMode::ASYNC);
                        let _ = conn.flush();
                        let res: Result<(), String> = match cookie {
                            Ok(c) => c.check().map_err(|e| format!("{e}")),
                            Err(e) => Err(format!("{e}")),
                        };
                        match res {
                            Ok(()) => grabbed += 1,
                            Err(err) => eprintln!(
                                "[clipboard] {hotkey_text} grab {:#06x} 失败: {err}（可能被其他客户端占用）",
                                u16::from(mask)
                            ),
                        }
                    }
                }
            }
            if grabbed == 0 {
                eprintln!("[clipboard] {hotkey_text} 全部 grab 失败，热键不可用");
            }
        }
        None => eprintln!("[clipboard] 未找到 {hotkey_char} 键码，{hotkey_text} 热键不可用"),
    }
    let _ = conn.flush();

    // 粘回即时通知 socket：面板点击后直接发包，poll 立即唤醒，消除文件轮询延迟
    let sock_path = super::paste_sock_path();
    let _ = std::fs::remove_file(&sock_path);
    let paste_sock = match UnixDatagram::bind(&sock_path) {
        Ok(s) => {
            let _ = s.set_nonblocking(true);
            Some(s)
        }
        Err(e) => {
            eprintln!("[clipboard] 粘回 socket 绑定失败: {e}（回退文件轮询）");
            None
        }
    };
    let x11_fd = conn.stream().as_raw_fd();
    let sock_fd = paste_sock.as_ref().map(|s| s.as_raw_fd());

    let mut last_owner: u32 = x11rb::NONE;
    let mut capture: Option<Capture> = None;
    let mut paste_trigger: Option<PasteTrigger> = None;
    let mut serving: Option<ServingPaste> = None;
    let mut ownership: Option<OwnershipGuard> = None;
    let mut merge: Option<(u64, Instant)> = None;
    let mut content_round: u32 = 0;
    // 首轮立即采当前剪贴板；时间驱动，避免事件唤醒加速采集
    let mut last_owner_poll = Instant::now() - Duration::from_millis(OWNER_POLL_MS);
    let mut child_reap_pending = false; // 本轮回是否收割到子进程退出（粘回即时触发信号）
    // 呼出面板前记录的焦点窗口；粘回注入前显式 set_input_focus 恢复，
    // 对齐 Python 版 WinVController._saved_focus，避免焦点落空重试
    let mut saved_focus: Option<u32> = None;

    loop {
        if MONITOR_STOP.load(Ordering::SeqCst) {
            break;
        }

        // ---- 事件分发（KeyPress / SelectionNotify / SelectionRequest /
        //      SelectionClear / PropertyNotify）----
        loop {
            match conn.poll_for_event() {
                Ok(Some(ev)) => match ev {
                    Event::KeyPress(ev) => {
                        // 修饰键组合已在 state 中出现（锁键组合不影响判定）
                        if Some(ev.detail) == keycode_v
                            && (u16::from(ev.state) & hotkey_mod) == hotkey_mod
                        {
                            // 呼出面板前记录焦点窗口（此时焦点仍在目标应用），
                            // 供粘回注入前显式恢复，避免被动等 WM 切焦点导致落空
                            if !panel_alive() {
                                saved_focus = conn
                                    .get_input_focus()
                                    .ok()
                                    .and_then(|c| c.reply().ok())
                                    .map(|r| r.focus)
                                    .filter(|&f| f != x11rb::NONE && f != 1);
                                dbg_clip(&format!("saved_focus={:?}", saved_focus));
                            }
                            toggle_panel();
                        }
                    }
                    Event::SelectionNotify(ev) if ev.requestor == win => {
                        on_selection_notify(
                            &conn,
                            win,
                            ev,
                            a_utf8,
                            a_string,
                            a_text,
                            a_png,
                            a_uri,
                            a_incr,
                            a_prop,
                            &mut capture,
                            &mut merge,
                        );
                    }
                    Event::SelectionRequest(ev) => {
                        on_selection_request(
                            &conn,
                            ev,
                            a_clipboard,
                            a_targets,
                            a_utf8,
                            a_string,
                            a_text,
                            a_png,
                            a_uri,
                            a_timestamp,
                            &serving,
                        );
                    }
                    // 所有权被抢：粘回窗口期内（微信 Qt / UKUI 剪贴板管理器抢回）
                    // 有限次夺回，保证 Ctrl+V 到达时 CLIPBOARD 仍由我们应答；
                    // 超出窗口期说明用户复制了别的内容，正常释放 serving。
                    Event::SelectionClear(_) => {
                        let reclaim = ownership.as_ref().map(|g| {
                            g.since.elapsed() < Duration::from_millis(OWNERSHIP_WINDOW_MS)
                                && g.reclaims < OWNERSHIP_MAX_RECLAIMS
                        }).unwrap_or(false);
                        if reclaim {
                            if let Some(g) = ownership.as_mut() {
                                g.reclaims = g.reclaims.saturating_add(1);
                            }
                            let _ = conn.set_selection_owner(win, a_clipboard, x11rb::CURRENT_TIME);
                            let _ = conn.flush();
                        } else {
                            serving = None;
                            paste_trigger = None;
                            ownership = None;
                        }
                    }
                    Event::PropertyNotify(ev) if ev.window == win => {
                        if let Some(cap) = capture.as_mut() {
                            if cap.incr
                                && ev.atom == a_prop
                                && ev.state == Property::NEW_VALUE
                            {
                                read_incr_chunk(&conn, win, a_prop, cap, &mut merge);
                            }
                        }
                    }
                    _ => {}
                },
                Ok(None) => break,
                Err(_) => break,
            }
        }

        // ---- owner 轮询采集 + 主动内容轮询（时间驱动 ≈600ms）----
        if last_owner_poll.elapsed() >= Duration::from_millis(OWNER_POLL_MS) {
            last_owner_poll = Instant::now();
            if let Some(reply) = conn
                .get_selection_owner(a_clipboard)
                .ok()
                .and_then(|c| c.reply().ok())
            {
                let owner = reply.owner;
                if owner != win && owner != x11rb::NONE {
                    let changed = owner != last_owner;
                    // owner 变化 → 立即抓取；同一 owner 连续复制时按固定周期
                    // 主动抓取（内容 hash 去重兜底），避免漏采新内容。
                    let mut want = changed;
                    if !want {
                        content_round += 1;
                        if content_round >= CONTENT_POLL_ROUNDS {
                            content_round = 0;
                            want = true;
                        }
                    }
                    if want {
                        // 原版 exclude_apps：来源应用 WM_CLASS 子串命中则不采集
                        let excluded = {
                            let cfg = crate::config::Config::load();
                            let list: Vec<String> = cfg
                                .clipboard_exclude_apps
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_lowercase)
                                .collect();
                            if list.is_empty() {
                                false
                            } else {
                                query_wm_class(&conn, owner, a_wm_class)
                                    .map(|cls| cls.to_lowercase())
                                    .map(|cls| list.iter().any(|x| cls.contains(x.as_str())))
                                    .unwrap_or(false)
                            }
                        };
                        if excluded {
                            last_owner = owner;
                        } else {
                            last_owner = owner;
                            // 先问 TARGETS，再按目标抓内容
                            let _ = conn.convert_selection(
                                win,
                                a_clipboard,
                                a_targets,
                                a_prop,
                                x11rb::CURRENT_TIME,
                            );
                            let _ = conn.flush();
                        }
                    }
                }
            }
        }

        // ---- 粘回延时触发（面板退出事件驱动 + 短稳定期）----
        // 借鉴 UKUI cliphistd.py：事件驱动计时而非固定轮询，注入前主动确认
        // 面板已退出。reap_children 收割到面板退出是天然即时信号，避免
        // 被 120ms 轮询粒度拖慢；面板退出后做短稳定期（对齐参考实现的
        // 60ms 注入前延迟），整体延迟由约 240ms 降至约 130ms 以内。
        if let Some(p) = paste_trigger.as_ref() {
            match p.phase {
                PastePhase::WaitingPanel => {
                    // 面板写完命令文件后立即 process::exit；收割到其退出即
                    // 可推进，不必空等固定时长。
                    let panel_exited = !panel_alive() || child_reap_pending;
                    if panel_exited && p.since.elapsed() >= Duration::from_millis(PASTE_PANEL_MIN_MS) {
                        if let Some(t) = paste_trigger.as_mut() {
                            t.phase = PastePhase::Settling;
                            t.since = Instant::now();
                        }
                    } else if p.since.elapsed() >= Duration::from_millis(PASTE_PANEL_WAIT_MS) {
                        // 面板迟迟不退出：不再等待，强制进入稳定期
                        if let Some(t) = paste_trigger.as_mut() {
                            t.phase = PastePhase::Settling;
                            t.since = Instant::now();
                        }
                    }
                }
                PastePhase::Settling => {
                    if p.since.elapsed() >= Duration::from_millis(PASTE_SETTLE_MS) {
                        // 显式恢复焦点到呼出面板前的目标窗口（对齐 Python 版
                        // set_focus_window(saved_focus)），避免被动等 WM 切焦点
                        // 导致 Ctrl+V 打进「任务管理器」等错误窗口而落空。
                        if let Some(focus) = saved_focus {
                            let _ = conn.set_input_focus(
                                InputFocus::POINTER_ROOT,
                                focus,
                                x11rb::CURRENT_TIME,
                            );
                            let _ = conn.flush();
                            dbg_clip(&format!("set_input_focus={focus:#x}"));
                        }
                        dbg_clip("inject ctrl+v start");
                        if let Some(ref xt) = xtest {
                            xt.inject_ctrl_v();
                        } else {
                            // XTest 不可用，fallback xdotool
                            let _ = std::process::Command::new("xdotool")
                                .args(["key", "--clearmodifiers", "ctrl+v"])
                                .status();
                        }
                        dbg_clip("inject ctrl+v done");
                        if let Some(t) = paste_trigger.as_mut() {
                            t.phase = PastePhase::Done;
                        }
                    }
                }
                PastePhase::Done => {
                    paste_trigger = None;
                }
            }
        }

        // ---- 面板粘回命令（socket 即时通知优先，文件回退）----
        if paste_trigger.is_none() {
            let cmd = read_paste_sock(&paste_sock).or_else(read_paste_cmd);
            if let Some((id, kind)) = cmd {
                dbg_clip(&format!("read_paste_cmd ok id={id} kind={kind:?}"));
                if let Some(data) = super::read_blob(&id) {
                    // 接管 CLIPBOARD 所有权，后续 SelectionRequest 由我们持续应答
                    let _ = conn.set_selection_owner(win, a_clipboard, x11rb::CURRENT_TIME);
                    if conn.flush().is_ok() {
                        last_owner = win;
                        serving = Some(ServingPaste { data, kind });
                        let now = Instant::now();
                        paste_trigger = Some(PasteTrigger {
                            phase: PastePhase::WaitingPanel,
                            since: now,
                        });
                        ownership = Some(OwnershipGuard { since: now, reclaims: 0 });
                        dbg_clip("serving set + ownership taken");
                    }
                } else {
                    dbg_clip(&format!("read_blob missing id={id}"));
                }
            }
        }

        // 收割退出的面板进程，防僵尸堆积干扰判活；其退出是粘回的即时触发信号
        child_reap_pending = reap_children();

        // 用 poll 同时等待 X11 连接与粘回 socket：命令包/X 事件即时唤醒，
        // 消除 120ms 文件轮询量化；超时仅作 stop/状态机推进的兜底节拍。
        let timeout_ms = if paste_trigger.is_some() {
            POLL_MS_PASTE as i32
        } else {
            POLL_MS as i32
        };
        let mut pfds = vec![libc::pollfd {
            fd: x11_fd,
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(sfd) = sock_fd {
            pfds.push(libc::pollfd {
                fd: sfd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        unsafe {
            libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, timeout_ms);
        }
        // socket 可读时立即排空（下一轮开头即处理，避免等到 poll 超时）
    }
    // 释放热键 grab 由连接关闭自动完成
}

/// 解析热键字符串（如 "Super+V" / "Ctrl+Shift+V"）→ (X11 修饰键掩码, 主键字符)
/// 修饰键口径：Shift=0x01、Ctrl=0x04、Alt=0x08、Super=0x40
pub fn parse_hotkey(s: &str) -> Option<(u16, char)> {
    let mut mask = 0u16;
    let mut key = None;
    for part in s.split('+') {
        match part.trim().to_ascii_lowercase().as_str() {
            "super" | "meta" | "win" | "mod4" => mask |= 0x40,
            "ctrl" | "control" | "ctl" => mask |= 0x04,
            "alt" | "mod1" => mask |= 0x08,
            "shift" => mask |= 0x01,
            other => {
                let mut chs = other.chars();
                let c = chs.next()?;
                if chs.next().is_some() || !c.is_ascii_alphanumeric() {
                    return None;
                }
                key = Some(c.to_ascii_lowercase());
            }
        }
    }
    if mask == 0 {
        return None;
    }
    Some((mask, key?))
}

/// 查 keysym 对应的 keycode（'v' = 0x0076）
fn find_keycode(conn: &RustConnection, _root: u32, ch: char) -> Option<u8> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup.max_keycode - setup.min_keycode + 1;
    let reply = conn
        .get_keyboard_mapping(min, count)
        .ok()?
        .reply()
        .ok()?;
    let target = ch as u32;
    for (i, &ks) in reply.keysyms.iter().enumerate() {
        if ks == target {
            return Some(keycode_of_index(min, i, reply.keysyms_per_keycode));
        }
    }
    None
}

/// 由 keysym 扁平索引计算键码：keycode = min + index / per_keycode。
/// 独立成纯函数便于回归测试（索引 >255 时先除后转，避免 u8 截断溢出）。
pub(crate) fn keycode_of_index(min: u8, index: usize, per_keycode: u8) -> u8 {
    min + (index / per_keycode.max(1) as usize) as u8
}

/// TARGETS 应答后的目标择优：文本优先 UTF8_STRING，其次 image/png
fn pick_target(
    atoms: &[u32],
    a_utf8: u32,
    a_string: u32,
    a_text: u32,
    a_png: u32,
    a_uri: u32,
) -> Option<(u32, ClipKind)> {
    if atoms.contains(&a_utf8) {
        return Some((a_utf8, ClipKind::Text));
    }
    if atoms.contains(&a_string) || atoms.contains(&a_text) {
        return Some((a_string, ClipKind::Text));
    }
    if atoms.contains(&a_png) {
        return Some((a_png, ClipKind::Image));
    }
    if atoms.contains(&a_uri) {
        return Some((a_uri, ClipKind::File)); // File/Link 在读完后按内容细分
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn on_selection_notify(
    conn: &RustConnection,
    win: u32,
    ev: xproto::SelectionNotifyEvent,
    a_utf8: u32,
    a_string: u32,
    a_text: u32,
    a_png: u32,
    a_uri: u32,
    a_incr: u32,
    a_prop: u32,
    capture: &mut Option<Capture>,
    merge: &mut Option<(u64, Instant)>,
) {
    // 阶段 1：TARGETS 列表到达 → 择优并请求内容
    if capture.is_none() {
        if ev.property == x11rb::NONE {
            return; // 转换失败（owner 不支持）
        }
        if let Some(reply) = conn
            .get_property(false, win, ev.property, 0u32 /*AnyPropertyType*/, 0, 16_384)
            .ok()
            .and_then(|c| c.reply().ok())
        {
            // ANY = 0 (AnyPropertyType)；x11rb 用 GetPropertyReply
            let atoms: Vec<u32> = reply
                .value32()
                .map(|it| it.collect())
                .unwrap_or_default();
            if let Some((target, kind)) = pick_target(&atoms, a_utf8, a_string, a_text, a_png, a_uri) {
                *capture = Some(Capture {
                    kind,
                    incr: false,
                    buf: Vec::new(),
                });
                let _ = conn.convert_selection(win, ev.selection, target, a_prop, x11rb::CURRENT_TIME);
                let _ = conn.flush();
            }
        }
        return;
    }

    // 阶段 2：内容到达（一次取完或 INCR 起点）
    let Some(cap) = capture.as_mut() else { return };
    let Some(reply) = conn
        .get_property(false, win, a_prop, 0u32 /*AnyPropertyType*/, 0, u32::MAX / 4)
        .ok()
        .and_then(|c| c.reply().ok())
    else {
        *capture = None;
        return;
    };
    if reply.type_ == a_incr {
        // INCR 起点：值为总字节数（4 字节）；删属性后由 PropertyNotify 分段送来
        let _ = conn.delete_property(win, a_prop);
        cap.incr = true;
        cap.buf.clear();
        let _ = conn.flush();
        return;
    }
    // 非增量：一次性读全（bytes_after=0 时 value 即全部）
    let _ = conn.delete_property(win, a_prop);
    let data = reply.value;
    let kind = cap.kind;
    *capture = None;
    store_captured(kind, &data, merge);
}

/// INCR 分段：删读模式取一块；空块 = 传输结束
fn read_incr_chunk(
    conn: &RustConnection,
    win: u32,
    a_prop: u32,
    cap: &mut Capture,
    merge: &mut Option<(u64, Instant)>,
) {
    if let Some(reply) = conn
        .get_property(true, win, a_prop, 0u32 /*AnyPropertyType*/, 0, u32::MAX / 4)
        .ok()
        .and_then(|c| c.reply().ok())
    {
        if reply.value.is_empty() {
            let kind = cap.kind;
            let data = std::mem::take(&mut cap.buf);
            store_captured(kind, &data, merge);
        } else {
            cap.buf.extend_from_slice(&reply.value);
        }
    }
}

/// 入库（磁盘为准：面板的固定/删除操作不会被缓存覆盖）。
/// merge_ms 合并窗口与 privacy_mode 在此层判定（原版行为）。
fn store_captured(kind: ClipKind, data: &[u8], merge: &mut Option<(u64, Instant)>) {
    if data.is_empty() {
        return;
    }
    // 原版 privacy_mode：不记录任何历史
    let cfg = crate::config::Config::load();
    if cfg.clipboard_privacy {
        return;
    }
    // 原版 merge_ms：同内容 80ms 内重复复制 → duplicate，不刷新排序；
    // 主动轮询（约 3s 周期）会反复读到同一内容，故同内容在轮询窗口内
    // （POLL_DEDUP_MS）一律跳过，避免同一内容每轮被重新置顶/刷新时间。
    let hash = super::fnv1a(data);
    const POLL_DEDUP_MS: u64 = 8_000;
    if let Some((h, t)) = merge.as_ref() {
        if *h == hash && t.elapsed() <= std::time::Duration::from_millis(POLL_DEDUP_MS) {
            return;
        }
    }
    *merge = Some((hash, Instant::now()));
    let kind = if kind == ClipKind::File {
        // uri-list 按内容细分：单条 http(s)/www → 链接，否则文件
        super::classify_uri_list(data)
    } else {
        kind
    };
    let mut entries = super::load_entries();
    let _ = super::save_entry(kind, data, &mut entries);
}

/// 查 owner 窗口的 WM_CLASS（instance\0class\0）→ 返回 class 段；
/// 用于原版 exclude_apps 按来源应用排除
fn query_wm_class(conn: &RustConnection, owner: u32, a_wm_class: u32) -> Option<String> {
    let reply = conn
        .get_property(false, owner, a_wm_class, 0u32, 0, 256)
        .ok()?
        .reply()
        .ok()?;
    let parts: Vec<&str> = reply
        .value
        .split(|b| *b == 0)
        .filter_map(|b| std::str::from_utf8(b).ok())
        .filter(|s| !s.is_empty())
        .collect();
    parts.last().map(|s| (*s).to_string())
}

/// 应答 SelectionRequest（我们作为 selection owner 持续提供原格式数据）
#[allow(clippy::too_many_arguments)]
fn on_selection_request(
    conn: &RustConnection,
    ev: xproto::SelectionRequestEvent,
    a_clipboard: u32,
    a_targets: u32,
    a_utf8: u32,
    a_string: u32,
    a_text: u32,
    a_png: u32,
    a_uri: u32,
    a_timestamp: u32,
    serving: &Option<ServingPaste>,
) {
    if ev.selection != a_clipboard {
        return;
    }
    dbg_clip(&format!("selection_request target={:#x}", ev.target));
    let Some(p) = serving else {
        // 理论上不应发生：仍发 property=NONE 的 SelectionNotify，
        // 绝不能静默丢弃请求（否则请求方永久阻塞、应用假死）
        let reply = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: ev.time,
            requestor: ev.requestor,
            selection: ev.selection,
            target: ev.target,
            property: x11rb::NONE,
        };
        let _ = conn.send_event(false, ev.requestor, EventMask::NO_EVENT, reply);
        let _ = conn.flush();
        return;
    };
    // 旧版 ICCCM：property=NONE 时 requestor 使用 target 作为属性名
    let prop = if ev.property == x11rb::NONE {
        ev.target
    } else {
        ev.property
    };
    // TARGETS/TIMESTAMP 以 32 位（ATOM/时间戳序列）应答，内容数据 8 位
    let (fmt, type_, data): (u8, u32, Vec<u8>) = if ev.target == a_targets {
        let targets: Vec<u32> = match p.kind {
            ClipKind::Text => vec![a_targets, a_utf8, a_string, a_text],
            ClipKind::Image => vec![a_targets, a_png],
            ClipKind::File | ClipKind::Link => vec![a_targets, a_uri, a_utf8],
        };
        let mut bytes = Vec::with_capacity(targets.len() * 4);
        for t in targets {
            bytes.extend_from_slice(&t.to_ne_bytes());
        }
        (32, a_targets, bytes)
    } else if ev.target == a_timestamp {
        (32, a_timestamp, super::unix_now().to_ne_bytes().to_vec())
    } else if p.kind == ClipKind::Text
        && (ev.target == a_utf8 || ev.target == a_string || ev.target == a_text)
    {
        (8, ev.target, p.data.clone())
    } else if p.kind == ClipKind::Image && ev.target == a_png {
        (8, a_png, p.data.clone())
    } else if matches!(p.kind, ClipKind::File | ClipKind::Link)
        && (ev.target == a_uri || ev.target == a_utf8)
    {
        // 文件/链接原格式粘回：uri-list 应用认 a_uri，文本编辑器认 UTF8_STRING
        (8, ev.target, p.data.clone())
    } else {
        // 不支持的目标：property = NONE 应答（通知转换失败）
        let reply = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: ev.time,
            requestor: ev.requestor,
            selection: ev.selection,
            target: ev.target,
            property: x11rb::NONE,
        };
        let _ = conn.send_event(false, ev.requestor, EventMask::NO_EVENT, reply);
        let _ = conn.flush();
        return;
    };

    let _ = conn.change_property(
        PropMode::REPLACE,
        ev.requestor,
        prop,
        type_,
        fmt,
        if fmt == 32 { (data.len() / 4) as u32 } else { data.len() as u32 },
        &data,
    );
    let reply = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: ev.time,
        requestor: ev.requestor,
        selection: ev.selection,
        target: ev.target,
        property: prop,
    };
    let _ = conn.send_event(false, ev.requestor, EventMask::NO_EVENT, reply);
    let _ = conn.flush();
}


/// 从Unix datagram socket 排空读取面板粘回命令（即时通知，无轮询延迟）
fn read_paste_sock(sock: &Option<UnixDatagram>) -> Option<(String, ClipKind)> {
    let s = sock.as_ref()?;
    let mut buf = [0u8; 512];
    let (n, _) = s.recv_from(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf[..n]).ok()?;
    parse_paste_cmd(text)
}

/// 读面板粘回命令文件（{"id":..,"kind":..}），读完即删（socket 不可用时的回退）
fn read_paste_cmd() -> Option<(String, ClipKind)> {
    let path: PathBuf = paste_cmd_path();
    let text = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(&path);
    parse_paste_cmd(&text)
}

/// 解析命令 JSON（{"id":"..","kind":".."}）
fn parse_paste_cmd(text: &str) -> Option<(String, ClipKind)> {
    let id = text
        .split("\"id\":\"")
        .nth(1)?
        .split('"')
        .next()?
        .to_string();
    // 解析 kind：精确匹配 "Text"/"Image"/"File"/"Link"，避免
    // 旧写法 contains("Image") 把 File/Link 误判为 Text 导致
    // on_selection_request 发出错误的 TARGETS 列表
    let kind_str = text
        .split("\"kind\":\"")
        .nth(1)?
        .split('"')
        .next()?;
    let kind = match kind_str {
        "Image" => ClipKind::Image,
        "File" => ClipKind::File,
        "Link" => ClipKind::Link,
        _ => ClipKind::Text,
    };
    Some((id, kind))
}


#[cfg(test)]
mod hotkey_tests {
    use super::parse_hotkey;

    #[test]
    fn test_parse_hotkey_variants() {
        assert_eq!(parse_hotkey("Super+V"), Some((0x40, 'v')));
        assert_eq!(parse_hotkey("Ctrl+Shift+V"), Some((0x05, 'v')));
        assert_eq!(parse_hotkey("alt + a"), Some((0x08, 'a')));
        assert_eq!(parse_hotkey("Meta+3"), Some((0x40, '3')));
        assert_eq!(parse_hotkey("V"), None, "缺少修饰键");
        assert_eq!(parse_hotkey("Super+"), None, "缺少主键");
        assert_eq!(parse_hotkey("Super+Enter"), None, "非单字符主键");
    }
}
