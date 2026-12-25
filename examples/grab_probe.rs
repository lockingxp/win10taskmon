//! 诊断探针：尝试 grab Mod4+V 并打印结果与收到的按键事件。
//! 用途：排查 Super+V 热键被其他 X 客户端抢占（grab 返回 Access）的情况。
//! 运行：cargo run --example grab_probe -- 随后用 xdotool key super+v 触发。

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;

    // 找 'v' 键码
    let mapping = conn.get_keyboard_mapping(8, 248)?.reply()?;
    let min_kc = conn.setup().min_keycode;
    let mut keycode_v = None;
    for (i, row) in mapping.keysyms.chunks(mapping.keysyms_per_keycode as usize).enumerate() {
        if row.contains(&('v' as u32)) {
            keycode_v = Some(min_kc + i as u8);
            break;
        }
    }
    let kc = match keycode_v {
        Some(kc) => kc,
        None => {
            eprintln!("未找到 v 键码");
            return Ok(());
        }
    };
    println!("v 键码: {kc}");

    // 8 种锁键组合全试，打印每种 grab 结果
    for &lock in &[0u16, 0x02] {
        for &num in &[0u16, 0x10] {
            for &scroll in &[0u16, 0x80] {
                let mask = ModMask::M4 | lock | num | scroll;
                let cookie = conn.grab_key(false, root, mask, kc, GrabMode::ASYNC, GrabMode::ASYNC);
                let _ = conn.flush();
                match cookie {
                    Err(e) => println!("grab {:#06x} 失败: {e}", u16::from(mask)),
                    Ok(c) => match c.check() {
                        Ok(_) => println!("grab {:#06x} 成功", u16::from(mask)),
                        Err(e) => println!("grab {:#06x} 失败: {e}", u16::from(mask)),
                    },
                }
            }
        }
    }

    // 监听 8 秒按键
    println!("监听 8 秒，请按 super+v …");
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 8 {
        if let Ok(Some(Event::KeyPress(ev))) = conn.poll_for_event() {
            println!("收到 KeyPress: keycode={} state={:#06x}", ev.detail, u16::from(ev.state));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    println!("探针结束");
    Ok(())
}
