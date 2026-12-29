//! 进程页（对齐 Win10 原版布局）：
//! - 列头带全机聚合值与迷你进度条（CPU/内存/磁盘/网络），点击排序
//! - 进程分组：应用 / 后台进程 / 系统进程（内核线程），可折叠
//! - 数值单元格热力图（白→黄→橙→红，占用越高颜色越深）
//! - 底部左下"^ 简略信息"由主窗口全局底栏提供；进程结束操作仅在行右键菜单中
//!   （"结束进程" / "结束进程树"，先 SIGTERM，1.5s 后仍存活则 SIGKILL）

use crate::i18n::t;
use std::collections::HashMap;

use iced::alignment::Vertical;
use iced::widget::{button, column, container, mouse_area, row, scrollable, text, Space, Stack};
use iced::{color, Fill};

use super::graph::UI_FONT;
use super::theme;
use super::{App, Message, ProcSortKey};
use crate::core::metric::{human_bytes, ProcessRow};

/// 每组最多渲染的行数（低配机性能保护）
const MAX_ROWS_PER_GROUP: usize = 200;

/// 列宽（值列固定，名称列 Fill）
const VALUE_COL_W: f32 = 108.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    Apps,
    Background,
    Kernel,
}

impl Group {
    fn title(self) -> &'static str {
        match self {
            Group::Apps => t("应用", "Apps"),
            Group::Background => t("后台进程", "Background processes"),
            Group::Kernel => t("系统进程", "System processes"),
        }
    }

    fn index(self) -> usize {
        match self {
            Group::Apps => 0,
            Group::Background => 1,
            Group::Kernel => 2,
        }
    }
}

/// 当前用户 uid（一次读取）
#[cfg(unix)]
fn current_uid() -> Option<u32> {
    static UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *UID.get_or_init(|| {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .and_then(|v| v.parse::<u32>().ok())
            })
    })
}

/// Windows 外观预览：与 winmock 进程表的当前用户 uid 对齐
#[cfg(not(unix))]
fn current_uid() -> Option<u32> {
    Some(1000)
}

fn group_of(p: &ProcessRow) -> Group {
    // 内核线程：kthreadd（pid 2）及其直接子进程
    if p.pid == 2 || p.ppid == 2 {
        return Group::Kernel;
    }
    if p.uid.is_some() && p.uid == current_uid() {
        Group::Apps
    } else {
        Group::Background
    }
}

pub fn view(app: &App) -> iced::Element<'_, Message> {
    let header = header_row(app);
    let list = grouped_list(app);

    column![header, scrollable(container(list).padding([2, 0])).height(Fill)]
        .width(Fill)
        .height(Fill)
        .into()
}

/// 进程行右键菜单（Win10 原版口径：结束进程 / 结束进程树，无底部结束任务按钮）
pub fn ctx_menu(app: &App) -> (iced::Element<'_, Message>, f32) {
    use super::{ctx_menu_panel, MENU_GAP, MENU_ITEM_H, MENU_PAD};
    let enabled = app.selected_process.is_some();
    let col = column![
        menu_item_style_enabled(
            t("结束进程", "End process"),
            enabled,
            Message::KillSelected,
        ),
        menu_item_style_enabled(
            t("结束进程树", "End process tree"),
            enabled,
            Message::KillProcessTree,
        ),
    ]
    .spacing(MENU_GAP);
    let panel_h = MENU_ITEM_H * 2.0 + MENU_GAP + MENU_PAD * 2.0;
    (ctx_menu_panel(col, panel_h), panel_h)
}

/// 带禁用态的菜单项（无选中进程时灰显）
fn menu_item_style_enabled(
    label: &'static str,
    enabled: bool,
    msg: Message,
) -> iced::Element<'static, Message> {
    use super::{menu_item_style, MENU_ITEM_H};
    button(text(label.to_string()).size(12).font(UI_FONT))
        .padding([5, 12])
        .width(Fill)
        .height(MENU_ITEM_H)
        .on_press_maybe(enabled.then_some(msg))
        .style(move |theme, status| {
            let mut s = menu_item_style(theme, status);
            if !enabled {
                s.text_color = theme::BTN_DISABLED_TEXT;
            }
            s
        })
        .into()
}

// ---------------- 列头 ----------------

fn header_row(app: &App) -> iced::Element<'_, Message> {
    let agg = aggregates(app);
    // 当前排序键列头显示 ▲/▼ 方向（原版 Win10 行为）
    let arrow = match (app.sort_key, app.sort_asc) {
        (ProcSortKey::Name, a) => if a { "▼" } else { "▲" },
        (_, a) => if a { "▲" } else { "▼" },
    };

    // 真机两行结构：上行大百分比数值（背景黄色渐变进度条），下行标签
    let cells = row![
        name_header(arrow, app.sort_key == ProcSortKey::Name),
        value_header("CPU", ProcSortKey::Cpu, agg.cpu, agg.cpu_frac, app.sort_key == ProcSortKey::Cpu, arrow),
        value_header(t("内存", "Memory"), ProcSortKey::Memory, agg.mem, agg.mem_frac, app.sort_key == ProcSortKey::Memory, arrow),
        value_header(t("磁盘", "Disk"), ProcSortKey::Disk, agg.disk, agg.disk_frac, app.sort_key == ProcSortKey::Disk, arrow),
        plain_header(t("网络", "Network")),
    ]
    .spacing(0)
    .width(Fill);

    container(cells)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::WINDOW_BG)),
            border: iced::Border {
                color: theme::BORDER,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        })
        .width(Fill)
        .into()
}

/// 名称列头（Fill 宽，无聚合值；active 时带排序方向箭头）
fn name_header(arrow: &str, active: bool) -> iced::Element<'_, Message> {
    button(
        container(
            row![
                text(t("名称", "Name")).size(12).font(UI_FONT),
                text(if active { format!(" {arrow}") } else { String::new() })
                    .size(12)
                    .font(UI_FONT)
                    .color(theme::TEXT_DIM),
            ]
            .spacing(2),
        )
        .width(Fill)
        .align_x(iced::alignment::Horizontal::Left),
    )
    .padding([4, 8])
    .width(Fill)
    .on_press(Message::SortSelected(ProcSortKey::Name))
    .style(|_theme, status| button::Style {
        background: Some(iced::Background::Color(match status {
            button::Status::Hovered => theme::ROW_HOVER,
            _ => theme::STRIP_BG,
        })),
        text_color: theme::TEXT,
        border: iced::Border::default(),
        ..Default::default()
    })
    .into()
}

/// 无聚合值的列头（网络列：/proc 不提供每进程网络速率）；
/// 与 value_header 同高，保持列头线对齐
fn plain_header(label: &'static str) -> iced::Element<'static, Message> {
    container(
        column![
            Space::new().width(VALUE_COL_W).height(20),
            text(label).size(12).font(UI_FONT),
        ]
        .spacing(1),
    )
    .padding([2, 8])
    .width(VALUE_COL_W)
    .into()
}

struct Aggregates {
    cpu: String,
    cpu_frac: f32,
    mem: String,
    mem_frac: f32,
    disk: String,
    disk_frac: f32,
}

fn aggregates(app: &App) -> Aggregates {
    let total_mem = app.snap.memory.total_bytes.max(1) as f32;
    let cpu_sum: f32 = app.snap.processes.iter().map(|p| p.cpu).sum();
    let mem_sum: u64 = app.snap.processes.iter().map(|p| p.memory_bytes).sum();
    let disk_sum: f64 = app.snap.processes.iter().map(|p| p.disk_bps).sum();

    Aggregates {
        cpu: format!("{:.0}%", cpu_sum.min(100.0)),
        cpu_frac: (cpu_sum / 100.0).clamp(0.0, 1.0),
        mem: format!("{:.0}%", mem_sum as f32 / total_mem * 100.0),
        mem_frac: (mem_sum as f32 / total_mem).clamp(0.0, 1.0),
        disk: crate::core::metric::human_bps(disk_sum),
        disk_frac: (disk_sum / (50.0 * 1024.0 * 1024.0)).clamp(0.0, 1.0) as f32,
    }
}

/// 列头迷你进度条的一段（填充或轨道）：黄色渐变近似色
fn hdr_bar_segment(width: f32, fill: bool) -> iced::Element<'static, Message> {
    container(Space::new().width(width.max(0.0)).height(20))
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(if fill {
                theme::HDR_BAR_FILL
            } else {
                theme::HDR_BAR_TRACK
            })),
            ..Default::default()
        })
        .into()
}

/// 列头单元格（真机两行结构）：上行大百分比数值居中，背后铺黄色
/// 渐变进度条（宽度 = 占用比例，轨道为极浅米黄）；下行标签居中。
/// 点击排序；active 时数值后跟方向箭头。
fn value_header(
    label: &'static str,
    key: ProcSortKey,
    value: String,
    frac: f32,
    active: bool,
    arrow: &str,
) -> iced::Element<'static, Message> {
    let inner_w = VALUE_COL_W - 16.0;
    let fill_w = (inner_w * frac.clamp(0.0, 1.0)).clamp(0.0, inner_w);
    let bar_row = row![
        hdr_bar_segment(fill_w, true),
        hdr_bar_segment(inner_w - fill_w, false),
    ];

    let value_text = if active {
        format!("{value} {arrow}")
    } else {
        value
    };
    // 数值行：黄条作背景，数值居中叠放（Stack）
    let value_line: iced::Element<'static, Message> = Stack::with_children(vec![
        container(bar_row)
            .width(Fill)
            .height(20)
            .into(),
        container(text(value_text).size(14).font(UI_FONT))
            .width(Fill)
            .height(20)
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(Vertical::Center)
            .into(),
    ])
    .into();

    button(column![value_line, text(label).size(12).font(UI_FONT)].spacing(1))
        .padding([2, 8])
        .width(VALUE_COL_W)
        .on_press(Message::SortSelected(key))
        .style(|_theme, status| button::Style {
            background: Some(iced::Background::Color(match status {
                button::Status::Hovered => theme::ROW_HOVER,
                _ => theme::HDR_BAR_TRACK,
            })),
            text_color: theme::TEXT,
            border: iced::Border::default(),
            ..Default::default()
        })
        .into()
}

// ---------------- 分组列表 ----------------

fn grouped_list(app: &App) -> iced::widget::Column<'_, Message> {
    let rows = &app.snap.processes;
    let mut groups: HashMap<Group, Vec<ProcessRow>> = HashMap::new();
    for p in rows {
        groups.entry(group_of(p)).or_default().push(p.clone());
    }

    let mut col = column![].spacing(0);
    for group in [Group::Apps, Group::Background, Group::Kernel] {
        let items = groups.remove(&group).unwrap_or_default();
        let count = items.len();
        let collapsed = app.collapsed[group.index()];

        // 分组头
        col = col.push(group_header(app, group, count));

        if collapsed {
            continue;
        }

        // 组内排序；树形模式按父子关系 DFS 输出（父进程缩进子进程），
        // 顶层按所选排序键排列（子层保持名称序）
        let mut items = items;
        if app.config.proc_tree {
            let tree = tree_order(items, MAX_ROWS_PER_GROUP, app.sort_key, app.sort_asc);
            let max_disk = tree
                .iter()
                .map(|(p, _)| p.disk_bps)
                .fold(0.0f64, f64::max)
                .max(1.0);
            for (p, depth) in tree {
                col = col.push(process_row(app, p, max_disk, depth));
            }
            continue;
        }
        match app.sort_key {
            ProcSortKey::Name => items.sort_by(|a, b| natural_cmp(&a.name, &b.name)),
            ProcSortKey::Cpu => items.sort_by(|a, b| b.cpu.total_cmp(&a.cpu)),
            ProcSortKey::Memory => items.sort_by_key(|p| std::cmp::Reverse(p.memory_bytes)),
            ProcSortKey::Disk => items.sort_by(|a, b| b.disk_bps.total_cmp(&a.disk_bps)),
        }
        if app.sort_asc {
            items.reverse();
        }
        items.truncate(MAX_ROWS_PER_GROUP);

        // 热力图分母：磁盘列用组内峰值
        let max_disk = items
            .iter()
            .map(|p| p.disk_bps)
            .fold(0.0f64, f64::max)
            .max(1.0);

        for p in items {
            col = col.push(process_row(app, p, max_disk, 0));
        }
    }
    col.width(Fill)
}

/// 树形序：按 PPID DFS（返回 (行, 深度)）。
/// 父进程不在同组（或为 init 的子进程链头）视为顶层；顶层按用户所选
/// 排序键排列（升降由 asc 控制），同层子进程保持名称自然排序。
fn tree_order(
    items: Vec<ProcessRow>,
    max_rows: usize,
    key: ProcSortKey,
    asc: bool,
) -> Vec<(ProcessRow, usize)> {
    let key_cmp = |a: &ProcessRow, b: &ProcessRow| -> std::cmp::Ordering {
        match key {
            ProcSortKey::Name => natural_cmp(&a.name, &b.name),
            ProcSortKey::Cpu => b.cpu.total_cmp(&a.cpu),
            ProcSortKey::Memory => b.memory_bytes.cmp(&a.memory_bytes),
            ProcSortKey::Disk => b.disk_bps.total_cmp(&a.disk_bps),
        }
    };
    let mut by_parent: HashMap<u32, Vec<ProcessRow>> = HashMap::new();
    let pids: std::collections::HashSet<u32> = items.iter().map(|p| p.pid).collect();
    for p in items {
        by_parent.entry(p.ppid).or_default().push(p);
    }
    let mut out: Vec<(ProcessRow, usize)> = Vec::new();
    // 顶层：父不在组内；顶层按排序键排，asc 时反转
    let mut roots: Vec<ProcessRow> = Vec::new();
    for (parent, children) in by_parent.iter() {
        if !pids.contains(parent) {
            roots.extend(children.iter().cloned());
        }
    }
    roots.sort_by(key_cmp);
    if asc {
        roots.reverse();
    }
    // DFS（迭代栈防爆栈）；根先压后弹保持顺序
    let mut stack: Vec<(ProcessRow, usize)> =
        roots.into_iter().rev().map(|p| (p, 0)).collect();
    while let Some((p, depth)) = stack.pop() {
        if out.len() >= max_rows {
            break;
        }
        let mut children = by_parent.remove(&p.pid).unwrap_or_default();
        children.sort_by(|a, b| natural_cmp(&a.name, &b.name));
        for c in children.into_iter().rev() {
            stack.push((c, depth + 1));
        }
        out.push((p, depth));
    }
    out
}

fn group_header(app: &App, group: Group, count: usize) -> iced::Element<'_, Message> {
    let idx = group.index();
    let collapsed = app.collapsed[idx];
    let arrow = if collapsed { "▸" } else { "▾" };

    // 真机：分组标题与计数均为蓝色，加粗视觉
    button(
        row![
            text(format!("{arrow} {}", group.title()))
                .size(12)
                .font(UI_FONT)
                .color(theme::ACCENT),
            text(format!("({count})"))
                .size(12)
                .font(UI_FONT)
                .color(theme::ACCENT),
        ]
        .spacing(6),
    )
    .padding([4, 8])
    .width(Fill)
    .on_press(Message::GroupToggled(idx))
    .style(move |_theme, status| button::Style {
        background: Some(iced::Background::Color(match status {
            button::Status::Hovered => theme::ROW_HOVER,
            _ => theme::STRIP_BG,
        })),
        text_color: theme::ACCENT,
        border: iced::Border::default(),
        ..Default::default()
    })
    .into()
}

fn process_row<'a>(
    app: &'a App,
    p: ProcessRow,
    max_disk: f64,
    depth: usize,
) -> iced::Element<'a, Message> {
    let selected = app.selected_process == Some(p.pid);
    let mem_frac = p.memory_bytes as f32 / app.snap.memory.total_bytes.max(1) as f32;
    let disk_frac = (p.disk_bps / max_disk) as f32;

    // 树形缩进：两空格/层 + 层级连线符号（顶层无缩进）
    let indent = if depth > 0 {
        format!("{}└ ", "  ".repeat(depth.min(6)))
    } else {
        String::new()
    };
    let name_text = format!("{indent}{}", p.name);

    // 真机每行左侧 16px 程序图标；无逐进程图标来源，用 Win10 无图标
    // 程序的通用样式（白底灰边小方块）占位
    let name_cell = button(
        container(
            row![
                proc_icon(),
                text(name_text).size(12).font(UI_FONT),
            ]
            .spacing(6),
        )
        .width(Fill)
        .align_x(iced::alignment::Horizontal::Left),
    )
    .padding([3, 8])
    .width(Fill)
    .on_press(Message::ProcessSelected(Some(p.pid)))
    .style(move |_theme, status| {
        let bg = match (selected, status) {
            (true, _) => Some(theme::SELECT_BG),
            (false, button::Status::Hovered) => Some(theme::ROW_HOVER),
            _ => None,
        };
        button::Style {
            background: bg.map(iced::Background::Color),
            text_color: theme::TEXT,
            border: iced::Border::default(),
            ..Default::default()
        }
    });

    mouse_area(
        row![
        name_cell,
        value_cell(format!("{:.1}%", p.cpu), heat_frac(p.cpu / 100.0), selected),
        value_cell(
            human_bytes(p.memory_bytes as f64),
            heat_frac(mem_frac),
            selected
        ),
        value_cell(
            if p.disk_bps > 0.0 {
                crate::core::metric::human_bps(p.disk_bps)
            } else {
                "—".to_string()
            },
            heat_frac(disk_frac),
            selected
        ),
        value_cell("—".to_string(), None, selected),
    ]
    .spacing(0)
    .width(Fill),
    )
    .on_right_press(Message::ProcessCtxOpened(p.pid))
    .into()
}

/// 通用进程图标（真机无图标程序的样式：白底 + 浅灰圆角边框）
fn proc_icon() -> iced::Element<'static, Message> {
    container(Space::new().width(14).height(14))
        .style(|_| container::Style {
            background: Some(iced::Background::Color(color!(0xffffff))),
            border: iced::Border {
                color: theme::BORDER,
                width: 1.0,
                radius: 2.0.into(),
            },
            ..Default::default()
        })
        .into()
}

/// 热力图分数（None 表示不着色）
fn heat_frac(t: f32) -> Option<f32> {
    let t = t.clamp(0.0, 1.0);
    if t < 0.02 {
        None
    } else {
        Some(t)
    }
}

fn value_cell(value: String, heat: Option<f32>, selected: bool) -> iced::Element<'static, Message> {
    let t = heat.unwrap_or(0.0);
    let bg = if selected {
        Some(theme::SELECT_BG)
    } else {
        heat.map(theme::heat)
    };
    let fg = if selected {
        theme::TEXT
    } else {
        theme::heat_text(t)
    };

    container(
        text(value)
            .size(12)
            .font(UI_FONT)
            .color(if heat.is_none() && !selected {
                theme::TEXT_DIM
            } else {
                fg
            }),
    )
    .width(VALUE_COL_W)
    .padding([4, 8])
    .style(move |_| container::Style {
        background: bg.map(iced::Background::Color),
        ..Default::default()
    })
    .into()
}

/// 进程页简略信息折叠视图（真机"简略信息"口径，默认窗口 365x365）：
/// 只显示应用分组的进程行（无分组头），底部"详细信息(D)"切回完整模式
pub fn summary_view(app: &App) -> iced::Element<'_, Message> {
    let mut rows: Vec<ProcessRow> = app
        .snap
        .processes
        .iter()
        .filter(|p| group_of(p) == Group::Apps)
        .cloned()
        .collect();
    match app.sort_key {
        ProcSortKey::Name => rows.sort_by(|a, b| natural_cmp(&a.name, &b.name)),
        ProcSortKey::Cpu => rows.sort_by(|a, b| b.cpu.total_cmp(&a.cpu)),
        ProcSortKey::Memory => rows.sort_by_key(|p| std::cmp::Reverse(p.memory_bytes)),
        ProcSortKey::Disk => rows.sort_by(|a, b| b.disk_bps.total_cmp(&a.disk_bps)),
    }
    if app.sort_asc {
        rows.reverse();
    }
    rows.truncate(MAX_ROWS_PER_GROUP);

    let max_disk = rows
        .iter()
        .map(|p| p.disk_bps)
        .fold(0.0f64, f64::max)
        .max(1.0);
    let _ = max_disk;
    let mut col = column![].spacing(0);
    // 真机折叠视图口径：只显示名称列（图标 + 进程名），无数值列
    for p in rows {
        let selected = app.selected_process == Some(p.pid);
        let name_cell = mouse_area(
            button(
                container(
                    row![proc_icon(), text(p.name.clone()).size(12).font(UI_FONT)].spacing(6),
                )
                .width(Fill)
                .align_x(iced::alignment::Horizontal::Left),
            )
            .padding([3, 8])
            .width(Fill)
            .on_press(Message::ProcessSelected(Some(p.pid)))
            .style(move |_theme, status| {
                let bg = match (selected, status) {
                    (true, _) => Some(theme::SELECT_BG),
                    (false, button::Status::Hovered) => Some(theme::ROW_HOVER),
                    _ => None,
                };
                button::Style {
                    background: bg.map(iced::Background::Color),
                    text_color: theme::TEXT,
                    border: iced::Border::default(),
                    ..Default::default()
                }
            }),
        )
        .on_right_press(Message::ProcessCtxOpened(p.pid));
        col = col.push(name_cell);
    }

    let list = scrollable(container(col).width(Fill)).height(Fill);
    let footer = container(
        row![
            win_button(t("详细信息", "Details"), true, Message::ProcSummaryToggled(false)),
            Space::new().width(Fill),
        ]
        .align_y(Vertical::Center),
    )
    .padding([6, 10])
    .style(|_| container::Style {
        background: Some(iced::Background::Color(theme::WINDOW_BG)),
        border: iced::Border {
            color: theme::BORDER,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    })
    .width(Fill);

    column![list, footer]
        .width(Fill)
        .height(Fill)
        .into()
}

/// Win10 标准灰按钮（结束任务 / 服务操作按钮）
pub(crate) fn win_button(label: &str, enabled: bool, msg: Message) -> iced::Element<'static, Message> {
    button(
        text(label.to_string())
            .size(12)
            .font(UI_FONT)
            .color(if enabled {
                theme::BTN_TEXT
            } else {
                theme::BTN_DISABLED_TEXT
            }),
    )
    .padding([4, 16])
    .on_press_maybe(enabled.then_some(msg))
    .style(move |_theme, status| {
        let (bg, border) = match (enabled, status) {
            (true, button::Status::Hovered) => (theme::BTN_HOVER_BG, theme::BTN_HOVER_BORDER),
            (true, button::Status::Pressed) => (theme::SELECT_BG, theme::ACCENT),
            (true, _) => (theme::BTN_BG, theme::BTN_BORDER),
            (false, _) => (theme::STRIP_BG, theme::BORDER),
        };
        button::Style {
            background: Some(iced::Background::Color(bg)),
            text_color: if enabled {
                theme::BTN_TEXT
            } else {
                theme::BTN_DISABLED_TEXT
            },
            border: iced::Border {
                color: border,
                width: 1.0,
                radius: 2.0.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

/// 进程名自然排序（数字段按数值比较，如 proc2 < proc10）
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let mut ai = a.chars().peekable();
    let mut bi = b.chars().peekable();
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(ca), Some(cb)) => {
                if ca.is_ascii_digit() && cb.is_ascii_digit() {
                    let an = take_number(&mut ai);
                    let bn = take_number(&mut bi);
                    match an.cmp(&bn) {
                        std::cmp::Ordering::Equal => continue,
                        ord => return ord,
                    }
                } else {
                    ai.next();
                    bi.next();
                    match ca.cmp(&cb) {
                        std::cmp::Ordering::Equal => continue,
                        ord => return ord,
                    }
                }
            }
        }
    }
}

fn take_number(iter: &mut std::iter::Peekable<std::str::Chars<'_>>) -> u64 {
    let mut n: u64 = 0;
    while let Some(c) = iter.peek() {
        if let Some(d) = c.to_digit(10) {
            n = n.saturating_mul(10).saturating_add(d as u64);
            iter.next();
        } else {
            break;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_natural_cmp() {
        assert_eq!(natural_cmp("proc2", "proc10"), std::cmp::Ordering::Less);
        assert_eq!(natural_cmp("proc10", "proc2"), std::cmp::Ordering::Greater);
        assert_eq!(natural_cmp("abc", "abc"), std::cmp::Ordering::Equal);
        assert_eq!(natural_cmp("a2b", "a10b"), std::cmp::Ordering::Less);
    }

    #[test]
    fn test_group_of_kernel_threads() {
        let mut p = ProcessRow {
            pid: 100,
            name: "kworker/0:1".into(),
            ppid: 2,
            uid: None,
            cpu: 0.0,
            memory_bytes: 0,
            disk_bps: 0.0,
        };
        assert_eq!(group_of(&p), Group::Kernel);
        p.ppid = 1;
        p.uid = Some(0);
        assert_eq!(group_of(&p), Group::Background);
    }
}
