//! 登录用户与会话采集（Users 页数据源）。
//!
//! 口径与 Win10 Users 页对齐：每个登录会话一行，
//! CPU/内存聚合 = 该会话用户全部进程之和（uid 匹配，进程快照由采样线程提供）。
//! 会话来自 `who -u`（/var/run/utmp），输出形如：
//! `user  tty7  2026-12-22 09:32  旧 2057 (:0)`

/// 登录会话行
#[derive(Debug, Clone)]
pub struct UserSession {
    pub user: String,
    /// 会话终端（tty7 / pts/0 …）
    pub tty: String,
    /// 登录时间（原样文本 "2026-12-22 09:32"）
    pub login_time: String,
    /// 会话进程 PID
    pub pid: Option<u32>,
    /// 远程主机或显示号（"(:0)" / "192.168.1.5"）
    pub from: String,
}

/// 解析 `who -u` 一行。列：USER TTY TIME… FROM PID (host)
/// 实测格式：`user tty7 2026-12-22 09:32 旧 2057 (:0)`
pub fn parse_who_line(line: &str) -> Option<UserSession> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 4 {
        return None;
    }
    // 时间固定两段 "YYYY-MM-DD HH:MM"（from 前）
    let user = fields[0].to_string();
    let tty = fields[1].to_string();
    // 找 PID：第一个纯数字且长度>=2 的字段
    let pid_idx = fields.iter().position(|f| f.parse::<u32>().is_ok() && f.len() >= 2);
    let pid = pid_idx.and_then(|i| fields[i].parse::<u32>().ok());
    // 登录时间 = 第 3、4 字段
    let login_time = if fields.len() >= 4 {
        format!("{} {}", fields[2], fields[3])
    } else {
        String::new()
    };
    // from = 括号字段（(:0) / (192.168.1.5)）优先；无括号取 PID 后一段
    let from = fields
        .iter()
        .find(|f| f.starts_with('('))
        .map(|f| f.to_string())
        .unwrap_or_default();
    Some(UserSession { user, tty, login_time, pid, from })
}

/// 列出登录会话（who 不可用返回空）
pub fn list_sessions() -> Vec<UserSession> {
    let Ok(out) = std::process::Command::new("who").args(["-u"]).output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().filter_map(parse_who_line).collect()
}

/// uid → 用户名（/etc/passwd；Users 页聚合显示用）
pub fn uid_to_name() -> std::collections::HashMap<u32, String> {
    let mut map = std::collections::HashMap::new();
    if let Ok(text) = std::fs::read_to_string("/etc/passwd") {
        for line in text.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() >= 3 {
                if let Ok(uid) = f[2].parse::<u32>() {
                    map.entry(uid).or_insert_with(|| f[0].to_string());
                }
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_who_line() {
        let s = parse_who_line("user tty7 2026-12-22 09:32 旧 2057 (:0)").unwrap();
        assert_eq!(s.user, "user");
        assert_eq!(s.tty, "tty7");
        assert_eq!(s.login_time, "2026-12-22 09:32");
        assert_eq!(s.pid, Some(2057));
        assert_eq!(s.from, "(:0)");
    }

    #[test]
    fn test_parse_who_line_short() {
        let s = parse_who_line("user pts/0 2026-12-22 09:32 (192.168.1.5)").unwrap();
        assert_eq!(s.user, "user");
        assert_eq!(s.from, "(192.168.1.5)");
    }
}
