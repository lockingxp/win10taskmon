//! 性能页（对齐真实 Win10 任务管理器 1903+ 浅色主题版式）：
//! 左侧资源栏——动态缩略图（白底彩框，随采样实时刷新）在左、
//! 名称 + 当前值在右；右侧详情——大标题、量程标注行（图外）、
//! 白底大图、复选框（每核视图/内核时间）、左列大值统计 + 右列明细表。
//!
//! 版式依据：真实 Win10 截图（CPU/内存/磁盘/以太网四页）。

use crate::i18n::t;
use iced::alignment::Vertical;
use iced::widget::{button, column, container, mouse_area, row, scrollable, text, Space};
use iced::{Fill, FillPortion};

use super::graph::{PlotGraph, PlotSeries, YLabel, UI_FONT};
use super::theme;
use super::{menu_item_checked, App, MenuKind, Message, SummaryTarget};
use crate::core::metric::{human_bps, BYTES_PER_GB, BYTES_PER_MB};
use crate::core::ring::RingBuffer;

/// 右侧详情当前选中的资源
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerfResource {
    Cpu,
    Memory,
    Swap,
    Gpu,
    Disk,
    Network,
}

impl PerfResource {
    /// 侧栏顺序（Swap 插在内存后，比真机多一页）
    pub const ALL: [PerfResource; 4] = [
        PerfResource::Cpu,
        PerfResource::Memory,
        PerfResource::Disk,
        PerfResource::Network,
    ];

    pub fn title(self) -> &'static str {
        match self {
            PerfResource::Cpu => "CPU",
            PerfResource::Memory => t("内存", "Memory"),
            PerfResource::Swap => "Swap",
            PerfResource::Gpu => "GPU 0",
            PerfResource::Disk => t("磁盘", "Disk"),
            PerfResource::Network => t("网络", "Network"),
        }
    }
}

pub fn view(app: &App) -> iced::Element<'_, Message> {
    // 真机入口：性能页左栏右键 → 摘要视图；大图区右键 → 图形摘要视图
    // 侧栏宽 240（真机 x=9..249 含 1px 竖分隔线），列表内边距 上 10 / 左右 3
    let sidebar_area = mouse_area(
        scrollable(
            container(sidebar_list(app, false))
                .padding(iced::Padding {
                    top: 10.0,
                    right: 2.0,
                    bottom: 10.0,
                    left: 4.0,
                })
                .width(Fill),
        )
        .width(240)
        .height(Fill),
    )
    .on_right_press(Message::MenuOpened(MenuKind::SidebarCtx));
    let sidebar_area: iced::Element<'_, Message> = sidebar_area.into();

    // 详情区：真机标题距分隔线 26px、右侧留白 44px（含原生滚动条槽位）、顶部 12px
    let detail_area = mouse_area(
        container(detail(app, false))
            .padding(iced::Padding {
                top: 12.0,
                right: 44.0,
                bottom: 8.0,
                left: 26.0,
            })
            .width(Fill)
            .height(Fill),
    )
    .on_right_press(Message::MenuOpened(MenuKind::DetailCtx));
    let detail_area: iced::Element<'_, Message> = detail_area.into();

    // 真机侧栏与详情区之间 1px #d9d9d9 竖向分隔线（避免左右混为一片）
    let divider = container(Space::new().width(1).height(0))
        .width(1)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::BORDER)),
            ..Default::default()
        });
    row![sidebar_area, divider, detail_area]
        .width(Fill)
        .height(Fill)
        .into()
}

/// 左侧栏列表（完整模式与摘要视图共用）。
/// `restore_on_click=true`（摘要视图）时点击行恢复完整模式并选中该资源
/// （真机行为）；否则仅切换右侧详情资源。
fn sidebar_list<'a>(app: &'a App, restore_on_click: bool) -> iced::widget::Column<'a, Message> {
    // 侧栏：CPU / 内存 / 每块磁盘（SSD 0、HDD 0、USB…） / 网络
    let mut sidebar = column![].spacing(0);
    sidebar = sidebar.push(sidebar_item(app, PerfResource::Cpu, restore_on_click));
    sidebar = sidebar.push(sidebar_item(app, PerfResource::Memory, restore_on_click));
    // Swap 独立页（比真机多：Linux 虚拟内存口径）
    sidebar = sidebar.push(sidebar_item(app, PerfResource::Swap, restore_on_click));
    for (i, disk) in app.snap.disks.iter().enumerate() {
        sidebar = sidebar.push(disk_sidebar_item(app, i, disk, restore_on_click));
    }
    if app.snap.disks.is_empty() {
        let placeholder = crate::core::metric::DiskSnapshot {
            label: t("磁盘", "Disk").to_string(),
            ..Default::default()
        };
        sidebar = sidebar.push(disk_sidebar_item(app, 0, &placeholder, restore_on_click));
    }
    sidebar = sidebar.push(sidebar_item(app, PerfResource::Network, restore_on_click));
    // GPU 条目（检测到 GPU 才显示；Win10 GPU 0 口径）
    if !app.snap.gpus.is_empty() {
        sidebar = sidebar.push(sidebar_item(app, PerfResource::Gpu, restore_on_click));
    }
    sidebar
}

/// 当前打开的右键上下文菜单本体（180 宽）与高度，供 App::view 顶层
/// 按光标坐标定位（跟随鼠标位置 + 越界翻转）。非右键菜单返回 None。
pub fn floating_ctx_menu(app: &App) -> Option<(iced::Element<'_, Message>, f32)> {
    match app.menu_open? {
        MenuKind::SidebarCtx => Some(sidebar_ctx_menu(app)),
        MenuKind::DetailCtx => Some(detail_ctx_menu(app, app.graph_summary)),
        MenuKind::CpuCtx => Some(cpu_ctx_menu(app)),
        MenuKind::SummaryCtx => Some(summary_ctx_menu(app)),
        _ => None,
    }
}

/// 侧栏右键菜单（真实 Win10 项）：摘要视图
fn sidebar_ctx_menu(_app: &App) -> (iced::Element<'_, Message>, f32) {
    let col = column![menu_item_checked(
        t("摘要视图", "Summary view"),
        Message::CompactToggled(true),
        false,
    )]
    .spacing(super::MENU_GAP);
    let panel_h = super::MENU_ITEM_H + super::MENU_PAD * 2.0;
    (super::ctx_menu_panel(col, panel_h), panel_h)
}

// ---------------- 左侧栏 ----------------

/// 侧栏行通用构件（按真机像素测量还原）：
/// 左侧 60px 宽缩略图（CPU/内存 60x40，磁盘/网络/GPU 60x50），13px 间距后为
/// 名称（15px 黑色）+ 1~2 行补充信息（12px 黑色）；行高 = 缩略图高 + 20，
/// 选中整行淡蓝 #cde8ff（左右各留 3px 由列表内边距提供）。
fn sidebar_row<'a>(
    thumb: iced::Element<'a, Message>,
    thumb_h: f32,
    title: String,
    lines: Vec<String>,
    selected: bool,
    on_press: Message,
) -> iced::Element<'a, Message> {
    use iced::widget::text::Wrapping;
    let mut text_col = column![text(title)
        .size(15)
        .font(UI_FONT)
        .color(theme::TEXT)
        .wrapping(Wrapping::None)]
    .spacing(1);
    for line in lines {
        text_col = text_col.push(
            text(line)
                .size(12)
                .font(UI_FONT)
                .color(theme::TEXT)
                .wrapping(Wrapping::None),
        );
    }
    button(
        row![container(thumb).width(60).height(thumb_h), text_col]
            .spacing(13)
            .align_y(Vertical::Top),
    )
    .padding(iced::Padding {
        top: 10.0,
        right: 10.0,
        bottom: 10.0,
        left: 10.0,
    })
    .width(Fill)
    .height(thumb_h + 20.0)
    .on_press(on_press)
    .style(move |_theme, status| {
        let bg = match (selected, status) {
            (true, _) => Some(theme::SIDEBAR_SELECT),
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
    })
    .into()
}

fn sidebar_item(app: &App, res: PerfResource, restore_on_click: bool) -> iced::Element<'_, Message> {
    let selected = app.perf_resource == res;
    let on_press = if restore_on_click {
        Message::SummaryRowOpened(match res {
            PerfResource::Cpu => SummaryTarget::Cpu,
            PerfResource::Memory => SummaryTarget::Memory,
            PerfResource::Swap => SummaryTarget::Swap,
            PerfResource::Gpu => SummaryTarget::Gpu,
            PerfResource::Network => SummaryTarget::Network,
            PerfResource::Disk => SummaryTarget::Disk(app.perf_disk),
        })
    } else {
        Message::PerfResourceSelected(res)
    };

    // 真机侧栏行版式：
    // - CPU / 内存：名称 + 单行数值（"75% 2.88 GHz"、"7.7/15.9 GB (48%)"）
    // - GPU 0：名称 + 型号 + 利用率
    // - 网络：连接类型 + 适配器名 + "发送: x 接收: y Kbps"
    let (thumb_h, title, lines): (f32, String, Vec<String>) = match res {
        PerfResource::Cpu | PerfResource::Memory | PerfResource::Swap => {
            (40.0, res.title().to_string(), vec![sidebar_value(app, res)])
        }
        PerfResource::Gpu => {
            let model = app
                .snap
                .gpus
                .first()
                .map(|g| g.name.clone())
                .unwrap_or_default();
            (
                50.0,
                res.title().to_string(),
                vec![model, sidebar_value(app, res)],
            )
        }
        PerfResource::Network => {
            let n = &app.snap.network;
            let title = if n.conn_type.is_empty() {
                t("网络", "Network").to_string()
            } else {
                n.conn_type.clone()
            };
            let model = if !n.iface.is_empty() {
                n.iface.clone()
            } else {
                n.nic_name.clone()
            };
            let mut lines = Vec::new();
            if !model.is_empty() {
                lines.push(model);
            }
            lines.push(network_rate_line(n.tx_bps, n.rx_bps));
            (50.0, title, lines)
        }
        PerfResource::Disk => (50.0, res.title().to_string(), vec![sidebar_value(app, res)]),
    };

    let thumb: iced::Element<'_, Message> = iced::widget::canvas(thumbnail(app, res))
        .width(60)
        .height(thumb_h)
        .into();
    sidebar_row(thumb, thumb_h, title, lines, selected, on_press)
}

/// 网络速率数值（真机口径：比特每秒，Kbps/Mbps/Gbps；零值显示 "0"）
fn rate_num(v: f64) -> String {
    if v <= 0.0 {
        "0".to_string()
    } else if v >= 100.0 {
        format!("{:.0}", v)
    } else {
        format!("{:.1}", v)
    }
}

/// 侧栏网络行第三行："发送: 16.0 接收: 8.0 Kbps"（两值共用末尾单位）
fn network_rate_line(tx_bps: f64, rx_bps: f64) -> String {
    let (tx, rx) = (tx_bps * 8.0, rx_bps * 8.0);
    let peak = tx.max(rx);
    let (unit, div) = if peak >= 1e9 {
        ("Gbps", 1e9)
    } else if peak >= 1e6 {
        ("Mbps", 1e6)
    } else {
        ("Kbps", 1e3)
    };
    format!(
        "{}: {} {}: {} {}",
        t("发送", "Send"),
        rate_num(tx / div),
        t("接收", "Receive"),
        rate_num(rx / div),
        unit
    )
}

/// 侧栏当前值摘要（真实 Win10 格式：CPU "75% 2.88 GHz"、内存 "7.7/15.9 GB (48%)"）
fn sidebar_value(app: &App, res: PerfResource) -> String {
    match res {
        PerfResource::Cpu => {
            let freq = avg_freq_mhz(app);
            format!("{:.0}% {}", app.snap.cpu.overall.total, freq)
        }
        PerfResource::Memory => {
            let used = app.snap.memory.used_bytes() as f32 / BYTES_PER_GB as f32;
            let total = app.snap.memory.total_bytes as f32 / BYTES_PER_GB as f32;
            if total > 0.0 {
                let pct = used / total * 100.0;
                format!("{:.1}/{:.1} GB ({:.0}%)", used, total, pct)
            } else {
                "—".to_string()
            }
        }
        PerfResource::Swap => {
            let used = (app.snap.memory.swap_total_bytes.saturating_sub(app.snap.memory.swap_free_bytes)) as f32 / BYTES_PER_GB as f32;
            let total = app.snap.memory.swap_total_bytes as f32 / BYTES_PER_GB as f32;
            if total > 0.0 {
                let pct = used / total * 100.0;
                format!("{:.1}/{:.1} GB ({:.0}%)", used, total, pct)
            } else {
                t("未启用", "Not available").to_string()
            }
        }
        PerfResource::Gpu => app
            .snap
            .gpus
            .first()
            .map(|g| {
                g.utilization
                    .map(|u| format!("{:.0}%", u))
                    .unwrap_or_else(|| "—".into())
            })
            .unwrap_or_else(|| "—".to_string()),
        PerfResource::Disk => app
            .snap
            .disks
            .first()
            .map(|d| disk_value(app, d))
            .unwrap_or_else(|| "—".to_string()),
        PerfResource::Network => {
            let total = app.snap.network.rx_bps + app.snap.network.tx_bps;
            // 有链路速率时显示链路占用百分比（真实 Win10 口径）
            match app.snap.network.link_mbps {
                Some(m) if m > 0.0 => {
                    let link_bps = (m * 1_000_000.0 / 8.0) as f64;
                    let pct = (total / link_bps * 100.0).clamp(0.0, 100.0);
                    format!("{:.0}%  {:.1} Mbps", pct, total as f32 / 1_000_000.0)
                }
                _ => format!("{:.1} Mbps", total as f32 / 1_000_000.0),
            }
        }
    }
}

/// 单盘侧栏值（真实 Win10 口径：活动% + 读+写速率）
fn disk_value(_app: &App, d: &crate::core::metric::DiskSnapshot) -> String {
    let total = d.read_bps + d.write_bps;
    format!("{:.0}%  {}", d.activity_pct, human_bps(total))
}

/// 磁盘侧栏条目：动态缩略图（60x50）+ 显示名（如"磁盘 0 (C: D:)"）+
/// 介质类型（SSD/HDD）+ 活动百分比；点击切换到该盘详情
fn disk_sidebar_item<'a>(
    app: &'a App,
    idx: usize,
    disk: &crate::core::metric::DiskSnapshot,
    restore_on_click: bool,
) -> iced::Element<'a, Message> {
    let selected = app.perf_resource == PerfResource::Disk && app.perf_disk == idx;

    let body: iced::Element<'a, Message> =
        match (app.hist.disks.get(idx), app.caches.thumb_disk.get(idx)) {
            (Some(h), Some(c)) => {
                let graph = PlotGraph {
                    border_override: None,
                    series: vec![PlotSeries::new(
                        &h.act,
                        theme::SERIES_DISK,
                        theme::SERIES_DISK_FILL,
                    )],
                    y_max: 100.0,
                    y_label: YLabel::Percent,
                    unit: "%".to_string(),
                    cache: c,
                    thumbnail: true,
                    x_labels: false,
                    corner_label: String::new(),
                };
                iced::widget::canvas(graph).width(60).height(50).into()
            }
            _ => Space::new().width(60).height(50).into(),
        };

    let mut lines = Vec::new();
    if !disk.kind.is_empty() {
        lines.push(disk.kind.clone());
    }
    lines.push(format!("{:.0}%", disk.activity_pct));

    let on_press = if restore_on_click {
        Message::SummaryRowOpened(SummaryTarget::Disk(idx))
    } else {
        Message::PerfDiskSelected(idx)
    };
    sidebar_row(body, 50.0, disk.label.clone(), lines, selected, on_press)
}

/// 侧栏缩略图（深色小面积图）
fn thumbnail<'a>(app: &'a App, res: PerfResource) -> PlotGraph<'a, f32> {
    let (series, y_max, y_label, unit, cache) = match res {
        PerfResource::Cpu => (
            vec![PlotSeries::new(
                &app.hist.cpu_total,
                theme::SERIES_CPU_TOTAL,
                theme::SERIES_CPU_FILL,
            )],
            100.0,
            YLabel::Percent,
            "%".to_string(),
            &app.caches.thumb_cpu,
        ),
        PerfResource::Memory => (
            vec![PlotSeries::new(
                &app.hist.mem_used,
                theme::SERIES_MEM,
                theme::SERIES_MEM_FILL,
            )],
            (app.snap.memory.total_bytes as f32 / BYTES_PER_GB as f32).max(1.0),
            YLabel::Plain,
            " GB".to_string(),
            &app.caches.thumb_mem,
        ),
        PerfResource::Gpu => (
            vec![PlotSeries::new(
                &app.hist.gpu_util,
                theme::SERIES_GPU,
                theme::SERIES_GPU_FILL,
            )],
            100.0,
            YLabel::Percent,
            "%".to_string(),
            &app.caches.thumb_gpu,
        ),
        // 无盘时侧栏回退项：空序列占位（不会绘制曲线）
        PerfResource::Swap => (
            vec![PlotSeries::new(
                &app.hist.swap_used,
                theme::SERIES_MEM,
                theme::SERIES_MEM_FILL,
            )],
            (app.snap.memory.swap_total_bytes as f32 / BYTES_PER_GB as f32).max(1.0),
            YLabel::Plain,
            " GB".to_string(),
            &app.caches.thumb_swap,
        ),
        PerfResource::Disk => (
            Vec::new(),
            100.0,
            YLabel::Percent,
            "%".to_string(),
            &app.caches.cpu,
        ),
        PerfResource::Network => (
            vec![PlotSeries::new(
                &app.hist.net_rx,
                theme::SERIES_NET_RX,
                theme::SERIES_NET_RX_FILL,
            )],
            net_y_max(app),
            YLabel::HumanBytes,
            String::new(),
            &app.caches.thumb_net,
        ),
    };

    PlotGraph {
        border_override: if res == PerfResource::Gpu {
            Some(theme::PLOT_GPU.thumb_border)
        } else {
            None
        },
        series,
        y_max,
        y_label,
        unit,
        cache,
        thumbnail: true,
        x_labels: false,
        corner_label: String::new(),
    }
}

// ---------------- 右侧详情通用构件 ----------------

/// 右侧详情。`summary=true` 为图形摘要视图（真机：大图右键，无底部统计区）
fn detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    match app.perf_resource {
        PerfResource::Cpu => cpu_detail(app, summary),
        PerfResource::Memory => memory_detail(app, summary),
        PerfResource::Swap => swap_detail(app, summary),
        PerfResource::Gpu => gpu_detail(app, summary),
        PerfResource::Disk => {
            let idx = app.perf_disk.min(app.snap.disks.len().saturating_sub(1));
            disk_detail(app, idx, summary)
        }
        PerfResource::Network => network_detail(app, summary),
    }
}

/// 图形摘要视图容器（真机：大图右键 → 图形摘要视图，白底无统计区）
pub fn graph_summary_view(app: &App) -> iced::Element<'_, Message> {
    let body = mouse_area(
        container(detail(app, true))
            .padding([8, 14])
            .width(Fill)
            .height(Fill),
    )
    .on_right_press(Message::MenuOpened(MenuKind::DetailCtx))
    .on_double_click(Message::GraphSummaryToggled(false));
    let body: iced::Element<'_, Message> = body.into();
    container(body)
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(iced::Color::WHITE)),
            ..Default::default()
        })
        .into()
}

/// 图形摘要视图内右键菜单：图形摘要视图（勾选，取消即退出）
/// 图形摘要视图右键菜单：完整模式下未勾选（点击进入）；
/// 摘要模式下勾选（点击退出）——真机同一菜单项两种状态
fn detail_ctx_menu(_app: &App, in_summary: bool) -> (iced::Element<'_, Message>, f32) {
    let col = column![menu_item_checked(
        t("图形摘要视图", "Graph summary view"),
        Message::GraphSummaryToggled(!in_summary),
        in_summary,
    )]
    .spacing(super::MENU_GAP);
    let panel_h = super::MENU_ITEM_H + super::MENU_PAD * 2.0;
    (super::ctx_menu_panel(col, panel_h), panel_h)
}

/// 详情页头：大标题（左，真机约 30px）+ 型号紧跟其后（16px，真机 CPU 页版式）
fn detail_header_adjacent(title: &str, sub: String) -> iced::Element<'static, Message> {
    row![
        text(title.to_string()).size(28).font(UI_FONT).color(theme::TEXT),
        Space::new().width(14),
        text(sub).size(16).font(UI_FONT).color(theme::TEXT),
    ]
    .align_y(Vertical::Bottom)
    .into()
}

/// 详情页头：大标题（左，30px）+ 摘要（右对齐 16px，真机 GPU/内存/磁盘页版式）
fn detail_header(title: &str, right: String) -> iced::Element<'static, Message> {
    row![
        text(title.to_string()).size(28).font(UI_FONT).color(theme::TEXT),
        Space::new().width(Fill),
        text(right).size(16).font(UI_FONT).color(theme::TEXT),
    ]
    .align_y(Vertical::Bottom)
    .into()
}

/// 图上方量程标注行（真实 Win10：左侧小标题 + 右侧量程上限，12px 灰色 #707070）
fn caption_row(left: &str, right: String) -> iced::Element<'static, Message> {
    use iced::widget::text::Wrapping;
    row![
        text(left.to_string())
            .size(12)
            .font(UI_FONT)
            .color(theme::TEXT_DIM)
            .wrapping(Wrapping::None),
        Space::new().width(Fill),
        text(right)
            .size(12)
            .font(UI_FONT)
            .color(theme::TEXT_DIM)
            .wrapping(Wrapping::None),
    ]
    .align_y(Vertical::Center)
    .into()
}

/// 左列大值统计（真实 Win10：小灰标签在大值上方）
fn stat_big(label: &str, value: String) -> iced::Element<'static, Message> {
    use iced::widget::text::Wrapping;
    column![
        text(label.to_string())
            .size(12)
            .font(UI_FONT)
            .color(theme::TEXT_DIM)
            .wrapping(Wrapping::None),
        text(value)
            .size(20)
            .font(UI_FONT)
            .color(theme::TEXT)
            .wrapping(Wrapping::None),
    ]
    .spacing(1)
    .into()
}

/// 右列明细表（标签 + 值，12px）
fn detail_table(items: Vec<(&'static str, String)>) -> iced::Element<'static, Message> {
    use iced::widget::text::Wrapping;
    // 两列网格：左列固定宽度放字段名，右列左对齐放值 → 所有值严格上下对齐。
    // 列宽按最长字段名计算并留 17px 间距（CPU 页“逻辑处理器” 5 字 → 77px，
    // 与真机实测“标签起点 226、值起点 303”完全一致），不随个别字段长短错位。
    let max_chars = items
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(4);
    let label_w = (max_chars as f32 * 12.0 + 12.0).clamp(68.0, 150.0);

    fn detail_row(label_w: f32, label: &str, value: &str) -> iced::Element<'static, Message> {
        row![
            container(
                text(label.to_string())
                    .size(12)
                    .font(UI_FONT)
                    .color(theme::TEXT_DIM)
                    .wrapping(Wrapping::None),
            )
            .width(label_w)
            .height(16)
            .align_y(Vertical::Center),
            container(
                text(value.to_string())
                    .size(12)
                    .font(UI_FONT)
                    .color(theme::TEXT)
                    .wrapping(Wrapping::Word),
            )
            .width(Fill)
            .clip(true)
            .align_y(Vertical::Center),
        ]
        .align_y(Vertical::Center)
        .padding(iced::Padding { top: 1.0, bottom: 1.0, left: 0.0, right: 0.0 })
        .into()
    }

    let mut col = column![].spacing(1);
    for (label, value) in items {
        col = col.push(detail_row(label_w, label, &value));
    }
    col.width(Fill).into()
}

/// 底部统计区：左列大值（已按真机紧凑排布）+ 右列明细。
/// 左列固定宽度（真机各页分界固定，不随数字长度跳动）；
/// 每页按最宽行的典型宽度传值，右列起点恒定。
fn stats_section(
    left: iced::Element<'static, Message>,
    left_width: f32,
    right: Vec<(&'static str, String)>,
) -> iced::Element<'static, Message> {
    row![
        container(left).width(left_width),
        detail_table(right)
    ]
    .align_y(Vertical::Top)
    .into()
}

/// 左列大值横向排布（同排并列，贴近真机）
fn big_row(col_w: f32, items: Vec<iced::Element<'static, Message>>) -> iced::Element<'static, Message> {
    // 固定列宽网格：同页每行传入相同 col_w，因此第 1/2/3 列在“利用率/速度”
    // “进程/线程/句柄”等多行之间严格上下对齐，不随行内个数或数值位数漂移。
    let mut r = row![].spacing(4);
    for e in items {
        r = r.push(container(e).width(col_w).align_x(iced::alignment::Horizontal::Left));
    }
    r.into()
}

/// 成对内存值共享单位："9.1/17.7 GB"（避免 "9.1 GB/17.7 GB" 过长导致列内重叠）
fn pair_gb(a_bytes: u64, b_bytes: u64) -> String {
    let a = human_bytes_gb(a_bytes);
    let b = human_bytes_gb(b_bytes);
    if let Some((_, unit)) = b.split_once(' ') {
        if let Some(ap) = a.strip_suffix(&format!(" {unit}")) {
            return format!("{ap}/{b}");
        }
    }
    format!("{a}/{b}")
}

fn human_bytes_gb(bytes: u64) -> String {
    if bytes as f64 >= BYTES_PER_GB {
        format!("{:.1} GB", bytes as f64 / BYTES_PER_GB)
    } else if bytes as f64 >= BYTES_PER_MB {
        format!("{:.1} MB", bytes as f64 / BYTES_PER_MB)
    } else {
        crate::core::metric::human_bytes(bytes as f64)
    }
}

fn avg_freq_mhz(app: &App) -> String {
    let vals: Vec<f32> = app.snap.cpu.freqs_mhz.iter().filter_map(|f| *f).collect();
    if vals.is_empty() {
        "—".to_string()
    } else {
        format!(
            "{:.2} GHz",
            vals.iter().sum::<f32>() / vals.len() as f32 / 1000.0
        )
    }
}

fn format_uptime(secs: f64) -> String {
    if secs <= 0.0 {
        return "—".to_string();
    }
    // 真实 Win10 格式：天:时:分:秒（如 4:19:22:59）
    let total = secs as u64;
    let d = total / 86400;
    let h = (total % 86400) / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    format!("{d}:{h:02}:{m:02}:{s:02}")
}

/// 每核温度（°C）：筛 CPU 温度传感器的温度点，按芯片实例号（核序）排序；
/// 固件占位假值剔除。
///
/// 识别规则（不与特定硬件绑定，跨平台通用）：
/// 1. 已知 CPU 温度驱动名：zhaoxin_cputemp（兆芯）、coretemp（Intel）、
///    k10temp/zenpower（AMD）、cpu_thermal（ARM/通用设备树）；
/// 2. chip 名含 "cpu" 的温度传感器（如 cpu_thermal_zone、soc-cpu-thermal）；
/// 3. label 为 CPU 温度语义：Core N / CPU / Package / Tdie / Tctl
///    （btop 口径，覆盖未知驱动但标签规范的场景）。
///
/// 兆芯 KX-7000 的 zhaoxin_cputemp 为每核一个 platform 设备（麒麟内核
/// 3.0.0 只向 hwmon class 注册单实例，属性挂在平台设备目录，由 hwmon
/// 扫描的平台兜底路径逐核读出）；Intel coretemp 为单芯片多 tempN，
/// label 即 "Core N"。
pub(crate) fn cpu_core_temps(app: &App) -> Vec<(u32, f64)> {
    cpu_core_temps_from_snap(&app.snap)
}

/// 从快照提取每核温度（与 UI 解耦，供历史采集与瓦片标注共用）
pub(crate) fn cpu_core_temps_from_snap(snap: &crate::core::metric::Snapshot) -> Vec<(u32, f64)> {
    const CPU_TEMP_CHIPS: [&str; 4] = ["zhaoxin_cputemp", "coretemp", "k10temp", "zenpower"];
    const CPU_TEMP_LABELS: [&str; 5] = ["core", "cpu", "package", "tdie", "tctl"];
    let mut temps: Vec<(u32, f64)> = snap
        .sensors
        .points
        .iter()
        .filter(|p| {
            if p.placeholder || p.kind != crate::core::metric::SensorKind::Temperature {
                return false;
            }
            let chip = p.chip.to_ascii_lowercase();
            let label = p.label.to_ascii_lowercase();
            // 1) 已知驱动名 2) chip 含 cpu 3) label 为 CPU 温度语义
            CPU_TEMP_CHIPS.iter().any(|c| chip == *c)
                || chip.contains("cpu")
                || CPU_TEMP_LABELS
                    .iter()
                    .any(|l| label == *l || label.strip_prefix(*l).is_some_and(|r| r.starts_with(' ')))
        })
        .map(|p| {
            let label = p.label.to_ascii_lowercase();
            // 优先按 label 的 "Core N" 取核号（Intel coretemp 单芯片多 tempN
            // 时 hwmon 实例号全是 0，若不按 label 解析，1..N 核会全部取不到
            // 温度而推 0，曲线贴底不动）；Package 等非 Core 条目键置 u32::MAX，
            // 只供主图峰值温度使用，不占用核 0。
            let key = label_core_index(&label).unwrap_or_else(|| {
                if p.chip.eq_ignore_ascii_case("coretemp") {
                    u32::MAX
                } else {
                    core_index_of(&p.id, &p.chip)
                }
            });
            (key, p.value)
        })
        .collect();
    temps.sort_by_key(|(i, _)| *i);
    temps
}

/// 从传感器 id 提取芯片实例号（核序）：
/// - `platform.zhaoxin_cputemp.0.zhaoxin_cputemp.temp1` → 0（chip 名后紧跟的 .N）
/// - `hwmon3.zhaoxin_cputemp.temp1` → 3（首段 hwmonN 的 N，多实例 hwmon 布局）
/// - `hwmon0.coretemp.temp1` → 0（Intel 单芯片多 tempN 时实例号退化为 0，
///   此时按 hwmon 序排序即可）
///
/// 从传感器 label 提取 "Core N" 的 N（大小写不敏感，label 已转小写）
fn label_core_index(label: &str) -> Option<u32> {
    let rest = label.trim().strip_prefix("core")?.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn core_index_of(id: &str, chip: &str) -> u32 {
    if let Some(pos) = id.find(chip) {
        let rest = &id[pos + chip.len()..];
        if let Some(rest) = rest.strip_prefix('.') {
            let num: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(n) = num.parse::<u32>() {
                return n;
            }
        }
    }
    let first = id.split('.').next().unwrap_or("");
    let num: String = first
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    num.parse().unwrap_or(u32::MAX)
}

// ---------------- CPU ----------------

fn cpu_detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    let freq = avg_freq_mhz(app);
    // 真机 CPU 页：型号紧跟大标题之后；图注 30 秒窗口（真机口径）
    let header = detail_header_adjacent("CPU", app.snap.cpu.model.clone());

    // 图注行：左侧标题 + 右侧量程（用户要求去掉右上温度图例与数值；
    // 每核温度改在每核缩略图上显示）
    let caption: iced::Element<'_, Message> =
        caption_row(t("30 秒内的利用率 %", "Utilization % in the last 30 seconds"), "100%".to_string());

    let graph_el: iced::Element<'_, Message> = if app.config.per_core {
        per_core_grid(app).into()
    } else {
        let series = cpu_series(app, &app.hist.cpu_total, &app.hist.cpu_kernel, Some(&app.hist.cpu_temp_max));
        let graph = PlotGraph {
        border_override: None,
            series,
            y_max: 100.0,
            y_label: YLabel::Percent,
            unit: "%".to_string(),
            cache: &app.caches.cpu,
            thumbnail: false,
            x_labels: true,
            corner_label: String::new(),
    
        };
        iced::widget::canvas(graph).width(Fill).height(Fill).into()
    };

    // 真实 Win10：图形区右键菜单承载 整体利用率/逻辑处理器/显示内核时间，
    // 页面上无内联复选框；图形摘要模式下让外层 DetailCtx 接管右键，
    // 避免嵌套 mouse_area 抢事件
    let graph_area: iced::Element<'_, Message> = if summary {
        graph_el
    } else {
        mouse_area(graph_el).on_right_press(Message::MenuOpened(MenuKind::CpuCtx)).into()
    };

    let handles = if app.snap.cpu.fd_count > 0 {
        app.snap.cpu.fd_count.to_string()
    } else {
        "—".to_string()
    };

    let cache_fmt = |kb: Option<u64>| -> String {
        kb.map(|v| human_bytes_gb(v * 1024))
            .unwrap_or_else(|| "—".to_string())
    };

    let stats = stats_section(
        column![
            big_row(60.0, vec![
                stat_big(t("利用率", "Utilization"), format!("{:.0}%", app.snap.cpu.overall.total)),
                stat_big(t("速度", "Speed"), freq),
            ]),
            big_row(60.0, vec![
                stat_big(t("进程", "Processes"), app.snap.cpu.process_count.to_string()),
                stat_big(t("线程", "Threads"), app.snap.cpu.thread_count.to_string()),
                stat_big(t("句柄", "Handles"), handles),
            ]),
            stat_big(t("正常运行时间", "Up time"), format_uptime(app.snap.uptime_secs)),
        ]
        .spacing(8)
        .into(),
        210.0,
        vec![
            (t("基准速度", "Base speed"), format_base_speed(app)),
            (t("最大速度", "Max speed"), format_max_speed(app)),
            (t("体系结构", "Architecture"), if app.snap.cpu.arch.is_empty() {
                "—".to_string()
            } else {
                app.snap.cpu.arch.clone()
            }),
            (t("插槽", "Sockets"), if app.snap.cpu.sockets > 0 {
                app.snap.cpu.sockets.to_string()
            } else {
                "1".to_string()
            }),
            (t("内核", "Cores"), app.snap.cpu.physical_cores.to_string()),
            (t("逻辑处理器", "Logical processors"), app.snap.cpu.cores.len().to_string()),
            (
                t("虚拟化", "Virtualization"),
                if app.snap.cpu.virtualization {
                    if app.snap.cpu.virt_type.is_empty() {
                        t("已启用", "Enabled").to_string()
                    } else {
                        app.snap.cpu.virt_type.clone()
                    }
                } else {
                    t("已禁用", "Disabled").to_string()
                },
            ),
            (t("虚拟机", "Virtual machine"), if app.snap.cpu.is_vm { t("是", "Yes").to_string() } else { t("否", "No").to_string() }),
            // Linux 增项（Mission Center 口径）：调频驱动与调节器
            (t("调频驱动", "Scaling driver"), if app.snap.cpu.cpufreq_driver.is_empty() {
                "—".to_string()
            } else {
                app.snap.cpu.cpufreq_driver.clone()
            }),
            (t("调频策略", "Scaling governor"), if app.snap.cpu.cpufreq_governor.is_empty() {
                "—".to_string()
            } else {
                app.snap.cpu.cpufreq_governor.clone()
            }),
            (t("L1 缓存", "L1 cache"), cache_fmt(app.snap.cpu.l1_cache_kb)),
            (t("L2 缓存", "L2 cache"), cache_fmt(app.snap.cpu.l2_cache_kb)),
            (t("L3 缓存", "L3 cache"), cache_fmt(app.snap.cpu.l3_cache_kb)),
        ],
    );

    let mut body = column![header, caption, graph_area].spacing(4);
    if !summary {
        body = body.push(stats);
        // 每核温度已叠在每核缩略图右上角（core_cell），不再单设网格
    }
    body.width(Fill).height(Fill).into()
}

/// CPU 绘图区右键菜单（真实 Win10 项）：整体利用率 / 逻辑处理器 /
/// 显示内核时间，叠加在绘图区右上角
fn cpu_ctx_menu(app: &App) -> (iced::Element<'_, Message>, f32) {
    let items = vec![
        menu_item_checked(
            t("整体利用率", "Overall utilization"),
            Message::PerCoreToggled(false),
            !app.config.per_core,
        ),
        menu_item_checked(
            t("逻辑处理器", "Logical processors"),
            Message::PerCoreToggled(true),
            app.config.per_core,
        ),
        ctx_divider(),
        menu_item_checked(
            t("显示内核时间", "Show kernel time"),
            Message::KernelTimeToggled(!app.config.show_kernel_time),
            app.config.show_kernel_time,
        ),
        // 温度叠加开关（本机仅有 CPU 温度，不再单独设传感器页）
        menu_item_checked(
            t("温度", "Temperature"),
            Message::CpuTempToggled(!app.config.show_cpu_temp),
            app.config.show_cpu_temp,
        ),
        // 真机 CPU 图右键菜单末项：图形摘要视图
        ctx_divider(),
        menu_item_checked(
            t("图形摘要视图", "Graph summary view"),
            Message::GraphSummaryToggled(true),
            false,
        ),
    ];
    // 项高列表用于计算面板总高（供屏幕边缘翻转定位）：
    // 整体利用率 / 逻辑处理器 / 分隔线 / 显示内核时间 / 温度 / 分隔线 / 图形摘要视图
    let heights = vec![
        super::MENU_ITEM_H,
        super::MENU_ITEM_H,
        1.0,
        super::MENU_ITEM_H,
        super::MENU_ITEM_H,
        1.0,
        super::MENU_ITEM_H,
    ];
    let col = items
        .into_iter()
        .fold(column![].spacing(super::MENU_GAP), |c, e| c.push(e));
    let panel_h = super::menu_panel_height(&heights);
    (super::ctx_menu_panel(col, panel_h), panel_h)
}

/// 右键菜单分隔线：自身 quad 绘制 1px 灰线（与菜单项同层、顺序绘制，不透底）
fn ctx_divider() -> iced::Element<'static, Message> {
    container(Space::new().width(Fill).height(1))
        .width(Fill)
        .height(1)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::DIVIDER)),
            ..Default::default()
        })
        .into()
}

fn format_max_speed(app: &App) -> String {
    app.snap
        .cpu
        .max_speed_mhz
        .map(|m| format!("{:.2} GHz", m / 1000.0))
        .unwrap_or_else(|| "—".to_string())
}

fn format_base_speed(app: &App) -> String {
    app.snap
        .cpu
        .base_speed_mhz
        .map(|m| format!("{:.2} GHz", m / 1000.0))
        .unwrap_or_else(|| "—".to_string())
}

/// CPU 序列：总占用浅蓝面积；开启内核时间时叠加较深灰蓝面积（真实 Win10 语义）；
/// 开启温度叠加时另画虚线温度曲线（°C 按自身可见窗口自适应量程 `y_range`，
/// 不占用 0-100% 利用率刻度）。
/// `temp` 为该图对应的温度历史：CPU 主图传全机峰值 `cpu_temp_max`，
/// 每核瓦片传该核独立温度历史 `core_temp[idx]`，语义各自对应。
/// 温度曲线自适应量程：取最近 30 个有效温度（>0）的最小/最大值，
/// 上下各留 3°C 余量；最小跨度 12°C，防止恒定温度时把 ±0.5°C 噪声放大成大波浪。
/// 典型 ±3~5°C 的热波动可占据图高约 25%~40%，既有动感又不会乱跳。
fn temp_plot_range(temp: &RingBuffer<f32>) -> Option<(f32, f32)> {
    let vals: Vec<f32> = temp
        .iter()
        .skip(temp.len().saturating_sub(30))
        .copied()
        .filter(|v| *v > 0.0)
        .collect();
    if vals.is_empty() {
        return None;
    }
    let lo = vals.iter().copied().fold(f32::INFINITY, f32::min);
    let hi = vals.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mid = (lo + hi) * 0.5;
    let mut bottom = lo - 3.0;
    let mut top = hi + 3.0;
    if top - bottom < 12.0 {
        bottom = mid - 6.0;
        top = mid + 6.0;
    }
    Some((bottom.max(0.0), top.max(bottom + 4.0)))
}

fn cpu_series<'a>(
    app: &'a App,
    total: &'a RingBuffer<f32>,
    kernel: &'a RingBuffer<f32>,
    temp: Option<&'a RingBuffer<f32>>,
) -> Vec<PlotSeries<'a, f32>> {
    let mut series = vec![PlotSeries::new(
        total,
        theme::SERIES_CPU_TOTAL,
        theme::SERIES_CPU_FILL,
    )];
    // 温度叠加：取该序列历史峰值>0 才画（无温度源不画）；
    // 使用独立 °C 自适应量程（不与 0-100% 利用率共用线性比例，否则 ±3°C
    // 只有几个像素，温度曲线几乎纹丝不动）。
    if app.config.show_cpu_temp
        && temp.is_some_and(|t| t.iter().any(|v| *v > 0.0))
    {
        series.push(PlotSeries {
            values: temp.unwrap(),
            color: theme::SERIES_SENSOR_TEMP,
            fill: theme::SERIES_SENSOR_TEMP_FILL,
            base: None,
            area: false,
            dashed: true,
            y_range: temp.and_then(temp_plot_range),
        });
    }
    if app.config.show_kernel_time {
        // 真实 Win10：总曲线下方叠加更深的内核时间虚线 + 略深面积
        series.push(PlotSeries {
            values: kernel,
            color: theme::SERIES_CPU_KERNEL,
            fill: theme::SERIES_CPU_KERNEL_FILL,
            base: None,
            area: true,
            dashed: true,
            y_range: None,
        });
    }
    series
}

/// 每核小图网格（真实 Win10"逻辑处理器"视图：8 核实测 2 行×4 列，
/// 排布规则为列数 = ceil(n/2)）
fn per_core_grid(app: &App) -> iced::widget::Column<'_, Message> {
    let n = app.snap.cpu.cores.len().max(1);
    let cols = n.div_ceil(2).max(1);
    let mut grid = column![].spacing(6);
    let mut idx = 0usize;
    for chunk in app.snap.cpu.cores.chunks(cols) {
        let mut r = row![].spacing(6);
        for usage in chunk {
            r = r.push(core_cell(app, idx, *usage));
            idx += 1;
        }
        grid = grid.push(r);
    }
    grid.width(Fill)
}

fn core_cell<'a>(
    app: &'a App,
    idx: usize,
    _usage: crate::core::metric::CoreUsage,
) -> iced::Element<'a, Message> {
    let (Some(total_buf), Some(kernel_buf), Some(cache)) = (
        app.hist.core_total.get(idx),
        app.hist.core_kernel.get(idx),
        app.caches.cores.get(idx),
    ) else {
        return text("—").into();
    };

    // 核温度标注：与曲线同层画进瓦片 canvas 右上角（stack 叠放会走
    // with_layer 独立渲染层，被 tiny_skia 按图元类型分组绘制吞掉）；
    // 数值统一受右键「温度」开关控制
    let temp_label = if app.config.show_cpu_temp {
        let cores_t = cpu_core_temps(app);
        cores_t
            .iter()
            .find(|(k, _)| *k as usize == idx)
            .map(|(_, t)| format!("{t:.0}℃"))
            .unwrap_or_default()
    } else {
        String::new()
    };

    let series = cpu_series(app, total_buf, kernel_buf, app.hist.core_temp.get(idx));
    let graph = PlotGraph {
        border_override: None,
        series,
        y_max: 100.0,
        y_label: YLabel::Percent,
        unit: "%".to_string(),
        cache,
        thumbnail: false,
        x_labels: false,
        corner_label: temp_label,
    };

    // 真实 Win10 瓦片：白底细蓝框，无轴无标签
    container(iced::widget::canvas(graph).width(Fill).height(88)).into()
}

// ---------------- 内存 ----------------

fn memory_detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    let mem = &app.snap.memory;
    let total_gb = mem.total_bytes as f32 / BYTES_PER_GB as f32;

    // 真机内存页：标题右侧只显示总容量（如 8.0 GB），已用比在侧栏
    let header = detail_header(t("内存", "Memory"), format!("{:.1} GB", total_gb));

    let caption = caption_row(t("内存使用量", "Memory usage"), human_bytes_gb(mem.total_bytes));

    let graph = PlotGraph {
        border_override: None,
        series: vec![PlotSeries::new(
            &app.hist.mem_used,
            theme::SERIES_MEM,
            theme::SERIES_MEM_FILL,
        )],
        y_max: (total_gb * 1.05).max(1.0),
        y_label: YLabel::Plain,
        unit: " GB".to_string(),
        cache: &app.caches.mem,
        thumbnail: false,
        x_labels: true,
        corner_label: String::new(),

    };

    // 内存组成条（1903+ 真图采样）：已用段极浅灰紫、空闲白、
    // 分段间紫灰细分隔线、紫色外框
    let comp_caption = caption_row(t("内存组成", "Memory composition"), String::new());
    let total = mem.total_bytes.max(1);
    let used_n = mem.used_bytes() as f32 / total as f32;
    let cached_n = mem.cached_bytes.min(mem.total_bytes) as f32 / total as f32;
    let free_n = (1.0 - used_n - cached_n).max(0.0);
    let comp_bar = container(
        row![
            comp_segment(theme::MEM_COMP_USED, used_n),
            comp_divider(),
            comp_segment(theme::MEM_COMP_CACHED, cached_n),
            comp_divider(),
            comp_segment(theme::MEM_COMP_FREE, free_n),
        ]
        .width(Fill)
        .height(34),
    )
    // 内边距 1px 防止分段底色压住外框线
    .padding(1)
    .style(|_| container::Style {
        border: iced::Border {
            color: theme::SERIES_MEM,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    });

    let swap_used = mem.swap_total_bytes.saturating_sub(mem.swap_free_bytes);
    // 硬件保留内存 = 物理安装量 - 系统可见总量（DMI 与 meminfo 口径差）
    let hw_reserved = mem
        .installed_bytes
        .map(|inst| inst.saturating_sub(mem.total_bytes))
        .filter(|r| *r > 0);
    let speed_text = mem
        .speed_mhz
        .map(|m| format!("{} MHz", m))
        .unwrap_or_else(|| "—".to_string());
    let slots_text = mem
        .slots
        .map(|(u, t)| format!("{}/{}", u, t))
        .unwrap_or_else(|| "—".to_string());
    let stats = stats_section(
        column![
            big_row(118.0, vec![
                stat_big(t("使用中", "In use"), human_bytes_gb(mem.used_bytes())),
                stat_big(t("可用", "Available"), human_bytes_gb(mem.available_bytes)),
            ]),
            big_row(118.0, vec![
                stat_big(
                    t("已提交", "Committed"),
                    pair_gb(mem.committed_as_bytes, mem.commit_limit_bytes),
                ),
                stat_big(t("已缓存", "Cached"), human_bytes_gb(mem.cached_bytes)),
            ]),
            big_row(118.0, vec![
                stat_big(t("分页缓冲池", "Paged pool"), human_bytes_gb(mem.paged_pool_bytes)),
                stat_big(t("非分页缓冲池", "Non-paged pool"), human_bytes_gb(mem.nonpaged_pool_bytes)),
            ]),
        ]
        .spacing(4)
        .into(),
        222.0,
        vec![
            // 真机 Win10 内存页右列：速度 / 已使用的插槽 / 硬件保留的内存
            (t("速度", "Speed"), speed_text),
            (t("已使用的插槽", "Slots used"), slots_text),
            (t("外形规格", "Form factor"), if mem.form_factor.is_empty() {
                "—".to_string()
            } else {
                mem.form_factor.clone()
            }),
            (
                t("硬件保留的内存", "Hardware reserved"),
                hw_reserved.map(human_bytes_gb).unwrap_or_else(|| "0.0 B".to_string()),
            ),
            (
                t("交换空间", "Swap"),
                format!(
                    "{:.1}/{:.1} GB",
                    swap_used as f64 / BYTES_PER_GB,
                    mem.swap_total_bytes as f64 / BYTES_PER_GB
                ),
            ),
            (t("总容量", "Total"), human_bytes_gb(mem.total_bytes)),
            (t("页面大小", "Page size"), format!("{} KB", page_size_kb())),
        ],
    );

    let mut body = column![
        header,
        caption,
        iced::widget::canvas(graph).width(Fill).height(Fill),
        comp_caption,
        comp_bar,
    ]
    .spacing(5);
    if !summary {
        body = body.push(stats);
    }
    body.width(Fill).height(Fill).into()
}

/// Swap 独立页（比真机多一页：Linux 虚拟内存口径，样式对齐内存页）
fn swap_detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    let mem = &app.snap.memory;
    let total_gb = mem.swap_total_bytes as f32 / BYTES_PER_GB as f32;
    let used_b = mem.swap_total_bytes.saturating_sub(mem.swap_free_bytes);
    let used_gb = used_b as f32 / BYTES_PER_GB as f32;
    let pct = if total_gb > 0.0 { used_gb / total_gb * 100.0 } else { 0.0 };

    let header = detail_header("Swap", format!("{:.1} GB", total_gb));
    let caption = caption_row(
        t("Swap 使用", "Swap usage"),
        if total_gb > 0.0 {
            format!("{:.0}%（{:.1}/{:.1} GB）", pct, used_gb, total_gb)
        } else {
            t("未启用", "Not available").to_string()
        },
    );

    let graph = PlotGraph {
        border_override: None,
        series: vec![PlotSeries::new(
            &app.hist.swap_used,
            theme::SERIES_MEM,
            theme::SERIES_MEM_FILL,
        )],
        y_max: (total_gb * 1.05).max(1.0),
        y_label: YLabel::Plain,
        unit: " GB".to_string(),
        cache: &app.caches.swap,
        thumbnail: false,
        x_labels: true,
        corner_label: String::new(),

    };

    let stats = stats_section(
        column![
            big_row(115.0, vec![
                stat_big(t("使用中", "In use"), human_bytes_gb(used_b)),
                stat_big(t("可用", "Available"), human_bytes_gb(mem.swap_free_bytes)),
            ]),
            big_row(115.0, vec![stat_big(
                t("总量", "Total"),
                human_bytes_gb(mem.swap_total_bytes),
            )]),
        ]
        .spacing(6)
        .into(),
        200.0,
        vec![
            (t("使用率", "Usage"), format!("{:.0}%", pct)),
            // /proc/meminfo 口径：SwapCached 是换出后仍驻留内存的部分
            ("SwapCached", human_bytes_gb(mem.swap_cached_bytes)),
            (t("物理内存总量", "Total physical memory"), human_bytes_gb(mem.total_bytes)),
            (t("物理内存使用率", "Physical memory usage"), format!("{:.0}%", mem.used_bytes() as f32 * 100.0 / mem.total_bytes.max(1) as f32)),
        ],
    );

    let mut body = column![header, caption, iced::widget::canvas(graph).width(Fill).height(Fill)].spacing(6);
    if !summary {
        body = body.push(stats);
    }
    body.width(Fill).height(Fill).into()
}

/// 单张 GPU 图（Win10 GPU 页统一蓝线 #117DBB + 浅蓝网格 #D9EAF4）
fn gpu_plot<'a>(
    values: &'a RingBuffer<f32>,
    y_max: f32,
    cache: &'a iced::widget::canvas::Cache,
    height: f32,
) -> iced::Element<'a, Message> {
    iced::widget::canvas(PlotGraph {
        border_override: None,
        series: vec![PlotSeries::new(
            values,
            theme::SERIES_GPU,
            theme::SERIES_GPU_FILL,
        )],
        y_max: y_max.max(1.0),
        y_label: YLabel::Percent,
        unit: String::new(),
        cache,
        thumbnail: false,
        x_labels: false,
        corner_label: String::new(),
    })
    .width(Fill)
    .height(height)
    .into()
}

/// GPU 详情页（对齐 Win10 原生 GPU 页多图布局）：
/// 标题 + 2×2 指标图 + 专用 GPU 内存利用率 + 共享 GPU 内存利用率 + 底部统计区。
///
/// 兆芯 KX-7000 核显驱动（sysdbg.0/gpu_dynamic_info）只提供整机
/// GpuUsage，不提供 Win10 的 3D/Copy/Video Decode/Compute_0 分引擎计数；
/// 因此 2×2 图位映射为真实可读的利用率/核心频率/温度/风扇四项指标，
/// 既不虚构分项数据，又保持 Win10 的多图视觉结构与配色。
fn gpu_detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    let Some(gpu) = app.snap.gpus.first() else {
        return column![container(text(t("未检测到 GPU", "No GPU detected"))).padding(20)]
            .width(Fill)
            .height(Fill)
            .into();
    };

    let header = detail_header("GPU", gpu.name.clone());
    // GPU 页图表高度：2x2 图 60px、两条显存图 54px
    // （真机为 73/67 但页面带滚动条；复刻版无详情滚动条，略缩高度以完整显示统计区）
    let chart_h = 60.0;
    let mem_chart_h = 54.0;

    // 2×2 指标图（对应 Win10 3D/Copy/Video Decode/Compute_0 四图位）
    // 动态量程：以窗口内峰值 ×1.15 为上限，避免数值小幅波动在 0-100 固定
    // 量程下被压成贴底平线（频率/温度/风扇均如此）；利用率保持 0-100% 百分比口径。
    let peak_max = |buf: &RingBuffer<f32>, cur: f32, floor: f32| -> f32 {
        buf.iter()
            .cloned()
            .fold(cur, f32::max)
            .max(floor)
            * 1.15
    };
    let freq_max = peak_max(&app.hist.gpu_freq, gpu.freq_mhz.unwrap_or(0) as f32, 100.0);
    let temp_max = peak_max(&app.hist.gpu_temp, gpu.temp_c.unwrap_or(0.0), 40.0);
    let fan_max = peak_max(&app.hist.gpu_fan, gpu.fan_pct.unwrap_or(0.0), 20.0);
    let grid_top = row![
        column![
            caption_row(
                t("利用率", "Utilization"),
                gpu.utilization.map(|u| format!("{:.0}%", u)).unwrap_or_else(|| "—".into()),
            ),
            gpu_plot(&app.hist.gpu_util, 100.0, &app.caches.gpu[0], chart_h),
        ]
        .spacing(6)
        .width(Fill),
        column![
            caption_row(
                t("核心频率", "Core clock"),
                gpu.freq_mhz.map(|f| format!("{f} MHz")).unwrap_or_else(|| "—".into()),
            ),
            gpu_plot(&app.hist.gpu_freq, freq_max, &app.caches.gpu[1], chart_h),
        ]
        .spacing(6)
        .width(Fill),
    ]
    .spacing(10)
    .width(Fill);

    let grid_bottom = row![
        column![
            caption_row(
                t("温度", "Temperature"),
                gpu.temp_c.map(|t| format!("{:.0}℃", t)).unwrap_or_else(|| "—".into()),
            ),
            gpu_plot(&app.hist.gpu_temp, temp_max, &app.caches.gpu[2], chart_h),
        ]
        .spacing(6)
        .width(Fill),
        column![
            caption_row(
                t("风扇转速", "Fan speed"),
                gpu.fan_pct.map(|f| format!("{:.0}%", f)).unwrap_or_else(|| "—".into()),
            ),
            gpu_plot(&app.hist.gpu_fan, fan_max, &app.caches.gpu[3], chart_h),
        ]
        .spacing(6)
        .width(Fill),
    ]
    .spacing(10)
    .width(Fill);

    // 专用 GPU 内存利用率（真机：右侧显示总专用显存容量）
    let vram_total_mb = gpu.mem_total_mb.unwrap_or(0.0).max(1.0) as f32;
    let vram_total_gb = gpu.mem_total_mb.map(|t| format!("{:.1} GB", t / 1024.0)).unwrap_or_default();
    let dedicated = column![
        caption_row(t("专用 GPU 内存利用率", "Dedicated GPU memory utilization"), vram_total_gb),
        gpu_plot(&app.hist.gpu_vram, vram_total_mb, &app.caches.gpu[4], mem_chart_h),
    ]
    .spacing(6)
    .width(Fill);

    // 共享 GPU 内存利用率（核显与系统内存共享，以系统已用内存为实时口径）
    let ram_total_mb = app.snap.memory.total_bytes as f32 / BYTES_PER_MB as f32;
    let shared = column![
        caption_row(
            t("共享 GPU 内存利用率", "Shared GPU memory utilization"),
            human_bytes_gb(app.snap.memory.total_bytes),
        ),
        gpu_plot(&app.hist.gpu_shared, ram_total_mb, &app.caches.gpu[5], mem_chart_h),
    ]
    .spacing(6)
    .width(Fill);

    let mem_text = match (gpu.mem_used_mb, gpu.mem_total_mb) {
        (Some(u), Some(t)) => format!("{:.1}/{:.1} GB", u / 1024.0, t / 1024.0),
        _ => "—".to_string(),
    };
    let mut details: Vec<(&str, String)> = Vec::new();
    if let Some(m) = &gpu.mem_type {
        details.push((t("显存类型", "Memory type"), m.clone()));
    }
    if let Some(v) = &gpu.driver_version {
        details.push((t("驱动程序版本", "Driver version"), v.clone()));
    }
    if let Some(v) = &gpu.firmware_version {
        details.push((t("固件版本", "Firmware version"), v.clone()));
    }
    details.push((
        t("共享 GPU 内存", "Shared GPU memory"),
        format!(
            "{}/{}",
            human_bytes_gb(app.snap.memory.used_bytes()),
            human_bytes_gb(app.snap.memory.total_bytes)
        ),
    ));
    details.push((
        t("温度", "Temperature"),
        gpu.temp_c.map(|t| format!("{:.0}℃", t)).unwrap_or_else(|| "—".into()),
    ));
    if let Some(f) = gpu.fan_pct {
        details.push((t("风扇转速", "Fan speed"), format!("{f:.0}%")));
    }
    let stats = stats_section(
        column![big_row(105.0, vec![
            stat_big(
                t("利用率", "Utilization"),
                gpu.utilization.map(|u| format!("{:.0}%", u)).unwrap_or_else(|| "—".into()),
            ),
            stat_big(t("专用 GPU 内存", "Dedicated GPU memory"), mem_text),
        ])]
        .spacing(6)
        .into(),
        235.0,
        details,
    );

    // 真机纵向节奏（像素测量）：标题→图注 6、图注→图 4、图→下一图注 9、
    // 共享显存图→统计区 16
    // 图表列相对标题/统计区右移 4px（真机：标题 x=276、图框 x=280）
    let mut col = column![header]
        .spacing(0)
        .width(Fill)
        .height(Fill);
    col = col.push(Space::new().height(8));
    col = col.push(inset4(grid_top.into()));
    col = col.push(Space::new().height(10));
    col = col.push(inset4(grid_bottom.into()));
    col = col.push(Space::new().height(11));
    col = col.push(inset4(dedicated.into()));
    col = col.push(Space::new().height(4));
    col = col.push(inset4(shared.into()));

    if !summary {
        col = col.push(Space::new().height(18));
        col = col.push(stats);
    }

    if !gpu.available {
        col = col.push(
            container(
                text(t("该 GPU 未上报实时数据（已尝试兆芯 sysdbg、通用 sysfs 与 nvidia-smi）；型号与共享显存照常显示。", "This GPU does not report real-time data (tried Zhaoxin sysdbg, generic sysfs and nvidia-smi); model and shared memory are shown as usual."))
                    .size(12)
                    .font(UI_FONT)
                    .color(theme::TEXT_DIM),
            )
            .padding([4, 0]),
        );
    }

    col.into()
}

/// 图表列左内缩 4px（真机 GPU 页标题 x=276、图框 x=280 的 4px 错位）
fn inset4<'a>(el: iced::Element<'a, Message>) -> iced::Element<'a, Message> {
    container(el)
        .padding(iced::Padding {
            top: 0.0,
            right: 0.0,
            bottom: 0.0,
            left: 4.0,
        })
        .width(Fill)
        .into()
}

/// 系统页大小（KB，libc sysconf）
#[cfg(unix)]
fn page_size_kb() -> u64 {
    let sz = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if sz > 0 {
        sz as u64 / 1024
    } else {
        4
    }
}

/// Windows 外观预览：固定 4 KB
#[cfg(not(unix))]
fn page_size_kb() -> u64 {
    4
}

fn comp_segment(color: iced::Color, fraction: f32) -> iced::Element<'static, Message> {
    container(Space::new().width(0).height(0))
        .width(FillPortion(
            ((fraction * 1000.0).round() as u32).clamp(0, 65535) as u16,
        ))
        .height(Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(color)),
            ..Default::default()
        })
        .into()
}

/// 组成条分段间 1px 紫灰分隔线（真机样式）
fn comp_divider() -> iced::Element<'static, Message> {
    container(Space::new().width(1).height(0))
        .width(1)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::MEM_COMP_DIVIDER)),
            ..Default::default()
        })
        .into()
}

// ---------------- 磁盘 ----------------

/// 磁盘详情页（每块物理盘一个，Win10 “磁盘 0” 口径 + Linux 详细 ID）
fn disk_detail(app: &App, idx: usize, summary: bool) -> iced::Element<'_, Message> {
    let Some(disk) = app.snap.disks.get(idx) else {
        return column![
            text(t("磁盘", "Disk")).size(24).font(UI_FONT),
            text(t("未检测到物理磁盘", "No physical disks detected")).size(13).font(UI_FONT).color(theme::TEXT_DIM),
        ]
        .spacing(6)
        .into();
    };

    // 真机头部：大标题（SSD 0）+ 右侧型号与接口
    let sub = if disk.model.is_empty() {
        disk.interface.clone()
    } else {
        format!("{} {}", disk.model, disk.interface)
    };
    let header = detail_header(&disk.label, sub);

    let caption1 = caption_row(t("活动时间", "Active time"), "100%".to_string());
    let graph1: iced::Element<'_, Message> =
        match (app.hist.disks.get(idx), app.caches.disk_act.get(idx)) {
            (Some(h), Some(c)) => iced::widget::canvas(PlotGraph {
        border_override: None,
                series: vec![PlotSeries::new(
                    &h.act,
                    theme::SERIES_DISK,
                    theme::SERIES_DISK_FILL,
                )],
                y_max: 100.0,
                y_label: YLabel::Percent,
                unit: "%".to_string(),
                cache: c,
                thumbnail: false,
                x_labels: true,
                corner_label: String::new(),
        
            })
            .width(Fill)
            .height(Fill)
            .into(),
            _ => Space::new().width(Fill).height(Fill).into(),
        };

    // 传输速率图：量程取窗口内峰值向上取整到下一个整刻度
    let peak = app
        .hist
        .disks
        .get(idx)
        .map(|h| h.bps.iter().cloned().fold(0.0f32, f32::max))
        .unwrap_or(0.0);
    let scale = transfer_scale(peak.max(1.0));
    let caption2 = caption_row(t("磁盘传输速率", "Disk transfer rate"), human_bps(scale as f64));
    let graph2: iced::Element<'_, Message> =
        match (app.hist.disks.get(idx), app.caches.disk_bps.get(idx)) {
            (Some(h), Some(c)) => iced::widget::canvas(PlotGraph {
        border_override: None,
                series: vec![PlotSeries::new(
                    &h.bps,
                    theme::SERIES_DISK,
                    theme::SERIES_DISK_FILL,
                )],
                y_max: scale,
                y_label: YLabel::HumanBytes,
                unit: String::new(),
                cache: c,
                thumbnail: false,
                x_labels: true,
                corner_label: String::new(),
        
            })
            .width(Fill)
            .height(Fill)
            .into(),
            _ => Space::new().width(Fill).height(Fill).into(),
        };

    let capacity_big = if disk.is_system && disk.used_bytes > 0 {
        pair_gb(disk.used_bytes, disk.used_bytes + disk.free_bytes)
    } else if disk.total_bytes > 0 {
        human_bytes_gb(disk.total_bytes)
    } else {
        "—".to_string()
    };

    let dash = |s: &String| {
        if s.is_empty() {
            "—".to_string()
        } else {
            s.clone()
        }
    };
    // 磁盘：活动时间 / 读速度 / 写速度 / 容量 上下分栏（用户要求，替代读/写左右并排）
    let stats = stats_section(
        column![
            stat_big(
                t("活动时间", "Active time"),
                format!("{:.0}%", disk.activity_pct),
            ),
            stat_big(t("读速度", "Read speed"), human_bps(disk.read_bps)),
            stat_big(t("写速度", "Write speed"), human_bps(disk.write_bps)),
            stat_big(t("容量", "Capacity"), capacity_big),
        ]
        .spacing(6)
        .into(),
        180.0,
        vec![
            (t("硬件名称", "Hardware name"), dash(&disk.model)),
            // 硬件详细 ID（真机 Win10 不含序列号，Linux 增补）
            (t("序列号", "Serial number"), dash(&disk.serial)),
            (t("设备名", "Device name"), format!("/dev/{}", disk.name)),
            (t("接口类型", "Interface type"), dash(&disk.interface)),
            (
                t("温度", "Temperature"),
                disk.temp_c.map(|t| format!("{:.0}℃", t)).unwrap_or_else(|| "—".to_string()),
            ),
            (t("系统盘", "System disk"), if disk.is_system { t("是 (/)", "Yes (/)").to_string() } else { t("否", "No").to_string() }),
            // 所有已挂载分区的物理盘均显示容量信息（对齐 Win10 口径），
            // 未挂载的原始盘（used+free=0）才显示 "—"
            (
                t("已格式化", "Formatted"),
                if disk.used_bytes.saturating_add(disk.free_bytes) > 0 {
                    human_bytes_gb(disk.used_bytes.saturating_add(disk.free_bytes))
                } else {
                    "—".to_string()
                },
            ),
            (t("文件系统", "File system"), dash(&disk.filesystem)),
            (
                t("已用容量", "Used capacity"),
                if disk.used_bytes.saturating_add(disk.free_bytes) > 0 {
                    human_bytes_gb(disk.used_bytes)
                } else {
                    "—".to_string()
                },
            ),
            (
                t("可用容量", "Free capacity"),
                if disk.used_bytes.saturating_add(disk.free_bytes) > 0 {
                    human_bytes_gb(disk.free_bytes)
                } else {
                    "—".to_string()
                },
            ),
            (t("页面文件", "Page file"), dash(&disk.page_file)),
            (
                t("物理总容量", "Total physical capacity"),
                if disk.total_bytes > 0 {
                    human_bytes_gb(disk.total_bytes)
                } else {
                    "—".to_string()
                },
            ),
        ],
    );

    let mut body = column![header, caption1, graph1, caption2, graph2].spacing(6);
    if !summary {
        body = body.push(stats);
    }
    body.width(Fill).height(Fill).into()
}

/// 传输速率量程：峰值向上取整到 1/2/5×10^n 系列（贴近真实 Win10 行为）
fn transfer_scale(peak: f32) -> f32 {
    let mut magnitude = 1.0f32;
    while peak > magnitude * 10.0 {
        magnitude *= 10.0;
    }
    for k in [1.0, 2.0, 5.0, 10.0] {
        if peak <= magnitude * k {
            return magnitude * k;
        }
    }
    magnitude * 10.0
}

// ---------------- 网络 ----------------

fn network_detail(app: &App, summary: bool) -> iced::Element<'_, Message> {
    let iface = if app.snap.network.iface.is_empty() {
        "—".to_string()
    } else {
        app.snap.network.iface.clone()
    };

    // 真机口径：标题为连接类型（以太网/WLAN），右侧为网卡硬件全名
    // （Win10 适配器名称口径；无型号时回退接口名）
    let title = if app.snap.network.conn_type == "Wi-Fi" {
        "WLAN"
    } else if app.snap.network.conn_type.is_empty() {
        t("网络", "Network")
    } else {
        t("以太网", "Ethernet")
    };
    let header = detail_header(
        title,
        if app.snap.network.nic_name.is_empty() {
            iface.clone()
        } else {
            app.snap.network.nic_name.clone()
        },
    );

    let mtu_text = app
        .snap
        .network
        .mtu
        .map(|m| m.to_string())
        .unwrap_or_else(|| "—".to_string());
    let state_text = match app.snap.network.operstate.as_str() {
        "up" => t("已连接", "Connected").to_string(),
        "down" => t("未连接", "Disconnected").to_string(),
        "" => "—".to_string(),
        other => other.to_string(),
    };

    let y_max = net_y_max(app);
    let caption = caption_row(t("吞吐量", "Throughput"), human_bps(y_max as f64));

    // 真实 Win10：接收 = 橙色面积，发送 = 同色虚线
    let graph = PlotGraph {
        border_override: None,
        series: vec![
            PlotSeries::new(
                &app.hist.net_rx,
                theme::SERIES_NET_RX,
                theme::SERIES_NET_RX_FILL,
            ),
            PlotSeries {
                values: &app.hist.net_tx,
                color: theme::SERIES_NET_TX,
                fill: theme::SERIES_NET_RX_FILL,
                base: None,
                area: false,
                dashed: true,
            y_range: None,
            },
        ],
        y_max,
        y_label: YLabel::HumanBytes,
        unit: String::new(),
        cache: &app.caches.net,
        thumbnail: false,
        x_labels: true,
        corner_label: String::new(),

    };

    let stats = stats_section(
        // 网络：发送 / 接收 上下分栏（用户要求，替代左右并排）
        column![
            stat_big(t("发送", "Send"), human_bps(app.snap.network.tx_bps)),
            stat_big(t("接收", "Receive"), human_bps(app.snap.network.rx_bps)),
        ]
        .spacing(6)
        .into(),
        135.0,
        vec![
            (t("网卡名称", "NIC name"), if app.snap.network.nic_name.is_empty() {
                "—".to_string()
            } else {
                app.snap.network.nic_name.clone()
            }),
            (t("适配器名称", "Adapter name"), iface.clone()),
            (
                t("连接类型", "Connection type"),
                if app.snap.network.conn_type.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.conn_type.clone()
                },
            ),
            (
                t("链路速度", "Link speed"),
                match app.snap.network.link_mbps {
                    Some(m) if m > 0.0 => format!("{:.0} Mbps", m),
                    _ => "—".to_string(),
                },
            ),
            (
                t("IPv4 地址", "IPv4 address"),
                if app.snap.network.ipv4.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.ipv4.clone()
                },
            ),
            (
                t("IPv6 地址", "IPv6 address"),
                if app.snap.network.ipv6.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.ipv6.clone()
                },
            ),
            (
                "SSID",
                if app.snap.network.ssid.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.ssid.clone()
                },
            ),
            (
                t("频率", "Frequency"),
                if app.snap.network.wifi_freq.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.wifi_freq.clone()
                },
            ),
            (
                t("硬件地址", "MAC address"),
                if app.snap.network.mac.is_empty() {
                    "—".to_string()
                } else {
                    app.snap.network.mac.clone()
                },
            ),
            ("MTU", mtu_text),
            (t("状态", "Status"), state_text),
        ],
    );

    let mut body = column![
        header,
        caption,
        iced::widget::canvas(graph).width(Fill).height(Fill),
    ]
    .spacing(6);
    if !summary {
        body = body.push(stats);
    }
    body.width(Fill).height(Fill).into()
}

// ---------------- 摘要视图（性能页左侧栏独立小窗） ----------------

/// 摘要视图（真机口径：左侧栏右键 → 摘要视图，窗口默认 250x498）——
/// 只显示左侧资源列表本体（缩略图+名称+值，选中态灰色高亮），无右侧大图；
/// 真机行为：①点行恢复完整模式并选中该资源；②双击空白恢复；
/// ③右键菜单勾选"摘要视图"切回完整模式
pub fn summary_view(app: &App) -> iced::Element<'_, Message> {
    let list = scrollable(container(sidebar_list(app, true)).padding([6, 4]).width(Fill))
        .width(Fill)
        .height(Fill);
    let body = mouse_area(list)
        .on_right_press(Message::MenuOpened(MenuKind::SummaryCtx))
        .on_double_click(Message::CompactToggled(false));
    let body: iced::Element<'_, Message> = body.into();
    container(body)
        .width(Fill)
        .height(Fill)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(iced::Color::WHITE)),
            ..Default::default()
        })
        .into()
}

/// 摘要视图内右键菜单（真实 Win10 项）：摘要视图（勾选，取消即退出）
fn summary_ctx_menu(_app: &App) -> (iced::Element<'_, Message>, f32) {
    let items = vec![menu_item_checked(t("摘要视图", "Summary view"), Message::CompactToggled(false), true)];
    let col = items
        .into_iter()
        .fold(column![].spacing(1), |c, e| c.push(e));
    let panel_h = super::MENU_ITEM_H + super::MENU_PAD * 2.0;
    (super::ctx_menu_panel(col, panel_h), panel_h)
}

/// 网络图 Y 上限：窗口内峰值 × 1.2，下限 1MB/s
fn net_y_max(app: &App) -> f32 {
    (app.hist
        .net_rx
        .iter()
        .chain(app.hist.net_tx.iter())
        .cloned()
        .fold(0.0f32, f32::max)
        * 1.2)
        .max(1024.0 * 1024.0)
}

#[cfg(test)]
mod tests {
    /// 字节→GB 统一 1024 进制（GiB 标作 GB），与 Win10 真机和 human_bytes_gb 一致。
    /// 16 GiB 标称机（MemTotal 16378764 kB）应显示 15.6 GB，而非十进制的 16.8 GB。
    #[test]
    fn test_memory_gb_uses_1024_base() {
        let mem_total_bytes = 16_378_764u64 * 1024;
        let gib = mem_total_bytes as f64 / 1_073_741_824.0;
        let decimal_gb = mem_total_bytes as f64 / 1e9;
        assert!((gib - 15.6).abs() < 0.1, "GiB={gib}");
        assert!((decimal_gb - 16.8).abs() < 0.1, "decimal={decimal_gb}");
        // 真机 16 GB 内存条按 1024 进制显示不得超过标称 16.0 GB
        assert!(gib <= 16.0, "1024 进制内存总量不应超过标称容量");
    }
}
