use win10taskmon::tray_icon::render_cpu_icon;

/// 量出每根柱的「可见高度」与「绿色高度」
fn bars(pct: f32, size: u32) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
    let b = render_cpu_icon(pct, size);
    let inner = (size as usize).saturating_sub(2);
    let bar_w = ((inner + 1) / 5).max(1);
    let total_w = 4 * bar_w + 3;
    let x_start = 1 + (inner - total_w) / 2;
    let mut vis = vec![]; let mut green = vec![]; let mut gray = vec![];
    for i in 0..4 {
        let x0 = x_start + i * (bar_w + 1);
        let (mut v, mut g, mut gr) = (0, 0, 0);
        for y in 0..size as usize { for x in x0..(x0+bar_w).min(size as usize) {
            let idx = (y*size as usize + x)*4;
            let (a,r,gg,b) = (b.pixels[idx],b.pixels[idx+1],b.pixels[idx+2],b.pixels[idx+3]);
            if a==0 { continue; }
            if r==0x8a&&gg==0x8a&&b==0x8a { gr+=1; } else { g+=1; }
            v+=1;
        }}
        vis.push(v/bar_w); green.push(g/bar_w); gray.push(gr/bar_w);
    }
    (vis, green, gray)
}

fn main() {
    println!("=== 不变量检查：每根柱的可见高度应恒等于 max_h（灰轨满高），绿色从底部上升 ===");
    for size in [16u32, 22, 32] {
        let inner=(size as usize).saturating_sub(2); let max_h = inner.saturating_sub(2).max(1);
        println!("\n--- {}×{} (max_h={} 行/柱) ---", size, size, max_h);
        let mut viol=0; let mut prev_green_total=0usize; let mut non_mono=0;
        for pct in [0.0f32,5.0,10.0,15.0,20.0,25.0,30.0,40.0,50.0,60.0,70.0,75.0,80.0,85.0,90.0,95.0,99.0,100.0] {
            let (vis, green, _gray) = bars(pct, size);
            let bad: Vec<usize> = vis.iter().cloned().filter(|v| *v != max_h).collect();
            let gt: usize = green.iter().sum();
            if !bad.is_empty() { viol+=1; }
            if gt < prev_green_total { non_mono+=1; }
            prev_green_total = gt;
            println!("{:>6.0}% | 可见高 {:?} | 绿高 {:?} | 绿合计 {:>3}行 {}",
                pct, vis, green, gt,
                if bad.is_empty() { "✅".to_string() } else { format!("❌ 应全为{}",max_h) });
        }
        println!("  → 可见高度违规档数: {} | 绿高非单调档数: {}", viol, non_mono);
    }
}
