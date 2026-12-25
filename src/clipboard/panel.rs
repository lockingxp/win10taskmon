//! 剪贴板历史面板：Super+V 呼出的无边框置顶窗，双样式（winv-clipboard 口径）。
//!
//! 样式一 **win10 原生精简版**（380x560）：标题行（剪贴板 / 全部清除 /
//! 样式切换 / 关闭）+ 单列灰底圆角行（左侧 [图片] 占位框，中间两行预览，
//! 右侧图钉 + 叉号），条目纵向堆叠；
//! 样式二 **enhanced 增强版**（648x440）：标题行 + 页签栏（全部/文本/
//! 图片/固定 + 搜索框）+ 三列卡片网格（186x110 卡片：操作行图钉/叉号 +
//! 居中缩略框或 3 行预览）+ 状态栏（共 N 项 · 已固定 M 项 | Esc 关闭）。
//!
//! 点击条目 = 原格式粘回：写 paste_cmd.json 通知 monitor 线程接管
//! CLIPBOARD 后发 Ctrl+V，面板随即退出（焦点回到目标窗口）。
//! 采集由主程序的 monitor 线程负责，面板只读索引文件。

use super::{ClipEntry, ClipKind};
use crate::taskbar::panel::{load_cjk_font, set_taskbar_hidden, PANEL_FONT};
use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named, Key};
use iced::widget::{button, column, container, row, scrollable, text, text_input, Button, Space};
use iced::{color, window, Element, Length, Subscription, Task, Theme};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};
use std::time::Duration;

/// 精简版窗口尺寸（Win10 原生口径）
const NATIVE_W: f32 = 380.0;
const NATIVE_H: f32 = 560.0;
/// 增强版窗口尺寸（三列卡片网格）
const ENHANCED_W: f32 = 648.0;
const ENHANCED_H: f32 = 440.0;
/// 增强版卡片尺寸（原版 ebox 186x110）
const CARD_W: f32 = 186.0;
const CARD_H: f32 = 110.0;
/// 缩略图占位框：精简版行内小图 / 增强版卡片大图（原版 THUMB_BOX 口径）
const THUMB_NATIVE: (f32, f32) = (72.0, 44.0);
const THUMB_ENHANCED: (f32, f32) = (168.0, 54.0);

/// 列表自动刷新间隔
static REFRESH_MS: AtomicU64 = AtomicU64::new(500);
/// 面板窗口矩形（x, y, w, h），供「点击窗口外收起」判定使用
static PANEL_RECT: (
    AtomicI32,
    AtomicI32,
    AtomicI32,
    AtomicI32,
) = (
    AtomicI32::new(0),
    AtomicI32::new(0),
    AtomicI32::new(0),
    AtomicI32::new(0),
);

fn set_panel_rect(x: f32, y: f32, w: f32, h: f32) {
    PANEL_RECT.0.store(x as i32, Ordering::Relaxed);
    PANEL_RECT.1.store(y as i32, Ordering::Relaxed);
    PANEL_RECT.2.store(w as i32, Ordering::Relaxed);
    PANEL_RECT.3.store(h as i32, Ordering::Relaxed);
}

fn panel_rect() -> (f32, f32, f32, f32) {
    (
        PANEL_RECT.0.load(Ordering::Relaxed) as f32,
        PANEL_RECT.1.load(Ordering::Relaxed) as f32,
        PANEL_RECT.2.load(Ordering::Relaxed) as f32,
        PANEL_RECT.3.load(Ordering::Relaxed) as f32,
    )
}

// ---------------- 样式配置（clipboard_panel.conf，key=value） ----------------

fn conf_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            std::path::PathBuf::from(home).join(".config")
        });
    base.join("win10taskmon").join("clipboard_panel.conf")
}

/// 面板样式：win10（原生精简）/ enhanced（增强版），默认 win10
fn load_style() -> String {
    if let Ok(text) = std::fs::read_to_string(conf_path()) {
        for line in text.lines() {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == "style" {
                    let v = v.trim();
                    if v == "enhanced" || v == "win10" {
                        return v.to_string();
                    }
                }
            }
        }
    }
    "win10".into()
}

fn save_style(style: &str) {
    if let Some(dir) = conf_path().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(conf_path(), format!("style = {style}\n"));
}

// ---------------- iced 应用 ----------------

/// 页签：全部 / 文本 / 图片 / 固定（增强版专用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Text,
    Image,
    Pinned,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::All, Tab::Text, Tab::Image, Tab::Pinned];
    fn label(self) -> &'static str {
        match self {
            Tab::All => "全部",
            Tab::Text => "文本",
            Tab::Image => "图片",
            Tab::Pinned => "固定",
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    /// 重读索引（monitor 入库后自动出现）
    Tick,
    SearchChanged(String),
    TabSelected(Tab),
    /// 点击条目 → 粘回并退出
    Paste(String, ClipKind),
    PinToggled(String),
    Delete(String),
    ClearAll,
    /// 切换 win10 精简 / enhanced 增强样式（保存 + 自重启）
    StyleSwitch,
    /// 进入/返回剪贴板设置视图
    SettingsOpen,
    SettingsClose,
    /// 设置项：剪贴板历史开关 / 隐私模式 / 排除应用
    HistoryToggled(bool),
    PrivacyToggled(bool),
    ExcludeAppsChanged(String),
    Exit,
}

fn hspace() -> Space {
    Space::new().width(Length::Fill)
}

struct ClipPanel {
    entries: Vec<ClipEntry>,
    filter: String,
    tab: Tab,
    enhanced: bool,
    /// 是否处于设置视图
    settings: bool,
    /// 设置项（来自主配置，写回即时生效）
    cfg: crate::config::Config,
}

impl ClipPanel {
    fn new() -> Self {
        Self {
            entries: super::load_entries(),
            filter: String::new(),
            tab: Tab::All,
            enhanced: load_style() == "enhanced",
            settings: false,
            cfg: crate::config::Config::load(),
        }
    }

    fn filtered(&self) -> Vec<&ClipEntry> {
        let f = self.filter.to_lowercase();
        self.entries
            .iter()
            .filter(|e| match self.tab {
                Tab::All => true,
                Tab::Text => e.kind == ClipKind::Text,
                Tab::Image => e.kind == ClipKind::Image,
                Tab::Pinned => e.pinned,
            })
            .filter(|e| {
                f.is_empty()
                    || e.preview.to_lowercase().contains(&f)
                    || (e.kind == ClipKind::Image && "图片 image".contains(&f))
            })
            .collect()
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.entries = super::load_entries();
            }
            Message::SearchChanged(v) => self.filter = v,
            Message::TabSelected(t) => self.tab = t,
            Message::Paste(id, kind) => {
                // 通知 monitor 接管 CLIPBOARD → Ctrl+V；面板退出让出焦点
                let cmd = format!("{{\"id\":\"{}\",\"kind\":\"{}\"}}", id, kind.as_str());
                if let Some(dir) = super::paste_cmd_path().parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(super::paste_cmd_path(), cmd);
                std::process::exit(0);
            }
            Message::PinToggled(id) => super::toggle_pinned(&id),
            Message::Delete(id) => super::delete_entry(&id),
            Message::ClearAll => super::clear_unpinned(),
            Message::StyleSwitch => {
                let next = if self.enhanced { "win10" } else { "enhanced" };
                save_style(next);
                restart_self();
            }
            Message::SettingsOpen => {
                self.cfg = crate::config::Config::load();
                self.settings = true;
            }
            Message::SettingsClose => self.settings = false,
            Message::HistoryToggled(v) => {
                self.cfg.clipboard_history = v;
                self.cfg.save();
            }
            Message::PrivacyToggled(v) => {
                self.cfg.clipboard_privacy = v;
                self.cfg.save();
            }
            Message::ExcludeAppsChanged(v) => {
                self.cfg.clipboard_exclude_apps = v;
                self.cfg.save();
            }
            Message::Exit => std::process::exit(0),
        }
        Task::none()
    }

    /// 标题行按钮统一 Win10 幽灵样式（默认样式为 iced 蓝底，与主题不符）
    fn header_button(inner: Element<'_, Message>) -> Button<'_, Message> {
        button(inner)
            .padding([4, 8])
            .style(ghost_button_style)
    }

    fn view(&self) -> Element<'_, Message> {
        let pinned_count = self.entries.iter().filter(|e| e.pinned).count();
        let mut root = column![].spacing(0);

        // 标题行（两样式共用）：剪贴板 | 全部清除 | 样式切换 | 设置 | 关闭
        let gear_label = if self.enhanced { "精简样式" } else { "增强样式" };
        let header = row![
            text("剪贴板").size(14).font(PANEL_FONT).color(color!(0x1a1a1a)),
            hspace(),
            Self::header_button(
                text("全部清除").size(12).font(PANEL_FONT).color(color!(0x353535)).into(),
            )
            .on_press(Message::ClearAll),
            Self::header_button(
                text(gear_label).size(11).font(PANEL_FONT).color(color!(0x555555)).into(),
            )
            .on_press(Message::StyleSwitch),
            Self::header_button(
                text("⚙ 设置").size(11).font(PANEL_FONT).color(color!(0x555555)).into(),
            )
            .on_press(Message::SettingsOpen),
            Self::header_button(
                text("✕").size(12).font(PANEL_FONT).color(color!(0x353535)).into(),
            )
            .padding([4, 10])
            .on_press(Message::Exit),
        ]
        .spacing(6);
        root = root.push(header);

        if self.settings {
            root = root.push(self.settings_view());
        } else {
            let items = self.filtered();
            if self.enhanced {
                root = root.push(self.enhanced_toolbar());
                root = root.push(self.enhanced_content(&items));
                root = root.push(self.enhanced_statusbar(items.len(), pinned_count));
            } else {
                root = root.push(self.native_content(&items));
            }
        }

        container(root)
            .padding(10)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(color!(0xf9f9f9).into()),
                ..Default::default()
            })
            .into()
    }

    /// 增强版页签栏：全部/文本/图片/固定 + 搜索框（原版 190px）
    fn enhanced_toolbar(&self) -> Element<'_, Message> {
        let tabs: Element<'_, Message> = Tab::ALL
            .iter()
            .fold(row![].spacing(4), |r, t| {
                let selected = *t == self.tab;
                r.push(
                    button(text(t.label()).size(12).font(PANEL_FONT).color(if selected {
                        color!(0x0078d7)
                    } else {
                        color!(0x444444)
                    }))
                    .padding([4, 12])
                    .style(move |_, _| {
                        let bg = if selected {
                            color!(0xe8f0fe)
                        } else {
                            color!(0xefefef)
                        };
                        button::Style {
                            background: Some(bg.into()),
                            border: iced::Border {
                                color: if selected { color!(0x0078d7) } else { color!(0xd9d9d9) },
                                width: 1.0,
                                radius: 2.0.into(),
                            },
                            ..Default::default()
                        }
                    })
                    .on_press(Message::TabSelected(*t)),
                )
            })
            .into();

        row![tabs, hspace(),
            text_input("搜索剪贴板历史", &self.filter)
                .size(12)
                .font(PANEL_FONT)
                .width(190.0)
                .padding([5, 8])
                .on_input(Message::SearchChanged),
        ]
        .spacing(8)
        .into()
    }

    /// 增强版内容：三列卡片网格（原版 FlowBox 3 列口径）
    fn enhanced_content(&self, items: &[&ClipEntry]) -> Element<'_, Message> {
        if items.is_empty() {
            return empty_view();
        }
        // iced 0.14 无 FlowBox/Wrap：手动每行 3 张定宽卡片（648/3≈198）
        let mut rows = column![].spacing(10);
        for chunk in items.chunks(3) {
            let mut r = row![].spacing(10);
            for e in chunk {
                r = r.push(enhanced_card(e));
            }
            rows = rows.push(r);
        }
        scrollable(container(rows).width(Length::Fill).padding(4))
            .height(Length::Fill)
            .into()
    }

    /// 增强版状态栏：左统计 + 右快捷键提示（原版 statusbar 口径）
    fn enhanced_statusbar(&self, total: usize, pinned: usize) -> Element<'_, Message> {
        row![
            text(format!("共 {total} 项 · 已固定 {pinned} 项"))
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x767676)),
            hspace(),
            text("Esc 关闭")
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x767676)),
        ]
        .padding([4, 4])
        .into()
    }

    /// 精简版内容：单列灰底圆角行（原版 native 口径）
    fn native_content(&self, items: &[&ClipEntry]) -> Element<'_, Message> {
        if items.is_empty() {
            return empty_view();
        }
        let mut list = column![].spacing(6);
        for e in items {
            list = list.push(native_row(e));
        }
        scrollable(container(list).width(Length::Fill))
            .height(Length::Fill)
            .into()
    }

    /// 设置视图：Win10 剪贴板设置口径（历史开关 / 隐私模式 / 排除应用 / 面板样式）
    fn settings_view(&self) -> Element<'_, Message> {
        let cfg = &self.cfg;
        let toggle = |label: &'static str, on: bool, msg: Message| -> Element<'static, Message> {
            row![
                text(label).size(12).font(PANEL_FONT).color(color!(0x1a1a1a)),
                hspace(),
                button(
                    text(if on { "开" } else { "关" })
                        .size(11)
                        .font(PANEL_FONT)
                        .color(if on { color!(0xffffff) } else { color!(0x555555) }),
                )
                .padding([3, 12])
                .style(move |_, _| button::Style {
                    background: Some(if on { color!(0x0078d7) } else { color!(0xe5e5e5) }.into()),
                    border: iced::Border {
                        color: iced::Color::TRANSPARENT,
                        width: 0.0,
                        radius: 2.0.into(),
                    },
                    ..Default::default()
                })
                .on_press(msg),
            ]
            .into()
        };
        let style_row = row![
            text("面板样式").size(12).font(PANEL_FONT).color(color!(0x1a1a1a)),
            hspace(),
            Self::header_button(
                text(if self.enhanced { "增强版" } else { "精简版" })
                    .size(11)
                    .font(PANEL_FONT)
                    .color(color!(0x0078d7))
                    .into(),
            )
            .on_press(Message::StyleSwitch),
        ];
        let body = column![
            row![
                text("剪贴板设置").size(14).font(PANEL_FONT).color(color!(0x1a1a1a)),
                hspace(),
                Self::header_button(
                    text("返回").size(11).font(PANEL_FONT).color(color!(0x555555)).into(),
                )
                .on_press(Message::SettingsClose),
            ],
            container(toggle("剪贴板历史", cfg.clipboard_history,
                Message::HistoryToggled(!cfg.clipboard_history)))
                .padding([10, 10])
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    border: iced::Border { color: color!(0xe2e2e2), width: 1.0, radius: 3.0.into() },
                    ..Default::default()
                }),
            container(toggle("隐私模式（不记录历史）", cfg.clipboard_privacy,
                Message::PrivacyToggled(!cfg.clipboard_privacy)))
                .padding([10, 10])
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    border: iced::Border { color: color!(0xe2e2e2), width: 1.0, radius: 3.0.into() },
                    ..Default::default()
                }),
            container(style_row)
                .padding([10, 10])
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    border: iced::Border { color: color!(0xe2e2e2), width: 1.0, radius: 3.0.into() },
                    ..Default::default()
                }),
            text("排除应用（WM_CLASS，逗号分隔）")
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x767676)),
            text_input("如：PasswordManager,1Password", &cfg.clipboard_exclude_apps)
                .size(12)
                .font(PANEL_FONT)
                .padding([6, 8])
                .on_input(Message::ExcludeAppsChanged),
            text("修改即时写回配置；隐私模式/排除应用下次复制生效")
                .size(10)
                .font(PANEL_FONT)
                .color(color!(0x9a9a9a)),
        ]
        .spacing(8);
        scrollable(container(body).width(Length::Fill).padding(4))
            .height(Length::Fill)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(stream_refresh)
    }
}

// ---------------- 条目 UI ----------------

/// 空状态（两样式共用文案口径）
fn empty_view() -> Element<'static, Message> {
    container(
        column![
            text("剪贴板为空").size(14).font(PANEL_FONT).color(color!(0x555555)),
            text("复制文本或图片后，按 Super+V 查看历史")
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x9a9a9a)),
        ]
        .spacing(6),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

/// 图片条目的缩略占位框（无 iced image 特性：灰底框 + 居中"[图片]"），
/// 尺寸按样式取 THUMB_NATIVE / THUMB_ENHANCED，定尺寸防撑高行/卡片
fn thumb_box(box_wh: (f32, f32)) -> Element<'static, Message> {
    container(text("[图片]").size(11).font(PANEL_FONT).color(color!(0x8a8a8a)))
        .width(box_wh.0)
        .height(box_wh.1)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_| container::Style {
            background: Some(color!(0xf0f0f0).into()),
            border: iced::Border {
                color: color!(0xd9d9d9),
                width: 1.0,
                radius: 2.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// 精简版点击区域：无边框、铺满整行，仅悬停淡蓝（外层卡片统一提供白底边框）
fn native_clickable(
    inner: impl Into<Element<'static, Message>>,
    id: String,
    kind: ClipKind,
) -> iced::widget::Button<'static, Message> {
    button(container(inner).width(Length::Fill).height(Length::Fill))
        .padding(0)
        .width(Length::Fill)
        .style(|_, status| {
            let bg = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                color!(0xe8f0fe)
            } else {
                iced::Color::TRANSPARENT
            };
            button::Style {
                background: Some(bg.into()),
                border: iced::Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: 2.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(Message::Paste(id, kind))
}

/// 精简版行：左缩略图/占位，中间两行文本（预览 + 元信息），右图钉 + 叉号
fn native_row(e: &ClipEntry) -> Element<'static, Message> {
    let id = e.id.clone();
    let kind = e.kind;
    let pinned = e.pinned;
    let preview = if e.kind == ClipKind::Image {
        String::new()
    } else {
        e.preview.clone()
    };
    let meta = match e.kind {
        ClipKind::Image => format!("图片 · {:.1} KB", e.size as f64 / 1024.0),
        ClipKind::Text | ClipKind::File | ClipKind::Link => {
            format!("{} · {}", fmt_size(e.size), fmt_ts(e.ts))
        }
    };

    let body = column![
        text(preview)
            .size(12)
            .font(PANEL_FONT)
            .color(color!(0x1a1a1a)),
        text(meta).size(10).font(PANEL_FONT).color(color!(0x767676)),
    ]
    .spacing(2);

    let mut main = row![].spacing(10).align_y(iced::alignment::Vertical::Center);
    if e.kind == ClipKind::Image {
        main = main.push(thumb_box(THUMB_NATIVE));
    }
    main = main.push(
        container(body)
            .width(Length::Fill)
            .center_y(Length::Shrink),
    );

    let pin_label = if pinned { "已固定" } else { "固定" };
    let pin_color = if pinned { color!(0x0078d7) } else { color!(0x555555) };
    let actions = row![
        button(text(pin_label).size(10).font(PANEL_FONT).color(pin_color))
            .padding([3, 6])
            .style(ghost_button_style)
            .on_press(Message::PinToggled(id.clone())),
        button(text("✕").size(10).font(PANEL_FONT).color(color!(0x767676)))
            .padding([3, 6])
            .style(ghost_button_style)
            .on_press(Message::Delete(id.clone())),
    ]
    .spacing(2)
    .align_y(iced::alignment::Vertical::Center);

    // 单层白底圆角卡片，点击区铺满左侧剩余宽度，操作按钮贴右对齐
    let full = row![native_clickable(main, id.clone(), kind), actions]
        .spacing(4)
        .padding([8, 10])
        .width(Length::Fill)
        .align_y(iced::alignment::Vertical::Center);

    container(full)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(color!(0xffffff).into()),
            border: iced::Border {
                color: if pinned { color!(0x0078d7) } else { color!(0xe2e2e2) },
                width: 1.0,
                radius: 3.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// 增强版卡片：操作行（图钉 + 叉号）+ 居中缩略框 / 3 行预览（186x110）
fn enhanced_card(e: &ClipEntry) -> Element<'static, Message> {
    let id = e.id.clone();
    let pinned = e.pinned;
    let actions = row![
        button(text(if pinned { "📌" } else { "–" }).size(11).color(if pinned {
            color!(0x0078d7)
        } else {
            color!(0xa0a0a0)
        }))
        .padding(2)
        .style(ghost_button_style)
        .on_press(Message::PinToggled(id.clone())),
        hspace(),
        button(text("✕").size(11).color(color!(0xa0a0a0)))
            .padding(2)
            .style(ghost_button_style)
            .on_press(Message::Delete(id.clone())),
    ]
    .width(Length::Fill);

    let body: Element<'static, Message> = if e.kind == ClipKind::Image {
        thumb_box(THUMB_ENHANCED)
    } else {
        container(
            text(e.preview.clone())
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x1a1a1a)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_y(Length::Fill)
        .into()
    };

    container(
        column![actions, body].spacing(4),
    )
    .width(CARD_W)
    .height(CARD_H)
    .padding([6, 9])
    .style(move |_| container::Style {
        background: Some(color!(0xffffff).into()),
        border: iced::Border {
            color: if pinned { color!(0x0078d7) } else { color!(0xe2e2e2) },
            width: 1.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    })
    .into()
}

/// Win10 幽灵按钮样式：常态透明无边框，悬停浅灰、按下更深。
/// 统一头部与条目操作按钮（默认样式是 iced 蓝底，与 Win10 浅色主题不符）
fn ghost_button_style(_theme: &Theme, status: button::Status) -> button::Style {
    let background = match status {
        button::Status::Hovered => Some(color!(0xe9e9e9).into()),
        button::Status::Pressed => Some(color!(0xdcdcdc).into()),
        _ => None,
    };
    button::Style {
        background,
        border: iced::Border {
            color: iced::Color::TRANSPARENT,
            width: 0.0,
            radius: 2.0.into(),
        },
        ..Default::default()
    }
}

fn fmt_size(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    }
}

fn fmt_ts(ts: u64) -> String {
    let now = super::unix_now();
    let d = now.saturating_sub(ts);
    match d {
        0..=59 => "刚刚".into(),
        60..=3599 => format!("{} 分钟前", d / 60),
        3600..=86_399 => format!("{} 小时前", d / 3600),
        _ => format!("{} 天前", d / 86_400),
    }
}

fn stream_refresh() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(4, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        loop {
            futures_timer::Delay::new(Duration::from_millis(
                REFRESH_MS.load(Ordering::Relaxed),
            ))
            .await;
            if out.send(Message::Tick).await.is_err() {
                break;
            }
        }
    })
}

fn panel_new() -> (ClipPanel, Task<Message>) {
    (ClipPanel::new(), Task::none())
}

/// 样式切换自重启：先删 pidfile（放行新实例），再拉起自身并退出当前进程
fn restart_self() {
    let _ = std::fs::remove_file(crate::taskbar::runtime_dir().join("clipboard_panel.pid"));
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("clipboard_panel"));
    let _ = std::process::Command::new(exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    std::process::exit(0);
}

/// 防双开：clipboard_panel.pid + 进程名校验
fn guard_single_instance() {
    let dir = crate::taskbar::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let pid_path = dir.join("clipboard_panel.pid");
    if let Ok(s) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = s.trim().parse::<i32>() {
            let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim().starts_with("clipboard_panel")
                || comm.trim().starts_with("win10taskmon-clipboard")
            {
                eprintln!("clipboard_panel 已在运行 (pid {pid})");
                std::process::exit(0);
            }
        }
    }
    let _ = std::fs::write(&pid_path, std::process::id().to_string());
}

/// 点击窗口外收起（Win10 原生 Win+V 口径）：
/// 独立 X11 连接以 ~30ms 轮询 query_pointer 的按键边沿（按下瞬间），
/// 若按下坐标落在面板矩形外则发 Exit；不 grab 指针，不影响其它应用的正常点击。
fn outside_click_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(4, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        let Ok((conn, _)) = x11rb::connect(None) else {
            return;
        };
        let root = conn.setup().roots[0].root;
        let mut prev_pressed = false;
        loop {
            futures_timer::Delay::new(Duration::from_millis(12)).await;
            let Some(reply) = conn.query_pointer(root).ok().and_then(|c| c.reply().ok()) else {
                continue;
            };
            let pressed = reply.mask.intersects(
                KeyButMask::BUTTON1
                    | KeyButMask::BUTTON2
                    | KeyButMask::BUTTON3
                    | KeyButMask::BUTTON4
                    | KeyButMask::BUTTON5,
            );
            let just_pressed = pressed && !prev_pressed;
            prev_pressed = pressed;
            if just_pressed {
                let (x, y, w, h) = panel_rect();
                let px = reply.root_x as f32;
                let py = reply.root_y as f32;
                let inside = px >= x && px <= x + w && py >= y && py <= y + h;
                if !inside {
                    let _ = out.send(Message::Exit).await;
                    break;
                }
            }
        }
    })
}

/// Esc 关闭（两样式共用原版 key-press 口径）；
/// iced 0.14 无 on_key_press 助手，用 keyboard::listen 过滤映射
fn esc_subscription() -> Subscription<Message> {
    keyboard::listen().map(|ev| match ev {
        keyboard::Event::KeyPressed {
            key: Key::Named(Named::Escape),
            ..
        }
        | keyboard::Event::KeyReleased {
            key: Key::Named(Named::Escape),
            ..
        } => Message::Exit,
        _ => Message::Tick, // 无操作
    })
}

/// 面板进程入口（src/bin/clipboard_panel.rs 调用）
pub fn run() -> iced::Result {
    guard_single_instance();
    let font = load_cjk_font();
    let style = load_style();
    let (w, h) = if style == "enhanced" {
        (ENHANCED_W, ENHANCED_H)
    } else {
        (NATIVE_W, NATIVE_H)
    };
    let (x, y) = panel_origin(w, h);
    set_panel_rect(x, y, w, h);

    let mut app = iced::application(panel_new, ClipPanel::update, ClipPanel::view)
        .subscription(|p: &ClipPanel| {
            Subscription::batch([
                p.subscription(),
                esc_subscription(),
                Subscription::run(outside_click_stream),
            ])
        })
        .theme(|_: &ClipPanel| Theme::Light)
        .title("剪贴板")
        .window(window::Settings {
            platform_specific: window::settings::PlatformSpecific {
                application_id: "clipboard_panel".into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .window_size(iced::Size::new(w, h))
        .position(iced::window::Position::Specific(iced::Point::new(x, y)))
        .level(window::Level::AlwaysOnTop)
        .resizable(false)
        .decorations(false)
        .default_font(PANEL_FONT);
    if !font.is_empty() {
        app = app.font(font);
    }
    set_taskbar_hidden(std::process::id());
    app.run()
}

/// 出现位置：跟随光标（Win10 原生 Win+V 口径）——光标作为面板左上角锚点，
/// 略偏移避免遮挡光标；靠近屏幕右/下边缘时自动向左/上翻转，保证面板完整可见。
/// 光标读取失败则回退到右上角。
fn panel_origin(w: f32, h: f32) -> (f32, f32) {
    let (sw, sh) = screen_size();
    let (sw, sh) = (sw as f32, sh as f32);
    let margin = 8.0;
    let offset = 6.0;
    let Some((cx, cy)) = cursor_position() else {
        return (sw - w - margin, 54.0);
    };
    // 目标：面板左上角落在光标右下 offset 处；放不下则翻到光标左/上方
    let mut x = cx + offset;
    if x + w > sw - margin {
        x = cx - w - offset;
    }
    let mut y = cy + offset;
    if y + h > sh - margin {
        y = cy - h - offset;
    }
    // 最终夹逼到屏幕内（光标贴近边角时仍完整可见）
    x = x.clamp(margin, (sw - w - margin).max(margin));
    y = y.clamp(margin, (sh - h - margin).max(margin));
    (x, y)
}

/// 读取当前光标坐标（`xdotool getmouselocation --shell` 输出 X=… / Y=…）
fn cursor_position() -> Option<(f32, f32)> {
    let out = std::process::Command::new("xdotool")
        .args(["getmouselocation", "--shell"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let mut x = None;
    let mut y = None;
    for line in s.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k {
                "X" => x = v.trim().parse::<f32>().ok(),
                "Y" => y = v.trim().parse::<f32>().ok(),
                _ => {}
            }
        }
    }
    Some((x?, y?))
}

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
