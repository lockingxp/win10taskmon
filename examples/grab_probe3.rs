//! 完全复刻 monitor.rs 的 find_keycode + grab 逻辑，打印键码与 grab 结果。

use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

fn find_keycode(conn: &RustConnection, _root: u32, ch: char) -> Option<u8> {
    let setup = conn.setup();
    let min = setup.min_keycode;
    let count = setup.max_keycode - setup.min_keycode + 1;
    let reply = conn
        .get_keyboard_mapping(min, count)
        .ok()?
        .reply()
        .ok()?;
    let target = ch as u32;
    for (i, &ks) in reply.keysyms.iter().enumerate() {
        if ks == target {
            return Some(min + (i as u8 / reply.keysyms_per_keycode));
        }
    }
    None
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen_idx) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_idx];
    let root = screen.root;
    println!(
        "min_keycode={} max_keycode={}",
        conn.setup().min_keycode,
        conn.setup().max_keycode
    );
    let kc = find_keycode(&conn, root, 'v');
    println!("find_keycode('v') = {:?}", kc);
    if let Some(kc) = kc {
        let cookie = conn.grab_key(false, root, ModMask::M4, kc, GrabMode::ASYNC, GrabMode::ASYNC);
        let _ = conn.flush();
        match cookie {
            Ok(c) => match c.check() {
                Ok(()) => println!("grab 成功"),
                Err(e) => println!("grab 失败: {e}"),
            },
            Err(e) => println!("grab 请求错误: {e}"),
        }
    }
    Ok(())
}
