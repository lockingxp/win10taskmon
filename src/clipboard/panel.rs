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

use crate::i18n::t;
use crate::tformat;
use super::{ClipEntry, ClipKind};
use crate::taskbar::panel::{load_cjk_font, set_taskbar_hidden, PANEL_FONT};
use iced::futures::SinkExt;
use iced::keyboard::{self, key::Named, Key};
use iced::widget::{button, column, container, mouse_area, row, scrollable, svg, text, text_input, Button, Space};
use iced::{color, font, window, Element, Length, Subscription, Task, Theme};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
#[cfg(unix)]
use x11rb::connection::Connection;
#[cfg(unix)]
use x11rb::protocol::xproto::{ConnectionExt, KeyButMask};
use std::time::Duration;

/// 与 Python 版一致的 CJK 粗体（标题/空状态标题）
const PANEL_FONT_BOLD: iced::Font = iced::Font {
    weight: font::Weight::Bold,
    ..PANEL_FONT
};

// ---------------- Win10 Segoe MDL2 风格线性 SVG 图标（零外部素材，与 winv-clipboard 同源） ----------------
const SVG_PIN: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">
<path d="M5.5 2 L10.5 2 L10 6 L12 8 L11.2 9 L8.6 8.4 L8.4 13.5 L7.6 13.5 L7.4 8.4 L4.8 9 L4 8 L6 6 Z"
 fill="none" stroke="{color}" stroke-width="1.2" stroke-linejoin="round"/></svg>"#;
const SVG_PIN_FILLED: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">
<path d="M5.5 2 L10.5 2 L10 6 L12 8 L11.2 9 L8.6 8.4 L8.4 13.5 L7.6 13.5 L7.4 8.4 L4.8 9 L4 8 L6 6 Z"
 fill="{color}" stroke="{color}" stroke-width="1.0" stroke-linejoin="round"/></svg>"#;
const SVG_CLOSE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16">
<path d="M4 4 L12 12 M12 4 L4 12" stroke="{color}" stroke-width="1.5" stroke-linecap="round"/></svg>"#;
const SVG_GEAR: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24">
<path fill="{color}" fill-rule="evenodd" d="M19.43 12.98c.04-.32.07-.65.07-.98s-.03-.66-.08-.98l2.11-1.65c.19-.15.24-.42.12-.64l-2-3.46c-.12-.22-.37-.31-.6-.22l-2.49 1c-.52-.4-1.07-.73-1.68-.98l-.38-2.65C14.46 2.18 14.25 2 14 2h-4c-.25 0-.46.18-.5.42l-.38 2.65c-.61.25-1.17.59-1.68.98l-2.49-1c-.23-.09-.48 0-.6.22l-2 3.46c-.13.22-.07.49.12.64l2.11 1.65c-.05.32-.08.66-.08.98s.03.66.08.98l-2.11 1.65c-.19.15-.24.42-.12.64l2 3.46c.12.22.37.31.6.22l2.49-1c.52.4 1.07.73 1.68.98l.38 2.65c.05.24.26.42.5.42h4c.25 0 .46-.18.5-.42l.38-2.65c.61-.25 1.17-.58 1.68-.98l2.49 1c.23.09.48 0 .6-.22l2-3.46c.12-.22.07-.49-.12-.64l-2.1-1.65zM12 15.5c-1.93 0-3.5-1.57-3.5-3.5s1.57-3.5 3.5-3.5 3.5 1.57 3.5 3.5-1.57 3.5-3.5 3.5z"/></svg>"#;
const SVG_CLIPBOARD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32" viewBox="0 0 32 32">
<rect x="5" y="5" width="22" height="24" rx="2.5" fill="{bg}" stroke="{fg}" stroke-width="1.8"/>
<rect x="11" y="3" width="10" height="5" rx="1.5" fill="{bg}" stroke="{fg}" stroke-width="1.8"/>
<path d="M10 14 L22 14 M10 19 L22 19 M10 24 L17 24" stroke="{fg}" stroke-width="1.6" stroke-linecap="round"/></svg>"#;
const SVG_FILE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<path d="M5 2.5 L14 2.5 L19 7.5 L19 21.5 L5 21.5 Z" fill="#eef5fc" stroke="#4a86c8" stroke-width="1.3" stroke-linejoin="round"/>
<path d="M14 2.5 L14 7.5 L19 7.5" fill="none" stroke="#4a86c8" stroke-width="1.3"/></svg>"##;

fn svg_icon(template: &str, size: f32, color_hex: &str) -> Element<'static, Message> {
    let data = template.replace("{color}", color_hex);
    svg(svg::Handle::from_memory(data.into_bytes()))
        .width(size)
        .height(size)
        .into()
}

/// 透明图标按钮：hover #e6f2fc，固定项图钉常亮 #cce8ff（原版 .icon-btn / .card-btn）
fn icon_button(
    icon: Element<'static, Message>,
    size: (f32, f32),
    msg: Message,
    pinned: bool,
) -> Button<'static, Message> {
    button(icon)
        .width(size.0)
        .height(size.1)
        .padding(1)
        .style(move |_, status| {
            let bg = if pinned {
                color!(0xcce8ff)
            } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                color!(0xe6f2fc)
            } else {
                iced::Color::TRANSPARENT
            };
            button::Style {
                background: Some(bg.into()),
                border: iced::Border {
                    color: iced::Color::TRANSPARENT,
                    width: 0.0,
                    radius: 3.0.into(),
                },
                ..Default::default()
            }
        })
        .on_press(msg)
}

/// 链接文字按钮（原版 .link-btn：#0078d7、hover #e6f2fc）
fn link_button(label: &'static str, size: f32, msg: Message) -> Button<'static, Message> {
    button(text(label).size(size).font(PANEL_FONT).color(color!(0x0078d7)))
        .padding([4, 8])
        .style(|_, status| button::Style {
            background: if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                Some(color!(0xe6f2fc).into())
            } else {
                None
            },
            border: iced::Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: 3.0.into(),
            },
            ..Default::default()
        })
        .on_press(msg)
}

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

/// 页签：全部 / 文本 / 图片 / 文件 / 链接（增强版专用，与原版 TABS 一致）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    All,
    Text,
    Image,
    File,
    Link,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::All, Tab::Text, Tab::Image, Tab::File, Tab::Link];
    fn label(self) -> &'static str {
        match self {
            Tab::All => t("全部", "All"),
            Tab::Text => t("文本", "Text"),
            Tab::Image => t("图片", "Image"),
            Tab::File => t("文件", "Files"),
            Tab::Link => t("链接", "Links"),
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    /// 重读索引（monitor 入库后自动出现）
    Tick,
    SearchChanged(String),
    TabSelected(Tab),
    PinFilterToggled,
    /// 点击条目 → 粘回并退出
    Paste(String, ClipKind),
    PinToggled(String),
    Delete(String),
    ClearAll,
    /// 切换 win10 精简 / enhanced 增强样式（保存 + 自重启）
    StyleSwitch,
    /// 鼠标进入/离开条目：控制图钉与删除按钮仅悬停显示
    RowHover(Option<String>),
    /// 进入/返回剪贴板设置视图
    SettingsOpen,
    SettingsClose,
    /// 设置项：对齐 Python SettingsWindow 全部可写项
    ExcludeAppsChanged(String),
    HotkeyChanged(String),
    MaxItemsChanged(String),
    HistoryPolicySelected(HistoryPolicy),
    ClearOnRebootToggled(bool),
    AutoClearMinutesChanged(String),
    AutostartToggled(bool),
    Exit,
}

/// 历史记录策略（三选一互斥，对齐 Python 设置窗口）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryPolicy {
    Persist,
    Memory,
    Privacy,
}

impl HistoryPolicy {
    fn from_cfg(cfg: &crate::config::Config) -> Self {
        if cfg.clipboard_privacy {
            Self::Privacy
        } else if cfg.clipboard_persist {
            Self::Persist
        } else {
            Self::Memory
        }
    }
}

fn hspace() -> Space {
    Space::new().width(Length::Fill)
}

struct ClipPanel {
    entries: Vec<ClipEntry>,
    filter: String,
    tab: Tab,
    /// 仅显示已固定条目（增强版独立图钉筛选按钮）
    pin_only: bool,
    enhanced: bool,
    /// 是否处于设置视图
    settings: bool,
    /// 当前鼠标悬停的条目 id（图钉/× 仅悬停显示）
    hovered: Option<String>,
    /// 设置项（来自主配置，写回即时生效）
    cfg: crate::config::Config,
}

impl ClipPanel {
    fn new() -> Self {
        Self {
            entries: super::load_entries(),
            filter: String::new(),
            tab: Tab::All,
            pin_only: false,
            enhanced: load_style() == "enhanced",
            settings: false,
            hovered: None,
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
                Tab::File => e.kind == ClipKind::File,
                Tab::Link => e.kind == ClipKind::Link,
            })
            .filter(|e| !self.pin_only || e.pinned)
            .filter(|e| {
                f.is_empty()
                    || e.preview.to_lowercase().contains(&f)
                    || (e.kind == ClipKind::Image && t("图片 image", "Image").contains(&f))
            })
            .collect()
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.entries = super::load_entries();
            }
            Message::RowHover(id) => self.hovered = id,
            Message::SearchChanged(v) => self.filter = v,
            Message::TabSelected(t) => {
                self.tab = t;
                self.pin_only = false;
            }
            Message::PinFilterToggled => self.pin_only = !self.pin_only,
            Message::Paste(id, kind) => {
                // 优先用 Unix datagram socket 即时通知 monitor（无 120ms 轮询量化），
                // 失败再回退写 paste_cmd.json。随后立即退出，焦点回到目标窗口。
                let cmd = format!("{{\"id\":\"{}\",\"kind\":\"{}\"}}", id, kind.as_str());
                #[cfg(unix)]
                let socket_sent = {
                    use std::os::unix::net::UnixDatagram;
                    UnixDatagram::unbound()
                        .and_then(|s| s.send_to(cmd.as_bytes(), super::paste_sock_path()))
                        .is_ok()
                };
                #[cfg(not(unix))]
                let socket_sent = false;
                if !socket_sent {
                    if let Some(dir) = super::paste_cmd_path().parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    let _ = std::fs::write(super::paste_cmd_path(), cmd);
                }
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
            Message::ExcludeAppsChanged(v) => {
                self.cfg.clipboard_exclude_apps = v;
                self.cfg.save();
            }
            Message::HotkeyChanged(v) => {
                self.cfg.clipboard_hotkey = v;
                self.cfg.save();
            }
            Message::MaxItemsChanged(v) => {
                if let Ok(n) = v.parse::<u32>() {
                    self.cfg.clipboard_max_items = n.clamp(1, 500);
                    self.cfg.save();
                }
            }
            Message::HistoryPolicySelected(policy) => {
                match policy {
                    HistoryPolicy::Persist => {
                        self.cfg.clipboard_privacy = false;
                        self.cfg.clipboard_persist = true;
                    }
                    HistoryPolicy::Memory => {
                        self.cfg.clipboard_privacy = false;
                        self.cfg.clipboard_persist = false;
                    }
                    HistoryPolicy::Privacy => {
                        self.cfg.clipboard_privacy = true;
                        self.cfg.clipboard_persist = false;
                    }
                }
                self.cfg.save();
            }
            Message::ClearOnRebootToggled(v) => {
                self.cfg.clipboard_clear_on_reboot = v;
                self.cfg.save();
            }
            Message::AutoClearMinutesChanged(v) => {
                if let Ok(n) = v.parse::<u32>() {
                    self.cfg.clipboard_auto_clear_minutes = n.min(1440);
                    self.cfg.save();
                }
            }
            Message::AutostartToggled(v) => {
                self.cfg.clipboard_autostart = v;
                self.cfg.save();
                set_autostart(v);
            }
            Message::Exit => std::process::exit(0),
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let pinned_count = self.entries.iter().filter(|e| e.pinned).count();
        let mut root = column![].spacing(0);

        // 标题行（对齐 Python .header：白底 + 1px #ededed 底线，margin 16/12/10/10）
        let mut header = row![
            text(t("剪贴板", "Clipboard")).size(15).font(PANEL_FONT_BOLD).color(color!(0x1a1a1a)),
            hspace(),
            link_button(t("全部清除", "Clear all"), 12.0, Message::ClearAll),
        ]
        .spacing(6);
        if self.enhanced {
            header = header.push(icon_button(
                svg_icon(
                    if self.pin_only { SVG_PIN_FILLED } else { SVG_PIN },
                    15.0,
                    if self.pin_only { "#0078d7" } else { "#767676" },
                ),
                (24.0, 24.0),
                Message::PinFilterToggled,
                false,
            ));
        }
        header = header.push(icon_button(
            svg_icon(SVG_GEAR, 15.0, "#4a4a4a"),
            (24.0, 24.0),
            Message::SettingsOpen,
            false,
        ));
        root = root.push(
            container(header)
                .padding(iced::Padding { top: 10.0, right: 12.0, bottom: 10.0, left: 16.0 })
                .width(Length::Fill)
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    ..Default::default()
                }),
        );
        // 仅底边 1px #ededed（Python .header border-bottom）
        root = root.push(
            container(Space::new().width(Length::Fill).height(1.0))
                .style(|_| container::Style {
                    background: Some(color!(0xededed).into()),
                    ..Default::default()
                }),
        );

        if self.settings {
            root = root.push(self.settings_view());
        } else {
            let items = self.filtered();
            if self.enhanced {
                root = root.push(self.enhanced_toolbar());
                root = root.push(self.enhanced_content(&items));
                root = root.push(
                    container(Space::new().width(Length::Fill).height(1.0))
                        .style(|_| container::Style {
                            background: Some(color!(0xededed).into()),
                            ..Default::default()
                        }),
                );
                root = root.push(self.enhanced_statusbar(items.len(), pinned_count));
            } else {
                root = root.push(self.native_content(&items));
            }
        }

        container(root)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(color!(0xffffff).into()),
                border: iced::Border {
                    color: color!(0xc6c6c6),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// 增强版页签栏：全部/文本/图片/文件/链接 + 搜索框（原版 .toolbar / .tab / .search 口径）
    fn enhanced_toolbar(&self) -> Element<'_, Message> {
        let tabs: Element<'_, Message> = Tab::ALL
            .iter()
            .fold(row![].spacing(2), |r, t| {
                let selected = *t == self.tab;
                let label = text(t.label())
                    .size(12)
                    .font(if selected { PANEL_FONT_BOLD } else { PANEL_FONT })
                    .color(if selected { color!(0x0078d7) } else { color!(0x4a4a4a) });
                let under = container(Space::new().width(Length::Fill).height(2.0))
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(if selected {
                            color!(0x0078d7)
                        } else {
                            iced::Color::TRANSPARENT
                        }.into()),
                        ..Default::default()
                    });
                r.push(
                    button(column![label, under].spacing(4).align_x(iced::alignment::Horizontal::Center))
                        .width(52.0)
                        .padding(iced::Padding { top: 6.0, right: 8.0, bottom: 0.0, left: 8.0 })
                        .style(|_, status| button::Style {
                            background: if matches!(status, button::Status::Hovered) {
                                Some(color!(0xf4f4f4).into())
                            } else {
                                None
                            },
                            border: iced::Border {
                                color: iced::Color::TRANSPARENT,
                                width: 0.0,
                                radius: 0.0.into(),
                            },
                            ..Default::default()
                        })
                        .on_press(Message::TabSelected(*t)),
                )
            })
            .into();

        row![tabs, hspace(),
            text_input(t("搜索剪贴板历史", "Search clipboard history"), &self.filter)
                .size(12)
                .font(PANEL_FONT)
                .width(190.0)
                .padding([3, 8])
                .style(|_, status| {
                    let focused = matches!(status, iced::widget::text_input::Status::Focused { .. });
                    iced::widget::text_input::Style {
                        background: iced::Background::Color(if focused { color!(0xffffff) } else { color!(0xf2f2f2) }),
                        border: iced::Border {
                            color: if focused { color!(0x0078d7) } else { iced::Color::TRANSPARENT },
                            width: 1.0,
                            radius: 3.0.into(),
                        },
                        icon: color!(0x767676),
                        placeholder: color!(0x8a8a8a),
                        value: color!(0x262626),
                        selection: color!(0xcce8ff),
                    }
                })
                .on_input(Message::SearchChanged),
        ]
        .spacing(4)
        .padding(iced::Padding { top: 6.0, right: 12.0, bottom: 6.0, left: 10.0 })
        .into()
    }

    /// 增强版内容：三列卡片网格（原版 FlowBox 3 列口径）
    fn enhanced_content(&self, items: &[&ClipEntry]) -> Element<'_, Message> {
        if items.is_empty() {
            return empty_view();
        }
        // iced 0.14 无 FlowBox/Wrap：手动每行 3 张定宽卡片（648/3≈198）
        let mut rows = column![].spacing(10);
        for (ri, chunk) in items.chunks(3).enumerate() {
            let mut r = row![].spacing(10);
            for (ci, e) in chunk.iter().enumerate() {
                let hovered = self.hovered.as_deref() == Some(e.id.as_str());
                r = r.push(
                    mouse_area(enhanced_card(e, ri * 3 + ci, hovered))
                        .on_enter(Message::RowHover(Some(e.id.clone())))
                        .on_exit(Message::RowHover(None)),
                );
            }
            rows = rows.push(r);
        }
        scrollable(container(rows).width(Length::Fill).padding(iced::Padding { top: 12.0, right: 14.0, bottom: 12.0, left: 14.0 }))
            .height(Length::Fill)
            .into()
    }

    /// 增强版状态栏：左统计（含隐私提示）+ 右快捷键提示（原版 .statusbar 口径）
    fn enhanced_statusbar(&self, total: usize, pinned: usize) -> Element<'_, Message> {
        let privacy = self.cfg.clipboard_privacy;
        let mut left = row![
            text(tformat!("共 {total} 项 · 已固定 {pinned} 项", "{total} items · {pinned} pinned"))
                .size(10)
                .font(PANEL_FONT)
                .color(color!(0x767676)),
        ]
        .spacing(8);
        if privacy {
            left = left.push(
                text(t("· 隐私模式：不记录历史", "· Privacy mode: history not recorded"))
                    .size(10)
                    .font(PANEL_FONT_BOLD)
                    .color(color!(0xc75600)),
            );
        }
        container(
            row![left, hspace(),
                text(t("1-9 快速粘贴   ·   Esc 关闭", "1-9 quick paste   ·   Esc close"))
                    .size(10)
                    .font(PANEL_FONT)
                    .color(color!(0x767676)),
            ]
            .padding([6, 14]),
        )
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(color!(0xf7f7f7).into()),
            ..Default::default()
        })
        .into()
    }

    /// 精简版内容：单列灰底圆角行（原版 .row-item / FlowBox 口径：行间距 12、边距 12）
    fn native_content(&self, items: &[&ClipEntry]) -> Element<'_, Message> {
        if items.is_empty() {
            return empty_view();
        }
        let mut list = column![].spacing(12);
        for e in items {
            let hovered = self.hovered.as_deref() == Some(e.id.as_str());
            list = list.push(
                mouse_area(native_row(e, hovered))
                    .on_enter(Message::RowHover(Some(e.id.clone())))
                    .on_exit(Message::RowHover(None)),
            );
        }
        scrollable(container(list).width(Length::Fill).padding(iced::Padding { top: 8.0, right: 12.0, bottom: 8.0, left: 12.0 }))
            .height(Length::Fill)
            .into()
    }

    /// 设置视图：对齐 Python SettingsWindow 全部设置项（样式/热键/上限/三选一策略/
    /// 重启清空/自动清除/排除应用/登录自启/合规提示），即时写回主配置
    fn settings_view(&self) -> Element<'_, Message> {
        let cfg = &self.cfg;
        let max_items = cfg.clipboard_max_items.to_string();
        let auto_clear = cfg.clipboard_auto_clear_minutes.to_string();
        let policy = HistoryPolicy::from_cfg(cfg);
        let toggle = |label: &'static str, on: bool, msg: Message| -> Element<'static, Message> {
            row![
                text(label).size(12).font(PANEL_FONT).color(color!(0x1a1a1a)),
                hspace(),
                button(
                    text(if on { t("开", "On") } else { t("关", "Off") })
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
        let choice = |label: &'static str, selected: bool, msg: Message| -> Element<'static, Message> {
            button(
                row![
                    text(if selected { "● " } else { "○ " })
                        .size(11)
                        .font(PANEL_FONT)
                        .color(if selected { color!(0x0078d7) } else { color!(0x8a8a8a) }),
                    text(label).size(12).font(PANEL_FONT).color(color!(0x1a1a1a)),
                ]
                .spacing(2),
            )
            .padding([5, 8])
            .width(Length::Fill)
            .style(move |_, _| button::Style {
                background: Some(if selected { color!(0xe8f0fe) } else { color!(0xffffff) }.into()),
                border: iced::Border {
                    color: if selected { color!(0x0078d7) } else { color!(0xe2e2e2) },
                    width: 1.0,
                    radius: 3.0.into(),
                },
                ..Default::default()
            })
            .on_press(msg)
            .into()
        };
        let heading = |label: &'static str| -> Element<'static, Message> {
            text(label).size(12).font(PANEL_FONT_BOLD).color(color!(0x0078d7)).into()
        };
        let field = |label: &'static str, control: Element<'static, Message>| -> Element<'static, Message> {
            row![
                text(label).size(11).font(PANEL_FONT).color(color!(0x353535)),
                hspace(),
                control,
            ]
            .spacing(6)
            .into()
        };
        let input_style = input_style;
        let body = column![
            row![
                text(t("剪贴板设置", "Clipboard settings")).size(15).font(PANEL_FONT_BOLD).color(color!(0x1a1a1a)),
                hspace(),
                link_button(t("返回", "Back"), 12.0, Message::SettingsClose),
            ],
            heading(t("界面样式", "Interface style")),
            choice(t("Win10 原生精简", "Win10 native compact"), !self.enhanced, Message::StyleSwitch),
            choice(t("增强版（分类 / 搜索 / 状态栏 / 徽章）", "Enhanced (tabs / search / status bar / badges)"), self.enhanced, Message::StyleSwitch),
            heading(t("常规", "General")),
            field(t("全局快捷键", "Global hotkey"),
                text_input("Super+V", &cfg.clipboard_hotkey)
                    .size(12).font(PANEL_FONT).width(150.0).padding([4, 8])
                    .style(input_style).on_input(Message::HotkeyChanged).into()),
            field(t("历史记录上限", "History limit"),
                text_input("50", &max_items)
                    .size(12).font(PANEL_FONT).width(90.0).padding([4, 8])
                    .style(input_style).on_input(Message::MaxItemsChanged).into()),
            heading(t("历史记录策略（三选一，互斥）", "History policy (choose one, mutually exclusive)")),
            choice(t("保存历史到磁盘（重启后保留）", "Save history to disk (kept after restart)"), policy == HistoryPolicy::Persist,
                Message::HistoryPolicySelected(HistoryPolicy::Persist)),
            choice(t("仅本次会话记录（不落盘，退出清空）", "Session only (no disk, cleared on exit)"), policy == HistoryPolicy::Memory,
                Message::HistoryPolicySelected(HistoryPolicy::Memory)),
            choice(t("隐私模式（不记录任何历史）", "Privacy mode (do not record any history)"), policy == HistoryPolicy::Privacy,
                Message::HistoryPolicySelected(HistoryPolicy::Privacy)),
            heading(t("自动清理与排除", "Auto-clear and exclusions")),
            field(t("自动清除(分钟, 0=关闭)", "Auto-clear (minutes, 0=off)"),
                text_input("0", &auto_clear)
                    .size(12).font(PANEL_FONT).width(90.0).padding([4, 8])
                    .style(input_style).on_input(Message::AutoClearMinutesChanged).into()),
            container(toggle(t("重启时清空未固定条目", "Clear unpinned items on restart"), cfg.clipboard_clear_on_reboot,
                Message::ClearOnRebootToggled(!cfg.clipboard_clear_on_reboot)))
                .padding([8, 10])
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    border: iced::Border { color: color!(0xe2e2e2), width: 1.0, radius: 3.0.into() },
                    ..Default::default()
                }),
            container(toggle(t("登录时自动启动", "Start at logon"), cfg.clipboard_autostart,
                Message::AutostartToggled(!cfg.clipboard_autostart)))
                .padding([8, 10])
                .style(|_| container::Style {
                    background: Some(color!(0xffffff).into()),
                    border: iced::Border { color: color!(0xe2e2e2), width: 1.0, radius: 3.0.into() },
                    ..Default::default()
                }),
            text(t("排除的应用（WM_CLASS，逗号分隔）", "Excluded apps (WM_CLASS, comma-separated)"))
                .size(11).font(PANEL_FONT).color(color!(0x767676)),
            text_input(t("如：firefox, chromium, gnome-terminal", "e.g. firefox, chromium, gnome-terminal"), &cfg.clipboard_exclude_apps)
                .size(12).font(PANEL_FONT).padding([6, 8])
                .style(input_style).on_input(Message::ExcludeAppsChanged),
            text(t("合规提示：仅本地保存、不云同步；X11 下任意进程可读剪贴板，勿记录口令或涉密信息。", "Compliance note: local only, no cloud sync; on X11 any process can read the clipboard, so do not record passwords or sensitive data."))
                .size(10).font(PANEL_FONT).color(color!(0xc75600)),
            text(t("样式/热键变更重启生效；其余即时写回配置", "Style/hotkey changes take effect after restart; all others are saved immediately"))
                .size(10).font(PANEL_FONT).color(color!(0x9a9a9a)),
        ]
        .spacing(8);
        scrollable(container(body).width(Length::Fill).padding([10, 12]))
            .height(Length::Fill)
            .into()
    }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(stream_refresh)
    }
}

// ---------------- 条目 UI ----------------

/// 空状态（对齐 Python .empty-title / .empty-sub + 48px 剪贴板 SVG）
fn empty_view() -> Element<'static, Message> {
    let clip = SVG_CLIPBOARD.replace("{bg}", "#f8f8f8").replace("{fg}", "#b4b4b4");
    container(
        column![
            svg(svg::Handle::from_memory(clip.into_bytes()))
                .width(48.0)
                .height(48.0),
            text(t("剪贴板为空", "Clipboard is empty"))
                .size(14)
                .font(PANEL_FONT_BOLD)
                .color(color!(0x4a4a4a)),
            text(t("复制文本、图片或文件后，按 Win+V 查看历史", "Copy text, an image or files, then press Win+V to view history"))
                .size(11)
                .font(PANEL_FONT)
                .color(color!(0x8a8a8a)),
        ]
        .spacing(8)
        .align_x(iced::alignment::Horizontal::Center),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .center_x(Length::Fill)
    .center_y(Length::Fill)
    .into()
}

/// 图片条目缩略图：从 blob 读入真实图片并等比缩放居中（对齐 Python load_thumbnail_image），
/// 解码/读取失败则回退灰底占位框；定尺寸防撑高行/卡片
fn thumb_box(box_wh: (f32, f32), e: &ClipEntry) -> Element<'static, Message> {
    if let Some(bytes) = super::read_blob(&e.id) {
        return iced::widget::image(iced::widget::image::Handle::from_bytes(bytes))
            .width(box_wh.0)
            .height(box_wh.1)
            .content_fit(iced::ContentFit::Contain)
            .into();
    }
    container(text(t("[图片]", "[Image]")).size(11).font(PANEL_FONT).color(color!(0x8a8a8a)))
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

/// 条目操作区：图钉与 × 仅悬停显示；已固定条目右上角常显蓝色实心图钉标志。
/// 未悬停时保留等宽占位，避免悬停切换导致文本重排抖动。
fn row_actions(id: &str, pinned: bool, hovered: bool, btn: (f32, f32)) -> Element<'static, Message> {
    if hovered {
        row![
            icon_button(
                svg_icon(
                    if pinned { SVG_PIN_FILLED } else { SVG_PIN },
                    13.0,
                    if pinned { "#0078d7" } else { "#a0a0a0" },
                ),
                btn,
                Message::PinToggled(id.to_string()),
                pinned,
            ),
            icon_button(
                svg_icon(SVG_CLOSE, 13.0, "#a0a0a0"),
                btn,
                Message::Delete(id.to_string()),
                false,
            ),
        ]
        .spacing(2)
        .align_y(iced::alignment::Vertical::Center)
        .into()
    } else if pinned {
        container(svg_icon(SVG_PIN_FILLED, 13.0, "#0078d7"))
            .width(btn.0 * 2.0 + 2.0)
            .height(btn.1)
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Center)
            .into()
    } else {
        Space::new().width(btn.0 * 2.0 + 2.0).height(btn.1).into()
    }
}

/// 精简版行：对齐 Python .row-item（灰底 #f2f2f2 / pinned #e8f1fb、圆角 4px、高 70px、
/// 左侧缩略图 72x44 或文件图标、中间 13px 两行省略文本、右侧悬停显示图钉 + 叉号）
fn native_row(e: &ClipEntry, hovered: bool) -> Element<'static, Message> {
    let id = e.id.clone();
    let kind = e.kind;
    let pinned = e.pinned;
    let preview = if e.kind == ClipKind::Image {
        t("[图片]", "[Image]").to_string()
    } else {
        let s = e.preview.replace(['\n', '\r'], " ");
        let chars: Vec<char> = s.chars().collect();
        if chars.len() > 46 {
            format!("{}…", chars[..46].iter().collect::<String>())
        } else {
            s
        }
    };
    let text_color = if e.kind == ClipKind::Link {
        color!(0x0078d7)
    } else {
        color!(0x1a1a1a)
    };

    let mut main = row![].spacing(10).align_y(iced::alignment::Vertical::Center);
    if e.kind == ClipKind::Image {
        main = main.push(thumb_box(THUMB_NATIVE, e));
    } else if e.kind == ClipKind::File {
        main = main.push(
            svg(svg::Handle::from_memory(SVG_FILE.as_bytes().to_vec()))
                .width(22.0)
                .height(22.0),
        );
    }
    main = main.push(
        container(
            text(preview)
                .size(13)
                .font(PANEL_FONT)
                .color(text_color),
        )
        .width(Length::Fill)
        .center_y(Length::Shrink),
    );

    let actions = row_actions(&id, pinned, hovered, (22.0, 22.0));

    let full = row![native_clickable(main, id.clone(), kind), actions]
        .spacing(2)
        .width(Length::Fill)
        .align_y(iced::alignment::Vertical::Center);

    container(full)
        .width(Length::Fill)
        .height(70.0)
        .padding(iced::Padding { top: 8.0, right: 10.0, bottom: 8.0, left: 12.0 })
        .style(move |_| container::Style {
            background: Some(if pinned { color!(0xe8f1fb) } else { color!(0xf2f2f2) }.into()),
            border: iced::Border {
                color: iced::Color::TRANSPARENT,
                width: 0.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn kind_label(kind: ClipKind) -> &'static str {
    match kind {
        ClipKind::Text => t("文本", "Text"),
        ClipKind::Image => t("图片", "Image"),
        ClipKind::File => t("文件", "Files"),
        ClipKind::Link => t("链接", "Links"),
    }
}

/// 增强版卡片：对齐 Python .card（186x110、#fafafa + #e5e5e5 边框、
/// 元信息头 + 20x20 SVG 图钉/叉号、居中缩略框或 3 行预览、底部数字徽章/已固定）
fn enhanced_card(e: &ClipEntry, idx: usize, hovered: bool) -> Element<'static, Message> {
    let id = e.id.clone();
    let pinned = e.pinned;
    let actions = row_actions(&id, pinned, hovered, (20.0, 20.0));

    let header = row![
        text(format!("{} · {}", kind_label(e.kind), fmt_ts(e.ts)))
            .size(10)
            .font(PANEL_FONT)
            .color(color!(0x8a8a8a)),
        hspace(),
        actions,
    ];

    let body: Element<'static, Message> = if e.kind == ClipKind::Image {
        container(thumb_box(THUMB_ENHANCED, e))
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .into()
    } else {
        let mut inner = row![].spacing(4).align_y(iced::alignment::Vertical::Top);
        if e.kind == ClipKind::File {
            inner = inner.push(
                svg(svg::Handle::from_memory(SVG_FILE.as_bytes().to_vec()))
                    .width(20.0)
                    .height(20.0),
            );
        }
        let s = e.preview.replace(['\n', '\r'], " ");
        let chars: Vec<char> = s.chars().collect();
        let shown: String = if chars.len() > 60 {
            format!("{}…", chars[..60].iter().collect::<String>())
        } else {
            s
        };
        inner = inner.push(
            text(shown)
                .size(12)
                .font(PANEL_FONT)
                .color(if e.kind == ClipKind::Link {
                    color!(0x0078d7)
                } else {
                    color!(0x262626)
                }),
        );
        container(inner)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_y(Length::Shrink)
            .into()
    };

    let mut footer = row![].spacing(4).align_y(iced::alignment::Vertical::Center);
    if idx < 9 {
        footer = footer.push(
            container(text(format!("{}", idx + 1)).size(10).font(PANEL_FONT).color(color!(0x595959)))
                .padding([0, 4])
                .style(|_| container::Style {
                    background: Some(color!(0xe8e8e8).into()),
                    border: iced::Border {
                        color: iced::Color::TRANSPARENT,
                        width: 0.0,
                        radius: 3.0.into(),
                    },
                    ..Default::default()
                }),
        );
    }
    footer = footer.push(hspace());
    if pinned {
        footer = footer.push(
            text(t("已固定", "Pinned")).size(10).font(PANEL_FONT).color(color!(0x8a8a8a)),
        );
    }
    let footer = footer.width(Length::Fill);

    container(
        column![header, body, footer].spacing(4),
    )
    .width(CARD_W)
    .height(CARD_H)
    .padding(iced::Padding { top: 7.0, right: 9.0, bottom: 6.0, left: 9.0 })
    .style(move |_| container::Style {
        background: Some(color!(0xfafafa).into()),
        border: iced::Border {
            color: color!(0xe5e5e5),
            width: 1.0,
            radius: 4.0.into(),
        },
        ..Default::default()
    })
    .into()
}

/// 设置页输入框样式：常态浅灰底，聚焦白底蓝边（对齐 Python .search:focus）
fn input_style(_theme: &Theme, status: iced::widget::text_input::Status) -> iced::widget::text_input::Style {
    let focused = matches!(status, iced::widget::text_input::Status::Focused { .. });
    iced::widget::text_input::Style {
        background: iced::Background::Color(if focused {
            color!(0xffffff)
        } else {
            color!(0xf2f2f2)
        }),
        border: iced::Border {
            color: if focused { color!(0x0078d7) } else { color!(0xe2e2e2) },
            width: 1.0,
            radius: 3.0.into(),
        },
        icon: color!(0x767676),
        placeholder: color!(0x8a8a8a),
        value: color!(0x262626),
        selection: color!(0xcce8ff),
    }
}

fn fmt_ts(ts: u64) -> String {
    let now = super::unix_now();
    let d = now.saturating_sub(ts);
    match d {
        0..=59 => t("刚刚", "Just now").into(),
        60..=3599 => tformat!("{} 分钟前", "{} min ago", d / 60),
        3600..=86_399 => tformat!("{} 小时前", "{} hr ago", d / 3600),
        _ => tformat!("{} 天前", "{} days ago", d / 86_400),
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

/// 登录自启：写/删 ~/.config/autostart/win10taskmon.desktop（对齐 Python autostart）
#[cfg(unix)]
fn set_autostart(on: bool) {
    let home = std::env::var("HOME").unwrap_or_default();
    let dir = PathBuf::from(home).join(".config/autostart");
    let path = dir.join("win10taskmon.desktop");
    if !on {
        let _ = std::fs::remove_file(path);
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("win10taskmon"));
    let main_exe = exe.with_file_name("win10taskmon");
    let exec = if main_exe.exists() {
        main_exe.to_string_lossy().into_owned()
    } else {
        "win10taskmon".to_string()
    };
    // 与主 .desktop 保持相同的 Icon/StartupWMClass，避免自启实例在任务栏
    // 退化成通用齿轮图标或与固定图标分成两项
    let content = format!(
        "[Desktop Entry]\nType=Application\nName=Win10 任务管理器\n\
         Comment=Win10-style system monitor with clipboard history\n\
         Exec={exec}\nIcon=win10taskmon\nStartupWMClass=win10taskmon\n\
         Categories=System;Utility;Monitor;\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\nNoDisplay=false\n"
    );
    let _ = std::fs::write(path, content);
}

/// Windows 外观预览：不写自启项
#[cfg(windows)]
fn set_autostart(_on: bool) {}

/// 防双开：clipboard_panel.pid + 进程名校验
#[cfg(unix)]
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

/// Windows 外观预览：仅记录 pid（不校验进程名，避免依赖 /proc）
#[cfg(windows)]
fn guard_single_instance() {
    let dir = crate::taskbar::runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(dir.join("clipboard_panel.pid"), std::process::id().to_string());
}

/// 点击窗口外收起（Win10 原生 Win+V 口径）：
/// 独立 X11 连接以 ~30ms 轮询 query_pointer 的按键边沿（按下瞬间），
/// 若按下坐标落在面板矩形外则发 Exit；不 grab 指针，不影响其它应用的正常点击。
#[cfg(unix)]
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

/// Windows 外观预览：轮询 Win32 鼠标按键与光标位置，点击面板外同样收起
#[cfg(windows)]
fn outside_click_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(4, |mut out: iced::futures::channel::mpsc::Sender<Message>| async move {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
        };
        let mut prev = false;
        loop {
            futures_timer::Delay::new(Duration::from_millis(16)).await;
            let down = |vk: i32| unsafe { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 };
            let pressed = down(VK_LBUTTON as i32) || down(VK_RBUTTON as i32) || down(VK_MBUTTON as i32);
            let just_pressed = pressed && !prev;
            prev = pressed;
            if just_pressed {
                if let Some((px, py)) = cursor_position() {
                    let (x, y, w, h) = panel_rect();
                    let inside = px >= x && px <= x + w && py >= y && py <= y + h;
                    if !inside {
                        let _ = out.send(Message::Exit).await;
                        break;
                    }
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
    crate::i18n::init(!font.is_empty());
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
        .title(t("剪贴板", "Clipboard"))
        .window(window::Settings {
            #[cfg(unix)]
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
#[cfg(unix)]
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

/// Windows 外观预览：Win32 读取光标位置
#[cfg(windows)]
fn cursor_position() -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    if unsafe { GetCursorPos(&mut p) } != 0 {
        Some((p.x as f32, p.y as f32))
    } else {
        None
    }
}

#[cfg(unix)]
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

/// Windows 外观预览：Win32 读取主屏分辨率
#[cfg(windows)]
fn screen_size() -> (u32, u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    unsafe {
        (
            GetSystemMetrics(SM_CXSCREEN) as u32,
            GetSystemMetrics(SM_CYSCREEN) as u32,
        )
    }
}
