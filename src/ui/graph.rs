//! Win10 风格时序图（对齐真实 Win10 浅色主题截图）：
//! - 主图：白底 + 极浅灰网格 + 彩色实线 + 同色系浅色面积；
//!   无左侧 Y 轴刻度（真实 Win10 仅在图外标注量程）；
//!   底部时间轴为左"30 秒"右"0"；
//! - 侧栏缩略图：白底 + 序列色边框 + 浅填充（1903+ 真机实测样式）；
//! - 内核时间：较深灰蓝面积叠加在用户时间浅蓝面积之上。
//!
//! 设计约束：曲线数据必须直接借用 App 持有的 `RingBuffer`（借用以 &App
//! 为根，活得过渲染期）；不能引用 view 过程中的临时 Vec。

use crate::i18n::t;
use iced::widget::canvas::{self, Cache, Geometry, LineDash, Path, Stroke, Text as CanvasText};
use iced::{font, mouse, Color, Font, Point, Rectangle, Renderer, Size, Theme};

use super::theme;
use crate::core::ring::RingBuffer;

/// 应用统一字体：Linux 用 CESI 黑体（覆盖简体中文；体积 2.8MB，远小于
/// Noto CJK 的 19MB）；Windows 外观预览直接用系统自带的微软雅黑 UI，
/// 与原生任务管理器同字体，便于逐像素对照。
///
/// UI_FONT_BOLD 为同字体的粗体变体（标题/关于面板用），与 UI_FONT
/// 共用同一 face，保证 CJK 粗体渲染一致。
#[cfg(not(windows))]
pub const UI_FONT: Font = Font::with_name("CESI_HT_GB2312");
#[cfg(not(windows))]
pub const UI_FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::with_name("CESI_HT_GB2312")
};
#[cfg(windows)]
pub const UI_FONT: Font = Font::with_name("Microsoft YaHei UI");
#[cfg(windows)]
pub const UI_FONT_BOLD: Font = Font {
    weight: font::Weight::Bold,
    ..Font::with_name("Microsoft YaHei UI")
};

/// 采样值类型抽象（f32/f64 通用）
pub trait Sample: Copy {
    fn to_f32(self) -> f32;
}

impl Sample for f32 {
    fn to_f32(self) -> f32 {
        self
    }
}

impl Sample for f64 {
    fn to_f32(self) -> f32 {
        self as f32
    }
}

/// Y 轴量程标签格式（供图外标注使用）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YLabel {
    /// 百分比（0–100）
    Percent,
    /// 人类可读字节
    HumanBytes,
    /// 纯数值 + 单位后缀
    Plain,
}

/// 一条曲线的数据引用（直接借用 App 的环形缓冲）
pub struct PlotSeries<'a, T = f32> {
    pub values: &'a RingBuffer<T>,
    /// 线色
    pub color: Color,
    /// 面积填充色（thumbnail 模式下忽略，按线色推导）
    pub fill: Color,
    /// 堆叠基准序列（画在它上方），None 表示从 0 起
    pub base: Option<&'a RingBuffer<T>>,
    /// 是否填充面积（false = 只画线）
    pub area: bool,
    /// 顶边虚线描边（Win10 网络发送曲线）
    pub dashed: bool,
    /// 独立纵向量程 (min, max)：用于温度叠加曲线（°C 与 0-100% 利用率
    /// 解耦，按可见窗口自适应量程，避免 ±2°C 波动在 0-100 刻度上被压成平线）。
    /// None 表示使用 0..g.y_max。
    pub y_range: Option<(f32, f32)>,
}

impl<'a, T> PlotSeries<'a, T> {
    /// 线 + 同色面积（面积为主色的浅色变体）
    pub fn new(values: &'a RingBuffer<T>, color: Color, fill: Color) -> Self {
        Self {
            values,
            color,
            fill,
            base: None,
            area: true,
            dashed: false,
            y_range: None,
        }
    }
}

/// 时序曲线组件
pub struct PlotGraph<'a, T = f32> {
    pub series: Vec<PlotSeries<'a, T>>,
    pub y_max: f32,
    pub y_label: YLabel,
    pub unit: String,
    pub cache: &'a Cache,
    /// 侧栏缩略图：深色底、无网格、无标签、满幅
    pub thumbnail: bool,
    /// 右上角标注（如每核温度「61℃」）；空串不绘制。
    /// 与曲线同层画进 canvas，绕开 tiny_skia 跨 widget 层级分组渲染。
    pub corner_label: String,
    /// 底部时间轴（左"30 秒"右"0"）
    pub x_labels: bool,
    /// 缩略图外框颜色覆盖（真机 GPU 0 缩略图为亮蓝 #66b6ff）
    pub border_override: Option<Color>,
}

impl<T> PlotGraph<'_, T> {
    pub fn x_labels(mut self, on: bool) -> Self {
        self.x_labels = on;
        self
    }
}

impl<Message, T: Sample> canvas::Program<Message> for PlotGraph<'_, T> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let geometry = self.cache.draw(renderer, bounds.size(), |frame| {
            draw_frame(frame, self, bounds);
        });
        vec![geometry]
    }
}

/// 将点列以 Catmull-Rom 样条转为三次贝塞尔段写入路径构建器。
/// 真机 Win10 曲线为平滑曲线而非折线；forward=false 时反向遍历。
/// `cont=true` 时首点用 line_to 接续已有子路径（面积带的下沿），
/// 否则用 move_to 开新子路径；`y_clamp` 夹紧控制点 Y，防止样条
/// 过冲冲出绘图区（真机曲线贴齐 100% 线不超出）。
fn push_curve(
    b: &mut canvas::path::Builder,
    pts: &[Point],
    forward: bool,
    cont: bool,
    y_clamp: Option<(f32, f32)>,
) {
    if pts.is_empty() {
        return;
    }
    let clamp_y = |y: f32| match y_clamp {
        Some((lo, hi)) => y.clamp(lo, hi),
        None => y,
    };
    let at = |i: usize| -> Point {
        if forward {
            pts[i]
        } else {
            pts[pts.len() - 1 - i]
        }
    };
    let n = pts.len();
    let first = at(0);
    if cont {
        b.line_to(first);
    } else {
        b.move_to(first);
    }
    if n == 1 {
        return;
    }
    if n == 2 {
        b.line_to(at(1));
        return;
    }
    for i in 0..n - 1 {
        let p0 = at(i.saturating_sub(1));
        let p1 = at(i);
        let p2 = at(i + 1);
        let p3 = at((i + 2).min(n - 1));
        // Catmull-Rom → Bezier 控制点（标准 1/6 张力）
        let c1 = Point::new(
            p1.x + (p2.x - p0.x) / 6.0,
            clamp_y(p1.y + (p2.y - p0.y) / 6.0),
        );
        let c2 = Point::new(
            p2.x - (p3.x - p1.x) / 6.0,
            clamp_y(p2.y - (p3.y - p1.y) / 6.0),
        );
        b.bezier_curve_to(c1, c2, p2);
    }
}

/// 把绝对坐标对齐到像素中心（n + 0.5），让 1px 边框/网格在任意小数布局
/// 偏移下都落在整像素上，避免抗锯齿糊成 2px 灰线
fn snap_center(abs: f32) -> f32 {
    let f = abs.fract().rem_euclid(1.0);
    if f < 0.5 { 0.5 - f } else { 1.5 - f }
}

fn draw_frame<T: Sample>(frame: &mut canvas::Frame, g: &PlotGraph<'_, T>, bounds: Rectangle) {
    let w = frame.width();
    let h = frame.height();
    // 画布左上角在窗口中的绝对坐标（用于像素对齐）
    let ox = bounds.x;
    let oy = bounds.y;
    let palette = g
        .series
        .first()
        .map(|s| theme::PlotPalette::for_line(s.color))
        .unwrap_or(theme::PLOT_CPU);

    if g.thumbnail {
        // 白底动态缩略图（真机 Win10 1903+ 侧栏：白底 + 序列色边框 +
        // 同色浅填充，随采样实时刷新）
        frame.fill_rectangle(Point::ORIGIN, Size::new(w, h), theme::PLOT_BG);
        draw_series_only(frame, g, 0.0, 0.0, w, h, 0);
        // 缩略图外框：贴合整像素（1px 实线）
        let tx = snap_center(ox);
        let ty = snap_center(oy);
        frame.stroke(
            &Path::rectangle(
                Point::new(tx, ty),
                Size::new((w - tx * 2.0).max(1.0), (h - ty * 2.0).max(1.0)),
            ),
            Stroke::default()
                .with_color(g.border_override.unwrap_or(palette.thumb_border))
                .with_width(1.0),
        );
        return;
    }

    // 白底主图
    frame.fill_rectangle(Point::ORIGIN, Size::new(w, h), theme::PLOT_BG);

    // 真机主图外框与内容列左右贴齐（无内缩）；0.5px 偏移让 1px 描边落在
    // 像素中心，避免抗锯齿把边框和网格糊成 2px 灰线
    // 四边各自对齐到绝对像素中心（通常约为 0.5，但会随布局小数偏移调整）；
    // 右/下边取画布内侧最近的像素中心，保证 1px 描边完整可见
    // 注意：返回值必须是【画布内局部坐标】（约 0.5 与约 w-0.5 / h-16.5），
    // 使 abs_origin + local 落在像素中心 n+0.5。此前 snap_inner 返回的是 ≤1px
    // 的小数偏移，被当成 bottom 边距后导致 plot_y1≈h、时间轴文字画到画布外。
    let left = (((ox + 0.5).floor()) + 0.5) - ox;
    let top = (((oy + 0.5).floor()) + 0.5) - oy;
    let right = (((ox + w - 0.5).round()) + 0.5) - ox;
    let bottom_y = if g.x_labels {
        (((oy + h - 16.0).floor()) + 0.5) - oy
    } else {
        (((oy + h - 0.5).round()) + 0.5) - oy
    };
    let plot_x0 = left;
    let plot_y1 = bottom_y.min(h - 1.0);
    let plot_w = (right - plot_x0).clamp(10.0, (w - plot_x0 - 0.5).max(10.0));
    let plot_h = (plot_y1 - top).max(10.0);
    // 网格线：绝对坐标向下取整后落在像素中心
    let snap_y = |y: f32| (oy + y).floor() + 0.5 - oy;
    let snap_x = |x: f32| (ox + x).floor() + 0.5 - ox;

    // 先画面积填充（位于网格/外框之下），再画网格与外框，最后画曲线
    draw_series_only(frame, g, plot_x0, top, plot_w, plot_h, 1);

    // 横向网格（每 10% 量程，真机为同色系浅色细网格）
    for i in 1..10 {
        let y = snap_y(plot_y1 - plot_h * i as f32 / 10.0);
        frame.stroke(
            &Path::line(Point::new(plot_x0, y), Point::new(plot_x0 + plot_w, y)),
            Stroke::default()
                .with_color(palette.grid)
                .with_width(1.0),
        );
    }

    // 纵向网格（30 秒窗口，每 5 秒一条）
    for i in 1..6 {
        let x = snap_x(plot_x0 + plot_w * i as f32 / 6.0);
        frame.stroke(
            &Path::line(Point::new(x, top), Point::new(x, plot_y1)),
            Stroke::default()
                .with_color(palette.grid)
                .with_width(1.0),
        );
    }

    // 绘图区外框（真机同色系主色 1px，与浅网格形成清晰边界）
    frame.stroke(
        &Path::rectangle(Point::new(plot_x0, top), Size::new(plot_w, plot_h)),
        Stroke::default()
            .with_color(palette.line)
            .with_width(1.0),
    );

    // 曲线画在外框之上（0% 时贴底与底边重合，与真机一致）
    draw_series_only(frame, g, plot_x0, top, plot_w, plot_h, 2);

    // 时间轴：左"30 秒"右"0"（真实 Win10 为 30 秒窗口，采样 1s × 30 点）
    if g.x_labels {
        let label_y = (plot_y1 + 3.0).min(h - 12.0);
        frame.fill_text(CanvasText {
            content: t("30 秒", "30 sec").to_string(),
            position: Point::new(plot_x0 + 2.0, label_y),
            color: theme::PLOT_TEXT,
            size: 9.0.into(),
            font: UI_FONT,
            align_x: iced::alignment::Horizontal::Left.into(),
            align_y: iced::alignment::Vertical::Top,
            ..Default::default()
        });
        frame.fill_text(CanvasText {
            content: "0".to_string(),
            position: Point::new(plot_x0 + plot_w - 2.0, label_y),
            color: theme::PLOT_TEXT,
            size: 9.0.into(),
            font: UI_FONT,
            align_x: iced::alignment::Horizontal::Right.into(),
            align_y: iced::alignment::Vertical::Top,
            ..Default::default()
        });
    }

    // 右上角标注（每核温度）：与曲线同层绘制，最后画保证盖在曲线上
    if !g.corner_label.is_empty() {
        frame.fill_text(CanvasText {
            content: g.corner_label.clone(),
            position: Point::new(plot_x0 + plot_w - 3.0, top + 2.0),
            color: theme::TEXT_DIM,
            size: 11.0.into(),
            font: UI_FONT,
            align_x: iced::alignment::Horizontal::Right.into(),
            align_y: iced::alignment::Vertical::Top,
            ..Default::default()
        });
    }
}

/// 在给定区域内绘制序列（面积带 + 可选虚线顶边）。
/// `mode`：0 = 面积与曲线一起画（缩略图）；1 = 只画面积填充；2 = 只画曲线。
/// 主图拆成两遍：填充在网格/外框之下，曲线在外框之上，保证边框始终清晰。
fn draw_series_only<T: Sample>(
    frame: &mut canvas::Frame,
    g: &PlotGraph<'_, T>,
    x0: f32,
    y0: f32,
    plot_w: f32,
    plot_h: f32,
    mode: u8,
) {
    // 缩略图：mode=0 且全量数据、满幅绘制、半透明填充
    let thumbnail = mode == 0;
    let plot_y1 = y0 + plot_h;
    // 真机 Win10 主图为 30 秒窗口（1s 采样 × 30 点）：非缩略图只画
    // 最近 30 个点，右端为最新值
    const MAIN_WINDOW: usize = 30;
    let n_max = g.series.iter().map(|s| s.values.len()).max().unwrap_or(0);
    // 主图实际绘图点数：最近 30 个（不足 30 全画）
    let n = if thumbnail {
        n_max
    } else {
        n_max.saturating_sub(n_max.saturating_sub(MAIN_WINDOW))
    };
    if n < 2 {
        if !thumbnail {
            frame.fill_text(CanvasText {
                content: t("采集中…", "Collecting…").to_string(),
                position: Point::new(x0 + plot_w / 2.0, y0 + plot_h / 2.0),
                color: theme::PLOT_TEXT,
                size: 12.0.into(),
                font: UI_FONT,
                align_x: iced::alignment::Horizontal::Center.into(),
                align_y: iced::alignment::Vertical::Center,
                ..Default::default()
            });
        }
        return;
    }

    let step = plot_w / (n - 1) as f32;
    for s in &g.series {
        if s.values.len() < 2 {
            continue;
        }
        // 在绘制闭包内取快照（避免借用冲突，点数开销可忽略）
        let skip = if thumbnail {
            0
        } else {
            s.values.len().saturating_sub(MAIN_WINDOW)
        };
        let mut vals: Vec<f32> = s.values.iter().skip(skip).map(|v| v.to_f32()).collect();
        // 独立量程序列（温度）：缺失采样推的 0 不能画到 0°C 底部拉平曲线，
        // 用邻近有效温度补齐（前向保持上一有效值，开头缺失用首个有效值）。
        if s.y_range.is_some() {
            let fallback = vals.iter().copied().find(|v| *v > 0.0).unwrap_or(50.0);
            let mut last = fallback;
            for v in &mut vals {
                if *v > 0.0 {
                    last = *v;
                } else {
                    *v = last;
                }
            }
        }
        let base: Vec<f32> = s
            .base
            .map(|b| b.iter().skip(skip).map(|v| v.to_f32()).collect())
            .unwrap_or_else(|| vec![0.0; vals.len()]);
        let m = vals.len().min(base.len()).max(2);

        let (lo, hi) = s.y_range.unwrap_or((0.0, g.y_max));
        let span = if hi > lo { hi - lo } else { 1.0 };
        let norm = |v: f32| -> f32 { ((v - lo) / span).clamp(0.0, 1.0) };

        let y_top = |i: usize| -> f32 {
            let v = norm(vals[i]);
            let b = if s.y_range.is_some() { 0.0 } else { (base[i] / span).clamp(0.0, 1.0) };
            plot_y1 - (v + b) * plot_h
        };
        let y_base = |i: usize| -> f32 {
            if s.y_range.is_some() {
                return plot_y1;
            }
            plot_y1 - (base[i] / span).clamp(0.0, 1.0) * plot_h
        };

        // 堆叠带状多边形：上沿沿 base+v 曲线，下沿沿 base 曲线。
        // 上沿与下沿必须共用同一个子路径（下沿用 cont 接续），否则
        // close() 各自闭合会出现填充空白/错位；控制点夹紧在绘图区内。
        let y_span = (y0 - 2.0, plot_y1 + 2.0);
        if s.area && mode != 2 {
            let fill = s.fill;
            let area = Path::new(|b| {
                let top: Vec<Point> = (0..m)
                    .map(|i| Point::new(x0 + i as f32 * step, y_top(i)))
                    .collect();
                let bot: Vec<Point> = (0..m)
                    .map(|i| Point::new(x0 + i as f32 * step, y_base(i)))
                    .collect();
                push_curve(b, &top, true, false, Some(y_span));
                push_curve(b, &bot, false, true, Some(y_span));
                b.close();
            });
            frame.fill(&area, fill);
        }

        if mode == 1 {
            continue;
        }
        // 顶边：虚线（网络发送）或实线，同样平滑
        let line = Path::new(|b| {
            let top: Vec<Point> = (0..m)
                .map(|i| Point::new(x0 + i as f32 * step, y_top(i)))
                .collect();
            push_curve(b, &top, true, false, Some(y_span));
        });
        let stroke = if s.dashed {
            // 更密更细的虚线（贴近 Win10 内核时间短促密虚线）：2.2px 段 + 1.2px 间隔，
            // 0.8px 线宽减少亚像素抗锯齿扩散造成的“粗糊”观感
            Stroke {
                line_dash: LineDash {
                    segments: &[2.2, 1.2],
                    offset: 0,
                },
                ..Stroke::default().with_color(s.color).with_width(0.8)
            }
        } else {
            Stroke::default().with_color(s.color).with_width(1.0)
        };
        frame.stroke(&line, stroke);
    }
}
