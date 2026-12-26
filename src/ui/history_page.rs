//! 历史回溯页（30 天资源历史；Win10 应用历史页的 Linux 口径改造：
//! 无 SRUM 按应用数据源，改为 CPU/内存/网络 系统级区间曲线）。

use crate::i18n::t;
use crate::tformat;
use super::{graph::UI_FONT, theme, App, Message};
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{Element, Fill};

/// 区间选择（24 小时 / 7 天 / 30 天）
fn ranges() -> [(u32, &'static str); 3] {
    [(1, t("24 小时", "24 hours")), (7, t("7 天", "7 days")), (30, t("30 天", "30 days"))]
}

pub fn view(app: &App) -> Element<'_, Message> {
    // 区间切换（Win10 应用历史页顶部口径）
    let mut range_row = row![].spacing(6);
    for (days, label) in ranges() {
        let selected = app.history_days == days;
        range_row = range_row.push(
            button(text(label.to_string()).size(12).font(UI_FONT))
                .padding([5, 14])
                .on_press(Message::HistoryRangeSelected(days))
                .style(move |_t, st| {
                    let bg = match (selected, st) {
                        (true, _) => Some(theme::SELECT_BG),
                        (false, button::Status::Hovered) => Some(theme::ROW_HOVER),
                        _ => None,
                    };
                    button::Style {
                        background: bg.map(iced::Background::Color),
                        text_color: theme::TEXT,
                        border: iced::Border {
                            radius: 2.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                }),
        );
    }
    let header = container(range_row).padding([8, 12]);

    // 数据摘要
    let n = app.history_points.len();
    let empty = app.history_points.is_empty();
    let summary_text: String = if empty {
        t("暂无历史数据（每分钟记录一次，使用一段时间后可回溯）", "No history data yet (recorded once per minute; available after some use)").to_string()
    } else {
        tformat!("共 {} 条记录（1 分钟粒度）", "{} records (1-minute granularity)", n)
    };
    let summary = text(summary_text)
    .size(12)
    .font(UI_FONT)
    .color(theme::TEXT_DIM);

    // 曲线（简易 canvas 由 graph 模块画不了动态点集——直接用文字统计 + 极简条形）
    // V1：区间统计表（均值/峰值），曲线待 PlotGraph 支持任意点集后接入
    let mut stats = column![].spacing(6);
    if !empty {
        let cpu_avg = app.history_points.iter().map(|p| p.cpu).sum::<f32>() / n as f32;
        let cpu_max = app.history_points.iter().fold(0.0f32, |m, p| m.max(p.cpu));
        let mem_avg = app.history_points.iter().map(|p| p.mem_gb).sum::<f32>() / n as f32;
        let mem_max = app.history_points.iter().fold(0.0f32, |m, p| m.max(p.mem_gb));
        let net_avg: f64 = app
            .history_points
            .iter()
            .map(|p| p.rx_bps + p.tx_bps)
            .sum::<f64>()
            / n as f64;
        let net_max: f64 = app
            .history_points
            .iter()
            .map(|p| p.rx_bps + p.tx_bps)
            .fold(0.0f64, f64::max);
        let fmt_bps = |v: f64| -> String {
            const U: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
            let mut x = v;
            let mut u = 0;
            while x >= 1024.0 && u < U.len() - 1 {
                x /= 1024.0;
                u += 1;
            }
            format!("{:.1} {}", x, U[u])
        };
        let line = |a: &str, b: String, c: String| -> Element<'static, Message> {
            // 三列定宽网格：资源名 | 均值列 | 峰值列，各列值上下严格对齐
            container(
                row![
                    container(text(a.to_string()).size(12).font(UI_FONT).color(theme::TEXT_DIM))
                        .width(64),
                    container(
                        text(tformat!("均值 {}", "Average {}", b))
                            .size(13)
                            .font(UI_FONT)
                            .wrapping(iced::widget::text::Wrapping::None),
                    )
                    .width(140),
                    text(tformat!("峰值 {}", "Peak {}", c))
                        .size(13)
                        .font(UI_FONT)
                        .wrapping(iced::widget::text::Wrapping::None),
                ]
                .align_y(iced::alignment::Vertical::Center),
            )
            .padding([6, 8])
            .width(Fill)
            .into()
        };
        stats = stats
            .push(line("CPU", format!("{:.1}%", cpu_avg), format!("{:.1}%", cpu_max)))
            .push(line(t("内存", "Memory"), format!("{:.1} GB", mem_avg), format!("{:.1} GB", mem_max)))
            .push(line(t("网络", "Network"), fmt_bps(net_avg), fmt_bps(net_max)));
    }

    column![
        header,
        container(summary).padding([4, 12]),
        container(scrollable(container(stats).width(Fill)).width(Fill).height(Fill))
            .width(Fill)
            .height(Fill),
    ]
    .width(Fill)
    .height(Fill)
    .into()
}
