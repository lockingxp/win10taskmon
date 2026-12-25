// 临时探针：打印 HwmonCollector 实际扫描到的传感器点
use win10taskmon::collectors::hwmon::scan_points_from_root;

fn main() {
    let points = scan_points_from_root(std::path::Path::new("/"));
    println!("共扫描到 {} 个传感器点:", points.len());
    for p in &points {
        println!(
            "  id={} chip={} label={} value={:.1} placeholder={}",
            p.id, p.chip, p.label, p.value, p.placeholder
        );
    }
}
