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
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => ui::run(),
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
