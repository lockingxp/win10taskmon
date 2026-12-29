//! win10taskmon 入口：无参数启动 GUI；`win10taskmon diagnose` 运行只读诊断。

use win10taskmon::diagnose;
use win10taskmon::ui;

const USAGE: &str = "\
win10taskmon — Win10 风格统一系统监视器（任务管理器 + 硬件传感器）

用法:
  win10taskmon              启动图形界面（默认）
  win10taskmon diagnose     只读诊断：CPU 身份、内核配置、hwmon/thermal 清单、
                      lockdown/MSR 状态与工具可用性（不修改任何内核状态）
  win10taskmon --help       显示本帮助

配置:
  ~/.config/win10taskmon/win10taskmon.conf

许可: MIT。功能思想参照开源项目（Win10 任务管理器、Argus 等），
未复制其代码；详见 README。
";

fn main() -> iced::Result {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // 提权实例由 pkexec 拉起时，pkexec 会净化环境（清掉 DISPLAY 等），
    // 导致 winit 无法创建事件循环。从父进程写出的 env 文件恢复 GUI 变量。
    if args.first().map(|s| s.as_str()) == Some("--elevated-env") {
        if let Some(path) = args.get(1) {
            if unsafe { libc::geteuid() } == 0 {
                restore_elevated_env(std::path::Path::new(path));
            }
            let _ = std::fs::remove_file(path);
        }
        args.drain(..2.min(args.len()));
    }
    match args.first().map(|s| s.as_str()) {
        None => {
            // 提权实例（「以超级用户身份运行」）以 root 启动，顺带导出 DMI
            // 内存规格缓存，供普通权限实例显示内存速度/插槽/外形规格
            win10taskmon::collectors::proc_stat::ensure_dmi_cache_if_root();
            ui::run()
        }
        Some("diagnose") => {
            diagnose::run();
            Ok(())
        }
        Some("--help") | Some("-h") | Some("help") => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => {
            eprintln!("未知参数: {other}\n\n{USAGE}");
            std::process::exit(2);
        }
    }
}

/// 仅恢复图形会话必需的 GUI/DBus 环境变量，白名单防止提权进程被注入任意环境。
/// 不覆盖 HOME/USER：root 实例须使用自己的 HOME，避免以 root 身份写用户配置。
#[cfg(unix)]
fn restore_elevated_env(path: &std::path::Path) {
    const ALLOW: &[&str] = &[
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_SESSION_TYPE",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
    ];
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                if ALLOW.contains(&k) {
                    std::env::set_var(k, v);
                }
            }
        }
    }
}
