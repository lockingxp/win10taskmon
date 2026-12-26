//! 传感器页（与性能页同构的 Win10 布局）：
//! 左侧——按芯片分组的传感器列表，每项深色缩略图 + 名称 + 当前值；
//! 右侧——选中传感器的大标题、深色历史曲线、统计（当前/最小/最大/临界）。
//! 无传感器时优雅降级，不影响其它页面。

use crate::i18n::t;
use crate::tformat;
use std::collections::HashSet;

use iced::alignment::Vertical;
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Center, Fill};

use super::graph::{PlotGraph, PlotSeries, YLabel, UI_FONT};
use super::theme;
use super::App;
use super::Message;
use crate::core::metric::{MetricPoint, SensorKind};
use crate::core::ring::stats_of;

pub fn view(app: &App) -> iced::Element<'_, Message> {
    if !app.snap.sensors.available {
        return empty_state(app);
    }

    let list = sensor_list(app);
    let detail = detail_panel(app);

    row![
        scrollable(container(list).padding([6, 4]).width(Fill))
            .width(224)
            .height(Fill),
        container(detail).padding([6, 14]).width(Fill).height(Fill),
    ]
    .width(Fill)
    .height(Fill)
    .into()
}

/// 无传感器降级页
fn empty_state(app: &App) -> iced::Element<'_, Message> {
    let hint = if app.snap.sensors.degraded {
        t("传感器目录扫描出现异常（权限或系统限制）。", "Error scanning sensor directory (permission or system restriction).")
    } else {
        t("本机 /sys/class/hwmon 与 /sys/class/thermal 均无可读传感器。", "No readable sensors in /sys/class/hwmon or /sys/class/thermal on this machine.")
    };

    container(
        column![
            text(t("未检测到传感器", "No sensors detected")).size(22).font(UI_FONT),
            text(hint.to_string()).size(13).font(UI_FONT),
            text(t("可能的原因与处理：", "Possible causes and remedies:")).size(13).font(UI_FONT),
            text(t("1. CPU 温度：内核需含对应 CPU 温度驱动（本机 zhaoxin_cputemp 已加载）；", "1. CPU temperature: the kernel needs the matching CPU temperature driver (zhaoxin_cputemp is loaded on this machine);"))
                .size(12)
                .font(UI_FONT),
            text(t("2. 风扇/电压：需 root 手动运行 sensors-detect 扫描 Super-I/O（本程序不会代为执行）；", "2. Fan/voltage: run sensors-detect as root to scan Super-I/O (this program will not do it for you);"))
                .size(12)
                .font(UI_FONT),
            text(t("3. 运行 `win10taskmon diagnose` 查看只读诊断清单。", "3. Run `win10taskmon diagnose` for a read-only diagnostic list."))
                .size(12)
                .font(UI_FONT),
        ]
        .spacing(6)
        .align_x(Center),
    )
    .width(Fill)
    .height(Fill)
    .align_x(Center)
    .align_y(Center)
    .into()
}

// ---------------- 左侧栏 ----------------

fn sensor_list(app: &App) -> iced::widget::Column<'_, Message> {
    let mut list = column![].spacing(2);
    let mut last_chip: Option<String> = None;
    let mut chips_seen: HashSet<&str> = HashSet::new();

    for p in &app.snap.sensors.points {
        if last_chip.as_deref() != Some(p.chip.as_str()) {
            chips_seen.insert(p.chip.as_str());
            list = list.push(
                container(
                    text(p.chip.clone())
                        .size(12)
                        .font(UI_FONT)
                        .color(theme::TEXT_DIM),
                )
                .padding([8, 4]),
            );
            last_chip = Some(p.chip.clone());
        }
        list = list.push(sensor_item(app, p));
    }

    list.width(Fill)
}

fn sensor_item<'a>(app: &'a App, p: &'a MetricPoint) -> iced::Element<'a, Message> {
    let selected = app.selected_sensor.as_deref() == Some(p.id.as_str());

    let rb = app.hist.sensors.get(&p.id);
    let (color, fill) = series_color(p.kind);
    let y_max = rb.map(|r| sensor_y_max(r, p)).unwrap_or(100.0);

    let series: Vec<PlotSeries<'_, f64>> = rb
        .map(|r| {
            vec![PlotSeries {
                values: r,
                color,
                fill,
                base: None,
                area: true,
                dashed: false,
            y_range: None,
            }]
        })
        .unwrap_or_default();

    let graph = PlotGraph {
        border_override: None,
        series,
        y_max,
        y_label: YLabel::Plain,
        unit: String::new(),
        cache: app
            .caches
            .sensor_thumbs
            .get(&p.id)
            .unwrap_or(&app.caches.sensor),
        thumbnail: true,
        x_labels: false,
        corner_label: String::new(),

    };

    let mut label_text = p.label.clone();
    if p.placeholder {
        label_text.push_str(t("（占位值?）", "(placeholder?)"));
    }

    button(
        column![
            iced::widget::canvas(graph).width(Fill).height(42),
            text(label_text).size(13).font(UI_FONT),
            text(sensor_value_text(p))
                .size(11)
                .font(UI_FONT)
                .color(if over_threshold(app, p) {
                    theme::DANGER
                } else {
                    theme::TEXT_DIM
                }),
        ]
        .spacing(3),
    )
    .padding([6, 8])
    .width(Fill)
    .on_press(Message::SensorSelected(Some(p.id.clone())))
    .style(move |_theme, status| {
        let bg = match (selected, status) {
            (true, _) => Some(theme::SELECT_BG),
            (false, button::Status::Hovered) => Some(theme::ROW_HOVER),
            _ => None,
        };
        button::Style {
            background: bg.map(iced::Background::Color),
            text_color: theme::TEXT,
            border: iced::Border {
                radius: 3.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .into()
}

fn series_color(kind: SensorKind) -> (iced::Color, iced::Color) {
    match kind {
        SensorKind::Temperature => (theme::SERIES_SENSOR_TEMP, theme::SERIES_SENSOR_TEMP_FILL),
        _ => (theme::SERIES_SENSOR_OTHER, theme::SERIES_SENSOR_OTHER_FILL),
    }
}

fn sensor_y_max(rb: &crate::core::ring::RingBuffer<f64>, p: &MetricPoint) -> f32 {
    let stats = stats_of(rb.iter().copied());
    let base = stats
        .map(|s| (s.max * 1.15).max(s.avg * 1.2).max(1.0))
        .unwrap_or(100.0) as f32;
    match p.kind {
        // 温度至少显示到 100°C 量程，曲线更有参照
        SensorKind::Temperature => base.max(100.0),
        _ => base,
    }
}

fn over_threshold(app: &App, p: &MetricPoint) -> bool {
    p.kind == SensorKind::Temperature
        && !p.placeholder
        && (p.value >= app.config.high_temp_threshold
            || p.crit.is_some_and(|c| p.value >= c * 0.95))
}

fn sensor_value_text(p: &MetricPoint) -> String {
    let unit = p.kind.unit();
    if p.placeholder {
        tformat!("{:.1} {}（占位值?）", "{:.1} {} (placeholder?)", p.value, unit)
    } else {
        format!("{:.1} {}", p.value, unit)
    }
}

// ---------------- 右侧详情 ----------------

fn detail_panel(app: &App) -> iced::Element<'_, Message> {
    let Some(point) = app
        .snap
        .sensors
        .points
        .iter()
        .find(|p| Some(&p.id) == app.selected_sensor.as_ref())
    else {
        return container(text(t("选择左侧传感器查看曲线", "Select a sensor on the left to view its curve")))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(Center)
            .into();
    };

    let Some(rb) = app.hist.sensors.get(&point.id) else {
        return container(text(t("等待采样数据…", "Waiting for samples…")))
            .width(Fill)
            .height(Fill)
            .align_x(Center)
            .align_y(Center)
            .into();
    };

    let stats = stats_of(rb.iter().copied());
    let (color, fill) = series_color(point.kind);

    let header = row![
        text(point.label.clone()).size(20).font(UI_FONT),
        text(format!("· {}", point.chip))
            .size(12)
            .font(UI_FONT)
            .color(theme::TEXT_DIM),
        Space::new().width(Fill),
        text(sensor_value_text(point)).size(17).font(UI_FONT).color(
            if over_threshold(app, point) {
                theme::DANGER
            } else {
                theme::TEXT
            }
        ),
        // sensor_value_text 已含单位，不再重复追加
    ]
    .align_y(Vertical::Center);

    let graph = PlotGraph {
        border_override: None,
        series: vec![PlotSeries {
            values: rb,
            color,
            fill,
            base: None,
            area: true,
            dashed: false,
            y_range: None,
        }],
        y_max: sensor_y_max(rb, point),
        y_label: YLabel::Plain,
        unit: String::new(),
        cache: &app.caches.sensor,
        thumbnail: false,
        x_labels: true,
        corner_label: String::new(),

    };

    let stat = |label: &str, value: String| -> iced::Element<'static, Message> {
        row![
            text(label.to_string())
                .size(12)
                .font(UI_FONT)
                .color(theme::TEXT_DIM),
            Space::new().width(10),
            text(value).size(13).font(UI_FONT),
        ]
        .align_y(Vertical::Center)
        .into()
    };

    let stat_row = row![
        stat(t("当前", "Current"), format!("{:.1}{}", point.value, point.kind.unit())),
        stat(
            t("最小", "Min"),
            stats
                .map(|s| format!("{:.1}", s.min))
                .unwrap_or_else(|| "—".to_string()),
        ),
        stat(
            t("最大", "Max"),
            stats
                .map(|s| format!("{:.1}", s.max))
                .unwrap_or_else(|| "—".to_string()),
        ),
        stat(
            t("临界", "Critical"),
            point
                .crit
                .map(|c| format!("{:.0}{}", c, point.kind.unit()))
                .unwrap_or_else(|| "—".to_string()),
        ),
        stat(
            t("状态", "Status"),
            if point.placeholder {
                t("固件占位假值，不参与告警", "Firmware placeholder value; ignored for alerts").to_string()
            } else if over_threshold(app, point) {
                t("高于阈值", "Above threshold").to_string()
            } else {
                t("正常", "Normal").to_string()
            },
        ),
    ]
    .spacing(36);

    column![
        header,
        iced::widget::canvas(graph).width(Fill).height(Fill),
        stat_row,
    ]
    .spacing(8)
    .width(Fill)
    .height(Fill)
    .into()
}
