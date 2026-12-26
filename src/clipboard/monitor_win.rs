//! Windows 外观预览用真实剪贴板采集（仅 `cfg(windows)` 编译）。
//!
//! 与 Linux 的 X11 采集口径一致：轮询剪贴板序号变化 → 按 CF_HDROP / CF_DIB /
//! CF_UNICODETEXT 优先级取内容 → 写入同一份 `index.jsonl` + blob 存储，
//! 使本机真实复制的内容能直接呈现在剪贴板面板预览中。
//! 不注册全局热键，面板由 `spawn_panel()` 手动拉起。

use crate::clipboard::{load_entries, save_entry, ClipKind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
    OpenClipboard,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::Shell::DragQueryFileW;

static RUNNING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn start() {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    STOP.store(false, Ordering::Release);
    let _ = std::thread::Builder::new()
        .name("clipboard-win".into())
        .spawn(|| {
            let mut last_seq = unsafe { GetClipboardSequenceNumber() };
            while !STOP.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(250));
                let seq = unsafe { GetClipboardSequenceNumber() };
                if seq == last_seq {
                    continue;
                }
                last_seq = seq;
                if let Some((kind, data)) = capture_clipboard() {
                    let mut entries = load_entries();
                    save_entry(kind, &data, &mut entries);
                }
            }
            RUNNING.store(false, Ordering::Release);
        });
}

pub fn stop() {
    STOP.store(true, Ordering::Release);
}

pub fn spawn_panel() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let panel = exe.with_file_name("clipboard_panel.exe");
    if panel.exists() {
        let _ = std::process::Command::new(panel)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

pub fn stop_panel() {
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/IM", "clipboard_panel.exe"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// 从 Win32 剪贴板读取一份当前内容，返回（类别，存储字节）。
fn capture_clipboard() -> Option<(ClipKind, Vec<u8>)> {
    let mut opened = 0;
    for _ in 0..4 {
        opened = unsafe { OpenClipboard(std::ptr::null_mut()) };
        if opened != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    if opened == 0 {
        return None;
    }
    let result = capture_open_clipboard();
    unsafe { CloseClipboard() };
    result
}

fn capture_open_clipboard() -> Option<(ClipKind, Vec<u8>)> {
    // 1. 文件列表（CF_HDROP）
    if unsafe { IsClipboardFormatAvailable(CF_HDROP as u32) } != 0 {
        let h = unsafe { GetClipboardData(CF_HDROP as u32) };
        if !h.is_null() {
            let count = unsafe { DragQueryFileW(h, 0xFFFF_FFFF, std::ptr::null_mut(), 0) };
            let mut paths = Vec::new();
            for i in 0..count {
                let n = unsafe { DragQueryFileW(h, i, std::ptr::null_mut(), 0) };
                let mut buf = vec![0u16; n as usize + 1];
                unsafe { DragQueryFileW(h, i, buf.as_mut_ptr(), buf.len() as u32) };
                let s = String::from_utf16_lossy(&buf[..n as usize]);
                paths.push(s);
            }
            if !paths.is_empty() {
                return Some((ClipKind::File, paths.join("\n").into_bytes()));
            }
        }
    }
    // 2. 位图（CF_DIB → 补 BITMAPFILEHEADER 形成 BMP，image crate 原生支持）
    if unsafe { IsClipboardFormatAvailable(CF_DIB as u32) } != 0 {
        let h = unsafe { GetClipboardData(CF_DIB as u32) };
        if !h.is_null() {
            let ptr = unsafe { GlobalLock(h) } as *const u8;
            if !ptr.is_null() {
                let dib_len = unsafe { GlobalSize(h) };
                let dib = unsafe { std::slice::from_raw_parts(ptr, dib_len) };
                // BITMAPFILEHEADER: 'BM' + total size + reserved + pixel offset 54
                let mut bmp = Vec::with_capacity(14 + dib.len());
                bmp.extend_from_slice(b"BM");
                bmp.extend_from_slice(&(14u32 + dib.len() as u32).to_le_bytes());
                bmp.extend_from_slice(&0u32.to_le_bytes());
                bmp.extend_from_slice(&54u32.to_le_bytes());
                bmp.extend_from_slice(dib);
                unsafe { GlobalUnlock(h) };
                if bmp.len() <= crate::clipboard::MAX_IMAGE_BYTES {
                    return Some((ClipKind::Image, bmp));
                }
            }
        }
    }
    // 3. 文本 / 链接（CF_UNICODETEXT）
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT as u32) } != 0 {
        let h = unsafe { GetClipboardData(CF_UNICODETEXT as u32) };
        if !h.is_null() {
            let ptr = unsafe { GlobalLock(h) } as *const u16;
            if !ptr.is_null() {
                let bytes = unsafe { GlobalSize(h) };
                let units = bytes / 2;
                let slice = unsafe { std::slice::from_raw_parts(ptr, units) };
                let end = slice.iter().position(|&c| c == 0).unwrap_or(units);
                let text = String::from_utf16_lossy(&slice[..end]).trim().to_string();
                unsafe { GlobalUnlock(h) };
                if !text.is_empty() {
                    let lines: Vec<&str> = text.lines().map(str::trim).collect();
                    let kind = if lines.len() == 1 {
                        let low = lines[0].to_lowercase();
                        if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("www.") {
                            ClipKind::Link
                        } else {
                            ClipKind::Text
                        }
                    } else {
                        ClipKind::Text
                    };
                    return Some((kind, text.into_bytes()));
                }
            }
        }
    }
    None
}
