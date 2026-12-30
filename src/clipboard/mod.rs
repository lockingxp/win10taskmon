//! 剪贴板历史子模块（winv-clipboard 的 Rust 重写，win10taskmon 子模块）。
//!
//! 对标原 Python/GTK3 项目 winv 的能力口径（README）：
//! - 后台采集：轮询 X11 CLIPBOARD selection，owner 变更时抓取文本
//!   （UTF8_STRING 家族）与图片（image/png），FNV 去重后落盘；
//! - 历史存储：`~/.local/share/win10taskmon/clipboard/` 下 index.jsonl
//!   （手工 JSON 行，不引 serde）+ blobs/<id>.bin（内容按 hash 存放）；
//! - 面板：Super+V 呼出，点击条目 = 原格式粘回（本模块充当 selection
//!   owner 响应 SelectionRequest，再用 XTest 直连 libXtst 注入 Ctrl+V），
//!   支持固定、删除、搜索、全部清除；
//! - 启停：主程序"选项 → 剪贴板历史"开关分别控制（与任务栏信息窗并列）。
//!
//! 组成：
//! - 本文件（store）：条目类型 + 索引读写 + 裁剪/去重；
//! - [`monitor`]：X11 事件线程（采集 + 热键 + 粘回服务）；
//! - [`panel`]：`clipboard_panel` 独立进程（iced 无边框面板）。

#[cfg(unix)]
pub mod monitor;
/// XTest 键盘注入（对标 Python 版 winv 的 x11.inject_ctrl_v）。
/// dlopen libXtst → XTestFakeKeyEvent 注入 Ctrl+V，绕开 xdotool。
#[cfg(unix)]
pub mod xtest;
/// Windows 外观预览：无 X11 采集线程，仅提供空实现（面板由独立进程手动启动）
#[cfg(windows)]
#[path = "monitor_win.rs"]
pub mod monitor;

pub mod panel;

use crate::i18n::t;
use std::path::PathBuf;

/// 条目类别：文本 / 图片 / 文件（uri-list）/ 链接（单 http URI）——与原版 KIND_LABEL 口径一致
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipKind {
    Text,
    Image,
    File,
    Link,
}

impl ClipKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ClipKind::Text => "Text",
            ClipKind::Image => "Image",
            ClipKind::File => "File",
            ClipKind::Link => "Link",
        }
    }
    fn from_str(s: &str) -> Option<Self> {
        match s {
            "Text" => Some(ClipKind::Text),
            "Image" => Some(ClipKind::Image),
            "File" => Some(ClipKind::File),
            "Link" => Some(ClipKind::Link),
            _ => None,
        }
    }
    /// 原版 kind_label 中文标签
    pub fn label(self) -> &'static str {
        match self {
            ClipKind::Text => t("文本", "Text"),
            ClipKind::Image => t("图片", "Image"),
            ClipKind::File => t("文件", "Files"),
            ClipKind::Link => t("链接", "Links"),
        }
    }
}

/// 一条剪贴板历史
#[derive(Debug, Clone)]
pub struct ClipEntry {
    /// 内容 FNV-1a 64 位 hash 的 16 位小写 hex（也是 blob 文件名）
    pub id: String,
    /// 入库时间（unix 秒）
    pub ts: u64,
    pub kind: ClipKind,
    /// 文本：首行截断 ~120 字符；图片：空
    pub preview: String,
    /// 内容字节数
    pub size: u64,
    pub pinned: bool,
}

/// 非固定条目上限（原版 max_items 默认 50，config 里限 1..=500）
pub const MAX_ENTRIES: usize = 50;
/// 单条文本上限（原版 max_text_bytes 1MB），超限不入库
pub const MAX_TEXT_BYTES: usize = 1024 * 1024;
/// 单条图片上限（原版 max_image_bytes 8MB），超限不入库
pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
/// 连续重复复制合并窗口（原版 merge_ms 80ms）：窗口内同内容不刷新排序
pub const MERGE_MS: u64 = 80;

// ---------------- 路径 ----------------

fn xdg_base() -> PathBuf {
    if let Ok(v) = std::env::var("XDG_DATA_HOME") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/share")
}

/// 历史存储目录（测试经环境变量重定向）
pub fn store_dir() -> PathBuf {
    if let Ok(v) = std::env::var("WIN10TASKMON_CLIPBOARD_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    xdg_base().join("win10taskmon/clipboard")
}

fn blobs_dir() -> PathBuf {
    store_dir().join("blobs")
}

pub fn blob_path(id: &str) -> PathBuf {
    blobs_dir().join(format!("{id}.bin"))
}

pub fn index_path() -> PathBuf {
    store_dir().join("index.jsonl")
}

/// 粘回命令文件（面板 → monitor 线程的通信通道，兼容 fallback）
pub fn paste_cmd_path() -> PathBuf {
    crate::taskbar::runtime_dir().join("clipboard_paste.json")
}

/// 粘回即时通知 socket（Unix datagram，面板点击后直接发包唤醒 monitor，
/// 消除命令文件 120ms 轮询量化延迟；对齐 Python 版单进程即时 set_clipboard）
#[cfg(unix)]
pub fn paste_sock_path() -> PathBuf {
    crate::taskbar::runtime_dir().join("clipboard_paste.sock")
}

// ---------------- JSON 行编解码（手工，不引 serde） ----------------

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn json_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = it.by_ref().take(4).collect();
                if let Ok(n) = u32::from_str_radix(&hex, 16) {
                    // 简化处理：按 UTF-32 直接转 char（覆盖常见 BMP 区）
                    if let Some(ch) = char::from_u32(n) {
                        out.push(ch);
                    }
                }
            }
            _ => out.push('\\'),
        }
    }
    out
}

fn entry_to_json(e: &ClipEntry) -> String {
    format!(
        "{{\"id\":\"{}\",\"ts\":{},\"kind\":\"{}\",\"preview\":\"{}\",\"size\":{},\"pinned\":{}}}",
        e.id,
        e.ts,
        e.kind.as_str(),
        json_escape(&e.preview),
        e.size,
        e.pinned,
    )
}

fn entry_from_json(line: &str) -> Option<ClipEntry> {
    let get_str = |key: &str| -> Option<String> {
        let pat = format!("\"{key}\":\"");
        let i = line.find(&pat)?;
        let rest = &line[i + pat.len()..];
        let mut out = String::new();
        let mut it = rest.chars();
        while let Some(c) = it.next() {
            if c == '\\' {
                out.push('\\');
                if let Some(c2) = it.next() {
                    out.push(c2);
                }
            } else if c == '"' {
                break;
            } else {
                out.push(c);
            }
        }
        Some(out)
    };
    let get_num = |key: &str| -> Option<u64> {
        let pat = format!("\"{key}\":");
        let i = line.find(&pat)?;
        let rest = line[i + pat.len()..].trim_start();
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    };
    let get_bool = |key: &str| -> bool {
        let pat = format!("\"{key}\":");
        line.find(&pat)
            .map(|i| line[i + pat.len()..].trim_start().starts_with("true"))
            .unwrap_or(false)
    };
    let id = get_str("id")?;
    let kind = get_str("kind").as_deref().and_then(ClipKind::from_str)?;
    Some(ClipEntry {
        id,
        ts: get_num("ts").unwrap_or(0),
        kind,
        preview: json_unescape(&get_str("preview").unwrap_or_default()),
        size: get_num("size").unwrap_or(0),
        pinned: get_bool("pinned"),
    })
}

/// 文本预览：截断（超 160 字符加省略号，原版 summarize 口径），
/// 连续空白折叠为单空格（原版 " ".join(text.split()) 口径）
pub fn make_preview(data: &[u8]) -> String {
    let s = String::from_utf8_lossy(data);
    let mut collapsed = String::with_capacity(s.len());
    let mut prev_ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
            }
            prev_ws = true;
        } else {
            collapsed.push(c);
            prev_ws = false;
        }
    }
    let trimmed = collapsed.trim();
    let mut result: String = trimmed.chars().take(160).collect();
    if trimmed.chars().count() > 160 {
        result.push('…');
    }
    result
}

/// 文件/链接预览（原版 summarize 口径）：文件取各 URI basename 逗号连接，
/// 链接取 URI 本体；截断同 160
pub fn make_uri_preview(data: &[u8]) -> String {
    let s = String::from_utf8_lossy(data);
    let uris: Vec<&str> = s
        .lines()
        .map(str::trim)
        .filter(|u| !u.is_empty() && !u.starts_with('#'))
        .collect();
    let names: Vec<String> = uris
        .iter()
        .map(|u| {
            let cleaned = u.trim_start_matches("file://").trim_end_matches(['/', '\\']);
            // 同时兼容 POSIX '/' 与 Windows '\\' 路径分隔符
            cleaned
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or(cleaned)
                .to_string()
        })
        .collect();
    make_preview(names.join(", ").as_bytes())
}

/// 判定 uri-list 的类别：单条 http(s)/www URI → 链接，否则文件（原版口径）
pub fn classify_uri_list(data: &[u8]) -> ClipKind {
    let s = String::from_utf8_lossy(data);
    let uris: Vec<&str> = s
        .lines()
        .map(str::trim)
        .filter(|u| !u.is_empty() && !u.starts_with('#'))
        .collect();
    if uris.len() == 1 {
        let u = uris[0].to_lowercase();
        if u.starts_with("http://") || u.starts_with("https://") || u.starts_with("www.") {
            return ClipKind::Link;
        }
    }
    ClipKind::File
}

// ---------------- 存储操作 ----------------

/// 内容入库（原版 store.add 语义）：
/// - 相同 hash 已存在于历史 → 不重复插入，仅把该条移到最前（刷新 last_at，
///   allow_reorder 口径）；固定条目保留固定标记；
/// - 新内容 → 插入最前 + 落 blob + 裁剪。
///
/// merge_ms 合并窗口（同内容 80ms 内重复复制）由调用方 monitor 判定后跳过。
pub fn save_entry(kind: ClipKind, data: &[u8], entries: &mut Vec<ClipEntry>) -> bool {
    if data.is_empty() {
        return false;
    }
    // 原版容量上限：文本/文件/链接 1MB，图片 8MB，超限不入库
    let cap = match kind {
        ClipKind::Image => MAX_IMAGE_BYTES,
        _ => MAX_TEXT_BYTES,
    };
    if data.len() > cap {
        return false;
    }
    // 非 UTF-8 文本类内容不入库，避免乱码
    if matches!(kind, ClipKind::Text | ClipKind::File | ClipKind::Link)
        && std::str::from_utf8(data).is_err()
    {
        return false;
    }
    let id = format!("{:016x}", fnv1a(data));
    // 历史中已存在（含固定条目）→ 移到最前，不新增
    if let Some(pos) = entries.iter().position(|e| e.id == id) {
        let mut e = entries.remove(pos);
        e.ts = unix_now();
        entries.insert(0, e);
        let _ = write_index(entries);
        return false;
    }
    let entry = ClipEntry {
        id: id.clone(),
        ts: unix_now(),
        kind,
        preview: match kind {
            ClipKind::Text => make_preview(data),
            ClipKind::Image => String::new(),
            ClipKind::File => make_uri_preview(data),
            ClipKind::Link => make_preview(data),
        },
        size: data.len() as u64,
        pinned: false,
    };
    entries.insert(0, entry);
    // 落 blob（同 hash 内容已存在则跳过写盘）
    if !blob_path(&id).exists() {
        let _ = std::fs::create_dir_all(blobs_dir());
        let _ = std::fs::write(blob_path(&id), data);
    }
    trim_entries(entries);
    let _ = write_index(entries);
    true
}

/// 裁剪：保留全部固定条目 + 最新 MAX_ENTRIES 条未固定；删除被裁者的孤儿 blob
fn trim_entries(entries: &mut Vec<ClipEntry>) {
    let limit = crate::config::Config::load().clipboard_max_items as usize;
    let mut unpinned = 0usize;
    let mut keep = Vec::with_capacity(entries.len());
    let mut removed_ids = Vec::new();
    for e in entries.drain(..) {
        if e.pinned || unpinned < limit {
            if !e.pinned {
                unpinned += 1;
            }
            keep.push(e);
        } else {
            removed_ids.push(e.id);
        }
    }
    for id in removed_ids {
        // blob 可能仍被某个固定条目引用（同 hash），只在无引用时删除
        if !keep.iter().any(|e| e.id == id) {
            let _ = std::fs::remove_file(blob_path(&id));
        }
    }
    *entries = keep;
}

/// 读全部条目（按索引序：最新在前）
pub fn load_entries() -> Vec<ClipEntry> {
    let mut entries: Vec<ClipEntry> = match std::fs::read_to_string(index_path()) {
        Ok(text) => text.lines().filter_map(entry_from_json).collect(),
        Err(_) => return Vec::new(),
    };
    // 原版 auto_clear_minutes：自动清除超时未固定条目（固定条目不受影响）
    let cfg = crate::config::Config::load();
    if cfg.clipboard_auto_clear_minutes > 0 {
        let cutoff = unix_now().saturating_sub(cfg.clipboard_auto_clear_minutes as u64 * 60);
        let before = entries.len();
        entries.retain(|e| e.pinned || e.ts >= cutoff);
        if entries.len() != before {
            let _ = write_index(&entries);
        }
    }
    entries
}

/// 启动策略：clear_on_reboot / 仅本次会话（persist=false） / 隐私模式 → 清空未固定历史
pub fn apply_startup_policy() {
    let cfg = crate::config::Config::load();
    if cfg.clipboard_clear_on_reboot || !cfg.clipboard_persist || cfg.clipboard_privacy {
        clear_unpinned();
    }
}

/// 原子写回索引（临时文件 + rename，避免半行损坏）
pub fn write_index(entries: &[ClipEntry]) -> std::io::Result<()> {
    let dir = store_dir();
    std::fs::create_dir_all(&dir)?;
    let mut text = String::with_capacity(entries.len() * 96);
    for e in entries {
        text.push_str(&entry_to_json(e));
        text.push('\n');
    }
    let tmp = dir.join(".index.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, index_path())
}

/// 切换固定状态
pub fn toggle_pinned(id: &str) {
    let mut entries = load_entries();
    if let Some(e) = entries.iter_mut().find(|e| e.id == id) {
        e.pinned = !e.pinned;
    }
    let _ = write_index(&entries);
}

/// 删除条目（blob 仅在无同 hash 引用时删除）
pub fn delete_entry(id: &str) {
    let mut entries = load_entries();
    entries.retain(|e| e.id != id);
    let _ = write_index(&entries);
    if !entries.iter().any(|e| e.id == id) {
        let _ = std::fs::remove_file(blob_path(id));
    }
}

/// 全部清除（保留固定条目，与 Win10 剪贴板口径一致）
pub fn clear_unpinned() {
    let mut entries = load_entries();
    let removed: Vec<String> = entries.iter().filter(|e| !e.pinned).map(|e| e.id.clone()).collect();
    entries.retain(|e| e.pinned);
    let _ = write_index(&entries);
    for id in removed {
        if !entries.iter().any(|e| e.id == id) {
            let _ = std::fs::remove_file(blob_path(&id));
        }
    }
}

/// 读条目内容（粘回时用）
pub fn read_blob(id: &str) -> Option<Vec<u8>> {
    std::fs::read(blob_path(id)).ok()
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// FNV-1a 64 位（去重口径；比引 crc/sm3 crate 轻）
pub fn fnv1a(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// 供面板/monitor 查找的可执行文件名（与 taskbar_panel 同目录约定）
pub fn panel_exe_names() -> [&'static str; 2] {
    ["clipboard_panel", "win10taskmon-clipboard-panel"]
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // ---- keycode_of_index 回归（Super+V 热键失效根因）----

    #[test]
    fn test_keycode_of_index_standard_v() {        // 本机实测：min=8，per_keycode=7，'v' 在扁平索引 331 → 键码 55。
        // 旧写法 (i as u8)/per 在 i=331 时截断为 75/7=10 → 错误键码 18
        assert_eq!(
            crate::clipboard::monitor::keycode_of_index(8, 331, 7),
            55,
            "索引 331 必须算出键码 55（'v'），不得因 u8 截断变成 18"
        );
    }

    #[test]
    fn test_keycode_of_index_basic_and_zero_per() {
        assert_eq!(crate::clipboard::monitor::keycode_of_index(8, 0, 7), 8);
        assert_eq!(crate::clipboard::monitor::keycode_of_index(8, 7, 7), 9);
        assert_eq!(crate::clipboard::monitor::keycode_of_index(8, 14, 7), 10);
        // per_keycode=0 防除零（按 per=1 处理，不 panic）
        assert_eq!(crate::clipboard::monitor::keycode_of_index(8, 100, 0), 108);
    }

    fn fresh_dir(tag: &str) -> PathBuf {
        // env 是进程级全局，并行测试会互相干扰 → 整个测试生命周期持锁
        let d = std::env::temp_dir().join(format!(
            "w10tm-clip-test-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::env::set_var("WIN10TASKMON_CLIPBOARD_DIR", &d);
        d
    }

    #[test]
    fn test_json_roundtrip() {
        let e = ClipEntry {
            id: "abcd1234abcd1234".into(),
            ts: 1700000000,
            kind: ClipKind::Text,
            preview: "带\"引号\"与\\反斜杠\n换行\t制表".into(),
            size: 42,
            pinned: true,
        };
        let line = entry_to_json(&e);
        assert!(!line.contains('\n') || line.ends_with('\n'));
        let back = entry_from_json(line.trim()).unwrap();
        assert_eq!(back.id, e.id);
        assert_eq!(back.ts, e.ts);
        assert_eq!(back.kind, e.kind);
        assert_eq!(back.preview, e.preview);
        assert_eq!(back.size, e.size);
        assert!(back.pinned);
    }

    #[test]
    fn test_save_dedupe_and_order() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("dedupe");
        let mut entries = Vec::new();
        assert!(save_entry(ClipKind::Text, b"hello world", &mut entries));
        // 同内容重复 → 去重，不新增
        assert!(!save_entry(ClipKind::Text, b"hello world", &mut entries));
        assert_eq!(entries.len(), 1);
        // 新内容插到最前
        assert!(save_entry(ClipKind::Text, b"second", &mut entries));
        assert_eq!(entries[0].preview, "second");
        // 空内容拒绝
        assert!(!save_entry(ClipKind::Text, b"", &mut entries));
        // 重载一致
        let reloaded = load_entries();
        assert_eq!(reloaded.len(), 2);
        assert_eq!(reloaded[0].preview, "second");
    }

    #[test]
    fn test_trim_keeps_pinned() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("trim");
        let mut entries = Vec::new();
        for i in 0..(MAX_ENTRIES + 10) {
            save_entry(ClipKind::Text, format!("content-{i}").as_bytes(), &mut entries);
        }
        assert_eq!(entries.len(), MAX_ENTRIES);
        assert_eq!(entries[0].preview, format!("content-{}", MAX_ENTRIES + 9));
        // 固定条目不被裁剪
        let pin_id = entries[0].id.clone();
        toggle_pinned(&pin_id);
        let mut entries2 = load_entries();
        for i in 0..(MAX_ENTRIES + 10) {
            save_entry(ClipKind::Text, format!("more-{i}").as_bytes(), &mut entries2);
        }
        assert!(entries2.iter().any(|e| e.id == pin_id && e.pinned));
        // 删除与清空
        delete_entry(&pin_id);
        assert!(!load_entries().iter().any(|e| e.id == pin_id));
        clear_unpinned();
        assert!(load_entries().is_empty());
    }

    #[test]
    fn test_preview_multiline_and_cjk() {
        let _g = TEST_LOCK.lock().unwrap();
        // 原版 summarize 口径：全空白折叠为单空格
        let p = make_preview("第一行\n第二行  更多   空格".as_bytes());
        assert_eq!(p, "第一行 第二行 更多 空格");
        let long: String = "字".repeat(200);
        let p2 = make_preview(long.as_bytes());
        assert_eq!(p2.chars().count(), 161);
        assert!(p2.ends_with('…'));
    }

    #[test]
    fn test_uri_preview_and_classify() {
        let _g = TEST_LOCK.lock().unwrap();
        // 文件：basename 逗号连接
        let files = "file:///home/u/report.docx\nfile:///tmp/图.png".as_bytes();
        let p = make_uri_preview(files);
        assert_eq!(p, "report.docx, 图.png");
        // 链接判定：单条 http(s)/www → Link，多条/其他 scheme → File
        assert_eq!(classify_uri_list(b"https://example.com/a"), ClipKind::Link);
        assert_eq!(classify_uri_list(b"http://e.com"), ClipKind::Link);
        assert_eq!(classify_uri_list(b"www.example.com"), ClipKind::Link);
        assert_eq!(classify_uri_list(b"file:///tmp/a"), ClipKind::File);
        assert_eq!(classify_uri_list(b"mailto:a@b.c"), ClipKind::File);
        let two = b"https://e.com\nhttps://f.com";
        assert_eq!(classify_uri_list(two), ClipKind::File);
    }

    #[test]
    fn test_reorder_existing_to_front() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("reorder");
        let mut entries = Vec::new();
        save_entry(ClipKind::Text, b"alpha", &mut entries);
        save_entry(ClipKind::Text, b"beta", &mut entries);
        save_entry(ClipKind::Text, b"gamma", &mut entries);
        assert_eq!(entries[0].preview, "gamma");
        // 重新复制 alpha → 移到最前，不新增（原版 allow_reorder 口径）
        assert!(!save_entry(ClipKind::Text, b"alpha", &mut entries));
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].preview, "alpha");
        // 磁盘一致
        let reloaded = load_entries();
        assert_eq!(reloaded[0].preview, "alpha");
    }

    #[test]
    fn test_size_caps() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("caps");
        let mut entries = Vec::new();
        let big_text = vec![b'a'; MAX_TEXT_BYTES + 1];
        assert!(!save_entry(ClipKind::Text, &big_text, &mut entries));
        let big_img = vec![0u8; MAX_IMAGE_BYTES + 1];
        assert!(!save_entry(ClipKind::Image, &big_img, &mut entries));
        assert!(entries.is_empty());
        // 上限内正常入库
        let ok_img = vec![0u8; MAX_IMAGE_BYTES];
        assert!(save_entry(ClipKind::Image, &ok_img, &mut entries));
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn test_blob_roundtrip_and_missing() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("blob");
        let mut entries = Vec::new();
        let data = "剪贴板内容-中文与emoji🦀".as_bytes();
        assert!(save_entry(ClipKind::Text, data, &mut entries));
        let id = entries[0].id.clone();
        // blob 可按 id 读回且字节一致（粘回口径）
        assert_eq!(read_blob(&id).as_deref(), Some(data));
        // 不存在的 id → None
        assert_eq!(read_blob("0000000000000000"), None);
    }

    #[test]
    fn test_clear_unpinned_keeps_pinned_and_blobs() {
        let _g = TEST_LOCK.lock().unwrap();
        fresh_dir("clear");
        let mut entries = Vec::new();
        save_entry(ClipKind::Text, b"keep-me", &mut entries);
        save_entry(ClipKind::Text, b"drop-a", &mut entries);
        save_entry(ClipKind::Text, b"drop-b", &mut entries);
        assert_eq!(entries.len(), 3);
        // 顺序为最新在前：[drop-b, drop-a, keep-me]；固定 drop-b，
        // 清空后应只剩它，且其 blob 保留、被清者 blob 删除
        toggle_pinned(&entries[0].id);
        let pinned_id = entries[0].id.clone();
        let dropped_id = entries[1].id.clone();
        clear_unpinned();
        let after = load_entries();
        assert_eq!(after.len(), 1, "清空后只留固定条目");
        assert_eq!(after[0].id, pinned_id);
        assert!(after[0].pinned);
        assert!(read_blob(&pinned_id).is_some());
        assert!(read_blob(&dropped_id).is_none(), "被清条目的 blob 应删除");
    }
}
