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

// —— 页面与框架 ——
pub const PAGE_BG: Color = color!(0xf0f0f0);
/// 页签条 / 表头 / 分组头底色
pub const STRIP_BG: Color = color!(0xf0f0f0);
pub const BORDER: Color = color!(0xdedede);
pub const TEXT: Color = color!(0x1f1f1f);
pub const TEXT_DIM: Color = color!(0x6d6d6d);

// —— 列表状态（Win10 列表控件标准色）——
pub const ROW_HOVER: Color = color!(0xe5f3ff);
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
/// 侧栏/资源列表选中态（真机为灰色高亮，非蓝色）
pub const SIDEBAR_SELECT: Color = color!(0xd9d9d9);

// —— 性能页主图（白底浅灰网格，采样值见规格书 §5.2）——
/// 主绘图区底色（白）
pub const PLOT_BG: Color = color!(0xffffff);
/// 横向网格线（每 10% 量程）
pub const PLOT_GRID_H: Color = color!(0xe4e4e4);
/// 纵向网格线（每 10 秒）
pub const PLOT_GRID_V: Color = color!(0xdedede);
/// 绘图区外框
pub const PLOT_BORDER: Color = color!(0xb4b4b4);
/// 坐标轴/标注文字
pub const PLOT_TEXT: Color = color!(0x6d6d6d);

// —— 序列色（线 + 面积填充）——
/// CPU 线（青蓝实线，采样 #117DBB/#26A0DA）
pub const SERIES_CPU_TOTAL: Color = color!(0x117dbb);
/// CPU 面积（浅蓝填充，采样 #DDECFF）
pub const SERIES_CPU_FILL: Color = color!(0xddecff);
/// 内核时间（更深的灰蓝虚线，位于总曲线下方；面积叠加略深）
pub const SERIES_CPU_KERNEL: Color = color!(0x57768a);
pub const SERIES_CPU_KERNEL_FILL: Color = color!(0xb8d3e8);
/// 内存线（紫，1903+ 真图采样 #8B12AE）
pub const SERIES_MEM: Color = color!(0x8b12ae);
/// 内存面积（浅紫，1903+ 真图采样 #ECD8F0）
pub const SERIES_MEM_FILL: Color = color!(0xecd8f0);
/// 内存合成条（1903+ 真图采样）：已用段极浅灰紫、空闲段白色、
/// 分段间紫灰细分隔线、外框紫色
pub const MEM_COMP_USED: Color = color!(0xf4f2f4);
pub const MEM_COMP_CACHED: Color = color!(0xffffff);
pub const MEM_COMP_FREE: Color = color!(0xffffff);
pub const MEM_COMP_DIVIDER: Color = color!(0xceb0d7);
/// 磁盘线（绿）
pub const SERIES_DISK: Color = color!(0x4aa64c);
/// 磁盘面积（浅绿）
pub const SERIES_DISK_FILL: Color = color!(0xdaecda);
/// 磁盘写（深绿，作为次序列）
pub const SERIES_DISK_W: Color = color!(0x2e7a33);
/// 网络接收线（橙，真实 Win10 网络图为橙色系）
pub const SERIES_NET_RX: Color = color!(0xd0741f);
/// 网络接收面积（浅橙）
pub const SERIES_NET_RX_FILL: Color = color!(0xf7dfc9);
/// 网络发送（同色虚线）
pub const SERIES_NET_TX: Color = color!(0xd0741f);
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

/// Win10 真机菜单投影：下拉/右键菜单带浅阴影，
/// 让菜单与被覆盖内容（侧栏条目、缩略图）层次分离
pub fn menu_shadow() -> iced::Shadow {
    iced::Shadow {
        color: iced::Color::from_rgba(0.0, 0.0, 0.0, 0.22),
        offset: iced::Vector::new(0.0, 2.0),
        blur_radius: 7.0,
    }
}
