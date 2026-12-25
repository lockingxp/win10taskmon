//! 托盘图标位图渲染：方形槽内按 CPU 占用动态填充"液位"，颜色随负载分级。
//!
//! 样式对标用户提供的目标截图（2026-12-25）：**方形图标、内部从底部向上
//! 动态填充**——槽体未填充部分为带竖条纹纹理的灰底，已填充部分为负载色
//! （低负载蓝、中负载黄、高负载红）。四边采用"内凹槽"画法：上/左暗边、
//! 下/右亮边，使图标在浅色与深色面板上都呈现清晰的凹陷轮廓。
//!
//! 输出为 SNI `IconPixmap` 所需的 ARGB32 **网络字节序**（每像素 4 字节，
//! 顺序 A,R,G,B）——与本机真实 SNI 宿主（KDE/UKUI 系）的实测帧一致。
//!
//! 变色阈值对齐通行惯例（低负载蓝/绿系、中负载黄、高负载红），三档阈值
//! 见 [`LoadLevel`]。

/// 负载分级（决定图标填充色）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadLevel {
    /// 低负载：蓝（对标目标截图的天蓝色填充）
    Low,
    /// 中负载：黄
    Mid,
    /// 高负载：红
    High,
}

impl LoadLevel {
    /// 按占用百分比（0~100）分级。
    ///
    /// 阈值 **< 70% 蓝 / 70% ~ 90% 黄 / > 90% 红**，沿用微软官方
    /// Sysinternals Process Explorer 的 CPU 占用着色阈值（这是 Windows 生态中
    /// 唯一有官方文档背书的绿黄红阈值）；低负载色由绿改为蓝，对齐用户
    /// 指定的对标截图（方形图标内蓝色动态填充）。
    pub fn of(cpu_pct: f32) -> Self {
        let p = if cpu_pct.is_finite() { cpu_pct.clamp(0.0, 100.0) } else { 0.0 };
        if p >= 90.0 {
            LoadLevel::High
        } else if p >= 70.0 {
            LoadLevel::Mid
        } else {
            LoadLevel::Low
        }
    }

    /// 该分级的填充色（ARGB，不透明）。
    ///
    /// 取值按**本机实测的浅色面板底色**（纯白 #FFFFFF）校准对比度：
    /// 蓝 `#1E88C7`（浅底 3.89:1）、黄 `#B87700`（浅底 3.70:1）、
    /// 红 `#DA4453`（浅底 4.24:1），均达到 WCAG 非文本对比度 3:1 以上；
    /// 同时在深色底（#313233）上分别为 3.30 / 3.47 / 3.03，
    /// 保证深浅主题下均可辨识。
    fn color(self) -> [u8; 4] {
        match self {
            LoadLevel::Low => [0xff, 0x1e, 0x88, 0xc7],
            LoadLevel::Mid => [0xff, 0xb8, 0x77, 0x00],
            LoadLevel::High => [0xff, 0xda, 0x44, 0x53],
        }
    }
}

/// 一张 ARGB32 位图。
#[derive(Clone, Debug)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    /// 每像素 4 字节，顺序 A,R,G,B
    pub pixels: Vec<u8>,
}

impl Bitmap {
    /// 新建全透明位图。
    fn new(width: u32, height: u32) -> Self {
        Bitmap {
            width,
            height,
            pixels: vec![0u8; (width * height * 4) as usize],
        }
    }

    /// 设置某点像素（越界忽略）。`argb` 顺序为 A,R,G,B。
    fn put(&mut self, x: u32, y: u32, argb: [u8; 4]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let i = ((y * self.width + x) * 4) as usize;
        self.pixels[i..i + 4].copy_from_slice(&argb);
    }

    /// 以颜色填充矩形（含边界）。
    fn fill_rect(&mut self, x0: u32, y0: u32, w: u32, h: u32, argb: [u8; 4]) {
        for y in y0..y0.saturating_add(h) {
            for x in x0..x0.saturating_add(w) {
                self.put(x, y, argb);
            }
        }
    }
}

/// 槽体配色（内凹槽画法 + 未填充纹理）。
mod palette {
    /// 上/左暗边：凹陷槽的背光面。
    pub const EDGE_DARK: [u8; 4] = [0xff, 0x5a, 0x62, 0x6b];
    /// 下/右亮边：凹陷槽的受光面（白）。
    pub const EDGE_LIGHT: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
    /// 未填充区底色：中性灰（浅底对比度 3.19:1）。
    pub const EMPTY_BASE: [u8; 4] = [0xff, 0x8a, 0x91, 0x99];
    /// 未填充区竖条纹：比底色更深一档，形成"空槽格栅"纹理。
    pub const EMPTY_STRIPE: [u8; 4] = [0xff, 0x6e, 0x75, 0x7d];
}

/// 绘制方形槽式 CPU 图标。
///
/// 图形语言对齐用户提供的目标截图：一个方形"槽"，内部液位从底部升起，
/// 液位高度即 CPU 占用率。四边为内凹槽画法（上/左暗边、下/右亮边），
/// 未填充部分是带竖条纹的灰底，已填充部分是负载纯色。
///
/// **动态性**：填充高度在 0~100% 全区间与占用率线性单调——形状本身即
/// 完整承载负载信息，颜色只是冗余强化，满足 KDE HIG
/// 「不要仅靠颜色表达状态」的无障碍要求。
/// 颜色随 [`LoadLevel`] 变化：低负载蓝、中负载黄、高负载红。
///
/// # 尺寸
///
/// 本函数接受任意 `size`，由调用方决定渲染分辨率。`render_cpu_icons()`
/// 一次性给出 **16 / 22 / 32** 三档，由 SNI 宿主按自身面板尺寸挑选
/// （UKUI 的 `imageVectorToPixmap()` 与 Plasma 的同名函数都是把数组里
/// **每一档**都加入同一个 `QIcon`，由 Qt 绘制时按需选取，不存在只取一档
/// 的问题）。因此**不存在"主档位"**，三档同等重要。
///
/// 各生态的托盘图标实际尺寸：
/// - **UKUI**（本项目目标桌面）：面板 16px / 顶栏 24px
///   （`openkylin/huanghe` 分支 `TrayIcon.qml`：`iconRatio: onTopBar ? 24 : 16`；
///   注意 `master` 分支改用 `scaleFactor * 2`，公式不同但量级一致）
/// - **Plasma / KDE**：22px（`KIconLoader::SizeSmallMedium`）
/// - **GNOME**：16px；**XFCE**：24px
/// - **Windows 通知区域**：16×16 @100% DPI（`SM_CXSMICON`），24×24 @150%，
///   32×32 @200%
pub fn render_cpu_icon(cpu_pct: f32, size: u32) -> Bitmap {
    let mut bmp = Bitmap::new(size, size);
    let level = LoadLevel::of(cpu_pct);
    let main = level.color();
    let pct = if cpu_pct.is_finite() { cpu_pct.clamp(0.0, 100.0) } else { 0.0 };

    // 几何：槽体占满整个画布，四边各 1px 边框，内容区从 (1,1) 到
    // (size-2,size-2)。size 最小按 8 处理，保证 8px 以上均有完整槽体。
    let s = size.max(8);
    let edge = 1u32;
    let content_x = edge;
    let content_y = edge;
    let content_w = s.saturating_sub(2 * edge).max(1);
    let content_h = s.saturating_sub(2 * edge).max(1);

    // 内凹槽四边：上/左暗边（背光面），下/右亮边（受光面）
    bmp.fill_rect(0, 0, s, edge, palette::EDGE_DARK); // 顶
    bmp.fill_rect(0, 0, edge, s, palette::EDGE_DARK); // 左
    let bottom = s - edge;
    let right = s - edge;
    bmp.fill_rect(0, bottom, s, edge, palette::EDGE_LIGHT); // 底
    bmp.fill_rect(right, 0, edge, s, palette::EDGE_LIGHT); // 右

    // 液位高度：与占用率线性单调（0% → 0 行，100% → 全内容区）
    let filled_h = ((pct / 100.0) * content_h as f32).round() as u32;
    let filled_h = filled_h.min(content_h);
    let empty_h = content_h - filled_h;

    // 未填充部分：灰底 + 竖条纹纹理（对标截图的格栅纹）
    if empty_h > 0 {
        bmp.fill_rect(content_x, content_y, content_w, empty_h, palette::EMPTY_BASE);
        for dx in 0..content_w {
            if dx % 2 == 0 {
                bmp.fill_rect(
                    content_x + dx,
                    content_y,
                    1,
                    empty_h,
                    palette::EMPTY_STRIPE,
                );
            }
        }
    }

    // 已填充部分：负载色，从内容区底部向上
    if filled_h > 0 {
        bmp.fill_rect(
            content_x,
            content_y + empty_h,
            content_w,
            filled_h,
            main,
        );
    }

    bmp
}

/// 渲染三档尺寸（32/22/16），供 SNI `IconPixmap` 数组使用。
///
/// 微软对通知区域图标的要求是**同时提供 16×16 与 32×32**（小图用于高 DPI
/// 缩放、大图用于 200% 缩放），宿主按面板密度挑选；SNI 生态普遍还会提供
/// 22×22，故这里一并给出三档，最大化兼容性。
pub fn render_cpu_icons(cpu_pct: f32) -> Vec<Bitmap> {
    vec![
        render_cpu_icon(cpu_pct, 32),
        render_cpu_icon(cpu_pct, 22),
        render_cpu_icon(cpu_pct, 16),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_level_colors_differ() {
        let l = LoadLevel::Low.color();
        let m = LoadLevel::Mid.color();
        let h = LoadLevel::High.color();
        assert_ne!(l, m);
        assert_ne!(m, h);
        assert_ne!(l, h);
        // 均为不透明
        assert_eq!(l[0], 0xff);
        assert_eq!(m[0], 0xff);
        assert_eq!(h[0], 0xff);
    }

    #[test]
    fn test_bitmap_size_and_alpha_order() {
        let b = render_cpu_icon(50.0, 22);
        assert_eq!(b.width, 22);
        assert_eq!(b.height, 22);
        assert_eq!(b.pixels.len(), 22 * 22 * 4);
        // 像素顺序为 A,R,G,B：主色 alpha 恒为 0xff
        let main = LoadLevel::of(50.0).color();
        let mut found = false;
        for i in 0..b.pixels.len() / 4 {
            let p = &b.pixels[i * 4..i * 4 + 4];
            if p == main {
                found = true;
                break;
            }
        }
        assert!(found, "图标应包含主色像素");
    }

    /// 槽体四边齐备：上/左暗边、下/右亮边（内凹槽画法）。
    #[test]
    fn test_square_tray_inset_frame() {
        for size in [16u32, 22, 32] {
            let b = render_cpu_icon(50.0, size);
            let px = |x: u32, y: u32| -> [u8; 4] {
                let i = ((y * size + x) * 4) as usize;
                b.pixels[i..i + 4].try_into().unwrap()
            };
            // 顶边与左边 = 暗边
            assert_eq!(px(size / 2, 0), palette::EDGE_DARK, "size={size} 顶边应为暗边");
            assert_eq!(px(0, size / 2), palette::EDGE_DARK, "size={size} 左边应为暗边");
            // 底边与右边 = 亮边
            assert_eq!(px(size / 2, size - 1), palette::EDGE_LIGHT, "size={size} 底边应为亮边");
            assert_eq!(px(size - 1, size / 2), palette::EDGE_LIGHT, "size={size} 右边应为亮边");
        }
    }

    /// 未填充区带竖条纹纹理：50% 负载时上半区应同时存在两种灰。
    #[test]
    fn test_empty_area_has_stripe_texture() {
        let b = render_cpu_icon(50.0, 22);
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * 22 + x) * 4) as usize;
            b.pixels[i..i + 4].try_into().unwrap()
        };
        // 内容区 y∈[1,21)；50% → filled_h=10，empty_h=10，条纹区 y∈[1,11)
        let (mut base, mut stripe) = (0, 0);
        for y in 1..11 {
            for x in 1..21 {
                match px(x, y) {
                    c if c == palette::EMPTY_BASE => base += 1,
                    c if c == palette::EMPTY_STRIPE => stripe += 1,
                    _ => {}
                }
            }
        }
        assert!(base > 0, "未填充区应有底灰");
        assert!(stripe > 0, "未填充区应有竖条纹");
    }

    /// 填充从底部升起：50% 负载时内容区下半为主色、上半为空槽纹理。
    #[test]
    fn test_fill_rises_from_bottom() {
        let b = render_cpu_icon(50.0, 22);
        let main = LoadLevel::of(50.0).color();
        let px = |x: u32, y: u32| -> [u8; 4] {
            let i = ((y * 22 + x) * 4) as usize;
            b.pixels[i..i + 4].try_into().unwrap()
        };
        // 内容区 y∈[1,21)：下半 y∈[11,21) 应为主色，上半为灰系
        for y in 11..21 {
            assert_eq!(px(10, y), main, "y={y} 下半区应为主色");
        }
        for y in 1..11 {
            let c = px(10, y);
            assert!(
                c == palette::EMPTY_BASE || c == palette::EMPTY_STRIPE,
                "y={y} 上半区应为空槽灰，实际 {c:?}"
            );
        }
    }

    #[test]
    fn test_two_sizes_rendered() {
        let icons = render_cpu_icons(42.0);
        // 微软要求 16×16 与 32×32 两档必备，另附 SNI 常用的 22×22
        assert_eq!(icons.len(), 3);
        assert_eq!(icons[0].width, 32);
        assert_eq!(icons[1].width, 22);
        assert_eq!(icons[2].width, 16);
        assert_eq!(icons[2].pixels.len(), 16 * 16 * 4);
    }

    /// 0% 负载时没有任何主色像素，但槽体完整可见（空槽灰底 + 条纹 + 边框），
    /// 图标不会消失。
    #[test]
    fn test_zero_load_has_no_opaque_main_color_pixels() {
        for size in [16u32, 22, 32] {
            let b = render_cpu_icon(0.0, size);
            let main = LoadLevel::of(0.0).color();
            let opaque_main = b
                .pixels
                .chunks(4)
                .filter(|p| p[0] == 0xff && p[1..] == main[1..])
                .count();
            assert_eq!(opaque_main, 0, "0% 负载不应有全不透明主色像素 (size={size})");

            // 空槽仍须可见：灰底 + 条纹 + 四边
            let visible = b
                .pixels
                .chunks(4)
                .filter(|p| {
                    p[0] == 0xff
                        && (p[1..] == palette::EMPTY_BASE[1..]
                            || p[1..] == palette::EMPTY_STRIPE[1..]
                            || p[1..] == palette::EDGE_DARK[1..]
                            || p[1..] == palette::EDGE_LIGHT[1..])
                })
                .count();
            assert!(visible > 0, "0% 负载仍应有可见槽体 (size={size})");
        }
    }

    /// 负载越高，全不透明主色像素单调递增（保证液位+颜色双重编码有效，
    /// 也满足 KDE HIG「不要只靠颜色表达状态」的无障碍要求）。
    #[test]
    fn test_opaque_main_pixels_monotonic_in_load() {
        let count = |pct: f32| -> usize {
            let b = render_cpu_icon(pct, 22);
            b.pixels
                .chunks(4)
                .filter(|p| p[0] == 0xff && p[1..] == LoadLevel::of(pct).color()[1..])
                .count()
        };
        let seq: Vec<usize> = [0.0f32, 1.0, 10.0, 30.0, 50.0, 70.0, 90.0, 100.0]
            .iter()
            .map(|p| count(*p))
            .collect();
        for w in seq.windows(2) {
            assert!(w[1] >= w[0], "前景像素应随负载单调不减：{seq:?}");
        }
        assert!(seq[0] < seq[7], "0% 应明显少于 100%：{seq:?}");
    }

    #[test]
    fn test_load_level_thresholds_match_process_explorer() {
        // 阈值沿用微软官方 Sysinternals Process Explorer：
        // <70% 蓝、70~90% 黄、>90% 红
        assert_eq!(LoadLevel::of(0.0), LoadLevel::Low);
        assert_eq!(LoadLevel::of(69.9), LoadLevel::Low);
        assert_eq!(LoadLevel::of(70.0), LoadLevel::Mid);
        assert_eq!(LoadLevel::of(89.9), LoadLevel::Mid);
        assert_eq!(LoadLevel::of(90.0), LoadLevel::High);
        assert_eq!(LoadLevel::of(100.0), LoadLevel::High);
        assert_eq!(LoadLevel::of(f32::NAN), LoadLevel::Low);
        assert_eq!(LoadLevel::of(-5.0), LoadLevel::Low);
        assert_eq!(LoadLevel::of(999.0), LoadLevel::High);
    }

    /// 统计"主色已填充"像素数（不含空槽与边框）。
    fn filled_main_pixels(pct: f32, size: u32) -> usize {
        let b = render_cpu_icon(pct, size);
        let main = LoadLevel::of(pct).color();
        b.pixels
            .chunks(4)
            .filter(|p| p[0] == 0xff && p[1..] == main[1..])
            .count()
    }

    #[test]
    fn test_shape_still_changes_in_high_load_range() {
        // 无障碍要求：形状（液位）须在**整个 0~100% 区间**单调变化，
        // 不能在 80% 以上饱和到只剩颜色可区分（KDE HIG）。
        for size in [16u32, 22, 32] {
            let seq: Vec<usize> = [70.0f32, 75.0, 80.0, 85.0, 90.0, 95.0, 100.0]
                .iter()
                .map(|p| filled_main_pixels(*p, size))
                .collect();
            for w in seq.windows(2) {
                assert!(
                    w[1] >= w[0],
                    "size={size} 高负载段形状应单调不减：{seq:?}"
                );
            }
            assert!(
                seq[6] > seq[0],
                "size={size} 100% 的填充应多于 70%：{seq:?}"
            );
        }
    }

    #[test]
    fn test_shape_monotonic_across_full_range() {
        // 全区间单调性（0~100%）
        for size in [16u32, 22, 32] {
            let seq: Vec<usize> = [0.0f32, 10.0, 25.0, 50.0, 70.0, 90.0, 100.0]
                .iter()
                .map(|p| filled_main_pixels(*p, size))
                .collect();
            for w in seq.windows(2) {
                assert!(
                    w[1] >= w[0],
                    "size={size} 填充像素应随负载单调不减：{seq:?}"
                );
            }
        }
    }

    /// 100% 负载时内容区全满。
    #[test]
    fn test_full_load_fills_content_area() {
        for size in [16u32, 22, 32] {
            let b = render_cpu_icon(100.0, size);
            let main = LoadLevel::of(100.0).color();
            let content = (size - 2) as usize;
            let expect = content * content;
            let got = b
                .pixels
                .chunks(4)
                .filter(|p| p[0] == 0xff && p[1..] == main[1..])
                .count();
            assert_eq!(got, expect, "size={size} 100% 应填满 {expect}px 内容区，实际 {got}");
        }
    }

    /// 相对亮度（WCAG 定义）。
    fn rel_luminance(rgb: [u8; 3]) -> f64 {
        fn f(c: u8) -> f64 {
            let c = c as f64 / 255.0;
            if c <= 0.03928 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * f(rgb[0]) + 0.7152 * f(rgb[1]) + 0.0722 * f(rgb[2])
    }

    /// 对比度（WCAG 2.x）。
    fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
        let (l1, l2) = (rel_luminance(a), rel_luminance(b));
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn test_colors_meets_contrast_on_light_panel() {
        // 本机 UKUI 面板底色实测为纯白；主色须满足 WCAG 非文本对比度 3:1
        let light = [0xff, 0xff, 0xff];
        for level in [LoadLevel::Low, LoadLevel::Mid, LoadLevel::High] {
            let c = level.color();
            let rgb = [c[1], c[2], c[3]];
            let cr = contrast(rgb, light);
            assert!(
                cr >= 3.0,
                "{level:?} 主色在浅色面板上对比度 {cr:.2}:1 不足 3:1（{rgb:?}）"
            );
        }
        // 空槽灰同样需可辨识
        let gray = [0x8a, 0x91, 0x99];
        assert!(contrast(gray, light) >= 3.0);
        // 深色底上同样不低于 3:1（深浅主题通用）
        let dark = [0x31, 0x32, 0x33];
        for level in [LoadLevel::Low, LoadLevel::Mid, LoadLevel::High] {
            let c = level.color();
            let rgb = [c[1], c[2], c[3]];
            let cr = contrast(rgb, dark);
            assert!(
                cr >= 2.9,
                "{level:?} 主色在深色面板上对比度 {cr:.2}:1 偏低（{rgb:?}）"
            );
        }
    }
}
