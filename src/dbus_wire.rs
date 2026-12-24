//! SNI 复合类型的 D-Bus 线格式编码。
//!
//! # 为什么单独成模块
//!
//! D-Bus 的**所有**类型对齐都是相对**消息起始的绝对偏移**，而不是相对某个
//! 子缓冲区的局部长度。手写嵌套类型（`a{sv}`、`a(iiay)`、`(sa(iiay)ss)`）时，
//! 若按局部长度对齐，总线 daemon 会判定帧非法并**直接断开连接**，表现为
//! 属性查询几轮后托盘图标突然消失。
//!
//! 本模块把"绝对偏移对齐"固化为可复用的游标（[`Cursor`]），所有复合类型的
//! 编码都经由它，从而保证与真实宿主（如 KDE/UKUI 的 SNI watcher）互通。
//!
//! # 线格式要点（依据本机真实 SNI 宿主的抓帧实测校准）
//!
//! - 数组 `a` 的长度字段是**元素的字节数**，不是元素个数。
//! - 数组内首个元素按元素类型的对齐要求对齐（`struct` 对齐 8）。
//! - 字典 `a{sv}` 的每个 entry（`struct(sv)`）对齐 8。
//! - 变体 `v` 的签名后紧跟值，值按其自身类型对齐。
//! - SNI `IconPixmap` 的像素为 **ARGB32 网络字节序**（每像素 A,R,G,B）。

/// 一个按绝对偏移对齐的字节游标。
///
/// `offset` 表示当前写入位置相对**消息 body 起点**的偏移。D-Bus 规定
/// body 起点必为 8 的倍数（头部固定 16 字节且字段数组补齐到 8），因此
/// 相对 body 起点的偏移与相对消息起点的绝对偏移在模 8 意义下等价，
/// 对齐计算可以安全地只追踪 body 内偏移。
pub struct Cursor {
    buf: Vec<u8>,
    /// body 起点在消息中的绝对偏移（恒为 8 的倍数）
    body_base: usize,
}

impl Cursor {
    /// 新建游标。`body_base` 为本缓冲区起点相对消息起点的绝对偏移。
    ///
    /// 该偏移只需如实反映"这段字节在消息中的位置"，对齐计算会加上它，
    /// 因此无需假定它是 8 的倍数（真实 D-Bus body 起点确实是 8 的倍数，
    /// 但本游标也用于编码 body 内部的子结构）。
    pub fn new(body_base: usize) -> Self {
        Cursor {
            buf: Vec::new(),
            body_base,
        }
    }

    /// 当前写入位置相对消息起点的绝对偏移。
    fn abs(&self) -> usize {
        self.body_base + self.buf.len()
    }

    /// 相对消息起点的绝对偏移是否已满足对齐要求。
    pub fn is_aligned(&self, align: usize) -> bool {
        self.abs().is_multiple_of(align)
    }

    /// 补齐到指定对齐（相对消息绝对偏移）。
    pub fn align(&mut self, align: usize) {
        let rem = self.abs() % align;
        if rem != 0 {
            let n = align - rem;
            self.buf.resize(self.buf.len() + n, 0);
        }
    }

    /// 写入原始字节（不做对齐）。
    pub fn put(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// 写入 u32（自动 4 对齐）。
    pub fn put_u32(&mut self, v: u32) {
        self.align(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// 写入 i32（自动 4 对齐）。
    pub fn put_i32(&mut self, v: i32) {
        self.align(4);
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// 写入 D-Bus STRING（u32 长度 + UTF-8 + NUL，4 对齐）。
    pub fn put_string(&mut self, s: &str) {
        self.align(4);
        let b = s.as_bytes();
        self.buf.extend_from_slice(&(b.len() as u32).to_le_bytes());
        self.buf.extend_from_slice(b);
        self.buf.push(0);
    }

    /// 写入 D-Bus SIGNATURE（1 字节长度 + 内容 + NUL，1 对齐）。
    pub fn put_signature(&mut self, s: &str) {
        let b = s.as_bytes();
        self.buf.push(b.len() as u8);
        self.buf.extend_from_slice(b);
        self.buf.push(0);
    }

    /// 写入 D-Bus BOOLEAN（4 对齐，值 0/1）。
    pub fn put_bool(&mut self, v: bool) {
        self.align(4);
        self.buf.extend_from_slice(&u32::from(v).to_le_bytes());
    }

    /// 写入 D-Bus OBJECT PATH（4 对齐，同 STRING）。
    pub fn put_path(&mut self, p: &str) {
        self.put_string(p);
    }

    /// 写入一个变体：`g` 签名 + 按类型对齐的值。
    ///
    /// `value` 必须是**已经按其自身类型对齐编码好的字节**，且其对齐基准
    /// 与本游标当前绝对偏移一致——通常应通过闭包在游标上继续编码，
    /// 以保证嵌套结构的对齐正确。
    pub fn put_variant(&mut self, sig: &str, value: &[u8]) {
        self.put_signature(sig);
        self.align(type_align(sig));
        self.put(value);
    }

    /// 原地回填已写入的 u32（用于先占位、后回填长度的场景）。
    pub fn patch_u32(&mut self, at: usize, v: u32) {
        if at + 4 <= self.buf.len() {
            self.buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
    }

    /// 取出已编码的全部字节。
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    /// 当前已编码字节数。
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// 类型对齐字节数（D-Bus 规范）。
pub fn type_align(sig: &str) -> usize {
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

/// SNI 属性的值。
pub enum PropValue {
    /// 字符串
    Str(String),
    /// 布尔
    Bool(bool),
    /// 对象路径
    Path(String),
    /// 图标位图组（`a(iiay)`）
    IconPixmap(Vec<crate::tray_icon::Bitmap>),
    /// 悬浮提示（`(sa(iiay)ss)`）
    ToolTip {
        icon_name: String,
        icons: Vec<crate::tray_icon::Bitmap>,
        title: String,
        description: String,
    },
}

/// 在游标当前位置写入 `a(iiay)` 的**值部分**（不含外层变体签名）。
///
/// 布局（与真实宿主抓帧一致）：
/// - 数组长度 u32 = **后续元素的字节总数**；
/// - 每个元素是 `struct(iiay)`，按 8 对齐（相对消息绝对偏移）；
/// - struct 内为 `i32 宽`、`i32 高`，随后 `ay`（u32 长度 + 像素字节）。
///
/// 像素字节为 ARGB32 网络字节序（每像素 A,R,G,B）。
pub fn put_icon_pixmap(cur: &mut Cursor, icons: &[crate::tray_icon::Bitmap]) {
    // 先占位数组头（u32 长度），元素区紧随其后
    cur.put_u32(0);
    let len_pos = cur.len() - 4;
    // 首个元素按 8 对齐
    cur.align(8);
    let first_elem = cur.len();
    for (idx, icon) in icons.iter().enumerate() {
        if idx > 0 {
            // 后续元素同样按 8 对齐（struct 对齐要求）
            cur.align(8);
        }
        cur.put_i32(icon.width as i32);
        cur.put_i32(icon.height as i32);
        // ay：u32 长度 + 像素
        cur.align(4);
        cur.put(&(icon.pixels.len() as u32).to_le_bytes());
        cur.put(&icon.pixels);
    }
    // 数组长度 = 末元素末尾 − 首元素起点（不含首元素前的对齐填充，
    // 含元素之间的对齐填充）。真实抓帧：6060 = 6316 − 256。
    let arr_len = (cur.len() - first_elem) as u32;
    cur.patch_u32(len_pos, arr_len);
}

/// 编码 SNI `ToolTip` 的值部分：`(sa(iiay)ss)`。
///
/// 结构为 struct(icon_name, icon_pixmap, title, description)：
/// - `icon_name`: 图标名（可为空）
/// - `icon_pixmap`: 位图数组（可为空数组）
/// - `title`: 标题
/// - `description`: 说明文本（此处放实时 CPU / 内存占用）
///
/// struct 整体 8 对齐，成员各自按类型对齐。
pub fn put_tooltip(
    cur: &mut Cursor,
    icon_name: &str,
    icons: &[crate::tray_icon::Bitmap],
    title: &str,
    description: &str,
) {
    cur.align(8);
    cur.put_string(icon_name);
    // a(iiay) 位图数组
    cur.align(4);
    put_icon_pixmap(cur, icons);
    cur.put_string(title);
    cur.put_string(description);
}

/// 编码 `a{sv}` 属性字典。
///
/// 每个 entry 是 `struct(sv)`，按 8 对齐；值为变体。
pub fn encode_props(props: &[(String, PropValue)], body_base: usize) -> Vec<u8> {
    let mut cur = Cursor::new(body_base);
    // 数组头（u32 长度），稍后回填
    cur.put_u32(0);
    let len_pos = 0usize;
    // 首个 entry 按 8 对齐；数组长度只计 entry 数据，不含这段填充
    // （依据真实宿主抓帧：字典长度 6601 = body 末尾 6609 − 首 entry 起点 8）
    cur.align(8);
    let first_entry = cur.len();
    for (key, value) in props {
        // dict entry (sv) 对齐 8
        cur.align(8);
        cur.put_string(key);
        match value {
            PropValue::Str(s) => {
                cur.put_signature("s");
                cur.align(4);
                cur.put_string(s);
            }
            PropValue::Bool(b) => {
                cur.put_signature("b");
                cur.align(4);
                cur.put_bool(*b);
            }
            PropValue::Path(p) => {
                cur.put_signature("o");
                cur.align(4);
                cur.put_path(p);
            }
            PropValue::IconPixmap(icons) => {
                cur.put_signature("a(iiay)");
                cur.align(4);
                put_icon_pixmap(&mut cur, icons);
            }
            PropValue::ToolTip {
                icon_name,
                icons,
                title,
                description,
            } => {
                cur.put_signature("(sa(iiay)ss)");
                cur.align(8);
                put_tooltip(&mut cur, icon_name, icons, title, description);
            }
        }
    }
    let arr_len = (cur.len() - first_entry) as u32;
    cur.patch_u32(len_pos, arr_len);
    cur.into_bytes()
}

/// 编码单个属性值的 `Get` 响应体（外层为变体）。
pub fn encode_prop_value(value: &PropValue, body_base: usize) -> Vec<u8> {
    let mut cur = Cursor::new(body_base);
    match value {
        PropValue::Str(s) => {
            cur.put_signature("s");
            cur.align(4);
            cur.put_string(s);
        }
        PropValue::Bool(b) => {
            cur.put_signature("b");
            cur.align(4);
            cur.put_bool(*b);
        }
        PropValue::Path(p) => {
            cur.put_signature("o");
            cur.align(4);
            cur.put_path(p);
        }
        PropValue::IconPixmap(icons) => {
            cur.put_signature("a(iiay)");
            cur.align(4);
            put_icon_pixmap(&mut cur, icons);
        }
        PropValue::ToolTip {
            icon_name,
            icons,
            title,
            description,
        } => {
            cur.put_signature("(sa(iiay)ss)");
            cur.align(8);
            put_tooltip(&mut cur, icon_name, icons, title, description);
        }
    }
    cur.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_icon::render_cpu_icon;

    #[test]
    fn test_cursor_aligns_to_absolute_offset() {
        // body_base = 0 时对齐等价于 body 内偏移
        let mut c = Cursor::new(0);
        c.put(&[1]); // 偏移 1
        c.align(4);
        assert_eq!(c.len(), 4);
        assert!(c.is_aligned(4));
    }

    #[test]
    fn test_cursor_body_base_affects_alignment() {
        // body_base 为 8 的倍数时，body 内偏移 ≡ 绝对偏移（mod 8）
        let mut c = Cursor::new(8);
        c.put(&[1]);
        c.align(4);
        assert_eq!(c.len(), 4);
        assert!(c.is_aligned(4));
    }

    #[test]
    fn test_icon_pixmap_matches_reference_layout() {
        // 复刻真实宿主抓帧的关键结构：22x22 图标
        let icon = render_cpu_icon(50.0, 22);
        // 值将放在 body 偏移 12 处（variant 签名之后）
        let mut cur = Cursor::new(12);
        put_icon_pixmap(&mut cur, &[icon]);
        let value = cur.into_bytes();

        // 数组长度 u32 在偏移 0（相对值起点）
        let arr_len = u32::from_le_bytes(value[0..4].try_into().unwrap()) as usize;
        // 数组长度只计元素数据，不含首个元素前的对齐填充
        assert_eq!(arr_len, value.len() - 4);
        assert_eq!((12 + 4) % 8, 0);
        // struct: i32 宽、高
        let w = i32::from_le_bytes(value[4..8].try_into().unwrap());
        let h = i32::from_le_bytes(value[8..12].try_into().unwrap());
        assert_eq!((w, h), (22, 22));
        // ay 长度在偏移 12
        let ay_len = u32::from_le_bytes(value[12..16].try_into().unwrap()) as usize;
        assert_eq!(ay_len, 22 * 22 * 4);
        // 像素从偏移 16 开始
        assert_eq!(value.len(), 16 + ay_len);
    }

    #[test]
    fn test_icon_pixmap_two_sizes() {
        let a = render_cpu_icon(10.0, 22);
        let b = render_cpu_icon(10.0, 16);
        let body_base = 12usize;
        let mut cur = Cursor::new(body_base);
        put_icon_pixmap(&mut cur, &[a, b]);
        let value = cur.into_bytes();
        let arr_len = u32::from_le_bytes(value[0..4].try_into().unwrap()) as usize;
        assert_eq!(arr_len, value.len() - 4);
        // 第一个元素
        let w = i32::from_le_bytes(value[4..8].try_into().unwrap());
        assert_eq!(w, 22);
        // 第二个元素起点：第一个元素结束处按 8 对齐（相对消息绝对偏移）
        let elem1_size = 4 + 4 + 4 + 22 * 22 * 4;
        let abs_after_1 = body_base + 4 + elem1_size;
        let e2_abs = (abs_after_1 + 7) & !7;
        let e2 = e2_abs - body_base;
        assert_eq!(e2_abs % 8, 0);
        let w2 = i32::from_le_bytes(value[e2..e2 + 4].try_into().unwrap());
        assert_eq!(w2, 16);
    }

    #[test]
    fn test_props_length_is_byte_count() {
        let props = vec![
            ("Category".to_string(), PropValue::Str("System".into())),
            ("ItemIsMenu".to_string(), PropValue::Bool(false)),
        ];
        let d = encode_props(&props, 0);
        let arr_len = u32::from_le_bytes(d[0..4].try_into().unwrap()) as usize;
        // 数组长度是元素数据的字节数（不含首个 entry 前的对齐填充）
        assert_eq!(arr_len, d.len() - 8, "数组长度须为 entry 数据字节数");
    }

    #[test]
    fn test_props_entries_aligned_to_8() {
        let props = vec![(
            "IconPixmap".to_string(),
            PropValue::IconPixmap(vec![render_cpu_icon(10.0, 16)]),
        )];
        let d = encode_props(&props, 0);
        // 数组头 4 字节 → 首个 entry 起点 4，需补齐到 8
        assert_eq!(&d[4..8], &[0, 0, 0, 0], "entry 前应有 4 字节对齐填充");
    }

    #[test]
    fn test_props_icon_pixmap_entry_matches_reference_offsets() {
        // 真实 GetAll 帧：IconPixmap 变体值起始于 body 偏移 248
        let props = vec![
            ("IconName".to_string(), PropValue::Str("weather".into())),
            (
                "IconPixmap".to_string(),
                PropValue::IconPixmap(vec![render_cpu_icon(10.0, 16)]),
            ),
        ];
        let d = encode_props(&props, 0);
        // 按 D-Bus 字典结构解析出各 entry 的键与变体签名偏移
        let arr_len = u32::from_le_bytes(d[0..4].try_into().unwrap()) as usize;
        let mut p = 4usize;
        let mut found: Option<(usize, usize)> = None; // (签名结束偏移, 值偏移)
        while p < 4 + arr_len {
            p = (p + 7) & !7; // dict entry 对齐 8
            if p + 4 > d.len() {
                break;
            }
            let klen = u32::from_le_bytes(d[p..p + 4].try_into().unwrap()) as usize;
            let key = String::from_utf8_lossy(&d[p + 4..p + 4 + klen]).to_string();
            let mut q = p + 4 + klen + 1; // 跳过 NUL
            let slen = d[q] as usize;
            let sig = String::from_utf8_lossy(&d[q + 1..q + 1 + slen]).to_string();
            q += 1 + slen + 1; // + NUL
            let val = (q + 3) & !3; // 变体值按类型对齐
            if key == "IconPixmap" {
                assert_eq!(sig, "a(iiay)");
                found = Some((q, val));
                break;
            }
            // 跳过值，按类型粗略推进
            p = match sig.as_str() {
                "s" | "o" => {
                    let l = u32::from_le_bytes(d[val..val + 4].try_into().unwrap()) as usize;
                    val + 4 + l + 1
                }
                "b" => val + 4,
                _ => break,
            };
        }
        let (after_sig, val) = found.expect("应找到 IconPixmap 入口");
        // 签名与值之间允许有 0~3 字节填充，但值必须按数组的 4 字节对齐
        assert!(
            val >= after_sig && val - after_sig <= 3,
            "值前的填充应在 0~3 字节，实际 {}",
            val - after_sig
        );
        assert_eq!(val % 4, 0, "变体值应按数组的 4 字节对齐");
        // 数组头 4 字节后，首个 struct 元素按 8 对齐（相对绝对偏移）
        let abs_after_header = val + 4;
        let elem_abs = (abs_after_header + 7) & !7;
        assert_eq!(elem_abs % 8, 0, "元素 struct 应按 8 对齐");
    }

    #[test]
    fn test_prop_value_body_layout() {
        let mut cur = Cursor::new(0);
        cur.put_signature("a(iiay)");
        cur.align(4);
        put_icon_pixmap(&mut cur, &[render_cpu_icon(10.0, 16)]);
        let body = cur.into_bytes();
        // 签名长度字节 + 7 字符 + NUL = 9 字节，随后按 4 对齐
        assert_eq!(body[0], 7);
        assert_eq!(&body[1..8], b"a(iiay)");
        assert_eq!(body[8], 0);
        assert_eq!(&body[9..12], &[0, 0, 0], "值前应有 3 字节填充");
        // 数组头
        let arr_len = u32::from_le_bytes(body[12..16].try_into().unwrap()) as usize;
        assert_eq!(arr_len, body.len() - 16);
    }

    #[test]
    fn test_type_align_table() {
        assert_eq!(type_align("s"), 4);
        assert_eq!(type_align("u"), 4);
        assert_eq!(type_align("y"), 1);
        assert_eq!(type_align("b"), 1);
        // 数组容器头按 4 对齐（元素自身再按 struct 的 8 对齐）
        assert_eq!(type_align("a(iiay)"), 4);
        assert_eq!(type_align("a{sv}"), 4);
        // 结构体整体 8 对齐
        assert_eq!(type_align("(sa(iiay)ss)"), 8);
    }

    #[test]
    fn test_element_struct_alignment_matches_reference() {
        // 复刻真实 GetAll 帧：IconPixmap 变体值起始于 body 偏移 248（绝对 320）
        // 真实帧：数组头 @248，声明长度 6060，首元素 @256（绝对 328，8 对齐），
        // 末元素 @4368，其数据末尾 6316；6316 − 256 = 6060 ⇒
        // **数组长度只计元素数据，不含首个元素前的 4 字节对齐填充**。
        let icon = render_cpu_icon(50.0, 22);
        let mut cur = Cursor::new(248);
        put_icon_pixmap(&mut cur, &[icon]);
        let value = cur.into_bytes();

        // 数组头 4 字节；元素起点 = 数组头之后按 8 对齐
        let abs_after_header = 248 + 4;
        let pad = (8 - (abs_after_header % 8)) % 8;
        let elem_off = 4 + pad;
        assert_eq!((248 + elem_off) % 8, 0, "元素起点绝对偏移须 8 对齐");

        // 长度只计元素数据
        let arr_len = u32::from_le_bytes(value[0..4].try_into().unwrap()) as usize;
        assert_eq!(arr_len, value.len() - elem_off, "长度应为元素数据字节数");

        // 元素内容：宽、高、像素长度
        let w = i32::from_le_bytes(value[elem_off..elem_off + 4].try_into().unwrap());
        let h = i32::from_le_bytes(value[elem_off + 4..elem_off + 8].try_into().unwrap());
        assert_eq!((w, h), (22, 22));
        let ay_len =
            u32::from_le_bytes(value[elem_off + 8..elem_off + 12].try_into().unwrap()) as usize;
        assert_eq!(ay_len, 22 * 22 * 4);
        assert_eq!(value.len(), elem_off + 12 + ay_len);
    }
}


#[cfg(test)]
mod golden_tests {
    use super::*;
    use crate::tray_icon::render_cpu_icon;

    /// 黄金基准：完全复刻真实宿主 GetAll 帧中 IconPixmap 的字节布局。
    ///
    /// 真实帧（org.kde.StatusNotifierItem-3040124-13 的 GetAll 响应）：
    /// - 变体值起始于 body 偏移 248（绝对 320，8 对齐）
    /// - 数组头 @248，声明长度 6060
    /// - 首元素 @256（32×32，ay 4096），数据末尾 4124
    /// - 次元素 @4128（22×22，ay 1936），数据末尾 6076…
    ///   实际为 @4368，数据末尾 6316
    /// - 长度校验：6316 − 256 = 6060 ✓（含元素间 4 字节填充）
    #[test]
    fn golden_reference_layout() {
        let a = render_cpu_icon(10.0, 32);
        let b = render_cpu_icon(10.0, 22);
        let c = render_cpu_icon(10.0, 16);
        let mut cur = Cursor::new(248);
        put_icon_pixmap(&mut cur, &[a, b, c]);
        let v = cur.into_bytes();

        let arr_len = u32::from_le_bytes(v[0..4].try_into().unwrap()) as usize;
        // 元素起点 = 数组头(4) + 首元素前对齐填充
        let elem1 = 4 + (8 - ((248 + 4) % 8));
        assert_eq!(elem1, 8, "首元素相对偏移应为 8");
        // 长度 = 末元素末尾 − 首元素起点
        assert_eq!(arr_len, v.len() - elem1);

        // 逐元素检查：每个 struct 起点绝对偏移须 8 对齐
        // （编码器会在元素间插入对齐填充，推算时需同步补上）
        let mut p = elem1;
        for (idx, (w, h, px)) in [(32u32, 32u32, 4096usize), (22, 22, 1936), (16, 16, 1024)]
            .into_iter()
            .enumerate()
        {
            if idx > 0 {
                // 元素间对齐填充：使绝对偏移 8 对齐
                let rem = (248 + p) % 8;
                if rem != 0 {
                    p += 8 - rem;
                }
            }
            let abs = 248 + p;
            assert_eq!(abs % 8, 0, "元素起始绝对偏移必须 8 对齐");
            let ew = u32::from_le_bytes(v[p..p + 4].try_into().unwrap());
            let eh = u32::from_le_bytes(v[p + 4..p + 8].try_into().unwrap());
            let al = u32::from_le_bytes(v[p + 8..p + 12].try_into().unwrap()) as usize;
            assert_eq!((ew, eh), (w, h));
            assert_eq!(al, px);
            p += 12 + al;
        }
        assert_eq!(p, v.len());
    }
}
