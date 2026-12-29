//! XTest 键盘注入（对标 Python 版 winv 的 x11.inject_ctrl_v）。
//!
//! Python 版用 ctypes 直连 libXtst 的 XTestFakeKeyEvent 注入 Ctrl+V，
//! 完全绕开 xdotool——因此不受 xdotool 版本新旧、有无 window/set_window
//! 子命令的影响。Rust 版同样走这条路：dlopen libXtst → dlsym
//! XTestFakeKeyEvent → XKeysymToKeycode → 逐事件注入。
//!
//! 对比 xdotool 方案的优势：
//! - 零外部进程 spawn，无竞态、无管道、无超时
//! - 不受 xdotool 版本约束（旧版无 window 命令、新版可能移除 set_window）
//! - 直接 X11 扩展调用，延迟更低
//! - 不依赖 PATH（xdotool 需在 PATH 中）

use std::ffi::CString;
use std::os::raw::{c_int, c_ulong, c_uint};

type XOpenDisplayFn = unsafe fn(*const libc::c_char) -> *mut libc::c_void;
type XCloseDisplayFn = unsafe fn(*mut libc::c_void) -> c_int;
type XKeysymToKeycodeFn = unsafe fn(*mut libc::c_void, c_ulong) -> c_uint;
// C 原型：Status XTestFakeKeyEvent(Display*, unsigned int keycode, Bool is_press, unsigned long delay)
// Bool = int（4 字节），delay = unsigned long（8 字节），不能用 Rust bool/c_uint 代替
type XTestFakeKeyEventFn = unsafe fn(*mut libc::c_void, c_uint, c_int, c_ulong);
// C 原型：int XSync(Display*, Bool discard_queued)
type XSyncFn = unsafe fn(*mut libc::c_void, c_int);

/// XTest 注入器：加载 libXtst + libX11，提供 inject_ctrl_v()。
/// 懒加载（首次 new() 时 dlopen），失败则返回 None（调用方 fallback xdotool）。
pub struct XTest {
    lib_xtst: *mut libc::c_void,
    lib_x11: *mut libc::c_void,
    display: *mut libc::c_void,
    fake_key_event: XTestFakeKeyEventFn,
    close_display: XCloseDisplayFn,
    sync: XSyncFn,
    ctrl_keycode: c_uint,
    v_keycode: c_uint,
}

impl XTest {
    /// 加载 libXtst + libX11 并初始化。返回 None 表示不可用。
    pub fn new() -> Option<Self> {
        unsafe {
            // 1. 加载 libXtst（XTest 扩展）
            let lib_xtst = libc::dlopen(
                CString::new("libXtst.so.6").ok()?.as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if lib_xtst.is_null() {
                let lib2 = libc::dlopen(
                    CString::new("libXtst.so").ok()?.as_ptr(),
                    libc::RTLD_NOW | libc::RTLD_LOCAL,
                );
                if lib2.is_null() {
                    return None;
                }
                let _ = lib2;
            }
            let _ = lib_xtst;

            // 2. 加载 libX11（XOpenDisplay / XKeysymToKeycode / XSync / XCloseDisplay）
            let lib_x11 = libc::dlopen(
                CString::new("libX11.so.6").ok()?.as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            );
            if lib_x11.is_null() {
                let lib2 = libc::dlopen(
                    CString::new("libX11.so").ok()?.as_ptr(),
                    libc::RTLD_NOW | libc::RTLD_LOCAL,
                );
                if lib2.is_null() {
                    return None;
                }
                let _ = lib2;
            }
            let _ = lib_x11;

            // 3. dlsym 各函数
            let open_display: XOpenDisplayFn = {
                let sym = libc::dlsym(lib_x11, CString::new("XOpenDisplay").ok()?.as_ptr());
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute(sym)
            };
            let close_display: XCloseDisplayFn = {
                let sym = libc::dlsym(lib_x11, CString::new("XCloseDisplay").ok()?.as_ptr());
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute(sym)
            };
            let keysym_to_keycode: XKeysymToKeycodeFn = {
                let sym = libc::dlsym(lib_x11, CString::new("XKeysymToKeycode").ok()?.as_ptr());
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute(sym)
            };
            let fake_key_event: XTestFakeKeyEventFn = {
                let sym = libc::dlsym(lib_xtst, CString::new("XTestFakeKeyEvent").ok()?.as_ptr());
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute(sym)
            };
            let sync: XSyncFn = {
                let sym = libc::dlsym(lib_x11, CString::new("XSync").ok()?.as_ptr());
                if sym.is_null() {
                    return None;
                }
                std::mem::transmute(sym)
            };

            // 4. 打开显示连接
            let display = open_display(std::ptr::null());
            if display.is_null() {
                return None;
            }

            // 5. 获取 Control 和 V 的 keycode
            let ctrl_keycode = keysym_to_keycode(display, XK_CONTROL_L);
            let v_keycode = keysym_to_keycode(display, XK_V);
            if ctrl_keycode == 0 || v_keycode == 0 {
                close_display(display);
                return None;
            }

            // 6. 测试注入（确保 XTest 扩展可用）
            fake_key_event(display, ctrl_keycode, 1, 0);
            fake_key_event(display, ctrl_keycode, 0, 0);
            sync(display, 0);

            Some(XTest {
                lib_xtst,
                lib_x11,
                display,
                fake_key_event,
                close_display,
                sync,
                ctrl_keycode: ctrl_keycode as c_uint,
                v_keycode: v_keycode as c_uint,
            })
        }
    }

    /// 向当前焦点窗口注入 Ctrl+V（XTest 直连，不依赖 xdotool）。
    /// 等价于 xdotool key --clearmodifiers ctrl+v。
    pub fn inject_ctrl_v(&self) -> bool {
        unsafe {
            // Control down → V down → V up → Control up
            (self.fake_key_event)(self.display, self.ctrl_keycode, 1, 0);
            (self.fake_key_event)(self.display, self.v_keycode, 1, 0);
            (self.fake_key_event)(self.display, self.v_keycode, 0, 0);
            (self.fake_key_event)(self.display, self.ctrl_keycode, 0, 0);
            // XSync 刷新，确保事件到达目标窗口
            (self.sync)(self.display, 0);
            true
        }
    }
}

impl Drop for XTest {
    fn drop(&mut self) {
        unsafe {
            (self.close_display)(self.display);
            libc::dlclose(self.lib_xtst);
            libc::dlclose(self.lib_x11);
        }
    }
}

// X11 keysym 常量（避免依赖 x11rb 的 keysym 模块）
const XK_CONTROL_L: libc::c_ulong = 0xffe3;
const XK_V: libc::c_ulong = 0x76;