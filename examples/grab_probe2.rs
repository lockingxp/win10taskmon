//! 验证 VoidCookie::check() 能否检测 grab 冲突（AlreadyGrabbed）。

use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let kc = 55u8; // v

    // 第一次 grab
    let c1 = conn.grab_key(false, root, ModMask::M4, kc, GrabMode::ASYNC, GrabMode::ASYNC);
    let _ = conn.flush();
    match c1 {
        Ok(c) => match c.check() {
            Ok(_) => println!("第1次 grab: 成功"),
            Err(e) => println!("第1次 grab: 失败 {e}"),
        },
        Err(e) => println!("第1次 grab 请求错误: {e}"),
    }

    // 第二次 grab 同组合（应 AlreadyGrabbed）
    let c2 = conn.grab_key(false, root, ModMask::M4, kc, GrabMode::ASYNC, GrabMode::ASYNC);
    let _ = conn.flush();
    match c2 {
        Ok(c) => match c.check() {
            Ok(_) => println!("第2次 grab: 成功（不应该！）"),
            Err(e) => println!("第2次 grab: 失败 {e}（符合预期）"),
        },
        Err(e) => println!("第2次 grab 请求错误: {e}"),
    }
    Ok(())
}
