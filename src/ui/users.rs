//! 用户页（Win10 Users 页口径：用户/会话/CPU/内存 列；
//! 每个登录会话一行，资源占用按该用户全部进程聚合）。

use crate::i18n::t;
use crate::tformat;
use super::{graph::UI_FONT, theme, App, Message};
use crate::collectors::users::{uid_to_name, UserSession};
use crate::core::metric::BYTES_PER_MB;
use iced::widget::{column, container, row, scrollable, text};
use iced::{Element, Fill};

const W_USER: f32 = 140.0;
const W_SESSION: f32 = 130.0;
const W_TIME: f32 = 170.0;
const W_CPU: f32 = 90.0;
const W_MEM: f32 = 120.0;

fn cell(s: String, w: f32, c: iced::Color, size: f32) -> iced::Element<'static, Message> {
    container(text(s).size(size).font(UI_FONT).color(c))
        .width(w)
        .padding([2, 6])
        .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let header = row![
        cell(t("用户", "Users").into(), W_USER, theme::TEXT, 12.0),
        cell(t("会话", "Session").into(), W_SESSION, theme::TEXT, 12.0),
        cell(t("登录时间", "Logon time").into(), W_TIME, theme::TEXT, 12.0),
        cell("CPU".into(), W_CPU, theme::TEXT, 12.0),
        cell(t("内存", "Memory").into(), W_MEM, theme::TEXT, 12.0),
    ]
    .padding([6, 10]);

    // uid → 用户名（每 tick 变化小，轻量重读）
    let names = uid_to_name();
    // 每用户聚合（进程快照 uid 匹配）
    let mut cpu_by_uid: std::collections::HashMap<u32, f32> = Default::default();
    let mut mem_by_uid: std::collections::HashMap<u32, u64> = Default::default();
    for p in &app.snap.processes {
        if let Some(uid) = p.uid {
            *cpu_by_uid.entry(uid).or_default() += p.cpu;
            *mem_by_uid.entry(uid).or_default() += p.memory_bytes;
        }
    }

    let sessions: &[UserSession] = &app.sessions;
    let mut list = column![].spacing(0);
    if sessions.is_empty() {
        list = list.push(container(text(t("未读取到登录会话（who -u）", "No logon sessions found (who -u)"))).padding(20));
    }
    for s in sessions {
        // 会话用户的 uid：从 /etc/passwd 名字反查
        let uid = names.iter().find(|(_, n)| n.as_str() == s.user.as_str()).map(|(u, _)| *u);
        let cpu = uid.and_then(|u| cpu_by_uid.get(&u)).copied().unwrap_or(0.0);
        let mem = uid.and_then(|u| mem_by_uid.get(&u)).copied().unwrap_or(0);
        let mem_text = if mem > 0 {
            format!("{:.1} MB", mem as f64 / BYTES_PER_MB)
        } else {
            "—".into()
        };
        list = list.push(
            row![
                cell(s.user.clone(), W_USER, theme::TEXT, 12.0),
                cell(
                    if s.tty.starts_with("tty") {
                        s.tty.clone()
                    } else {
                        format!("{} {}", s.tty, s.from)
                    },
                    W_SESSION,
                    theme::TEXT_DIM,
                    12.0,
                ),
                cell(s.login_time.clone(), W_TIME, theme::TEXT_DIM, 12.0),
                cell(format!("{:.1}%", cpu), W_CPU, theme::TEXT, 12.0),
                cell(mem_text, W_MEM, theme::TEXT, 12.0),
            ]
            .padding([2, 4]),
        );
    }

    column![
        header,
        container(scrollable(container(list).width(Fill)).width(Fill).height(Fill))
            .width(Fill)
            .height(Fill),
        container(
            row![
                text(tformat!("用户 {}", "User {}", app.sessions.len()))
                    .size(12)
                    .font(UI_FONT)
                    .color(theme::TEXT_DIM)
            ]
        )
        .padding([6, 8]),
    ]
    .width(Fill)
    .height(Fill)
    .into()
}
