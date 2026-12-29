//! 系统托盘图标（StatusNotifierItem / SNI，Win10 任务管理器托盘图标等价物）。
//!
//! UKUI / KDE / GNOME 等现代桌面用 D-Bus `org.kde.StatusNotifierItem` 协议
//! 渲染通知区域图标（无 XEmbed 托盘时唯一可用方式）。本模块在独立于 iced 的
//! 后台线程里实现最小 SNI 服务端，**零新依赖**（直接读写 D-Bus 会话总线
//! Unix socket + 手写线协议编解码），提供：
//! - 图标：**自绘 12×13 点阵槽 ARGB32 位图**（`IconPixmap`），填充高度与颜色随 CPU
//!   占用变化（低蓝 `#57C0FF` / 中黄 `#B87700` / 高红 `#DA4453`，几何逐像素对标真机 Win10 托盘图标）
//! - 悬浮提示：CPU / 内存占用
//! - 单击激活：`Activate` / `SecondaryActivate` 唤起并置前主窗口
//!
//! # 两个关键协议约束（依据 UKUI 宿主一手源码）
//!
//! 1. **必须把 `IconName` 置空**。UKUI `status-notifier-item.cpp` 的 `loadIcon()`
//!    在 `iconName` 非空且主题命中时直接 `return`，**根本不会去读 `IconPixmap`**；
//!    Plasma 自 BUG 418996 起同样"prefer IconName over IconPixmap"。
//!    故本实现只送 `IconPixmap`。
//! 2. **刷新靠 `NewIcon` 信号**。UKUI 把 `NewIcon`/`NewToolTip` 等连接到 `refresh()`，
//!    收到后重新 `GetAll` 拉取全部属性。因此负载变化时发一个 `NewIcon` 信号即可，
//!    无需自行实现增量推送。
//!
//! 若会话总线不可用（如无头环境），后台线程静默退出，不影响主程序。

use crate::tformat;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;

use crate::dbus_wire::{encode_prop_value, encode_props, PropValue};
use crate::tray_icon::render_cpu_icons;

static TRAY_RUNNING: AtomicBool = AtomicBool::new(false);
static TRAY_STOP: AtomicBool = AtomicBool::new(false);

/// 当前整机 CPU 占用（百分比 × 100 的定点整数，避免 f32 原子操作）。
///
/// 由主程序采样循环更新，托盘线程读取以渲染图标。
static CPU_PERCENT_X100: AtomicU32 = AtomicU32::new(0);

/// 当前内存占用（百分比 × 100 的定点整数），用于悬浮提示。
static MEM_PERCENT_X100: AtomicU32 = AtomicU32::new(0);

/// 业务名（SNI well-known bus name 后缀）
const SNI_ID: &str = "win10taskmon";
/// 主窗口标题（用于点击托盘时定位并激活，与 App 窗口标题一致；
/// 超级用户模式含 [超级用户] 后缀，须与窗口标题同步）
fn main_window_title() -> String {
    crate::ui::window_title_text()
}
/// SNI 对象路径
const SNI_PATH: &str = "/StatusNotifierItem";
/// SNI 接口名
const SNI_IFACE: &str = "org.kde.StatusNotifierItem";

/// 更新托盘图标所依据的 CPU 占用（0~100）。
///
/// 主程序每次采样后调用；托盘线程据此重绘图标并发出 `NewIcon` 信号。
pub fn update_cpu_percent(percent: f32) {
    let p = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    CPU_PERCENT_X100.store((p * 100.0) as u32, Ordering::Relaxed);
}

/// 更新悬浮提示所依据的内存占用（0~100）。
pub fn update_mem_percent(percent: f32) {
    let p = if percent.is_finite() { percent.clamp(0.0, 100.0) } else { 0.0 };
    MEM_PERCENT_X100.store((p * 100.0) as u32, Ordering::Relaxed);
}

/// 读取当前记录的 CPU 占用（0~100）。
fn cpu_percent() -> f32 {
    CPU_PERCENT_X100.load(Ordering::Relaxed) as f32 / 100.0
}

/// 读取当前记录的内存占用（0~100）。
fn mem_percent() -> f32 {
    MEM_PERCENT_X100.load(Ordering::Relaxed) as f32 / 100.0
}

/// 当前活动连接的 socket 句柄（供 `stop()` 关闭以唤醒阻塞读）。
static TRAY_SOCKET: Mutex<Option<UnixStream>> = Mutex::new(None);

/// 启动托盘后台线程（幂等）。失败静默，不影响主程序。
pub fn start() {
    if TRAY_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    TRAY_STOP.store(false, Ordering::Release);
    let _ = std::thread::Builder::new()
        .name("sni-tray".into())
        .spawn(|| {
            // 会话总线可能短暂重启/断开：断线后退避重连，维持托盘图标
            while !TRAY_STOP.load(Ordering::Acquire) {
                if let Err(e) = run_sni() {
                    let _ = e;
                    std::thread::sleep(std::time::Duration::from_millis(800));
                }
            }
            TRAY_RUNNING.store(false, Ordering::Release);
        });
}

/// 托盘服务当前是否在运行。
///
/// 供「选项 → 系统托盘图标」开关同步状态与测试断言使用。
pub fn is_running() -> bool {
    TRAY_RUNNING.load(Ordering::Acquire)
}

/// 停止托盘线程。
///
/// 关闭活动 socket 以唤醒阻塞中的 `read_message`，使线程立即退出；
/// 之后可再次调用 [`start()`] 重新启用（对应「选项 → 系统托盘图标」开关）。
pub fn stop() {
    TRAY_STOP.store(true, Ordering::Release);
    // 关闭 socket：阻塞中的读会返回 EOF，线程随即退出
    if let Ok(mut guard) = TRAY_SOCKET.lock() {
        if let Some(s) = guard.take() {
            let _ = s.shutdown(std::net::Shutdown::Both);
        }
    }
}

// ---------------- D-Bus 线协议编解码 ----------------

const DBUS_METHOD_CALL: u8 = 1;
const DBUS_METHOD_RETURN: u8 = 2;
const DBUS_ERROR: u8 = 3;
/// D-Bus 信号消息类型
const DBUS_SIGNAL: u8 = 4;

fn pad_len(len: usize, align: usize) -> usize {
    let rem = len % align;
    if rem != 0 { align - rem } else { 0 }
}

fn pad_to(buf: &mut Vec<u8>, align: usize) {
    let n = pad_len(buf.len(), align);
    if n != 0 {
        buf.resize(buf.len() + n, 0);
    }
}

fn dbus_string(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(4 + b.len() + 1);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b);
    out.push(0);
    out
}

fn dbus_signature(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(1 + b.len() + 1);
    out.push(b.len() as u8);
    out.extend_from_slice(b);
    out.push(0);
    out
}

/// 类型对齐字节数（D-Bus 规范，相对整个消息起始的绝对偏移）
fn type_align(sig: &str) -> usize {
    match sig.as_bytes().first().copied() {
        Some(b'y' | b'b') => 1,
        Some(b'n' | b'q') => 2,
        Some(b'i' | b'u' | b'f' | b's' | b'o') => 4,
        Some(b'x' | b't' | b'd') => 8,
        Some(b'g') => 1,
        Some(b'a') => 4,
        Some(b'(' | b'{') => 8,
        Some(b'v') => 1,
        _ => 1,
    }
}

/// 编码一个 VARIANT（签名 + 对齐后的值）。
/// `base` 为 variant 起始相对所在 8 字节对齐段（消息或 body）起点的偏移；
/// 由于消息头固定 16 字节且 header 补齐到 8，body 起点亦为 8 的倍数，
/// 故相对偏移对齐与相对消息起始的绝对偏移对齐等价。
fn dbus_variant(sig: &str, val: &[u8], base: usize) -> Vec<u8> {
    let mut out = dbus_signature(sig);
    let rem = (base + out.len()) % type_align(sig);
    if rem != 0 {
        out.resize(out.len() + type_align(sig) - rem, 0);
    }
    out.extend_from_slice(val);
    out
}

fn dbus_u32(v: u32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

/// 编码消息头字段数组（a(yv)），每个 field 为 struct(yv) 对齐 8。
/// `fields`: (field_code, variant_signature, variant_value)
fn dbus_fields(fields: &[(u8, &str, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (code, sig, val) in fields {
        pad_to(&mut out, 8);
        out.push(*code);
        // variant 起始相对 fields 段起点 = out.len()，加 16（固定头）后仍是 8 的倍数对齐基准
        let variant = dbus_variant(sig, val, 16 + out.len());
        out.extend_from_slice(&variant);
    }
    out
}

/// 组装完整 D-Bus 消息（header 补齐到 8 字节对齐后接 body）
fn dbus_message(
    msg_type: u8,
    serial: u32,
    fields: &[(u8, &str, Vec<u8>)],
    body: &[u8],
) -> Vec<u8> {
    let f = dbus_fields(fields);
    let mut out = Vec::with_capacity(16 + f.len() + 8 + body.len());
    out.push(b'l');
    out.push(msg_type);
    out.push(0);
    out.push(1);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&serial.to_le_bytes());
    out.extend_from_slice(&(f.len() as u32).to_le_bytes());
    out.extend_from_slice(&f);
    pad_to(&mut out, 8);
    out.extend_from_slice(body);
    out
}

/// 从 body 起始偏移解析 D-Bus STRING（u32 长度 + UTF-8 + NUL）
fn parse_string(body: &[u8], pos: &mut usize) -> Option<String> {
    let aligned = (*pos + 3) & !3;
    if aligned + 4 > body.len() {
        return None;
    }
    *pos = aligned;
    let len = u32::from_le_bytes(body[*pos..*pos + 4].try_into().ok()?) as usize;
    *pos += 4;
    if *pos + len + 1 > body.len() {
        return None;
    }
    let s = std::str::from_utf8(&body[*pos..*pos + len]).ok()?.to_string();
    *pos += len + 1;
    Some(s)
}

struct Incoming {
    msg_type: u8,
    serial: u32,
    path: String,
    interface: String,
    member: String,
    sender: String,
    signature: String,
    reply_serial: Option<u32>,
    body: Vec<u8>,
}

/// 读取并解析一帧 D-Bus 消息
fn read_message(stream: &mut UnixStream) -> std::io::Result<Option<Incoming>> {
    let mut hdr = [0u8; 16];
    match stream.read_exact(&mut hdr) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let body_len = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
    let serial = u32::from_le_bytes(hdr[8..12].try_into().unwrap());
    let fields_len = u32::from_le_bytes(hdr[12..16].try_into().unwrap()) as usize;
    let mut fields = vec![0u8; fields_len];
    stream.read_exact(&mut fields)?;
    let pad = (8 - ((16 + fields_len) % 8)) % 8;
    if pad > 0 {
        let mut sink = vec![0u8; pad];
        stream.read_exact(&mut sink)?;
    }
    let mut body = vec![0u8; body_len];
    stream.read_exact(&mut body)?;

    // 解析 header fields 数组 a(yv)
    let mut msg = Incoming {
        msg_type: hdr[1],
        serial,
        path: String::new(),
        interface: String::new(),
        member: String::new(),
        sender: String::new(),
        signature: String::new(),
        reply_serial: None,
        body,
    };
    let mut pos = 0usize;
    while pos < fields.len() {
        pos = (pos + 7) & !7; // struct(yv) 对齐 8
        if pos >= fields.len() {
            break;
        }
        let code = fields[pos];
        pos += 1;
        // variant signature 'g'
        if pos + 1 > fields.len() {
            break;
        }
        let glen = fields[pos] as usize;
        if pos + 1 + glen + 1 > fields.len() {
            break;
        }
        let sig = String::from_utf8_lossy(&fields[pos + 1..pos + 1 + glen]).to_string();
        pos += 1 + glen + 1; // + NUL
        pos += pad_len(pos, type_align(&sig));
        // 所有分支都必须推进 pos，否则后续字段解析会错位
        match (code, sig.as_str()) {
            (1, "o") | (1, "s") => msg.path = parse_string(&fields, &mut pos).unwrap_or_default(),
            (2, "s") => msg.interface = parse_string(&fields, &mut pos).unwrap_or_default(),
            (3, "s") => msg.member = parse_string(&fields, &mut pos).unwrap_or_default(),
            // 字段 6 = DESTINATION（发给我们），字段 7 = SENDER（对端）
            (6, "s") => { let _ = parse_string(&fields, &mut pos); }
            (7, "s") => msg.sender = parse_string(&fields, &mut pos).unwrap_or_default(),
            (4, "s") => { let _ = parse_string(&fields, &mut pos); }
            (8, "g") => {
                if pos < fields.len() {
                    let l = fields[pos] as usize;
                    if pos + 1 + l <= fields.len() {
                        msg.signature =
                            String::from_utf8_lossy(&fields[pos + 1..pos + 1 + l]).to_string();
                    }
                    pos += 1 + l + 1; // + NUL
                }
            }
            (5, "u") if pos + 4 <= fields.len() => {
                msg.reply_serial =
                    Some(u32::from_le_bytes(fields[pos..pos + 4].try_into().unwrap()));
                pos += 4;
            }
            _ => {
                // 未知字段：按 variant 值类型跳过，保持 pos 对齐
                if sig == "s" || sig == "o" {
                    let _ = parse_string(&fields, &mut pos);
                    continue;
                }
                let skip = match sig.as_bytes().first() {
                    Some(b'y' | b'b') => 1,
                    Some(b'n' | b'q') => 2,
                    Some(b'i' | b'u' | b'f') => 4,
                    Some(b'x' | b't' | b'd') => 8,
                    _ => 0,
                };
                pos = (pos + skip).min(fields.len());
            }
        }
    }
    Ok(Some(msg))
}

/// 构造 METHOD_RETURN 回复
fn reply_ok(
    req: &Incoming,
    serial: u32,
    body: &[u8],
    signature: &str,
) -> Vec<u8> {
    // 字段 5 = REPLY_SERIAL：必须回填**请求消息的序列号**，
    // 即 D-Bus 固定头 bytes 8..12（req.serial），**不是** header field 5
    // （field 5 只出现在 METHOD_RETURN/ERROR 里，METHOD_CALL 请求没有它）。
    // 取错会导致带 body 的回复被 daemon 直接断连。
    let mut fields: Vec<(u8, &str, Vec<u8>)> = vec![(5, "u", dbus_u32(req.serial))];
    if !signature.is_empty() {
        fields.push((8, "g", dbus_signature(signature)));
    }
    if !req.sender.is_empty() {
        // 字段 6 = DESTINATION，回复发给请求方的 sender
        fields.push((6, "s", dbus_string(&req.sender)));
    }
    dbus_message(DBUS_METHOD_RETURN, serial, &fields, body)
}

/// 构造 ERROR 回复
fn reply_error(req: &Incoming, serial: u32, err_name: &str, msg: &str) -> Vec<u8> {
    let mut fields: Vec<(u8, &str, Vec<u8>)> = vec![
        (4, "s", dbus_string(err_name)),
        (5, "u", dbus_u32(req.serial)),
        (8, "g", dbus_signature("s")),
    ];
    if !req.sender.is_empty() {
        fields.push((6, "s", dbus_string(&req.sender)));
    }
    dbus_message(DBUS_ERROR, serial, &fields, &dbus_string(msg))
}

// ---------------- SNI 图标与属性 ----------------

/// 构造当前应公开的 SNI 属性集合。
///
/// `IconName` **故意置空**：UKUI / Plasma 的 `loadIcon()` 在 IconName 非空且
/// 主题命中时直接返回，不会读取 `IconPixmap`，动态柱状图会被静默忽略。
fn current_props() -> Vec<(String, PropValue)> {
    let icons = render_cpu_icons(cpu_percent());
    vec![
        ("Category".into(), PropValue::Str("System".into())),
        ("Id".into(), PropValue::Str(SNI_ID.into())),
        // 实时 CPU / 内存写进 Title：UKUI 等只读 Title 的托盘宿主悬停时能显示负载。
        ("Title".into(), PropValue::Str(title_text())),
        ("Status".into(), PropValue::Str("Active".into())),
        // 置空：强制宿主使用 IconPixmap 位图
        ("IconName".into(), PropValue::Str(String::new())),
        ("IconPixmap".into(), PropValue::IconPixmap(icons.clone())),
        // ToolTip 文本字段留空：部分宿主（Plasma/AppIndicator）会同时显示
        // Title 与 ToolTip 文本，若两者都带负载信息会导致悬停提示重复两遍。
        // 只由 Title 承载动态文本，保证各宿主最多显示一次。
        (
            "ToolTip".into(),
            PropValue::ToolTip {
                icon_name: String::new(),
                icons: Vec::new(),
                title: String::new(),
                description: String::new(),
            },
        ),
        // 供宿主在主题查不到图标时补充搜索路径（本项目图标为内嵌位图，无需目录）
        ("IconThemePath".into(), PropValue::Str(String::new())),
        ("ItemIsMenu".into(), PropValue::Bool(false)),
        ("Menu".into(), PropValue::Path("/".into())),
    ]
}

/// 托盘悬浮文本（写入 Title）：对齐 Win10 任务管理器托盘口径 ——
/// 不含软件名、CPU / 内存各占一行。
/// UKUI 托盘只渲染 Title，因此负载信息必须放在 Title 而非 ToolTip。
fn title_text() -> String {
    let cpu = cpu_percent();
    let mem = mem_percent();
    tformat!(
        "CPU: {cpu:.0}%\n内存: {mem:.0}%",
        "CPU: {cpu:.0}%\nMemory: {mem:.0}%"
    )
}

/// 按属性名取当前值。
fn prop_by_name(name: &str) -> Option<PropValue> {
    current_props()
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

/// SNI Introspection XML
const INTROSPECT_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.DBus.Introspectable"><method name="Introspect"><arg name="xml" type="s" direction="out"/></method></interface>
  <interface name="org.freedesktop.DBus.Peer"><method name="Ping"/><method name="GetMachineId"><arg name="machine_uuid" type="s" direction="out"/></method></interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get"><arg name="interface_name" type="s" direction="in"/><arg name="property_name" type="s" direction="in"/><arg name="value" type="v" direction="out"/></method>
    <method name="GetAll"><arg name="interface_name" type="s" direction="in"/><arg name="properties" type="a{sv}" direction="out"/></method>
    <method name="Set"><arg name="interface_name" type="s" direction="in"/><arg name="property_name" type="s" direction="in"/><arg name="value" type="v" direction="in"/></method>
    <signal name="PropertiesChanged"><arg name="interface_name" type="s"/><arg name="changed_properties" type="a{sv}"/><arg name="invalidated_properties" type="as"/></signal>
  </interface>
  <interface name="org.kde.StatusNotifierItem">
    <property name="Category" type="s" access="read"/>
    <property name="Id" type="s" access="read"/>
    <property name="Title" type="s" access="read"/>
    <property name="Status" type="s" access="read"/>
    <property name="IconName" type="s" access="read"/>
    <property name="IconPixmap" type="a(iiay)" access="read"/>
    <property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
    <property name="IconThemePath" type="s" access="read"/>
    <property name="ItemIsMenu" type="b" access="read"/>
    <property name="Menu" type="o" access="read"/>
    <method name="Activate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="SecondaryActivate"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <method name="ContextMenu"><arg name="x" type="i" direction="in"/><arg name="y" type="i" direction="in"/></method>
    <signal name="NewIcon"/>
    <signal name="NewToolTip"/>
    <signal name="NewStatus"><arg name="status" type="s"/></signal>
  </interface>
</node>"#;

// ---------------- 会话总线连接与 SNI 注册 ----------------

fn session_bus_addr() -> Option<String> {
    let addr = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok()?;
    addr.strip_prefix("unix:path=")
        .map(|s| s.to_string())
        .or_else(|| addr.strip_prefix("unix:").map(|s| s.to_string()))
}

fn sasl_auth(stream: &mut UnixStream) -> std::io::Result<()> {
    // D-Bus SASL EXTERNAL 的授权身份是 UID 十进制字符串（如 "1000"）的十六进制，
    // 不是 UID 数值本身的十六进制；例如 1000 → "31303030"，而非 "3E8"
    let uid = unsafe { libc::getuid() };
    let hex: String = uid.to_string().as_bytes().iter().map(|b| format!("{b:02X}")).collect();
    stream.write_all(format!("\0AUTH EXTERNAL {hex}\r\n").as_bytes())?;
    stream.flush()?;
    let mut resp = [0u8; 128];
    let n = stream.read(&mut resp)?;
    if !resp[..n].starts_with(b"OK ") {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "SASL EXTERNAL rejected",
        ));
    }
    stream.write_all(b"BEGIN\r\n")?;
    stream.flush()?;
    Ok(())
}

/// 发送 hello（该 daemon 要求带 SENDER 字段），返回唯一 bus name
fn dbus_hello(stream: &mut UnixStream, serial: &mut u32) -> std::io::Result<String> {
    *serial += 1;
    let fields = vec![
        (1, "o", dbus_string("/org/freedesktop/DBus")),
        (6, "s", dbus_string("org.freedesktop.DBus")),
        (2, "s", dbus_string("org.freedesktop.DBus")),
        (3, "s", dbus_string("Hello")),
    ];
    let msg = dbus_message(DBUS_METHOD_CALL, *serial, &fields, &[]);
    stream.write_all(&msg)?;
    stream.flush()?;
    let resp = read_message(stream)?.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "Hello no reply")
    })?;
    let mut pos = 0;
    parse_string(&resp.body, &mut pos)
        .filter(|s| s.starts_with(':'))
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "Hello bad reply"))
}

#[allow(clippy::too_many_arguments)]
fn dbus_call(
    stream: &mut UnixStream,
    serial: &mut u32,
    dest: &str,
    path: &str,
    interface: &str,
    member: &str,
    signature: &str,
    body: &[u8],
) -> std::io::Result<()> {
    *serial += 1;
    // 客户端发送消息无需填 SENDER（由 daemon 自动补）；
    // 字段 6 = DESTINATION 指向目标服务
    let mut fields = vec![
        (1, "o", dbus_string(path)),
        (2, "s", dbus_string(interface)),
        (3, "s", dbus_string(member)),
        (6, "s", dbus_string(dest)),
    ];
    if !signature.is_empty() {
        fields.push((8, "g", dbus_signature(signature)));
    }
    let msg = dbus_message(DBUS_METHOD_CALL, *serial, &fields, body);
    stream.write_all(&msg)?;
    stream.flush()?;
    Ok(())
}

/// 单击托盘时激活主窗口（通过 X11 找到标题匹配窗口并 map/raise/activate）
fn activate_main_window() {
    let Ok((conn, screen_idx)) = x11rb::connect(None) else {
        return;
    };
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{ConnectionExt, AtomEnum, ConfigureWindowAux, StackMode, EventMask};
    let screen = &conn.setup().roots[screen_idx];
    let root = screen.root;
    let a_name = conn
        .intern_atom(false, b"_NET_WM_NAME")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);
    let a_utf8 = conn
        .intern_atom(false, b"UTF8_STRING")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);
    let a_active = conn
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom);
    let Some(tree) = conn
        .query_tree(root)
        .ok()
        .and_then(|c| c.reply().ok())
    else {
        return;
    };
    for win in tree.children {
        let title = (|| -> Option<String> {
            let prop = conn
                .get_property(false, win, a_name?, AtomEnum::ANY, 0, 1024)
                .ok()?
                .reply()
                .ok()?;
            if prop.value.is_empty() {
                return None;
            }
            if let Some(a) = a_utf8 {
                if prop.type_ != a {
                    return None;
                }
            }
            String::from_utf8(prop.value).ok()
        })();
        if title.as_deref() == Some(main_window_title().as_str()) {
            let _ = conn.map_window(win);
            let _ = conn.configure_window(
                win,
                &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
            );
            // EWMH _NET_ACTIVE_WINDOW client message
            if let Some(a) = a_active {
                let mut data = [0u32; 5];
                data[0] = 1; // source = application
                let ev = x11rb::protocol::xproto::ClientMessageEvent::new(
                    32,
                    win,
                    a,
                    x11rb::protocol::xproto::ClientMessageData::from(data),
                );
                let _ = conn.send_event(
                    false,
                    root,
                    EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                    ev,
                );
            }
            let _ = conn.flush();
            return;
        }
    }
}

fn run_sni() -> std::io::Result<()> {
    let addr = session_bus_addr()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no session bus"))?;
    let mut stream = UnixStream::connect(addr)?;
    // 登记句柄，供 stop() 关闭以唤醒阻塞读
    if let Ok(mut guard) = TRAY_SOCKET.lock() {
        *guard = Some(stream.try_clone()?);
    }
    sasl_auth(&mut stream)?;
    let mut serial = 0u32;
    let _unique = dbus_hello(&mut stream, &mut serial)?;

    let bus_name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
    // RequestName("org.kde.StatusNotifierItem-<pid>-1", 0)
    let mut req_body = dbus_string(&bus_name);
    pad_to(&mut req_body, 4); // "su"：u32 相对 body 起始需 4 字节对齐
    req_body.extend_from_slice(&0u32.to_le_bytes());
    dbus_call(
        &mut stream,
        &mut serial,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "RequestName",
        "su",
        &req_body,
    )?;
    // RegisterStatusNotifierItem(bus_name)
    dbus_call(
        &mut stream,
        &mut serial,
        "org.kde.StatusNotifierWatcher",
        "/StatusNotifierWatcher",
        "org.kde.StatusNotifierWatcher",
        "RegisterStatusNotifierItem",
        "s",
        &dbus_string(&bus_name),
    )?;
    // 排空注册阶段的 NameAcquired / RequestName 响应
    for _ in 0..3 {
        if read_message(&mut stream)?.is_none() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "closed during registration",
            ));
        }
    }

    let mut reply_serial = 1000u32;
    // 上一次推送时的 CPU/MEM 占用；图标随 CPU 变化，悬浮提示随 CPU 或内存变化
    let mut last_pushed_cpu = cpu_percent();
    let mut last_pushed_mem = mem_percent();
    // 独立线程负责周期推送 NewIcon / NewToolTip 信号：
    // 宿主只在注册时拉一次属性，之后连接上可能长时间没有请求到达，
    // 因此不能把"发送信号"挂在请求处理循环里，否则图标永远不会刷新。
    let mut writer = stream.try_clone()?;
    let _push_handle = std::thread::Builder::new()
        .name("sni-push".into())
        .spawn(move || {
            let mut serial = 1000u32;
            let mut last_cpu = cpu_percent();
            let mut last_mem = mem_percent();
            while !TRAY_STOP.load(Ordering::Acquire) {
                std::thread::sleep(std::time::Duration::from_millis(1000));
                let now_cpu = cpu_percent();
                let now_mem = mem_percent();
                let cpu_changed = (now_cpu - last_cpu).abs() >= 1.0;
                let mem_changed = (now_mem - last_mem).abs() >= 1.0;
                let mut signals = Vec::new();
                if cpu_changed {
                    last_cpu = now_cpu;
                    signals.push(new_icon_signal(&mut serial));
                }
                if cpu_changed || mem_changed {
                    last_mem = now_mem;
                    signals.push(new_tooltip_signal(&mut serial));
                }
                for sig in signals {
                    if writer.write_all(&sig).is_err() || writer.flush().is_err() {
                        return;
                    }
                }
            }
        });
    while !TRAY_STOP.load(Ordering::Acquire) {
        let Some(req) = read_message(&mut stream)? else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "tray connection closed",
            ));
        };
        if req.msg_type != DBUS_METHOD_CALL {
            continue;
        }
        reply_serial = reply_serial.wrapping_add(1);
        let resp = match (req.interface.as_str(), req.member.as_str()) {
            ("org.freedesktop.DBus.Introspectable", "Introspect") => {
                Some(reply_ok(&req, reply_serial, INTROSPECT_XML.as_bytes(), "s"))
            }
            ("org.freedesktop.DBus.Peer", "Ping") => {
                Some(reply_ok(&req, reply_serial, &[], ""))
            }
            ("org.freedesktop.DBus.Peer", "GetMachineId") => {
                Some(reply_ok(&req, reply_serial, &dbus_string("00000000000000000000000000000000"), "s"))
            }
            ("org.freedesktop.DBus.Properties", "GetAll") => {
                let body = encode_props(&current_props(), 0);
                Some(reply_ok(&req, reply_serial, &body, "a{sv}"))
            }
            ("org.freedesktop.DBus.Properties", "Get") => {
                let mut pos = 0;
                let _iface = parse_string(&req.body, &mut pos);
                let prop = parse_string(&req.body, &mut pos).unwrap_or_default();
                match prop_by_name(&prop) {
                    Some(value) => {
                        // Get 返回 v；body 起点位于消息 8 对齐处，故 base=0
                        let v = encode_prop_value(&value, 0);
                        Some(reply_ok(&req, reply_serial, &v, "v"))
                    }
                    None => Some(reply_error(
                        &req,
                        reply_serial,
                        "org.freedesktop.DBus.Error.UnknownProperty",
                        "Unknown property",
                    )),
                }
            }
            ("org.kde.StatusNotifierItem", "Activate")
            | ("org.kde.StatusNotifierItem", "SecondaryActivate") => {
                activate_main_window();
                Some(reply_ok(&req, reply_serial, &[], ""))
            }
            ("org.kde.StatusNotifierItem", "ContextMenu")
            | ("org.freedesktop.DBus.Properties", "Set") => {
                Some(reply_ok(&req, reply_serial, &[], ""))
            }
            _ => Some(reply_error(
                &req,
                reply_serial,
                "org.freedesktop.DBus.Error.UnknownMethod",
                "Unknown method",
            )),
        };
        if let Some(resp) = resp {
            stream.write_all(&resp)?;
            stream.flush()?;
        }

        // 负载变化 → 重绘图标/提示并通知宿主重新 GetAll
        let now_cpu = cpu_percent();
        let now_mem = mem_percent();
        let cpu_changed = (now_cpu - last_pushed_cpu).abs() >= 1.0;
        let mem_changed = (now_mem - last_pushed_mem).abs() >= 1.0;
        if cpu_changed {
            last_pushed_cpu = now_cpu;
            let sig = new_icon_signal(&mut serial);
            stream.write_all(&sig)?;
            stream.flush()?;
        }
        if cpu_changed || mem_changed {
            last_pushed_mem = now_mem;
            let sig = new_tooltip_signal(&mut serial);
            stream.write_all(&sig)?;
            stream.flush()?;
        }
    }
    Ok(())
}

/// 构造 `org.kde.StatusNotifierItem` 的无参信号。
fn sni_signal(serial: &mut u32, member: &str) -> Vec<u8> {
    *serial = serial.wrapping_add(1);
    let fields: Vec<(u8, &str, Vec<u8>)> = vec![
        (1, "o", dbus_string(SNI_PATH)),
        (2, "s", dbus_string(SNI_IFACE)),
        (3, "s", dbus_string(member)),
    ];
    dbus_message(DBUS_SIGNAL, *serial, &fields, &[])
}

/// 构造 `NewIcon` 信号（org.kde.StatusNotifierItem），无参数。
///
/// UKUI / Plasma 收到该信号后会调用 `refresh()` 重新 `GetAll` 拉取属性，
/// 从而取到最新的 `IconPixmap` 位图。
fn new_icon_signal(serial: &mut u32) -> Vec<u8> {
    sni_signal(serial, "NewIcon")
}

/// 构造 `NewToolTip` 信号：内存变化但 CPU 稳定时也需要刷新悬浮文本（Title）。
/// SNI 无 NewTitle 信号，宿主收到 NewToolTip 后会重新 GetAll/Get Title。
fn new_tooltip_signal(serial: &mut u32) -> Vec<u8> {
    sni_signal(serial, "NewToolTip")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dbus_string_and_signature() {
        assert_eq!(dbus_string("/org/freedesktop/DBus").len(), 4 + 21 + 1);
        assert_eq!(dbus_signature("s"), vec![1, b's', 0]);
    }

    #[test]
    fn test_dbus_variant_alignment() {
        // "s" 变体，base=0：签名(3字节) + 1字节 padding + 字符串(4+1+1=6)
        let v = dbus_variant("s", &dbus_string("a"), 0);
        assert_eq!(v.len(), 3 + 1 + 6);
        // base=1 时签名落在偏移 1..4，值起始偏移 4 已 4 对齐，无需 padding
        let v2 = dbus_variant("s", &dbus_string("a"), 1);
        assert_eq!(v2.len(), 3 + 6);
    }

    #[test]
    fn test_dbus_fields_hello_alignment() {
        // 校准过的最小 Hello 帧：首字段 PATH "o" 值对齐后的头部字段区
        let fields = vec![
            (1, "o", dbus_string("/org/freedesktop/DBus")),
            (6, "s", dbus_string("org.freedesktop.DBus")),
            (2, "s", dbus_string("org.freedesktop.DBus")),
            (3, "s", dbus_string("Hello")),
        ];
        let f = dbus_fields(&fields);
        // 与真实 dbus-send 捕获的帧头字段区逐字节一致
        let expected = "01016f00150000002f6f72672f667265656465736b746f702f4442757300000006017300140000006f72672e667265656465736b746f702e444275730000000002017300140000006f72672e667265656465736b746f702e4442757300000000030173000500000048656c6c6f00";
        assert_eq!(hex_of(&f), expected);
    }

    fn hex_of(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn test_current_props_shape() {
        let props = current_props();
        // 数组长度是 entry 数据的字节数（不含首个 entry 前的对齐填充）
        let body = encode_props(&props, 0);
        let arr_len = u32::from_le_bytes(body[0..4].try_into().unwrap()) as usize;
        assert_eq!(arr_len, body.len() - 8);
        // IconName 必须为空：否则 UKUI/Plasma 会忽略 IconPixmap
        let icon_name = prop_by_name("IconName").expect("应有 IconName");
        match icon_name {
            PropValue::Str(s) => assert!(s.is_empty(), "IconName 必须置空"),
            _ => panic!("IconName 类型应为字符串"),
        }
        // IconPixmap 必须提供位图
        match prop_by_name("IconPixmap").expect("应有 IconPixmap") {
            PropValue::IconPixmap(v) => {
                assert!(!v.is_empty());
                // 微软要求同时提供 16×16 与 32×32
                assert!(v.iter().any(|b| b.width == 16 && b.height == 16));
                assert!(v.iter().any(|b| b.width == 32 && b.height == 32));
            }
            _ => panic!("IconPixmap 类型应为位图数组"),
        }
    }

    #[test]
    fn test_new_icon_signal_shape() {
        let mut serial = 1u32;
        let sig = new_icon_signal(&mut serial);
        // 消息类型为 SIGNAL
        assert_eq!(sig[1], DBUS_SIGNAL);
        // 头部含路径、接口、方法三个字段
        let fields_len = u32::from_le_bytes(sig[12..16].try_into().unwrap()) as usize;
        assert!(fields_len > 0);
        // 含 "NewIcon" 成员名
        assert!(sig.windows(7).any(|w| w == b"NewIcon"));
    }

    #[test]
    fn test_new_tooltip_signal_shape() {
        let mut serial = 1u32;
        let sig = new_tooltip_signal(&mut serial);
        assert_eq!(sig[1], DBUS_SIGNAL);
        assert!(sig.windows(10).any(|w| w == b"NewToolTip"));
    }

    #[test]
    fn test_reply_serial_comes_from_request_header() {
        // REPLY_SERIAL 必须回填请求消息的序列号（固定头 bytes 8..12），
        // 取错会让 daemon 断连——此处固化该约束
        let req = Incoming {
            msg_type: DBUS_METHOD_CALL,
            serial: 42,
            path: SNI_PATH.into(),
            interface: "org.freedesktop.DBus.Properties".into(),
            member: "GetAll".into(),
            sender: ":1.99".into(),
            signature: String::new(),
            reply_serial: None,
            body: Vec::new(),
        };
        let frame = reply_ok(&req, 7, b"", "");
        // 找到字段 5 的值：应为 req.serial = 42，而非 header field 5
        let flen = u32::from_le_bytes(frame[12..16].try_into().unwrap()) as usize;
        let f = &frame[16..16 + flen];
        let mut pos = 0usize;
        let mut found = None;
        while pos < f.len() {
            pos = (pos + 7) & !7;
            if pos >= f.len() {
                break;
            }
            let code = f[pos];
            pos += 1;
            let glen = f[pos] as usize;
            let sig = &f[pos + 1..pos + 1 + glen];
            pos += 1 + glen + 1;
            let al = match sig[0] {
                b's' | b'o' | b'u' => 4,
                _ => 1,
            };
            pos = (pos + al - 1) & !(al - 1);
            if code == 5 {
                found = Some(u32::from_le_bytes(f[pos..pos + 4].try_into().unwrap()));
                break;
            }
            if sig[0] == b's' || sig[0] == b'o' {
                let l = u32::from_le_bytes(f[pos..pos + 4].try_into().unwrap()) as usize;
                pos += 4 + l + 1;
            } else if sig[0] == b'u' {
                pos += 4;
            }
        }
        assert_eq!(found, Some(42), "REPLY_SERIAL 应为请求序列号 42");
    }

    #[test]
    fn test_start_stop_is_reversible() {
        // 启停可逆：关闭后线程退出，再次启动可重新注册
        // （无 D-Bus 会话时线程会静默退出，此时以"不处于运行态"为准）
        start();
        std::thread::sleep(std::time::Duration::from_millis(300));
        stop();
        // 关闭后应最终退出运行态
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while is_running() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(!is_running(), "stop() 后托盘线程应退出");
        // 可再次启动
        start();
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop();
    }

    #[test]
    fn test_cpu_percent_roundtrip() {
        update_cpu_percent(42.5);
        assert!((cpu_percent() - 42.5).abs() < 0.01);
        // 越界值被夹紧
        update_cpu_percent(999.0);
        assert!((cpu_percent() - 100.0).abs() < 0.01);
        update_cpu_percent(f32::NAN);
        assert!((cpu_percent() - 0.0).abs() < 0.01);
        update_cpu_percent(0.0);
    }
}
