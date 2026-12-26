//! 配色与样式——Win10 任务管理器原生风格（浅色主题）。
//!
//! 色值依据：真实 Win10 1903+ 截图像素采样（2021 年 Q&A 真图、
//! Server 2022 真图、微软官方文档 19041 真图、TechRepublic 早期真图）：
//! - 主绘图区白底 + 极浅灰网格，曲线彩色实线 + 同色系浅色面积
//!   （CPU 蓝 / 内存紫 / 磁盘绿 / 网络橙）
//! - 侧栏缩略图白底 + 序列色边框（1903+ 实测，非深底）
//! - 内存组成条：极浅灰紫已用段 + 白色空闲段 + 紫灰分隔线 + 紫色外框
//! - 内核时间 = 较深的灰蓝色面积叠加在用户时间浅蓝面积之上
//! - 进程页热力图：白 → 浅黄 → 黄 → 橙 → 红
//! - 列表选中浅蓝 #CCE8FF、强调蓝 #0078D7、标准灰按钮

use iced::{color, Color};

// —— 页面与框架（Win10 原生原图像素采样：主窗口/菜单栏/页签条/内容区均为纯白）——
pub const WINDOW_BG: Color = color!(0xffffff);
pub const PAGE_BG: Color = color!(0xffffff);
/// 表头 / 分组头 / 状态栏底色
pub const STRIP_BG: Color = color!(0xf0f0f0);
/// 页签选中底色（真机像素采样：选中页签纯白 #ffffff，底边与白色内容区融合）
pub const TAB_SELECT_BG: Color = color!(0xffffff);
/// 页签未选中底色（真机 #f0f0f0 + #d9d9d9 1px 边框）
pub const TAB_BG: Color = color!(0xf0f0f0);
/// 菜单栏下分隔线、页签/表格/侧栏竖线（真机 #d9d9d9）
pub const BORDER: Color = color!(0xd9d9d9);
/// 菜单栏底部 2px 浅灰分隔（真机 y=49 #f2f2f2、y=50 #f0f0f0）
pub const MENU_BAR_LINE: Color = color!(0xf0f0f0);
/// 细分隔线（菜单分隔线、表头行线）
pub const DIVIDER: Color = color!(0xe0e0e0);
pub const TEXT: Color = color!(0x000000);
pub const TEXT_DIM: Color = color!(0x707070);

// —— 列表状态（Win10 列表控件标准色）——
pub const ROW_HOVER: Color = color!(0xe5f3fb);
pub const SELECT_BG: Color = color!(0xcce8ff);

// —— 按钮（Win10 标准灰按钮，如"结束任务"）——
pub const BTN_BG: Color = color!(0xe1e1e1);
pub const BTN_BORDER: Color = color!(0xadadad);
pub const BTN_HOVER_BG: Color = color!(0xe5f1fb);
pub const BTN_HOVER_BORDER: Color = color!(0x0078d7);
pub const BTN_TEXT: Color = color!(0x1f1f1f);
pub const BTN_DISABLED_TEXT: Color = color!(0xa6a6a6);

pub const ACCENT: Color = color!(0x0078d7);
/// 列头迷你进度条轨道
pub const BAR_TRACK: Color = color!(0xd9d9d9);
pub const OK: Color = color!(0x2e8b57);
pub const DANGER: Color = color!(0xc94848);

// —— 进程页列头（真机 Win10 两行结构：大数值行背景黄色渐变进度条）——
/// 数值行进度条填充色（浅黄）
pub const HDR_BAR_FILL: Color = color!(0xfce49c);
/// 数值行进度条轨道（极浅米黄，整列数值区同色）
pub const HDR_BAR_TRACK: Color = color!(0xfffbea);
/// 侧栏/资源列表选中态（真机像素采样：淡蓝 #cde8ff，非灰色）
pub const SIDEBAR_SELECT: Color = color!(0xcde8ff);

// —— 性能页主图（白底 + 同色系浅网格/边框，Win10 1903+ 原图像素采样）——
/// 主绘图区底色（白）
pub const PLOT_BG: Color = color!(0xffffff);
/// 坐标轴/标注文字
pub const PLOT_TEXT: Color = color!(0x707070);

/// 单个资源图表的完整配色（真机每种资源都有独立色系，
/// 曲线/网格/边框同色系，避免灰底灰线混为一片）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlotPalette {
    /// 曲线与图表外框主色
    pub line: Color,
    /// 网格线（主色的浅色变体）
    pub grid: Color,
    /// 面积填充（主色的极浅变体）
    pub fill: Color,
    /// 侧栏缩略图外框（真机缩略图边框可比主图略亮）
    pub thumb_border: Color,
}

/// CPU：#117dbb 蓝线 / #d9eaf4 浅蓝网格 / #f1f6fa 面积
pub const PLOT_CPU: PlotPalette = PlotPalette {
    line: color!(0x117dbb),
    grid: color!(0xd9eaf4),
    fill: color!(0xf1f6fa),
    thumb_border: color!(0x117dbb),
};
/// 内存：#8b12ae 紫线 / #e3d4e6 浅紫网格 / #f4f2f4 面积
pub const PLOT_MEM: PlotPalette = PlotPalette {
    line: color!(0x8b12ae),
    grid: color!(0xe3d4e6),
    fill: color!(0xf4f2f4),
    thumb_border: color!(0x8b12ae),
};
/// 磁盘：#4da60c 绿线 / #dbedce 浅绿网格 / #e8f5e3 面积
pub const PLOT_DISK: PlotPalette = PlotPalette {
    line: color!(0x4da60c),
    grid: color!(0xdbedce),
    fill: color!(0xe8f5e3),
    thumb_border: color!(0x4da60c),
};
/// 网络：#a74f01 橙线 / #eedecf 浅橙网格 / #f7e5d5 面积
pub const PLOT_NET: PlotPalette = PlotPalette {
    line: color!(0xa74f01),
    grid: color!(0xeedecf),
    fill: color!(0xf7e5d5),
    thumb_border: color!(0xa74f01),
};
/// GPU：#117dbb 蓝线 / #d9eaf4 浅蓝网格；侧栏缩略图边框同主色 #117dbb
pub const PLOT_GPU: PlotPalette = PlotPalette {
    line: color!(0x117dbb),
    grid: color!(0xd9eaf4),
    fill: color!(0xf1f6fa),
    thumb_border: color!(0x117dbb),
};

impl PlotPalette {
    /// 按曲线主色自动匹配对应资源色系（避免逐个调用点改动）。
    /// 未知颜色回退 CPU 蓝色系。
    pub fn for_line(c: Color) -> Self {
        let key = |x: f32| (x * 255.0).round() as i32;
        let target = (key(c.r), key(c.g), key(c.b));
        let near = |p: PlotPalette| {
            let d = |a: Color| {
                (key(a.r) - target.0).abs()
                    + (key(a.g) - target.1).abs()
                    + (key(a.b) - target.2).abs()
            };
            d(p.line) <= 24
        };
        if near(PLOT_CPU) {
            PLOT_CPU
        } else if near(PLOT_MEM) {
            PLOT_MEM
        } else if near(PLOT_DISK) {
            PLOT_DISK
        } else if near(PLOT_NET) {
            PLOT_NET
        } else if near(PLOT_GPU) {
            PLOT_GPU
        } else {
            PLOT_CPU
        }
    }
}

// —— 序列色（线 + 面积填充）——
/// CPU 线（青蓝实线，采样 #117DBB/#26A0DA）
pub const SERIES_CPU_TOTAL: Color = color!(0x117dbb);
/// CPU 面积（浅蓝填充，原图采样 #F1F6FA）
pub const SERIES_CPU_FILL: Color = color!(0xf1f6fa);
/// 内核时间（更深的灰蓝虚线，位于总曲线下方；面积叠加略深，真图 #CEE2F0）
pub const SERIES_CPU_KERNEL: Color = color!(0x57768a);
pub const SERIES_CPU_KERNEL_FILL: Color = color!(0xcee2f0);
/// 内存线（紫，1903+ 真图采样 #8B12AE）
pub const SERIES_MEM: Color = color!(0x8b12ae);
/// 内存面积（浅紫，1903+ 真图采样 #ECDEF0）
pub const SERIES_MEM_FILL: Color = color!(0xf4f2f4);
/// 内存合成条（1903+ 真图采样）：已用段极浅灰紫、空闲段白色、
/// 分段间紫灰细分隔线、外框紫色
pub const MEM_COMP_USED: Color = color!(0xf4f2f4);
pub const MEM_COMP_CACHED: Color = color!(0xffffff);
pub const MEM_COMP_FREE: Color = color!(0xffffff);
pub const MEM_COMP_DIVIDER: Color = color!(0xceb0d7);
/// 磁盘线（绿，原图采样 #4DA60C）
pub const SERIES_DISK: Color = color!(0x4da60c);
/// 磁盘面积（浅绿，原图采样 #E8F5E3）
pub const SERIES_DISK_FILL: Color = color!(0xe8f5e3);
/// 磁盘写（深绿，作为次序列）
pub const SERIES_DISK_W: Color = color!(0x2e7a33);
/// 网络接收线（橙，原图采样 #A74F01）
pub const SERIES_NET_RX: Color = color!(0xa74f01);
/// 网络接收面积（浅橙，原图采样 #F7E5D5）
pub const SERIES_NET_RX_FILL: Color = color!(0xf7e5d5);
/// 网络发送（同色虚线）
pub const SERIES_NET_TX: Color = color!(0xa74f01);
/// GPU 引擎线（蓝，原图采样 #117DBB）
pub const SERIES_GPU: Color = color!(0x117dbb);
/// GPU 面积（浅蓝，原图采样 #F1F6FA）
pub const SERIES_GPU_FILL: Color = color!(0xf1f6fa);
/// 传感器-温度（橙红）
pub const SERIES_SENSOR_TEMP: Color = color!(0xb85c38);
pub const SERIES_SENSOR_TEMP_FILL: Color = color!(0xf2e0d6);
/// 传感器-其它（蓝）
pub const SERIES_SENSOR_OTHER: Color = color!(0x0078d7);
pub const SERIES_SENSOR_OTHER_FILL: Color = color!(0xcfe1f5);

/// 进程页热力图：白 → 浅黄 → 黄 → 橙 → 红（t ∈ [0,1]，按列内相对占用）
pub fn heat(t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    const STOPS: [(f32, Color); 5] = [
        (0.00, color!(0xffffff)),
        (0.25, color!(0xfff3b0)),
        (0.50, color!(0xffd164)),
        (0.75, color!(0xff9f40)),
        (1.00, color!(0xd13438)),
    ];
    for w in STOPS.windows(2) {
        if t <= w[1].0 {
            let k = (t - w[0].0) / (w[1].0 - w[0].0);
            return Color {
                r: w[0].1.r + (w[1].1.r - w[0].1.r) * k,
                g: w[0].1.g + (w[1].1.g - w[0].1.g) * k,
                b: w[0].1.b + (w[1].1.b - w[0].1.b) * k,
                a: 1.0,
            };
        }
    }
    STOPS[4].1
}

/// 热力图单元格上的文字颜色（深底配白字，与 Win10 一致）
pub fn heat_text(t: f32) -> Color {
    if t > 0.62 {
        Color::WHITE
    } else {
        TEXT
    }
}

/// 菜单不绘制阴影（alpha=0），仅以 1px 边框分隔层次。
///
/// 原因：iced 0.14 tiny-skia 软件渲染器 `engine::draw_quad` 绘制阴影位图时
/// 硬编码 `clip_mask = None`（不裁剪到脏矩形），而白色背景 `fill_path` 会裁剪到
/// 本次脏矩形。底层图表/统计每秒刷新产生局部脏矩形时，菜单阴影会被反复叠加到
/// 未被重绘白底的区域（alpha 0.22 * 0.5 = 0.11/次，逐次加深成 #e3/#d8/#c8 灰块），
/// 造成菜单半透明、透出横线/曲线、颜色深浅不一。禁用阴影后彻底规避该渲染器缺陷。
pub fn menu_shadow() -> iced::Shadow {
    iced::Shadow::default()
}
