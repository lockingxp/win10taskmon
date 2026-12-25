//! 任务栏信息面板：置顶无边框小窗，自动贴靠任务栏边缘（路线 A）。
//!
//! 行为对标 NetSpeedMonitor / TrafficMonitor：
//! - 置顶（AlwaysOnTop）、无边框、不可调尺寸；
//! - 位置：读 gsettings org.ukui.panel.settings（panelposition/panelsize）
//!   计算 UKUI 任务栏几何，无 UKUI 时默认贴屏幕底边（兜底通用桌面）；
//! - 数据：轮询主程序导出的 taskbar.json（速率口径与 TrafficMonitor 相同）；
//! - 右键菜单：显示项勾选（网速/CPU/内存/Swap/磁盘）、退出；
//! - 防双开：panel.pid 记录存活进程。

use crate::i18n::t;
use crate::tformat;
use super::panel_config_path;
use iced::futures::SinkExt;
use iced::widget::{container, mouse_area, row, text};
use iced::{color, window, Color, Element, Subscription, Task, Theme};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// 面板刷新间隔（subscription 无捕获 fn 与 update 间的传递通道）
static REFRESH_MS: AtomicU64 = AtomicU64::new(1000);
/// 与主程序一致的显示字体（CESI 黑体，麒麟自带）
pub const PANEL_FONT: iced::Font = iced::Font::with_name("CESI_HT_GB2312");

// ---------------- 配置 ----------------

#[derive(Debug, Clone)]
pub struct PanelConfig {
    pub show_net: bool,
    pub show_cpu: bool,
    pub show_mem: bool,
    pub show_swap: bool,
    pub show_disk: bool,
    /// 贴靠边：bottom / top / left / right / auto
    pub edge: String,
    pub font_size: f32,
    pub bg: Color,
    pub fg: Color,
    pub refresh_ms: u64,
    /// 右键菜单展开态（临时态，重启后按本值决定窗口形态）
    pub menu_open: bool,
}

impl Default for PanelConfig {
    fn default() -> Self {
        Self {
            show_net: true,
            show_cpu: true,
            show_mem: true,
            show_swap: false,
            show_disk: false,
            edge: "auto".into(),
            font_size: 12.0,
            bg: color!(0xf0f0f0), // Win10 任务栏浅灰口径
            fg: color!(0x202020),
            refresh_ms: 1000,
            menu_open: false,
        }
    }
}

impl PanelConfig {
    fn load() -> Self {
        let mut cfg = Self::default();
        let Ok(text) = std::fs::read_to_string(panel_config_path()) else {
            return cfg;
        };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) else {
                continue;
            };
            match k {
                "show_net" => cfg.show_net = v == "true",
                "show_cpu" => cfg.show_cpu = v == "true",
                "show_mem" => cfg.show_mem = v == "true",
                "show_swap" => cfg.show_swap = v == "true",
                "show_disk" => cfg.show_disk = v == "true",
                "edge" => cfg.edge = v.to_string(),
                "font_size" => {
                    if let Ok(n) = v.parse::<f32>() {
                        cfg.font_size = n.clamp(9.0, 20.0);
                    }
                }
                "bg" => {
                    if let Some(c) = parse_hex(v) {
                        cfg.bg = c;
                    }
                }
                "fg" => {
                    if let Some(c) = parse_hex(v) {
                        cfg.fg = c;
                    }
                }
                "refresh_ms" => {
                    if let Ok(n) = v.parse::<u64>() {
                        cfg.refresh_ms = n.clamp(250, 10_000);
                    }
                }
                // menu_open 是运行时态：面板被杀/重启时若菜单开着，
                // 读回会导致下次启动自动弹出菜单，故故意忽略旧配置中的该键
                "menu_open" => {}
                _ => {}
            }
        }
        cfg
    }

    fn save(&self) {
        let text = format!(
            "show_net = {}\nshow_cpu = {}\nshow_mem = {}\nshow_swap = {}\n\
             show_disk = {}\nedge = {}\nfont_size = {}\nbg = {:02x}{:02x}{:02x}\n\
             fg = {:02x}{:02x}{:02x}\nrefresh_ms = {}\n",
            self.show_net,
            self.show_cpu,
            self.show_mem,
            self.show_swap,
            self.show_disk,
            self.edge,
            self.font_size,
            (self.bg.r * 255.0) as u8,
            (self.bg.g * 255.0) as u8,
            (self.bg.b * 255.0) as u8,
            (self.fg.r * 255.0) as u8,
            (self.fg.g * 255.0) as u8,
            (self.fg.b * 255.0) as u8,
            self.refresh_ms,
        );
        if let Some(dir) = panel_config_path().parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(panel_config_path(), text);
    }

    /// 按显示项估算窗口大小（TrafficMonitor 单行小窗口径）；
    /// 菜单展开态用固定菜单尺寸（stack 菜单无法超出窗口边界）
    pub fn window_size(&self) -> iced::Size {
        if self.menu_open {
            return MENU_SIZE;
        }
        let mut w: f32 = 16.0;
        if self.show_net {
            w += 148.0;
        }
        if self.show_cpu {
            w += 74.0;
        }
        if self.show_mem {
            w += 74.0;
        }
        if self.show_swap {
            w += 74.0;
        }
        if self.show_disk {
            w += 74.0;
        }
        iced::Size::new(w.max(60.0), self.font_size + 10.0)
    }
}

fn parse_hex(v: &str) -> Option<Color> {
    let v = v.trim().trim_start_matches('#');
    if v.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&v[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&v[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&v[4..6], 16).ok()? as f32 / 255.0;
    Some(Color::from_rgb(r, g, b))
}

// ---------------- 数据文件 ----------------

/// 面板读的摘要（迷你解析，避免引 serde）
#[derive(Debug, Default, Clone, Copy)]
pub struct Summary {
    pub cpu: f64,
    pub mem_pct: f64,
    pub swap_pct: f64,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub disk_pct: f64,
}

impl Summary {
    fn from_json(s: &str) -> Self {
        let get = |key: &str| -> f64 {
            let pat = format!("\"{key}\":");
            let Some(i) = s.find(&pat) else { return 0.0 };
            let rest = s[i + pat.len()..].trim_start();
            let end = rest
                .find(|c: char| {
                    !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e' || c == 'E' || c == '+')
                })
                .unwrap_or(rest.len());
            rest[..end].parse().unwrap_or(0.0)
        };
        Self {
            cpu: get("cpu"),
            mem_pct: get("mem_pct"),
            swap_pct: get("swap_pct"),
            rx_bps: get("rx_bps"),
            tx_bps: get("tx_bps"),
            disk_pct: get("disk_pct"),
        }
    }
}

fn read_summary() -> Summary {
    let path: PathBuf = super::export::data_path();
    std::fs::read_to_string(path)
        .map(|s| Summary::from_json(&s))
        .unwrap_or_default()
}

/// 字节/秒 → "12.3 KB/s"（TrafficMonitor 口径）
pub fn fmt_speed(bps: f64) -> String {
    const UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    let mut v = bps;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{v:.0} {}", UNITS[u])
    } else {
        format!("{v:.1} {}", UNITS[u])
    }
}

// ---------------- 贴靠定位 ----------------

/// 屏幕分辨率：xrandr --current 解析（无 X 工具时默认 1920x1080）
fn screen_size() -> (u32, u32) {
    if let Ok(out) = std::process::Command::new("xrandr").arg("--current").output() {
        let s = String::from_utf8_lossy(&out.stdout);
        for line in s.lines() {
            if let Some(i) = line.find("current") {
                let rest = &line[i + 7..];
                let nums: Vec<&str> = rest
                    .split(|c: char| !c.is_ascii_digit())
                    .filter(|n| !n.is_empty())
                    .collect();
                if nums.len() >= 2 {
                    if let (Ok(w), Ok(h)) = (nums[0].parse(), nums[1].parse()) {
                        return (w, h);
                    }
                }
            }
        }
    }
    (1920, 1080)
}

/// UKUI 面板几何：gsettings org.ukui.panel.settings
/// panelposition（0 下/1 上/2 左/3 右）+ panelsize（px）；无 UKUI 返回 None
fn ukui_panel() -> Option<(u32, u32)> {
    let pos = std::process::Command::new("gsettings")
        .args(["get", "org.ukui.panel.settings", "panelposition"])
        .output()
        .ok()?;
    let size = std::process::Command::new("gsettings")
        .args(["get", "org.ukui.panel.settings", "panelsize"])
        .output()
        .ok()?;
    let pos: u32 = String::from_utf8_lossy(&pos.stdout).trim().parse().ok()?;
    let size: u32 = String::from_utf8_lossy(&size.stdout).trim().parse().ok()?;
    Some((pos, size))
}

/// 计算窗口贴靠坐标（TrafficMonitor：贴任务栏、右侧留出托盘区）
pub fn dock_origin(cfg: &PanelConfig, win: iced::Size) -> (f32, f32) {
    let (sw, sh) = screen_size();
    let (w, h) = (win.width, win.height);
    // auto：优先按 UKUI 面板实际位置；否则默认底边 46px（通用任务栏口径）
    let (edge, panel_px) = if cfg.edge == "auto" {
        match ukui_panel() {
            Some((pos, size)) => (
                match pos {
                    1 => "top",
                    2 => "left",
                    3 => "right",
                    _ => "bottom",
                },
                size,
            ),
            None => ("bottom", 46),
        }
    } else {
        (cfg.edge.as_str(), 46)
    };
    let m = 8.0; // 距屏边缘留白（托盘/系统图标区）
    match edge {
        "top" => (sw as f32 - w - m, panel_px as f32 + 2.0),
        "left" => (panel_px as f32 + 2.0, sh as f32 - h - m),
        "right" => (sw as f32 - panel_px as f32 - w - 2.0, sh as f32 - h - m),
        // bottom（默认）：任务栏上方、右对齐
        _ => (sw as f32 - w - m, sh as f32 - panel_px as f32 - h - 2.0),
    }
}

// ---------------- iced 应用 ----------------

#[derive(Debug, Clone)]
enum Message {
    /// 定时刷新（读数据文件）
    Tick,
    /// 右键开菜单（true）/点空白关菜单（false）
    MenuToggled(bool),
    /// 切换显示项（0=网速 1=CPU 2=内存 3=Swap 4=磁盘）
    ToggleItem(u8),
    Exit,
}

/// 菜单展开时的窗口尺寸（stack 菜单无法超出窗口边界）
const MENU_SIZE: iced::Size = iced::Size::new(190.0, 210.0);

struct Panel {
    cfg: PanelConfig,
    data: Summary,
}

impl Panel {
    fn new() -> Self {
        let mut cfg = PanelConfig::load();
        cfg.menu_open = menu_open_from_args();
        Self {
            cfg,
            data: Summary::default(),
        }
    }

    /// 形态变更（开/关菜单、切显示项）：保存并自重启，
    /// 面板轻量，重启 <100ms；运行时 resize 渲染时序不可靠故不采用。
    /// 菜单态通过命令行参数 --menu 传给新进程，不写入配置文件
    fn apply_and_restart(&mut self) {
        self.cfg.save();
        restart_self(self.cfg.menu_open);
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.data = read_summary();
            }
            Message::MenuToggled(v) => {
                // 同态无操作；开菜单/关菜单都是保存+自重启换形态
                if self.cfg.menu_open != v {
                    self.cfg.menu_open = v;
                    self.apply_and_restart();
                }
            }
            Message::ToggleItem(idx) => {
                match idx {
                    0 => self.cfg.show_net = !self.cfg.show_net,
                    1 => self.cfg.show_cpu = !self.cfg.show_cpu,
                    2 => self.cfg.show_mem = !self.cfg.show_mem,
                    3 => self.cfg.show_swap = !self.cfg.show_swap,
                    _ => self.cfg.show_disk = !self.cfg.show_disk,
                }
                self.cfg.menu_open = false;
                self.apply_and_restart();
            }
            Message::Exit => std::process::exit(0),
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let mut r = row![].spacing(14);
        if self.cfg.show_net {
            r = r
                .push(
                    text(format!("↓ {}", fmt_speed(self.data.rx_bps)))
                        .size(self.cfg.font_size)
                        .font(PANEL_FONT)
                        .color(self.cfg.fg),
                )
                .push(
                    text(format!("↑ {}", fmt_speed(self.data.tx_bps)))
                        .size(self.cfg.font_size)
                        .font(PANEL_FONT)
                        .color(self.cfg.fg),
                );
        }
        if self.cfg.show_cpu {
            r = r.push(
                text(format!("CPU {:.0}%", self.data.cpu))
                    .size(self.cfg.font_size)
                    .font(PANEL_FONT)
                    .color(self.cfg.fg),
            );
        }
        if self.cfg.show_mem {
            r = r.push(
                text(tformat!("内存 {:.0}%", "Memory {:.0}%", self.data.mem_pct))
                    .size(self.cfg.font_size)
                    .font(PANEL_FONT)
                    .color(self.cfg.fg),
            );
        }
        if self.cfg.show_swap {
            r = r.push(
                text(format!("Swap {:.0}%", self.data.swap_pct))
                    .size(self.cfg.font_size)
                    .font(PANEL_FONT)
                    .color(self.cfg.fg),
            );
        }
        if self.cfg.show_disk {
            r = r.push(
                text(tformat!("磁盘 {:.0}%", "Disk {:.0}%", self.data.disk_pct))
                    .size(self.cfg.font_size)
                    .font(PANEL_FONT)
                    .color(self.cfg.fg),
            );
        }
        let bg = self.cfg.bg;
        let body = mouse_area(
            container(r).padding([2, 8]).style(move |_| container::Style {
                background: Some(bg.into()),
                ..Default::default()
            }),
        )
        .on_right_press(Message::MenuToggled(true));

        // 菜单展开态（自重启进入，窗口尺寸 = MENU_SIZE）。
        // 注意：iced 嵌套 mouse_area 会多重发消息，故外层不设"点空白关闭"
        // （否则外层消息抢先自重启，吞掉菜单项消息）；右键再点一次关闭。
        let root: Element<'_, Message> = if self.cfg.menu_open {
            mouse_area(
                container(menu_view(&self.cfg))
                    .padding(6)
                    .align_x(iced::alignment::Horizontal::Right)
                    .align_y(iced::alignment::Vertical::Top)
                    .style(|_| container::Style {
                        background: Some(color!(0xffffff).into()),
                        border: iced::Border {
                            color: color!(0xb5b5b5),
                            width: 1.0,
                            radius: 2.0.into(),
                        },
                        ..Default::default()
                    }),
            )
            .on_press(Message::MenuToggled(true))
            .on_right_press(Message::MenuToggled(false))
            .into()
        } else {
            body.into()
        };
        root
    }

    fn subscription(&self) -> Subscription<Message> {
        // thread-pool 后端无 time::every；Subscription::run 要求无捕获 fn，
        // 间隔经全局原子量传递；与主程序采样线程同款 stream + futures_timer
        REFRESH_MS.store(self.cfg.refresh_ms, Ordering::Relaxed);
        Subscription::run(stream_refresh)
    }
}

/// 定时刷新流（间隔每轮重读原子量，配置变更即时生效）
fn stream_refresh() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(4, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        loop {
            let ms = REFRESH_MS.load(Ordering::Relaxed).clamp(250, 10_000);
            futures_timer::Delay::new(Duration::from_millis(ms)).await;
            if out.send(Message::Tick).await.is_err() {
                break;
            }
        }
    })
}

/// 自重启：先删 pidfile（放行新实例），再拉起自身并退出当前进程
fn restart_self(menu_open: bool) {
    let _ = std::fs::remove_file(super::runtime_dir().join("panel.pid"));
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("win10taskmon-panel"));
    let mut cmd = std::process::Command::new(exe);
    if menu_open {
        cmd.arg("--menu");
    }
    let _ = cmd
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    std::process::exit(0);
}

/// 菜单态仅由本次启动的 --menu 参数决定（运行时态，不持久化）
fn menu_open_from_args() -> bool {
    std::env::args().any(|a| a == "--menu")
}

fn panel_new() -> (Panel, Task<Message>) {
    (Panel::new(), Task::none())
}

/// 防双开：panel.pid 记录存活进程；已有实例则退出（单实例口径）。
/// 校验 /proc/<pid>/comm 进程名，避免系统复用 pid 造成误判
fn guard_single_instance() {
    let dir = super::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let pid_path = dir.join("panel.pid");
    if let Ok(s) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = s.trim().parse::<i32>() {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim().starts_with("taskbar_panel")
                || comm.trim().starts_with("win10taskmon-panel")
            {
                eprintln!("win10taskmon-panel 已在运行 (pid {pid})");
                std::process::exit(0);
            }
        }
    }
    let _ = std::fs::write(&pid_path, std::process::id().to_string());
}

// ---------------- 菜单 UI ----------------

fn menu_label(s: &str) -> iced::widget::Text<'static> {
    text(s.to_string())
        .size(12)
        .font(PANEL_FONT)
        .color(color!(0x202020))
}

fn menu_row(s: &str, checked: bool, msg: Message) -> Element<'static, Message> {
    let mark = if checked { "✓ " } else { "   " };
    mouse_area(container(row![menu_label(&format!("{mark}{s}"))]).padding([4, 10]))
        .on_press(msg)
        .into()
}

fn menu_view(cfg: &PanelConfig) -> Element<'static, Message> {
    let items: [(&str, bool, u8); 6] = [
        (t("网速", "Network"), cfg.show_net, 0),
        ("CPU", cfg.show_cpu, 1),
        (t("内存", "Memory"), cfg.show_mem, 2),
        ("Swap", cfg.show_swap, 3),
        (t("磁盘", "Disk"), cfg.show_disk, 4),
        (t("退出面板", "Exit panel"), false, 255),
    ];
    items
        .into_iter()
        .fold(iced::widget::column![].spacing(2), |col, (label, checked, idx)| {
            let msg = if idx == 255 { Message::Exit } else { Message::ToggleItem(idx) };
            col.push(menu_row(label, checked, msg))
        })
        .into()
}

// ---------------- 入口 ----------------

/// 面板进程入口（src/bin/taskbar_panel.rs 调用）
pub fn run() -> iced::Result {
    guard_single_instance();
    let mut cfg = PanelConfig::load();
    cfg.menu_open = menu_open_from_args();
    let (x, y) = dock_origin(&cfg, cfg.window_size());
    let font = load_cjk_font();
    crate::i18n::init(!font.is_empty());

    let mut app = iced::application(panel_new, Panel::update, Panel::view)
        .subscription(Panel::subscription)
        .theme(|_: &Panel| Theme::Light)
        .title(t("任务栏信息", "Taskbar info"))
        // 独立 application_id：避免任务栏把面板与主程序归为一组
        .window(window::Settings {
            platform_specific: window::settings::PlatformSpecific {
                application_id: "taskbar_panel".into(),
                // 绕过窗口管理器映射（X11 OverrideRedirect）：WM 不接管本窗口，
                // 不进 _NET_CLIENT_LIST，任务栏因此不会把它当普通窗口处理——
                // 不显示按钮、不显示默认齿轮图标、无悬停缩略图预览。
                // 用户实机反馈（2026-12-25）：仅靠 SKIP_TASKBAR 时 ukui-panel
                // 仍给面板显示齿轮窗口按钮，必须从映射源头绕过。
                // 注意：本面板为纯展示 + 鼠标交互（无键盘焦点需求），适合该模式；
                // 剪贴板面板含输入框需键盘焦点，不可用。
                override_redirect: true,
            },
            ..Default::default()
        })
        .window_size(cfg.window_size())
        .position(iced::window::Position::Specific(iced::Point::new(x, y)))
        .level(window::Level::AlwaysOnTop)
        .resizable(false)
        .decorations(false)
        .default_font(PANEL_FONT);
    if !font.is_empty() {
        app = app.font(font);
    }
    // 不在任务栏显示窗口按钮/悬停缩略图：主手段为窗口创建时的
    // override_redirect（见上方 Settings），从映射源头绕过 WM；
    // set_taskbar_hidden 作为兜底继续补 SKIP_TASKBAR/SKIP_PAGER/ABOVE 状态。
    set_taskbar_hidden(std::process::id());
    app.run()
}

/// 兜底：让本进程的 X11 窗口不出现在任务栏（无按钮、无悬停缩略图预览）。
/// wmctrl 发 EWMH client message 设置 _NET_WM_STATE_SKIP_TASKBAR +
/// SKIP_PAGER —— 任务栏按钮显隐的规范开关。
/// 实机结论（2026-12-24 ukui-panel）：_NET_WM_WINDOW_TYPE_DOCK 会让
/// ukui-panel 显示默认齿轮按钮并弹出窗口预览缩略图，禁止使用 dock 类型。
/// 主修复是 override_redirect（窗口不进 _NET_CLIENT_LIST），本函数仅在
/// 该机制失效时兜底。窗口映射前 xdotool 查不到，轮询重试约 5 秒。
pub fn set_taskbar_hidden(pid: u32) {
    std::thread::spawn(move || {
        let pid_s = pid.to_string();
        for _ in 0..50 {
            let win = std::process::Command::new("xdotool")
                .args(["search", "--all", "--onlyvisible", "--pid", &pid_s])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
                .and_then(|s| s.lines().next().map(str::to_string));
            if let Some(id) = win {
                // above：iced 的 Level::AlwaysOnTop 在麒麟 UKWM 下未落上
                // _NET_WM_STATE_ABOVE，显式补一次保证置顶贴靠任务栏
                for state in ["skip_taskbar", "skip_pager", "above"] {
                    let _ = std::process::Command::new("wmctrl")
                        .args(["-i", "-r", &id, "-b", &format!("add,{}", state)])
                        .status();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}

pub fn load_cjk_font() -> Vec<u8> {
    const CANDIDATES: [&str; 4] = [
        "/usr/share/fonts/cesi/CESI_HT_GB2312.TTF",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/wps-office/FZHTK.TTF",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for path in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            return bytes;
        }
    }
    Vec::new()
}
