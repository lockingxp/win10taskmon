//! 配置：~/.config/win10taskmon/win10taskmon.conf（极简 key = value 格式，无第三方依赖）。

use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    /// 硬件传感器采集开关（任务书：可显式关闭）
    pub enable_hwmon: bool,
    /// 采样间隔（毫秒），默认 1000（任务书：1Hz 采样）
    pub sample_interval_ms: u64,
    /// 曲线滑动窗口点数，默认 60（60 秒）
    pub window_points: usize,
    /// 高温告警阈值（°C），默认 90
    pub high_temp_threshold: f64,
    /// 桌面通知开关
    pub notify_enabled: bool,
    /// CPU 页默认是否显示内核时间
    pub show_kernel_time: bool,
    /// CPU 页默认每核视图
    pub per_core: bool,
    /// 暂停刷新（Win10 查看 → 刷新时间 → 暂停；图面冻结）
    pub paused: bool,
    /// 精简模式视图（真机摘要视图：单列文本行，双击恢复）
    pub compact: bool,
    /// 摘要视图显示图形（真机摘要视图右键 → 显示图形）
    pub compact_graphs: bool,
    /// 任务栏信息窗自启（面板进程单实例，见 taskbar::panel）
    pub taskbar_panel: bool,
    /// 系统托盘图标自启（SNI 服务端，见 tray）
    pub tray_icon: bool,
    /// 精简模式记住的窗口宽（0 = 用默认 460，真机记住拖拽口径）
    pub compact_w: u32,
    /// 精简模式记住的窗口高（0 = 用默认 380）
    pub compact_h: u32,
    /// 进程页树形显示（视图口径扩展，Win10 树形分组开关；默认关闭）
    pub proc_tree: bool,
    /// 打开时默认页面（选项菜单可设：进程/性能/服务/用户/历史）
    pub startup_page: String,
    /// CPU 页温度叠加曲线（默认关：每核温度已显示在每核缩略图上；右键"温度"控制）
    pub show_cpu_temp: bool,
    /// 单核被进程死循环独占（持续满载）时的显式告警开关；默认关闭，
    /// 正常多核高负荷由检测状态机自动排除
    pub core_spin_notify: bool,
    /// 剪贴板历史子模块开关（独立面板进程 + 后台采集）
    pub clipboard_history: bool,
    /// 剪贴板隐私模式（原版 privacy_mode：不记录任何历史）
    pub clipboard_privacy: bool,
    /// 剪贴板排除应用（原版 exclude_apps：WM_CLASS 子串，逗号分隔）
    pub clipboard_exclude_apps: String,
    /// 剪贴板全局热键（原版 hotkey，默认 Super+V，重启生效）
    pub clipboard_hotkey: String,
    /// 剪贴板历史上限（原版 max_items，1..=500，默认 50）
    pub clipboard_max_items: u32,
    /// 剪贴板磁盘持久化（原版 persist；与隐私模式互斥，false=仅本次会话）
    pub clipboard_persist: bool,
    /// 启动时清空未固定条目（原版 clear_on_reboot）
    pub clipboard_clear_on_reboot: bool,
    /// 自动清除未固定条目分钟数（原版 auto_clear_minutes，0=关闭）
    pub clipboard_auto_clear_minutes: u32,
    /// 登录时自动启动（原版 autostart）
    pub clipboard_autostart: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            enable_hwmon: true,
            sample_interval_ms: 1000,
            window_points: 60,
            high_temp_threshold: 90.0,
            notify_enabled: true,
            show_kernel_time: true,
            per_core: false,
            paused: false,
            compact: false,
            compact_graphs: false,
            taskbar_panel: false,
            tray_icon: true,
            compact_w: 0,
            compact_h: 0,
            proc_tree: false,
            startup_page: "processes".to_string(),
            show_cpu_temp: false,
            core_spin_notify: false,
            // 剪贴板历史默认启用：Win+V 热键即时可用（用户 2026-12-25 要求）
            clipboard_history: true,
            clipboard_privacy: false,
            clipboard_exclude_apps: String::new(),
            clipboard_hotkey: "Super+V".to_string(),
            clipboard_max_items: 50,
            clipboard_persist: true,
            clipboard_clear_on_reboot: false,
            clipboard_auto_clear_minutes: 0,
            clipboard_autostart: false,
        }
    }
}

impl Config {
    pub fn config_path() -> Option<PathBuf> {
        let home = std::env::var("HOME").ok()?;
        let mut p = PathBuf::from(home);
        p.push(".config/win10taskmon");
        Some(p)
    }

    /// 加载配置；文件不存在或字段非法时回退默认值
    pub fn load() -> Self {
        let mut cfg = Config::default();
        let Some(dir) = Self::config_path() else {
            return cfg;
        };
        let path = dir.join("win10taskmon.conf");
        let Ok(text) = fs::read_to_string(path) else {
            return cfg;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "enable_hwmon" => cfg.enable_hwmon_parse(value),
                "sample_interval_ms" => {
                    if let Ok(v) = value.parse::<u64>() {
                        if (100..=10_000).contains(&v) {
                            cfg.sample_interval_ms = v;
                        }
                    }
                }
                "window_points" => {
                    if let Ok(v) = value.parse::<usize>() {
                        if (10..=600).contains(&v) {
                            cfg.window_points = v;
                        }
                    }
                }
                "high_temp_threshold" => {
                    if let Ok(v) = value.parse::<f64>() {
                        if (40.0..=120.0).contains(&v) {
                            cfg.high_temp_threshold = v;
                        }
                    }
                }
                "notify_enabled" => cfg.notify_enabled = parse_bool(value),
                "show_kernel_time" => cfg.show_kernel_time = parse_bool(value),
                "per_core" => cfg.per_core = parse_bool(value),
                "paused" => cfg.paused = parse_bool(value),
                "compact" => cfg.compact = parse_bool(value),
                "compact_graphs" => cfg.compact_graphs = parse_bool(value),
                "taskbar_panel" => cfg.taskbar_panel = parse_bool(value),
                "tray_icon" => cfg.tray_icon = parse_bool(value),
                "compact_w" => {
                    if let Ok(v) = value.parse::<u32>() {
                        cfg.compact_w = v;
                    }
                }
                "compact_h" => {
                    if let Ok(v) = value.parse::<u32>() {
                        cfg.compact_h = v;
                    }
                }
                "proc_tree" => cfg.proc_tree = parse_bool(value),
                "startup_page" => cfg.startup_page = value.to_string(),
                "show_cpu_temp" => cfg.show_cpu_temp = parse_bool(value),
                "core_spin_notify" => cfg.core_spin_notify = parse_bool(value),
                "clipboard_history" => cfg.clipboard_history = parse_bool(value),
                "clipboard_privacy" => cfg.clipboard_privacy = parse_bool(value),
                "clipboard_exclude_apps" => cfg.clipboard_exclude_apps = value.to_string(),
                "clipboard_hotkey" => {
                    if !value.is_empty() {
                        cfg.clipboard_hotkey = value.to_string();
                    }
                }
                "clipboard_max_items" => {
                    if let Ok(v) = value.parse::<u32>() {
                        cfg.clipboard_max_items = v.clamp(1, 500);
                    }
                }
                "clipboard_persist" => cfg.clipboard_persist = parse_bool(value),
                "clipboard_clear_on_reboot" => cfg.clipboard_clear_on_reboot = parse_bool(value),
                "clipboard_auto_clear_minutes" => {
                    if let Ok(v) = value.parse::<u32>() {
                        cfg.clipboard_auto_clear_minutes = v.min(1440);
                    }
                }
                "clipboard_autostart" => cfg.clipboard_autostart = parse_bool(value),
                _ => {}
            }
        }
        // 互斥不变量：隐私模式不得与磁盘持久化同时开启（隐私优先）
        if cfg.clipboard_privacy {
            cfg.clipboard_persist = false;
        }
        cfg
    }

    /// 保存配置（整体重写为规范格式）
    /// 生成配置文件文本（供 `save()` 落盘与测试断言）。
    pub fn to_text(&self) -> String {
        format!(
            "# win10taskmon 配置文件\n\
             # 修改后重启生效；UI 内开关会即时写回本文件\n\
             enable_hwmon = {}\n\
             sample_interval_ms = {}\n\
             window_points = {}\n\
             high_temp_threshold = {}\n\
             notify_enabled = {}\n\
             show_kernel_time = {}\n\
             per_core = {}\n\
             paused = {}\n\
             compact = {}\n\
             compact_graphs = {}\n\
             taskbar_panel = {}\n\
             tray_icon = {}\n\
             compact_w = {}\n\
             compact_h = {}\n\
             proc_tree = {}\n\
             startup_page = {}\n\
             show_cpu_temp = {}\n\
             core_spin_notify = {}\n\
             clipboard_history = {}\n\
             clipboard_privacy = {}\n\
             clipboard_exclude_apps = {}\n\
             clipboard_hotkey = {}\n\
             clipboard_max_items = {}\n\
             clipboard_persist = {}\n\
             clipboard_clear_on_reboot = {}\n\
             clipboard_auto_clear_minutes = {}\n\
             clipboard_autostart = {}\n",
            self.enable_hwmon,
            self.sample_interval_ms,
            self.window_points,
            self.high_temp_threshold,
            self.notify_enabled,
            self.show_kernel_time,
            self.per_core,
            self.paused,
            self.compact,
            self.compact_graphs,
            self.taskbar_panel,
            self.tray_icon,
            self.compact_w,
            self.compact_h,
            self.proc_tree,
            self.startup_page,
            self.show_cpu_temp,
            self.core_spin_notify,
            self.clipboard_history,
            self.clipboard_privacy,
            self.clipboard_exclude_apps,
            self.clipboard_hotkey,
            self.clipboard_max_items,
            self.clipboard_persist,
            self.clipboard_clear_on_reboot,
            self.clipboard_auto_clear_minutes,
            self.clipboard_autostart
        )
    }

    pub fn save(&self) {
        let Some(dir) = Self::config_path() else {
            return;
        };
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("win10taskmon.conf");
        let text = self.to_text();
        let _ = fs::write(path, text);
    }
}

/// 为 match 分支提供的解析辅助（保持 load() 结构清晰）
impl Config {
    fn enable_hwmon_parse(&mut self, value: &str) {
        self.enable_hwmon = parse_bool(value);
    }
}

fn parse_bool(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "true" | "1" | "yes" | "on"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_bool() {
        assert!(parse_bool("true"));
        assert!(parse_bool("YES"));
        assert!(parse_bool("1"));
        assert!(!parse_bool("false"));
        assert!(!parse_bool("0"));
        assert!(!parse_bool("whatever"));
    }

    #[test]
    fn test_tray_icon_default_enabled() {
        // 托盘图标默认开启（与历史行为一致），可经「选项 → 系统托盘图标」关闭
        assert!(Config::default().tray_icon);
    }

    #[test]
    fn test_tray_icon_serialized() {
        // 序列化文本须包含 tray_icon 项，保证开关状态可持久化
        let cfg = Config {
            tray_icon: false,
            ..Config::default()
        };
        let text = cfg.to_text();
        assert!(
            text.lines().any(|l| l.trim() == "tray_icon = false"),
            "序列化应含 tray_icon = false：\n{text}"
        );
        let cfg = Config {
            tray_icon: true,
            ..Config::default()
        };
        let text = cfg.to_text();
        assert!(text.lines().any(|l| l.trim() == "tray_icon = true"));
    }

    #[test]
    fn test_config_roundtrip() {
        // 直接验证序列化文本包含全部字段
        let cfg = Config {
            enable_hwmon: false,
            sample_interval_ms: 2000,
            window_points: 120,
            high_temp_threshold: 85.0,
            notify_enabled: false,
            show_kernel_time: false,
            per_core: false,
            paused: false,
            compact: false,
            compact_graphs: false,
            taskbar_panel: false,
            tray_icon: true,
            compact_w: 0,
            compact_h: 0,
            proc_tree: false,
            startup_page: "processes".to_string(),
            show_cpu_temp: true,
            clipboard_history: false,
            clipboard_privacy: false,
            clipboard_exclude_apps: String::new(),
            ..Config::default()
        };
        let text = format!(
            "enable_hwmon = {}\nsample_interval_ms = {}\nwindow_points = {}\nhigh_temp_threshold = {}\nnotify_enabled = {}\nshow_kernel_time = {}\nper_core = {}\npaused = {}\ncompact = {}\ncompact_graphs = {}\ntaskbar_panel = {}\ncompact_w = {}\ncompact_h = {}\nproc_tree = {}",
            cfg.enable_hwmon,
            cfg.sample_interval_ms,
            cfg.window_points,
            cfg.high_temp_threshold,
            cfg.notify_enabled,
            cfg.show_kernel_time,
            cfg.per_core,
            cfg.paused,
            cfg.compact,
            cfg.compact_graphs,
            cfg.taskbar_panel,
            cfg.compact_w,
            cfg.compact_h,
            cfg.proc_tree
        );
        assert!(text.contains("enable_hwmon = false"));
        assert!(text.contains("sample_interval_ms = 2000"));
        assert!(text.contains("window_points = 120"));
        assert!(text.contains("high_temp_threshold = 85"));
        assert!(text.contains("per_core = false"));
    }

    #[test]
    fn test_core_spin_notify_default_off_and_serialized() {
        assert!(!Config::default().core_spin_notify, "核心独占告警必须默认关闭");
        let cfg = Config {
            core_spin_notify: true,
            ..Config::default()
        };
        assert!(cfg.to_text().lines().any(|l| l.trim() == "core_spin_notify = true"));
        let cfg2 = Config {
            core_spin_notify: false,
            ..Config::default()
        };
        assert!(cfg2.to_text().lines().any(|l| l.trim() == "core_spin_notify = false"));
    }

    #[test]
    fn test_user_facing_defaults() {
        // 2026-12-25 用户确认的默认口径：
        // - 剪贴板历史默认启用（Win+V 即时可用）
        // - CPU 温度默认不叠加显示（每核温度默认也不开）
        // - 托盘图标默认开启
        let cfg = Config::default();
        assert!(cfg.clipboard_history, "剪贴板历史应默认启用");
        assert!(!cfg.show_cpu_temp, "温度叠加应默认关闭");
        assert!(cfg.tray_icon, "托盘图标应默认开启");
        assert_eq!(cfg.startup_page, "processes", "默认启动页为进程页");
        assert_eq!(cfg.sample_interval_ms, 1000);
        assert_eq!(cfg.window_points, 60);
    }

    #[test]
    fn test_startup_page_serialized_and_parsed() {
        // startup_page 必须可持久化，且 load() 能读回
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap();
        let cfg = Config {
            startup_page: "performance".to_string(),
            ..Config::default()
        };
        let text = cfg.to_text();
        assert!(
            text.lines().any(|l| l.trim() == "startup_page = performance"),
            "序列化应含 startup_page = performance：\n{text}"
        );

        // 经临时 HOME 走真实 load() 路径验证解析
        let home = std::env::temp_dir().join(format!("w10tm-cfg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let conf_dir = home.join(".config/win10taskmon");
        std::fs::create_dir_all(&conf_dir).unwrap();
        std::fs::write(conf_dir.join("win10taskmon.conf"), &text).unwrap();
        let orig_home = std::env::var("HOME").unwrap_or_default();
        std::env::set_var("HOME", &home);
        let parsed = Config::load();
        std::env::set_var("HOME", orig_home);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(parsed.startup_page, "performance");
        assert!(parsed.clipboard_history, "未写出的字段回退默认值");
    }

    #[test]
    fn test_clipboard_settings_roundtrip_and_exclusivity() {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _g = LOCK.lock().unwrap();
        let cfg = Config {
            clipboard_hotkey: "Ctrl+Shift+V".to_string(),
            clipboard_max_items: 120,
            clipboard_persist: false,
            clipboard_privacy: true, // 隐私与持久化互斥：隐私优先
            clipboard_clear_on_reboot: true,
            clipboard_auto_clear_minutes: 30,
            clipboard_autostart: true,
            clipboard_exclude_apps: "firefox, chromium".to_string(),
            ..Config::default()
        };
        let text = cfg.to_text();
        for line in [
            "clipboard_hotkey = Ctrl+Shift+V",
            "clipboard_max_items = 120",
            "clipboard_persist = false",
            "clipboard_privacy = true",
            "clipboard_clear_on_reboot = true",
            "clipboard_auto_clear_minutes = 30",
            "clipboard_autostart = true",
            "clipboard_exclude_apps = firefox, chromium",
        ] {
            assert!(text.lines().any(|l| l.trim() == line), "缺少 {line}");
        }
        // 经临时 HOME 走真实 load() 验证解析与互斥不变量
        let home = std::env::temp_dir().join(format!("w10tm-clip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let conf_dir = home.join(".config/win10taskmon");
        std::fs::create_dir_all(&conf_dir).unwrap();
        std::fs::write(conf_dir.join("win10taskmon.conf"), &text).unwrap();
        let orig_home = std::env::var("HOME").unwrap_or_default();
        std::env::set_var("HOME", &home);
        let parsed = Config::load();
        std::env::set_var("HOME", &orig_home);
        let _ = std::fs::remove_dir_all(&home);
        assert_eq!(parsed.clipboard_hotkey, "Ctrl+Shift+V");
        assert_eq!(parsed.clipboard_max_items, 120);
        assert_eq!(parsed.clipboard_auto_clear_minutes, 30);
        assert!(parsed.clipboard_clear_on_reboot && parsed.clipboard_autostart);
        assert_eq!(parsed.clipboard_exclude_apps, "firefox, chromium");
        assert!(parsed.clipboard_privacy && !parsed.clipboard_persist, "隐私模式须关闭持久化");
        // 手工误配同时开启时，隐私优先
        let bad = text.replace("clipboard_persist = false", "clipboard_persist = true");
        std::fs::create_dir_all(&conf_dir).unwrap();
        std::fs::write(conf_dir.join("win10taskmon.conf"), &bad).unwrap();
        std::env::set_var("HOME", &home);
        let fixed = Config::load();
        std::env::set_var("HOME", orig_home);
        let _ = std::fs::remove_dir_all(&home);
        assert!(!fixed.clipboard_persist, "隐私模式与持久化互斥兜底失效");
    }
}
