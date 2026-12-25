//! 服务页（Win10 服务页口径：名称 / 描述 / 状态 / PID 列；
//! 右键或底部按钮 启动/停止/重启，pkexec 提权）。

use crate::i18n::t;
use crate::tformat;
use super::{graph::UI_FONT, theme, App, Message};
use iced::widget::{button, column, container, row, scrollable, text};
use iced::{color, Element, Fill};

use crate::collectors::services::{ServiceAction, ServiceRow};

/// 列宽（Win10 服务页列序：名称 描述 状态 PID）
const W_NAME: f32 = 150.0;
const W_DESC: f32 = 280.0;
const W_STATUS: f32 = 100.0;
const W_PID: f32 = 70.0;

/// 表头/单元格复用：固定宽度文本
fn col_text(s: String, c: iced::Color, size: f32) -> iced::widget::Text<'static> {
    text(s).size(size).font(UI_FONT).color(c)
}

fn cell(s: String, w: f32, c: iced::Color) -> iced::Element<'static, Message> {
    container(col_text(s, c, 12.0))
        .width(w)
        .padding([2, 6])
        .into()
}

/// 状态列配色（Win10 服务页：失败=红字，其余黑字）
fn status_color(row: &ServiceRow) -> iced::Color {
    if row.active == "failed" {
        color!(0xc42b1c)
    } else {
        theme::TEXT
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let header = row![
        cell(t("名称", "Name").into(), W_NAME, theme::TEXT),
        cell(t("描述", "Description").into(), W_DESC, theme::TEXT),
        cell(t("状态", "Status").into(), W_STATUS, theme::TEXT),
        cell("PID".into(), W_PID, theme::TEXT),
    ]
    .padding([6, 10]);

    let mut list = column![].spacing(0);
    if app.services.is_empty() {
        list = list.push(
            container(text(if crate::collectors::services::systemd_available() {
                t("正在读取服务列表…", "Loading services…")
            } else {
                t("未检测到 systemd（服务页不可用）", "systemd not detected (Services page unavailable)")
            }))
            .padding(20),
        );
    }
    for s in &app.services {
        let selected = app.selected_service.as_deref() == Some(s.name.as_str());
        let unit = s.name.clone();
        let status = s.status_text().to_string();
        let sc = status_color(s);
        list = list.push(
            button(
                row![
                    cell(s.name.clone(), W_NAME, theme::TEXT),
                    cell(s.description.clone(), W_DESC, theme::TEXT_DIM),
                    cell(status, W_STATUS, sc),
                    cell(
                        s.pid.map(|p| p.to_string()).unwrap_or_else(|| "—".into()),
                        W_PID,
                        theme::TEXT_DIM,
                    ),
                ]
                .padding([2, 4]),
            )
            .padding([0, 0])
            .width(Fill)
            .on_press(Message::ServiceSelected(unit))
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
                        radius: 0.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            }),
        );
    }

    // 底部：操作按钮（选中后）+ 服务数摘要（Win10 服务页底部口径）
    let running = app.services.iter().filter(|s| s.active == "active").count();
    let actions: Element<'_, Message> = if let Some(u) = app.selected_service.clone() {
        let mk = |label: &'static str, act: ServiceAction| {
            button(text(label.to_string()).size(12).font(UI_FONT))
                .padding([5, 14])
                .on_press(Message::ServiceAction(act, u.clone()))
        };
        row![
            mk(t("启动", "Start"), ServiceAction::Start),
            iced::widget::Space::new().width(6),
            mk(t("停止", "Stop"), ServiceAction::Stop),
            iced::widget::Space::new().width(6),
            mk(t("重启", "Restart"), ServiceAction::Restart),
        ]
        .into()
    } else {
        button(text(t("结束任务", "End task").to_string()).size(12).font(UI_FONT))
            .padding([5, 14])
            .into()
    };
    let footer = text(tformat!(
        "服务 {} · 正在运行 {} · 操作需管理员授权（pkexec）", "Services {} · Running {} · Actions require administrator authorization (pkexec)",
        app.services.len(),
        running
    ))
    .size(12)
    .font(UI_FONT)
    .color(theme::TEXT_DIM);

    column![
        header,
        container(scrollable(container(list).width(Fill)).width(Fill).height(Fill))
            .width(Fill)
            .height(Fill),
        container(
            row![actions, iced::widget::Space::new().width(Fill), footer]
                .align_y(iced::alignment::Vertical::Center)
        )
        .padding([6, 8]),
    ]
    .width(Fill)
    .height(Fill)
    .into()
}
