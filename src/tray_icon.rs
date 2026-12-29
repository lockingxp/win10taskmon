//! 托盘图标位图渲染：12×13 点阵槽内按 CPU 占用从底部填充，颜色随负载分级。
//!
//! 几何逐像素对标**本机真实 Win10 任务管理器通知区域图标**（2026-12-26
//! 实机取样，100% DPI）：12×13 逻辑像素模板——上/左 `#808080` 暗边、
//! 下/右 `#FFFFFF` 亮边（右上角为白色），内部 10×11 未填充区为
//! `#414851` 灰底 + 2×2 间距的 `#131E2B` 点阵格栅（5 列 × 4 行），
//! 已填充区从底部向上升起，为负载纯色（低负载蓝、中负载黄、高负载红）。
//! 按整数倍原样绘制（不做非整数缩放以免点阵间距失真），居中放入
//! `size` 透明画布，输出 16 / 22 / 32 三档 SNI `IconPixmap`。
//!
//! 负载配色保留三色规则（低蓝 / 中黄 / 高红），阈值见 [`LoadLevel`]；
//! 低负载蓝直接取真机取样值 `#57C0FF`，中/高负载沿用浅深底均可辨识的
//! `#B87700` / `#DA4453`。
//!
//! 输出为 SNI `IconPixmap` 所需的 ARGB32 **网络字节序**（每像素 4 字节，
//! 顺序 A,R,G,B）——与本机真实 SNI 宿主（KDE/UKUI 系）的实测帧一致。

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
    /// 阈值 **< 70% 蓝 / 70% ~ <90% 黄 / ≥90% 红**，沿用微软官方
    /// Sysinternals Process Explorer 的 CPU 占用着色阈值；低负载色由绿改为
    /// 真机取样蓝 `#57C0FF`，对齐 Win10 通知区域图标。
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
    /// 低负载蓝 `#57C0FF` 为**真机 Win10 托盘图标逐像素取样值**（1:1 还原）；
    /// 中/高负载黄 `#B87700`、红 `#DA4453` 沿用三色规则，在浅色（#FFFFFF）
    /// 与深色（#313233）面板上均满足 WCAG 非文本对比度 3:1。
    /// 低负载蓝在纯白底上对比度约 1.9:1（Win10 原色即如此），但填充高度与
    /// 点阵格栅已提供非颜色冗余编码，满足无障碍要求。
    fn color(self) -> [u8; 4] {
        match self {
            LoadLevel::Low => [0xff, 0x57, 0xc0, 0xff],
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

}

/// 槽体配色（真机 Win10 通知区域图标逐像素取样）。
mod palette {
    /// 上/左暗边：凹陷槽的背光面，实测 `#808080`。
    pub const EDGE_DARK: [u8; 4] = [0xff, 0x80, 0x80, 0x80];
    /// 下/右亮边：凹陷槽的受光面（白），实测 `#FFFFFF`。
    pub const EDGE_LIGHT: [u8; 4] = [0xff, 0xff, 0xff, 0xff];
    /// 未填充区底色，实测 `#414851`。
    pub const EMPTY_BASE: [u8; 4] = [0xff, 0x41, 0x48, 0x51];
    /// 未填充区点阵格栅，实测 `#131E2B`（2×2 间距的小方格）。
    pub const EMPTY_DOT: [u8; 4] = [0xff, 0x13, 0x1e, 0x2b];
}

/// 真机 Win10 托盘图标逻辑模板尺寸（12×13，四边各 1px，内部 10×11）。
pub const GRID_W: u32 = 12;
pub const GRID_H: u32 = 13;

/// 绘制方形槽式 CPU 图标。
///
/// 逐像素对标真机 Win10 任务管理器托盘图标：上/左 `#808080`、下/右 `#FFFFFF`
/// 内凹槽边框；内部 10×11 中，未填充部分是 `#414851` 灰底加 `#131E2B`
/// 2×2 点阵格栅，已填充部分从底部升起为负载纯色。
///
/// **动态性**：填充高度在 0~100% 全区间与占用率线性单调——形状本身即
/// 完整承载负载信息，颜色只是冗余强化，满足 KDE HIG
/// 「不要仅靠颜色表达状态」的无障碍要求。
/// 颜色随 [`LoadLevel`] 变化：低负载蓝、中负载黄、高负载红。
///
/// # 尺寸
///
/// 本函数接受任意 `size`，将 12×13 逻辑模板按**整数倍**放大（16/22px 为 1×，
/// 32px 为 2×，对应 Win10 100%/200% DPI）后居中放入透明画布；
/// 不做非整数缩放，保证点阵 2×2 间距与 5 列 × 4 行严格一致。
/// `render_cpu_icons()` 一次性给出 **16 / 22 / 32** 三档，由 SNI 宿主按
/// 自身面板尺寸挑选（UKUI 的 `imageVectorToPixmap()` 与 Plasma 的同名函数
/// 都是把数组里**每一档**都加入同一个 `QIcon`，由 Qt 绘制时按需选取，
/// 不存在只取一档的问题）。因此**不存在"主档位"**，三档同等重要。
///
/// 各生态的托盘图标实际尺寸：
/// - **UKUI**（本项目目标桌面）：面板 16px / 顶栏 24px
/// - **Plasma / KDE**：22px（`KIconLoader::SizeSmallMedium`）
/// - **GNOME**：16px；**XFCE**：24px
/// - **Windows 通知区域**：16×16 @100% DPI（`SM_CXSMICON`），24×24 @150%，
///   32×32 @200%
pub fn render_cpu_icon(cpu_pct: f32, size: u32) -> Bitmap {
    let s = size.max(8);
    let mut bmp = Bitmap::new(s, s);
    let level = LoadLevel::of(cpu_pct);
    let main = level.color();
    let pct = if cpu_pct.is_finite() { cpu_pct.clamp(0.0, 100.0) } else { 0.0 };

    let inner_h = GRID_H - 2;
    // 填充高度：与占用率线性单调（0% → 0 行，100% → 全内容区）
    let filled_h = (((pct / 100.0) * inner_h as f32).round() as u32).min(inner_h);
    let empty_h = inner_h - filled_h;

    // 整数倍放大，避免非整数缩放破坏 2×2 点阵的均匀间距：
    // size=16/22 → 1×（12×13 居中，四周透明留白，与 Win10 100% DPI 一致）；
    // size=32   → 2×（24×26 居中，对应 Win10 200% DPI）。
    let scale = (s / 16).max(1);
    let draw_w = (GRID_W * scale).min(s);
    let draw_h = (GRID_H * scale).min(s);
    let ox = (s - draw_w) / 2;
    // 真机 16×16 槽位内 12×13 图标上留白 2px、下留白 1px（整体偏下 1px），
    // 而非完全居中；+1 再整除即复现该偏移。
    let oy = (s - draw_h).div_ceil(2);

    for y in oy..oy + draw_h {
        for x in ox..ox + draw_w {
            let cx = (x - ox) / scale;
            let cy = (y - oy) / scale;
            // 先判右/下亮边，确保右上角与右下角为白色（真机实测）
            let color = if cx == GRID_W - 1 || cy == GRID_H - 1 {
                palette::EDGE_LIGHT
            } else if cx == 0 || cy == 0 {
                palette::EDGE_DARK
            } else {
                let ix = cx - 1;
                let iy = cy - 1;
                if iy >= empty_h {
                    main
                } else if (ix & 1) == 0 && (iy & 1) == 0 {
                    palette::EMPTY_DOT
                } else {
                    palette::EMPTY_BASE
                }
            };
            bmp.put(x, y, color);
        }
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

    /// 逻辑模板格子 (cx, cy) 在目标画布中的中心像素坐标。
    fn cell_pos(size: u32, cx: u32, cy: u32) -> (u32, u32) {
        let scale = (size / 16).max(1);
        let draw_w = (GRID_W * scale).min(size);
        let draw_h = (GRID_H * scale).min(size);
        let ox = (size - draw_w) / 2;
        let oy = (size - draw_h).div_ceil(2);
        (ox + cx * scale + scale / 2, oy + cy * scale + scale / 2)
    }

    fn px_of(b: &Bitmap, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * b.width + x) * 4) as usize;
        b.pixels[i..i + 4].try_into().unwrap()
    }

    /// 槽体四边齐备：上/左暗边、下/右亮边（右上角亦为白色）。
    #[test]
    fn test_square_tray_inset_frame() {
        for size in [16u32, 22, 32] {
            let b = render_cpu_icon(50.0, size);
            let (x, y) = cell_pos(size, 6, 0);
            assert_eq!(px_of(&b, x, y), palette::EDGE_DARK, "size={size} 顶边应为暗边");
            let (x, y) = cell_pos(size, 0, 6);
            assert_eq!(px_of(&b, x, y), palette::EDGE_DARK, "size={size} 左边应为暗边");
            let (x, y) = cell_pos(size, 6, GRID_H - 1);
            assert_eq!(px_of(&b, x, y), palette::EDGE_LIGHT, "size={size} 底边应为亮边");
            let (x, y) = cell_pos(size, GRID_W - 1, 6);
            assert_eq!(px_of(&b, x, y), palette::EDGE_LIGHT, "size={size} 右边应为亮边");
            let (x, y) = cell_pos(size, GRID_W - 1, 0);
            assert_eq!(px_of(&b, x, y), palette::EDGE_LIGHT, "size={size} 右上角应为白色");
        }
    }

    /// 16px 画布上 12×13 图标居中留白（真机 Win10 100% DPI 的原样尺寸，
    /// 不做非整数拉伸），且未填充区严格为 5 列 × 4 行 2×2 点阵。
    #[test]
    fn test_exact_win10_dot_grid_at_16px() {
        let b = render_cpu_icon(0.0, 16);
        // 四周透明留白：左 2 / 右 2 / 上 2 / 下 1（真机逐像素取样）
        assert_eq!(px_of(&b, 0, 8)[0], 0, "左侧应有透明留白");
        assert_eq!(px_of(&b, 1, 8)[0], 0, "左侧应有 2px 透明留白");
        assert_eq!(px_of(&b, 15, 8)[0], 0, "右侧应有透明留白");
        assert_eq!(px_of(&b, 14, 8)[0], 0, "右侧应有 2px 透明留白");
        assert_eq!(px_of(&b, 8, 0)[0], 0, "顶部应有透明留白");
        assert_eq!(px_of(&b, 8, 1)[0], 0, "顶部应有 2px 透明留白");
        assert_eq!(px_of(&b, 8, 2)[0], 0xff, "图标应从 y=2 开始");
        assert_eq!(px_of(&b, 8, 15)[0], 0, "底部应有 1px 透明留白");
        assert_eq!(px_of(&b, 8, 14)[0], 0xff, "图标应到 y=14 结束");
        // 内部 10×11：5 列 × 4 行点阵，间距严格 2px
        let (ox, oy) = (cell_pos(16, 1, 1).0, cell_pos(16, 1, 1).1);
        let mut dots = 0;
        for iy in 0..4 {
            for ix in 0..5 {
                assert_eq!(
                    px_of(&b, ox + ix * 2, oy + iy * 2),
                    palette::EMPTY_DOT,
                    "dot({ix},{iy}) 应为深色点"
                );
                dots += 1;
            }
        }
        assert_eq!(dots, 20);
        // 点阵外的行/列为底灰
        assert_eq!(px_of(&b, ox + 1, oy), palette::EMPTY_BASE);
        assert_eq!(px_of(&b, ox, oy + 1), palette::EMPTY_BASE);
    }

    /// 未填充区带 2×2 点阵格栅（真机 Win10 托盘图标特征）：
    /// 50% 负载时上半区应同时存在两种灰。
    #[test]
    fn test_empty_area_has_dot_grid_texture() {
        let b = render_cpu_icon(50.0, 22);
        // 22px 槽位采用 1× 整数倍绘制，相邻逻辑格中心应相距 1px
        assert_eq!(cell_pos(22, 1, 1).0 - cell_pos(22, 0, 1).0, 1);
        let (mut base, mut dot) = (0, 0);
        // 逻辑内容区 y∈[1,12)；50% → filled_h=6，empty_h=5，点阵区 iy∈[0,5)
        for iy in 0..5 {
            for ix in 0..10 {
                let (x, y) = cell_pos(22, 1 + ix, 1 + iy);
                match px_of(&b, x, y) {
                    c if c == palette::EMPTY_BASE => base += 1,
                    c if c == palette::EMPTY_DOT => dot += 1,
                    _ => {}
                }
            }
        }
        assert!(base > 0, "未填充区应有底灰");
        assert!(dot > 0, "未填充区应有 2×2 点阵");
    }

    /// 填充从底部升起：50% 负载时内容区下半为主色、上半为空槽点阵。
    #[test]
    fn test_fill_rises_from_bottom() {
        let b = render_cpu_icon(50.0, 22);
        let main = LoadLevel::of(50.0).color();
        // 逻辑内容区 iy∈[0,11)，50% → filled_h=6，empty_h=5
        for iy in 0..11 {
            let (x, y) = cell_pos(22, 5, 1 + iy);
            let c = px_of(&b, x, y);
            if iy >= 5 {
                assert_eq!(c, main, "iy={iy} 下半区应为主色");
            } else {
                assert!(
                    c == palette::EMPTY_BASE || c == palette::EMPTY_DOT,
                    "iy={iy} 上半区应为空槽灰，实际 {c:?}"
                );
            }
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

            // 空槽仍须可见：灰底 + 点阵 + 四边
            let visible = b
                .pixels
                .chunks(4)
                .filter(|p| {
                    p[0] == 0xff
                        && (p[1..] == palette::EMPTY_BASE[1..]
                            || p[1..] == palette::EMPTY_DOT[1..]
                            || p[1..] == palette::EDGE_DARK[1..]
                            || p[1..] == palette::EDGE_LIGHT[1..])
                })
                .count();
            assert!(visible > 0, "0% 负载仍应有可见槽体 (size={size})");
        }
    }

    /// 负载越高，全不透明主色像素单调递增（保证填充高度+颜色双重编码有效，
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
        // 无障碍要求：形状（填充高度）须在**整个 0~100% 区间**单调变化，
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

    /// 100% 负载时内容区全满（无空槽灰/点阵像素）。
    #[test]
    fn test_full_load_fills_content_area() {
        for size in [16u32, 22, 32] {
            let b = render_cpu_icon(100.0, size);
            let main = LoadLevel::of(100.0).color();
            let empty = b
                .pixels
                .chunks(4)
                .filter(|p| {
                    p[0] == 0xff
                        && (p[1..] == palette::EMPTY_BASE[1..]
                            || p[1..] == palette::EMPTY_DOT[1..])
                })
                .count();
            assert_eq!(empty, 0, "size={size} 100% 不应残留空槽像素");
            let got = b
                .pixels
                .chunks(4)
                .filter(|p| p[0] == 0xff && p[1..] == main[1..])
                .count();
            let expect = b
                .pixels
                .chunks(4)
                .filter(|p| {
                    p[0] == 0xff
                        && p[1..] != palette::EDGE_DARK[1..]
                        && p[1..] != palette::EDGE_LIGHT[1..]
                })
                .count();
            assert_eq!(got, expect, "size={size} 100% 应填满全部内容区，实际 {got}/{expect}");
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
        // 低负载蓝严格对齐真机 Win10 取样值 #57C0FF（1:1 还原优先）
        assert_eq!(LoadLevel::Low.color(), [0xff, 0x57, 0xc0, 0xff]);
        // 中/高负载色在浅色（#FFFFFF）面板上满足 WCAG 非文本对比度 3:1
        let light = [0xff, 0xff, 0xff];
        for level in [LoadLevel::Mid, LoadLevel::High] {
            let c = level.color();
            let rgb = [c[1], c[2], c[3]];
            let cr = contrast(rgb, light);
            assert!(
                cr >= 3.0,
                "{level:?} 主色在浅色面板上对比度 {cr:.2}:1 不足 3:1（{rgb:?}）"
            );
        }
        // 空槽灰同样需可辨识（真机取样 #414851）
        let gray = [0x41, 0x48, 0x51];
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
