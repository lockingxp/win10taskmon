//! 中英双语与英文兜底。
//!
//! 触发规则（由各入口启动时调用一次 `init`）：
//! - 环境变量 `WIN10TASKMON_LANG=en|zh` 显式指定时优先生效；
//! - 否则：系统 locale 含 `zh` 且中文字体可用 → 中文；其余情况（英文桌面、
//!   无中文字体）自动回退英文，避免中文渲染成方块。
//!
//! 英文术语对齐 Windows 10 任务管理器英文版（Processes / Performance /
//! Services / Users / End task / Utilization / Dedicated GPU memory 等）与
//! Linux 标准术语（Swap / Cores / Logical processors / Scaling governor /
//! Ethernet / MAC address 等）。
//!
//! 未调用 `init` 时（如单元测试）默认中文，保证既有中文断言不变。

use std::sync::OnceLock;

static EN: OnceLock<bool> = OnceLock::new();

/// 系统是否具备可用的中文字体（与 ui::load_cjk_font 候选列表一致）。
pub fn cjk_font_available() -> bool {
    const CANDIDATES: [&str; 4] = [
        "/usr/share/fonts/cesi/CESI_HT_GB2312.TTF",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/wps-office/FZHTK.TTF",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    CANDIDATES.iter().any(|p| std::path::Path::new(p).exists())
}

/// 由各入口在启动时调用一次，决定全局文案语言。
pub fn init(cjk_font_available: bool) {
    let en = match std::env::var("WIN10TASKMON_LANG")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
    {
        Some(v) if v.starts_with("en") => true,
        Some(v) if v.starts_with("zh") => false,
        _ => {
            let zh_locale = ["LANG", "LC_ALL", "LC_MESSAGES"].iter().any(|k| {
                std::env::var(k)
                    .map(|v| v.to_lowercase().contains("zh"))
                    .unwrap_or(false)
            });
            !zh_locale || !cjk_font_available
        }
    };
    let _ = EN.set(en);
}

#[inline]
pub fn is_en() -> bool {
    *EN.get().unwrap_or(&false)
}

/// 双语文案选择：英文兜底时返回 `en`，否则返回 `zh`。
#[inline]
pub fn t(zh: &'static str, en: &'static str) -> &'static str {
    if is_en() {
        en
    } else {
        zh
    }
}

/// 带格式参数的双语文案：`format!` 的首参必须是字面量，故分别格式化。
#[macro_export]
macro_rules! tformat {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_en() {
            format!($en $(, $arg)*)
        } else {
            format!($zh $(, $arg)*)
        }
    };
}
