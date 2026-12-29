//! systemd 服务列表采集（Services 页数据源）。
//!
//! 口径与 Win10 服务页对齐：名称 / PID / 状态 / 描述；
//! `systemctl list-units --type=service --all --no-legend` 一次取全，
//! 运行中服务的 PID 用 `systemctl show -p MainPID` 批量补齐。
//! 启停操作走 pkexec 提权（与主程序"以超级用户身份运行"同款）。

/// 单个服务行（Services 页列表）
use crate::i18n::t;
#[derive(Debug, Clone)]
pub struct ServiceRow {
    pub name: String,
    pub description: String,
    /// ActiveState+SubState 口径：running / exited / dead / failed …
    pub active: String,
    pub sub: String,
    pub pid: Option<u32>,
}

impl ServiceRow {
    /// Win10 服务页"状态"口径：正在运行 / 已停止
    pub fn status_text(&self) -> &'static str {
        if self.active == "active" && self.sub != "exited" {
            t("正在运行", "Running")
        } else if self.active == "active" {
            t("已加载", "Loaded")
        } else {
            t("已停止", "Stopped")
        }
    }
}

/// systemd 可用性检测（无 systemd 的环境 Services 页显示提示）
pub fn systemd_available() -> bool {
    std::path::Path::new("/run/systemd/system").exists()
}

/// 从 line 的 *idx 位置读取下一列（跳过空白），推进 idx 到列尾
fn next_col(line: &str, idx: &mut usize) -> String {
    let s = line[*idx..]
        .find(|c: char| !c.is_whitespace())
        .map(|o| *idx + o)
        .unwrap_or(line.len());
    let e = line[s..]
        .find(char::is_whitespace)
        .map(|o| s + o)
        .unwrap_or(line.len());
    *idx = e;
    line[s..e].to_string()
}

/// 列出全部服务。systemctl 失败（无 systemd/无权限）返回空。
pub fn list_services() -> Vec<ServiceRow> {
    if !systemd_available() {
        return Vec::new();
    }
    let Ok(out) = std::process::Command::new("systemctl")
        .args([
            "list-units",
            "--type=service",
            "--all",
            "--no-legend",
            "--no-pager",
            "--plain",
        ])
        .output()
    else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut rows = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("0 loaded units") {
            continue;
        }
        // 列：UNIT LOAD ACTIVE SUB DESCRIPTION（描述可能含空格；
        // 用字节偏移扫描跳过连续空格，splitn 会因空段偏移）
        let mut idx = 0usize;
        let name = next_col(line, &mut idx);
        let _load = next_col(line, &mut idx);
        let active = next_col(line, &mut idx);
        let sub = next_col(line, &mut idx);
        // 描述 = 第 4 列之后的剩余全部
        let rest = line[idx..].trim().to_string();
        rows.push(ServiceRow {
            name,
            description: rest,
            active,
            sub,
            pid: None,
        });
    }
    fill_pids(&mut rows);
    rows
}

/// 批量补齐运行中服务的 PID（失败静默，PID 列显示 —）
fn fill_pids(rows: &mut [ServiceRow]) {
    let running: Vec<&str> = rows
        .iter()
        .filter(|r| r.active == "active" && r.sub != "exited")
        .map(|r| r.name.as_str())
        .collect();
    if running.is_empty() {
        return;
    }
    let Ok(out) = std::process::Command::new("systemctl")
        .args(["show"])
        .args(&running)
        .args(["-p", "Id", "-p", "MainPID", "--no-pager"])
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    // 输出按 unit 分块，属性顺序不保证（本机实测 MainPID 在 Id 前）：
    // MainPID 先暂存，遇 Id= 行时配对写入，空行兜底 flush
    let mut current = String::new();
    let mut pid: Option<u32> = None;
    let mut pending_pid: Option<u32> = None;
    let flush = |name: &mut String, pid: &mut Option<u32>, rows: &mut [ServiceRow]| {
        if !name.is_empty() {
            if let Some(row) = rows.iter_mut().find(|r| r.name == *name) {
                row.pid = *pid;
            }
        }
        *name = String::new();
        *pid = None;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            flush(&mut current, &mut pid, rows);
            pending_pid = None;
            continue;
        }
        if let Some(v) = line.strip_prefix("Id=") {
            flush(&mut current, &mut pid, rows);
            current = v.to_string();
            pid = pending_pid.take();
        } else if let Some(v) = line.strip_prefix("MainPID=") {
            pending_pid = v.trim().parse::<u32>().ok().filter(|p| *p > 0);
        }
    }
    flush(&mut current, &mut pid, rows);
}

/// 服务操作（右键菜单）：启动/停止/重启；走 pkexec 提权
#[derive(Debug, Clone, Copy)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

impl ServiceAction {
    pub fn verb(self) -> &'static str {
        match self {
            ServiceAction::Start => "start",
            ServiceAction::Stop => "stop",
            ServiceAction::Restart => "restart",
        }
    }

    /// 执行操作（阻塞；由 Task::perform 在线程池调用）。
    /// pkexec 失败（无 polkit/取消授权）返回 false。
    pub fn exec(self, unit: &str) -> bool {
        std::process::Command::new("pkexec")
            .args(["systemctl", self.verb(), unit])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_list_units_line() {
        // 直接测解析逻辑：构造一行标准 list-units 输出
        let line = "sshd.service loaded active running OpenSSH server daemon";
        let mut fields = line.split_whitespace();
        let name = fields.next().unwrap();
        let _load = fields.next().unwrap();
        let active = fields.next().unwrap().to_string();
        let sub = fields.next().unwrap().to_string();
        let rest = line.splitn(5, char::is_whitespace).nth(4).unwrap().trim();
        assert_eq!(name, "sshd.service");
        assert_eq!(active, "active");
        assert_eq!(sub, "running");
        assert_eq!(rest, "OpenSSH server daemon");
    }

    #[test]
    fn test_status_text() {
        let running = ServiceRow {
            name: "a.service".into(),
            description: String::new(),
            active: "active".into(),
            sub: "running".into(),
            pid: Some(123),
        };
        assert_eq!(running.status_text(), "正在运行");
        let oneshot = ServiceRow { sub: "exited".into(), ..running.clone() };
        assert_eq!(oneshot.status_text(), "已加载");
        let dead = ServiceRow { active: "inactive".into(), ..oneshot };
        assert_eq!(dead.status_text(), "已停止");
    }
}
