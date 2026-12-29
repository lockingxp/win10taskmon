//! UI 主模块：App 状态、消息、更新与视图骨架（Win10 任务管理器布局）。
//!
//! 线程模型（任务书 §一）：
//! - 采样在 iced 订阅的异步执行器线程上进行（与 UI 线程分离），
//!   通过 Message::Tick(Snapshot) 单向送达；
//! - 各 Collector 由 collect_all 做独立异常捕获，任一后端失败不影响
//!   任务管理器页面；
//! - 主进程不执行 modprobe/sensors-detect/rdmsr（合规红线）。
//!
//! 页面结构对齐 Win10：进程（默认）｜性能｜传感器。
//! （Win10 的 应用历史/启动/用户/详细信息/服务 超出任务书范围，不做假页签。）

pub mod graph;
pub mod perf;
pub mod process;
pub mod sensors;
pub mod services;
pub mod history_page;
pub mod users;
pub mod theme;

use crate::i18n::t;
use crate::tformat;
use std::collections::HashMap;
use std::time::Duration;

use crate::config::Config;

/// 主窗口在 X11 `WM_CLASS` / Wayland `app_id` 中使用的标识，
/// 必须与 `packaging/win10taskmon.desktop` 的 `StartupWMClass` 一致，
/// 否则任务栏无法把运行窗口与固定图标归为同一应用。
pub const APP_WM_CLASS: &str = "win10taskmon";

/// 光标位置的跨帧静默缓存（位表示，避免浮点原子类型依赖）
static CURSOR_X_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static CURSOR_Y_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// 单核独占告警横幅内容
#[derive(Debug, Clone)]
pub struct SpinBanner {
    pub body: String,
    pub pid: Option<u32>,
}
use crate::core::metric::{collect_all, Snapshot, BYTES_PER_GB, BYTES_PER_MB};
use crate::core::ring::RingBuffer;
use crate::taskbar;

/// 真机默认窗口（Win10 19045 任务管理器 757x615 外框 → 客户区约 741x576）
pub const FULL_WINDOW: iced::Size = iced::Size::new(740.0, 576.0);
/// 摘要视图（性能页左侧栏独立小窗）默认窗口：真机图实测 250x498；
/// 用户拖拽后记住（见 config.compact_w/h）
pub const COMPACT_WINDOW: iced::Size = iced::Size::new(250.0, 498.0);
/// 进程页“简略信息”折叠视图默认窗口（真机图实测 365x365）
pub const PROC_SUMMARY_WINDOW: iced::Size = iced::Size::new(365.0, 365.0);
use iced::futures::SinkExt;
use iced::widget::{button, column, container, mouse_area, row, stack, text, Space};
use iced::{stream, window, Element, Fill, Subscription, Task, Theme};
use graph::{UI_FONT, UI_FONT_BOLD};

/// 页签（Win10 顺序：进程 | 性能）。本机传感器仅 CPU 温度，已并入
/// CPU 页叠加曲线（右键"温度"开关），不再单设页签
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Processes,
    Performance,
    Sensors,
    Services,
    Users,
    History,
}

impl Page {
    pub const ALL: [Page; 5] = [
        Page::Processes,
        Page::Performance,
        Page::Services,
        Page::Users,
        Page::History,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::Processes => t("进程", "Processes"),
            Page::Performance => t("性能", "Performance"),
            Page::Sensors => t("传感器", "Sensors"),
            Page::Services => t("服务", "Services"),
            Page::Users => t("用户", "Users"),
            Page::History => t("历史", "History"),
        }
    }

    /// 配置持久化用的稳定键名
    pub fn key(self) -> &'static str {
        match self {
            Page::Processes => "processes",
            Page::Performance => "performance",
            Page::Sensors => "sensors",
            Page::Services => "services",
            Page::Users => "users",
            Page::History => "history",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "processes" => Some(Page::Processes),
            "performance" => Some(Page::Performance),
            "sensors" => Some(Page::Sensors),
            "services" => Some(Page::Services),
            "users" => Some(Page::Users),
            "history" => Some(Page::History),
            _ => None,
        }
    }
}

/// 进程排序键
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcSortKey {
    Name,
    Cpu,
    Memory,
    Disk,
}

/// 当前打开的下拉菜单（同一时刻只开一个）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKind {
    /// 文件菜单（以超级用户身份运行 / 退出）
    File,
    /// 查看菜单（立即刷新 / 更新速度 ▸）
    Refresh,
    /// 查看 → 更新速度子菜单（高 / 正常 / 低 / 暂停）
    UpdateSpeed,
    /// 选项菜单（原生视图组 → 分隔线 → 复刻扩展组）
    Options,
    /// 选项 → 设置默认选项卡子菜单
    StartupPage,
    /// 关于菜单（软件名 / 版本 / GitHub / 版权）
    About,
    /// CPU 页绘图区右键菜单（整体利用率 / 逻辑处理器 / 内核时间）
    CpuCtx,
    /// 性能页侧栏右键菜单（摘要视图）
    SidebarCtx,
    /// 性能页大图区右键菜单（图形摘要视图）
    DetailCtx,
    /// 摘要视图内右键菜单（摘要视图勾选）
    SummaryCtx,
    /// 进程行右键菜单（结束进程 / 结束进程树）
    ProcessCtx,
}

/// 摘要视图行点击目标（真机：点行恢复完整模式并选中该资源）
#[derive(Debug, Clone, Copy)]
pub enum SummaryTarget {
    Cpu,
    Memory,
    Swap,
    Gpu,
    Network,
    Disk(usize),
}

/// 消息
#[derive(Debug, Clone)]
pub enum Message {
    /// 采样线程的新快照（Box 避免 enum 尺寸膨胀）
    Tick(Box<Snapshot>),
    PageSelected(Page),
    /// 性能页左侧资源栏选择
    PerfResourceSelected(perf::PerfResource),
    KernelTimeToggled(bool),
    PerCoreToggled(bool),
    ProcessSelected(Option<u32>),
    KillSelected,
    /// 结束进程的 1.5s 后续检查（仍存活则 SIGKILL）
    KillFollowup(u32),
    /// 进程行右键：选中该行并打开进程右键菜单（跟随光标记录位置）
    ProcessCtxOpened(u32),
    /// 右键菜单 → 结束进程树（SIGTERM 整棵子树，1.5s 后 SIGKILL 残留）
    KillProcessTree,
    /// 结束进程树的 1.5s 后续检查（携带 (pid, starttime) 防 PID 复用，仍存活则 SIGKILL）
    KillTreeFollowup(Vec<(u32, u64)>),
    /// 性能页底部 → 打开系统监视器（麒麟 V10 的 ukui-system-monitor）
    OpenSystemMonitor,
    SortSelected(ProcSortKey),
    /// 进程分组折叠切换（应用/后台/系统）
    GroupToggled(usize),
    SensorSelected(Option<String>),
    /// 打开/切换下拉菜单（再点同一项则关闭）
    MenuOpened(MenuKind),
    /// 鼠标悬停折叠菜单项：自动展开对应子菜单（不 toggle）
    MenuHover(MenuKind),
    /// 鼠标移入父菜单普通项：收起当前展开的级联子菜单
    SubmenuHoverClose,
    /// 关闭所有下拉菜单（点击菜单外区域）
    MenuClosed,
    /// 查看 → 立即刷新（不等待采样周期，立即取一次快照）
    RefreshNow,
    /// 查看 → 更新速度选择：None = 暂停，Some(毫秒) = 采样间隔
    RefreshRateSelected(Option<u64>),
    /// 文件 → 退出
    ExitRequested,
    /// 文件 → 以超级用户身份运行（pkexec 提权重启，解锁 DMI 硬件信息）
    RunAsAdmin,
    /// 以超级用户身份运行的结果：Ok(()) = 已拉起提权实例，Err(msg) = 失败原因
    RunAsAdminResult(Result<(), String>),
    /// 清除顶部 toast 提示（3s 后自动触发）
    ClearToast,
    /// 选择某块磁盘的详情页（多盘侧栏）
    PerfDiskSelected(usize),
    /// 切换精简模式视图（Win10 选项 → 精简模式视图）
    CompactToggled(bool),
    /// 切换摘要视图显示图形（真机摘要视图右键 → 显示图形）
    CompactGraphsToggled(bool),
    /// 性能页大图区右键 → 图形摘要视图（进入/退出）
    GraphSummaryToggled(bool),
    /// CPU 页温度叠加曲线开关（右键"温度"）
    CpuTempToggled(bool),
    /// 进程页底部“简略信息(D)”折叠视图切换
    ProcSummaryToggled(bool),
    /// 摘要视图行点击：恢复完整模式并选中对应资源
    SummaryRowOpened(SummaryTarget),
    /// 选项 → 任务栏信息窗（启动/停止置顶贴靠小窗）
    TaskbarPanelToggled(bool),
    /// 选项 → 剪贴板历史（启动/停止采集线程 + Super+V 面板）
    ClipboardToggled(bool),
    /// 选项 → 系统托盘图标（启动/停止 SNI 服务端）
    TrayIconToggled(bool),
    /// 选项 → 核心独占告警开关（默认关闭）
    CoreSpinNotifyToggled(bool),
    /// 关闭核心独占告警横幅
    SpinAlertDismiss,
    /// 告警横幅点击“查看进程”：跳转进程页并选中该 PID
    SpinAlertOpenProcess(u32),
    /// 窗口被拖拽 resize：记录主窗口 Id + 精简模式下记住大小
    WinResized(iced::window::Id, iced::Size),
    /// 延迟二次应用窗口尺寸（UKWM 对 iced resize 偶发丢高度通道）
    ResizeApply(iced::Size),
    /// 服务页：后台采集完成
    ServicesLoaded(Vec<crate::collectors::services::ServiceRow>),
    /// 服务页：选中某服务
    ServiceSelected(String),
    /// 服务页：启动/停止/重启（pkexec 提权）
    ServiceAction(crate::collectors::services::ServiceAction, String),
    /// 服务页：操作完成后重采列表
    ServicesRefresh,
    /// 用户页：会话采集完成
    UsersLoaded(Vec<crate::collectors::users::UserSession>),
    /// 选项 → 显示进程树
    TreeToggled(bool),
    /// 选项 → 打开时默认页面
    StartupPageSelected(Page),
    /// 历史页：区间数据加载完成
    HistoryLoaded(Vec<crate::collectors::history::HistPoint>),
    /// 历史页：切换回溯区间（天数）
    HistoryRangeSelected(u32),
}

/// 每块磁盘的独立历史（活动时间% 与总传输速率）
pub struct DiskHist {
    pub act: RingBuffer<f32>,
    pub bps: RingBuffer<f32>,
}

/// 历史数据（定长环形缓冲，固定内存）
pub struct Histories {
    pub window: usize,
    /// 每核总占用 / 内核占用 / 每核温度（°C）
    pub core_total: Vec<RingBuffer<f32>>,
    pub core_kernel: Vec<RingBuffer<f32>>,
    pub core_temp: Vec<RingBuffer<f32>>,
    /// 全机总占用 / 内核占用
    pub cpu_total: RingBuffer<f32>,
    pub cpu_kernel: RingBuffer<f32>,
    /// CPU 温度（°C，取全部温度传感器最大值；叠加在 CPU 页曲线，真机 btop 口径）
    pub cpu_temp_max: RingBuffer<f32>,
    pub mem_used: RingBuffer<f32>,
    /// Swap 已用量（GB；Swap 独立页曲线）
    pub swap_used: RingBuffer<f32>,
    /// GPU 0 各项指标（Win10 GPU 页多图布局；兆芯 sysdbg 实测可用）
    pub gpu_util: RingBuffer<f32>,
    pub gpu_freq: RingBuffer<f32>,
    pub gpu_temp: RingBuffer<f32>,
    pub gpu_fan: RingBuffer<f32>,
    pub gpu_vram: RingBuffer<f32>,
    pub gpu_shared: RingBuffer<f32>,
    /// 每块磁盘的历史（USB 热插时随快照同步增减）
    pub disks: Vec<DiskHist>,
    pub net_rx: RingBuffer<f32>,
    pub net_tx: RingBuffer<f32>,
    /// 传感器历史（按指标点 id）
    pub sensors: HashMap<String, RingBuffer<f64>>,
}

impl Histories {
    fn new(window: usize) -> Self {
        Self {
            window,
            core_total: Vec::new(),
            core_kernel: Vec::new(),
            core_temp: Vec::new(),
            cpu_total: RingBuffer::with_capacity(window),
            cpu_kernel: RingBuffer::with_capacity(window),
            cpu_temp_max: RingBuffer::with_capacity(window),
            mem_used: RingBuffer::with_capacity(window),
            swap_used: RingBuffer::with_capacity(window),
            gpu_util: RingBuffer::with_capacity(window),
            gpu_freq: RingBuffer::with_capacity(window),
            gpu_temp: RingBuffer::with_capacity(window),
            gpu_fan: RingBuffer::with_capacity(window),
            gpu_vram: RingBuffer::with_capacity(window),
            gpu_shared: RingBuffer::with_capacity(window),
            disks: Vec::new(),
            net_rx: RingBuffer::with_capacity(window),
            net_tx: RingBuffer::with_capacity(window),
            sensors: HashMap::new(),
        }
    }

    fn ensure_core_buffers(&mut self, cores: usize) {
        if self.core_total.len() != cores {
            self.core_total = (0..cores)
                .map(|_| RingBuffer::with_capacity(self.window))
                .collect();
            self.core_kernel = (0..cores)
                .map(|_| RingBuffer::with_capacity(self.window))
                .collect();
            self.core_temp = (0..cores)
                .map(|_| RingBuffer::with_capacity(self.window))
                .collect();
        }
    }

    /// 同步磁盘历史缓冲数量（热插拔：新盘新建，拔出截断）
    fn ensure_disk_buffers(&mut self, disks: usize) {
        if self.disks.len() != disks {
            if self.disks.len() < disks {
                self.disks.extend((self.disks.len()..disks).map(|_| DiskHist {
                    act: RingBuffer::with_capacity(self.window),
                    bps: RingBuffer::with_capacity(self.window),
                }));
            } else {
                self.disks.truncate(disks);
            }
        }
    }
}

/// canvas 缓存（每图一个；数据更新时整体清除重绘）
#[derive(Default)]
pub struct Caches {
    pub cores: Vec<iced::widget::canvas::Cache>,
    /// 性能页大图
    pub cpu: iced::widget::canvas::Cache,
    pub mem: iced::widget::canvas::Cache,
    /// Swap 独立页大图
    pub swap: iced::widget::canvas::Cache,
    /// GPU 页 6 张图（利用率/频率/温度/风扇/专用显存/共享显存）
    pub gpu: [iced::widget::canvas::Cache; 6],
    /// 每块磁盘的大图（活动时间 / 传输速率）与缩略图
    pub disk_act: Vec<iced::widget::canvas::Cache>,
    pub disk_bps: Vec<iced::widget::canvas::Cache>,
    pub thumb_disk: Vec<iced::widget::canvas::Cache>,
    pub net: iced::widget::canvas::Cache,
    /// 性能页侧栏缩略图
    pub thumb_cpu: iced::widget::canvas::Cache,
    pub thumb_mem: iced::widget::canvas::Cache,
    pub thumb_swap: iced::widget::canvas::Cache,
    pub thumb_gpu: iced::widget::canvas::Cache,
    pub thumb_net: iced::widget::canvas::Cache,
    /// 传感器大图与缩略图
    pub sensor: iced::widget::canvas::Cache,
    pub sensor_thumbs: HashMap<String, iced::widget::canvas::Cache>,
}

/// 应用状态
pub struct App {
    pub config: Config,
    pub page: Page,
    pub snap: Snapshot,
    pub hist: Histories,
    pub caches: Caches,
    /// 性能页当前资源
    pub perf_resource: perf::PerfResource,
    /// 性能页当前选中的磁盘（多盘侧栏索引）
    pub perf_disk: usize,
    pub selected_process: Option<u32>,
    pub sort_key: ProcSortKey,
    pub sort_asc: bool,
    /// 进程分组折叠状态（应用/后台/系统）
    pub collapsed: [bool; 3],
    pub selected_sensor: Option<String>,
    /// 上次告警时间（按传感器 id，冷却 300s）
    pub last_notify_ms: HashMap<String, u64>,
    /// 单核死循环独占状态机（正常多核高负荷已内置排除）
    pub spin_monitor: crate::core::spin::CoreSpinMonitor,
    /// 最近一次核心独占告警横幅（显式界面通知，关机/重启或手动忽略前可点击定位进程）
    pub spin_banner: Option<SpinBanner>,
    /// 正在进行后台线程归因采样的核心索引（防止重复扫描）
    pub spin_attr_inflight: std::collections::HashSet<usize>,
    /// 后台归因线程完成结果队列：(core, 完成时间戳ms, 归因)
    pub spin_attr_ready: std::sync::Arc<
        std::sync::Mutex<Vec<(usize, u64, crate::core::spin::CoreAttribution)>>,
    >,
    /// 本地归因结果缓存（供 CoreSpinMonitor 查询）
    pub spin_attr_cache:
        std::collections::HashMap<usize, (u64, crate::core::spin::CoreAttribution)>,
    /// 当前打开的下拉菜单
    pub menu_open: Option<MenuKind>,
    /// 右键菜单打开瞬间的光标位置（打开后固定不变，不随光标移动）
    pub ctx_pos: iced::Point,
    /// 当前窗口尺寸（右键菜单越界翻转用）
    pub win_size: iced::Size,
    /// 主窗口 Id（resize_events 拿到后存入，供切换精简模式 resize）
    win_id: Option<window::Id>,
    /// 服务页列表（进入页签时后台采集，不随采样刷新）
    pub services: Vec<crate::collectors::services::ServiceRow>,
    /// 服务页当前选中服务
    pub selected_service: Option<String>,
    /// 用户页登录会话
    pub sessions: Vec<crate::collectors::users::UserSession>,
    /// 历史页数据（区间天数 + 点集）
    pub history_days: u32,
    pub history_points: Vec<crate::collectors::history::HistPoint>,
    /// 性能页图形摘要视图（大图区右键进入，只显示图无统计区）
    pub graph_summary: bool,
    /// 进程页简略信息折叠视图（只显示应用分组）
    pub proc_summary: bool,
    /// 顶部 toast 提示（用于"以超级用户身份运行"等操作反馈），(内容, 是否错误)
    pub toast: Option<(String, bool)>,
}

impl App {
    fn new() -> Self {
        let config = Config::load();
        // 任务栏信息窗自启：面板自身有 pidfile 防双开，重复 spawn 无副作用
        if config.taskbar_panel {
            spawn_taskbar_panel();
        }
        // 剪贴板历史自启：采集线程 + Super+V 热键在主程序进程内
        if config.clipboard_history {
            crate::clipboard::monitor::start();
        }
        // 系统托盘图标（SNI，Win10 原生托盘图标等价物）：默认开启，可经选项关闭
        if config.tray_icon {
            crate::tray::start();
        }
        let hist = Histories::new(config.window_points);
        let startup_page = Page::from_key(&config.startup_page).unwrap_or(Page::Processes);
        #[allow(unused_mut)]
        let mut app = Self {
            config,
            page: startup_page,
            snap: Snapshot::default(),
            hist,
            caches: Caches::default(),
            perf_resource: perf::PerfResource::Cpu,
            perf_disk: 0,
            selected_process: None,
            sort_key: ProcSortKey::Cpu,
            sort_asc: false,
            collapsed: [false; 3],
            selected_sensor: None,
            last_notify_ms: HashMap::new(),
            spin_monitor: crate::core::spin::CoreSpinMonitor::default(),
            spin_banner: None,
            spin_attr_inflight: std::collections::HashSet::new(),
            spin_attr_ready: std::sync::Arc::new(std::sync::Mutex::new(Vec::new())),
            spin_attr_cache: std::collections::HashMap::new(),
            menu_open: None,
            ctx_pos: iced::Point::ORIGIN,
            win_size: FULL_WINDOW,
            win_id: None,
            services: Vec::new(),
            selected_service: None,
            sessions: Vec::new(),
            history_days: 1,
            history_points: Vec::new(),
            toast: None,
            graph_summary: false,
            proc_summary: false,
        };
        // 外观预览（仅 Windows 构建）：用环境变量指定初始页面/资源，便于逐页截图对照
        #[cfg(windows)]
        app.apply_preview_overrides();
        app
    }

    /// Windows 外观预览：读取 WIN10TASKMON_PREVIEW_* 环境变量设置初始视图
    #[cfg(windows)]
    fn apply_preview_overrides(&mut self) {
        if let Ok(v) = std::env::var("WIN10TASKMON_PREVIEW_PAGE") {
            if let Some(p) = Page::from_key(v.trim()) {
                self.page = p;
            }
        }
        if let Ok(v) = std::env::var("WIN10TASKMON_PREVIEW_RESOURCE") {
            self.perf_resource = match v.trim() {
                "memory" => perf::PerfResource::Memory,
                "swap" => perf::PerfResource::Swap,
                "gpu" => perf::PerfResource::Gpu,
                "disk" => perf::PerfResource::Disk,
                "network" => perf::PerfResource::Network,
                _ => perf::PerfResource::Cpu,
            };
        }
        if std::env::var("WIN10TASKMON_PREVIEW_COMPACT").is_ok() {
            self.config.compact = true;
        }
        if std::env::var("WIN10TASKMON_PREVIEW_PROC_SUMMARY").is_ok() {
            self.proc_summary = true;
        }
        if std::env::var("WIN10TASKMON_PREVIEW_GRAPH_SUMMARY").is_ok() {
            self.graph_summary = true;
        }
    }

    // ---------------- 订阅（采样线程） ----------------

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(sampler),
            // 窗口 resize 事件：拿主窗口 Id + 精简模式记住拖拽大小
            window::resize_events().map(|(id, size)| Message::WinResized(id, size)),
            // 光标位置静默记录到静态量：不产生 Message、不触发重绘。
            // 右键菜单只在打开瞬间读取一次位置，之后固定不跟随光标。
            iced::event::listen_with(|event, _status, _id| -> Option<Message> {
                if let iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) = event {
                    CURSOR_X_BITS.store(position.x.to_bits(), std::sync::atomic::Ordering::Relaxed);
                    CURSOR_Y_BITS.store(position.y.to_bits(), std::sync::atomic::Ordering::Relaxed);
                }
                None
            }),
        ])
    }

    /// 摘要视图窗口尺寸：真机固定默认 250x498（不持久化：resize_events
    /// 回存程序化尺寸会形成反馈环，且用户要求默认宽度恒定）
    fn compact_window_size(&self) -> (u32, u32) {
        (
            COMPACT_WINDOW.width as u32,
            COMPACT_WINDOW.height as u32,
        )
    }

    /// 图形摘要视图窗口尺寸（真机图实测：每资源有各自默认大小）：
    /// CPU 494x346、内存 494x358、Swap 494x386、磁盘 494x406、
    /// 网络 494x410、GPU 494x489（真机 17 号参考图实测）
    fn graph_summary_window_size(&self) -> iced::Size {
        use perf::PerfResource as R;
        match self.perf_resource {
            R::Cpu => iced::Size::new(494.0, 346.0),
            R::Memory => iced::Size::new(494.0, 358.0),
            R::Swap => iced::Size::new(494.0, 386.0),
            R::Disk => iced::Size::new(494.0, 406.0),
            R::Network => iced::Size::new(494.0, 410.0),
            R::Gpu => iced::Size::new(494.0, 489.0),
        }
    }

    /// 单次对主窗口应用尺寸（ResizeApply 重试用，不再叠加延迟）
    fn resize_main_once(size: iced::Size) -> Task<Message> {
        window::latest().then(move |opt| match opt {
            Some(id) => window::resize(id, size),
            None => Task::none(),
        })
    }

    /// 对主窗口应用尺寸（含延迟重试；UKWM 下 iced window::resize
    /// 偶发只应用宽度不应用高度，150ms 后二次下发保证生效）
    fn resize_main(size: iced::Size) -> Task<Message> {
        Task::batch([
            window::latest().then(move |opt| match opt {
                Some(id) => window::resize(id, size),
                None => Task::none(),
            }),
            Task::perform(
                async {
                    futures_timer::Delay::new(std::time::Duration::from_millis(150)).await;
                },
                move |_| Message::ResizeApply(size),
            ),
        ])
    }

    // ---------------- 更新 ----------------

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick(snap) => {
                // 任务栏信息窗数据源：每 tick 导出摘要（原子写，面板轮询读）
                taskbar::export::write_summary(&snap);
                // 托盘图标数据源：CPU 占用变化时重绘柱状图并变色
                crate::tray::update_cpu_percent(snap.cpu.overall.total);
                // 托盘悬浮提示：内存占用
                let mem_pct = if snap.memory.total_bytes > 0 {
                    snap.memory.total_bytes.saturating_sub(snap.memory.available_bytes) as f64
                        * 100.0
                        / snap.memory.total_bytes as f64
                } else {
                    0.0
                };
                crate::tray::update_mem_percent(mem_pct as f32);
                self.apply_snapshot(*snap);
                Task::none()
            }
            Message::PageSelected(page) => {
                self.page = page;
                // 服务页进入时后台采集一次（systemctl 调用较重，不进采样循环）
                if page == Page::Services {
                    return Task::perform(
                        async { crate::collectors::services::list_services() },
                        Message::ServicesLoaded,
                    );
                }
                if page == Page::Users {
                    return Task::perform(
                        async { crate::collectors::users::list_sessions() },
                        Message::UsersLoaded,
                    );
                }
                if page == Page::History {
                    let days = self.history_days;
                    return Task::perform(
                        async move { crate::collectors::history::read_recent(days) },
                        Message::HistoryLoaded,
                    );
                }
                Task::none()
            }
            Message::UsersLoaded(sessions) => {
                self.sessions = sessions;
                Task::none()
            }
            Message::HistoryLoaded(points) => {
                self.history_points = points;
                Task::none()
            }
            Message::HistoryRangeSelected(days) => {
                self.history_days = days;
                Task::perform(
                    async move { crate::collectors::history::read_recent(days) },
                    Message::HistoryLoaded,
                )
            }
            Message::ServicesLoaded(rows) => {
                self.services = rows;
                Task::none()
            }
            Message::ServiceSelected(unit) => {
                self.selected_service = Some(unit);
                Task::none()
            }
            Message::ServiceAction(act, unit) => {
                // pkexec 阻塞调用放线程池；完成后重采列表
                Task::perform(
                    async move { act.exec(&unit) },
                    move |ok| {
                        let _ = ok;
                        Message::ServicesRefresh
                    },
                )
            }
            Message::ServicesRefresh => {
                Task::perform(
                    async { crate::collectors::services::list_services() },
                    Message::ServicesLoaded,
                )
            }
            Message::PerfResourceSelected(res) => {
                self.perf_resource = res;
                Task::none()
            }
            Message::KernelTimeToggled(v) => {
                self.config.show_kernel_time = v;
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::CpuTempToggled(v) => {
                self.config.show_cpu_temp = v;
                self.config.save();
                self.menu_open = None;
                // CPU 主图与侧栏缩略图都需重绘
                self.caches.cpu = iced::widget::canvas::Cache::default();
                self.caches.thumb_cpu = iced::widget::canvas::Cache::default();
                Task::none()
            }
            Message::PerCoreToggled(v) => {
                self.config.per_core = v;
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::MenuOpened(kind) => {
                // 再点同一项则收起，点其它项则切换
                let next = if self.menu_open == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
                if next.is_some() {
                    // 菜单打开瞬间记录一次位置（之后固定，不跟随光标移动）
                    let cx = f32::from_bits(CURSOR_X_BITS.load(std::sync::atomic::Ordering::Relaxed));
                    let cy = f32::from_bits(CURSOR_Y_BITS.load(std::sync::atomic::Ordering::Relaxed));
                    self.ctx_pos = iced::Point::new(cx, cy);
                }
                self.menu_open = next;
                Task::none()
            }
            Message::MenuHover(kind) => {
                // 悬停折叠项自动展开对应子菜单（父菜单保持显示）。
                // 与 MenuOpened 不同：只设置、不 toggle，避免悬停时反复开合。
                self.menu_open = Some(kind);
                Task::none()
            }
            Message::SubmenuHoverClose => {
                // 鼠标移入父菜单其它普通项时收起子菜单，回到父菜单
                if let Some(parent) = self.menu_open.and_then(parent_of_submenu) {
                    self.menu_open = Some(parent);
                }
                Task::none()
            }
            Message::MenuClosed => {
                self.menu_open = None;
                Task::none()
            }
            Message::RefreshNow => {
                self.menu_open = None;
                let enable_hwmon = self.config.enable_hwmon;
                Task::perform(
                    async move {
                        collect_all(&mut crate::collectors::build_sources(enable_hwmon))
                    },
                    |snap| Message::Tick(Box::new(snap)),
                )
            }
            Message::RefreshRateSelected(rate) => {
                match rate {
                    Some(ms) => {
                        self.config.sample_interval_ms = ms;
                        self.config.paused = false;
                    }
                    None => self.config.paused = true,
                }
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::RunAsAdmin => {
                self.menu_open = None;
                #[cfg(unix)]
                {
                    run_as_admin_impl(self)
                }
                #[cfg(windows)]
                {
                    self.toast = Some(("Windows 预览版暂不支持提权重启".to_string(), true));
                    iced::Task::perform(
                        futures_timer::Delay::new(std::time::Duration::from_millis(3000)),
                        |_| Message::ClearToast,
                    )
                }
            }
            Message::PerfDiskSelected(idx) => {
                self.perf_disk = idx;
                self.perf_resource = perf::PerfResource::Disk;
                Task::none()
            }
            Message::CompactToggled(v) => {
                self.config.compact = v;
                self.config.save();
                self.menu_open = None;
                // 真机行为：切摘要视图时窗口缩到左侧栏默认小窗（250x498），
                // 切回恢复完整尺寸
                let size = if v {
                    let (w, h) = self.compact_window_size();
                    iced::Size::new(w as f32, h as f32)
                } else {
                    FULL_WINDOW
                };
                Self::resize_main(size)
            }
            Message::GraphSummaryToggled(v) => {
                self.graph_summary = v;
                self.menu_open = None;
                // 真机行为：进入图形摘要视图时按资源缩放到各自默认大小
                let size = if v {
                    self.graph_summary_window_size()
                } else {
                    FULL_WINDOW
                };
                Self::resize_main(size)
            }
            Message::ProcSummaryToggled(v) => {
                self.proc_summary = v;
                self.menu_open = None;
                // 真机行为：简略信息折叠视图默认 365x365
                let size = if v { PROC_SUMMARY_WINDOW } else { FULL_WINDOW };
                Self::resize_main(size)
            }
            Message::ResizeApply(size) => Self::resize_main_once(size),
            Message::CompactGraphsToggled(v) => {
                self.config.compact_graphs = v;
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::TreeToggled(v) => {
                self.config.proc_tree = v;
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::StartupPageSelected(page) => {
                self.config.startup_page = page.key().to_string();
                self.config.save();
                self.menu_open = None;
                Task::none()
            }
            Message::SummaryRowOpened(target) => {
                match target {
                    SummaryTarget::Cpu => self.perf_resource = perf::PerfResource::Cpu,
                    SummaryTarget::Memory => self.perf_resource = perf::PerfResource::Memory,
                    SummaryTarget::Swap => self.perf_resource = perf::PerfResource::Swap,
                    SummaryTarget::Gpu => self.perf_resource = perf::PerfResource::Gpu,
                    SummaryTarget::Network => self.perf_resource = perf::PerfResource::Network,
                    SummaryTarget::Disk(i) => {
                        self.perf_disk = i;
                        self.perf_resource = perf::PerfResource::Disk;
                    }
                }
                self.config.compact = false;
                self.graph_summary = false;
                self.config.save();
                self.menu_open = None;
                // 真机行为：点摘要行恢复完整模式（窗口同步恢复完整尺寸）
                Self::resize_main(FULL_WINDOW)
            }
            Message::TaskbarPanelToggled(v) => {
                self.config.taskbar_panel = v;
                self.config.save();
                self.menu_open = None;
                if v {
                    spawn_taskbar_panel();
                } else {
                    stop_taskbar_panel();
                }
                Task::none()
            }
            Message::TrayIconToggled(v) => {
                self.config.tray_icon = v;
                self.config.save();
                self.menu_open = None;
                if v {
                    crate::tray::start();
                } else {
                    crate::tray::stop();
                }
                Task::none()
            }
            Message::CoreSpinNotifyToggled(v) => {
                self.config.core_spin_notify = v;
                self.config.save();
                self.menu_open = None;
                if !v {
                    self.spin_monitor.reset();
                    self.spin_banner = None;
                    self.spin_attr_cache.clear();
                    self.spin_attr_inflight.clear();
                }
                Task::none()
            }
            Message::SpinAlertDismiss => {
                self.spin_banner = None;
                Task::none()
            }
            Message::SpinAlertOpenProcess(pid) => {
                self.page = Page::Processes;
                self.proc_summary = false;
                self.selected_process = Some(pid);
                self.spin_banner = None;
                Task::none()
            }
            Message::ClipboardToggled(v) => {
                self.config.clipboard_history = v;
                self.config.save();
                self.menu_open = None;
                if v {
                    // 启动采集 + 呼出面板确认可用（Super+V 随时可开关）
                    crate::clipboard::monitor::start();
                    crate::clipboard::monitor::spawn_panel();
                } else {
                    crate::clipboard::monitor::stop();
                    crate::clipboard::monitor::stop_panel();
                }
                Task::none()
            }
            Message::WinResized(id, size) => {
                self.win_id = Some(id);
                self.win_size = size;
                Task::none()
            }

            Message::ExitRequested => iced::exit(),
            Message::ClearToast => {
                self.toast = None;
                Task::none()
            }
            Message::RunAsAdminResult(Ok(())) => {
                // 提权实例已启动，当前实例应已退出；此分支仅作防御
                Task::none()
            }
            Message::RunAsAdminResult(Err(msg)) => {
                self.toast = Some((msg, true));
                iced::Task::perform(
                    futures_timer::Delay::new(std::time::Duration::from_millis(3000)),
                    |_| Message::ClearToast,
                )
            }
            Message::ProcessSelected(pid) => {
                self.selected_process = pid;
                Task::none()
            }
            Message::KillSelected => {
                self.menu_open = None;
                self.kill_selected()
            }
            Message::KillFollowup(pid) => {
                let alive = self.snap.processes.iter().any(|p| p.pid == pid);
                if alive {
                    // 1.5s 后仍存活 → 强制结束；同样核对护栏，防 PID 复用误杀
                    #[cfg(unix)]
                    {
                        let ancestors = self_ancestors();
                        if is_safe_pid(pid) && !ancestors.contains(&pid) {
                            unsafe {
                                libc::kill(pid as i32, libc::SIGKILL)
                            };
                        }
                    }
                    #[cfg(not(unix))]
                    let _ = (alive, pid);
                }
                Task::none()
            }
            Message::ProcessCtxOpened(pid) => {
                // 右键行时选中该进程；菜单打开后位置固定，不再跟随光标跳动
                self.selected_process = Some(pid);
                if self.menu_open != Some(MenuKind::ProcessCtx) {
                    let cx =
                        f32::from_bits(CURSOR_X_BITS.load(std::sync::atomic::Ordering::Relaxed));
                    let cy =
                        f32::from_bits(CURSOR_Y_BITS.load(std::sync::atomic::Ordering::Relaxed));
                    self.ctx_pos = iced::Point::new(cx, cy);
                    self.menu_open = Some(MenuKind::ProcessCtx);
                }
                Task::none()
            }
            Message::KillProcessTree => {
                self.menu_open = None;
                self.kill_process_tree()
            }
            Message::KillTreeFollowup(targets) => {
                #[cfg(unix)]
                {
                    let ancestors = self_ancestors();
                    let proc_root = std::path::Path::new("/proc");
                    unsafe {
                        for (pid, starttime) in targets {
                            // 三重复核：安全护栏 + starttime 未变（排除 PID 复用）+ 进程仍在
                            if is_safe_pid(pid)
                                && !ancestors.contains(&pid)
                                && proc_starttime(pid, proc_root) == Some(starttime)
                            {
                                libc::kill(pid as i32, libc::SIGKILL);
                            }
                        }
                    }
                }
                #[cfg(not(unix))]
                let _ = targets;
                Task::none()
            }
            Message::OpenSystemMonitor => self.open_system_monitor(),
            Message::SortSelected(key) => {
                if self.sort_key == key {
                    self.sort_asc = !self.sort_asc;
                } else {
                    self.sort_key = key;
                    self.sort_asc = false;
                }
                Task::none()
            }
            Message::GroupToggled(idx) => {
                if idx < self.collapsed.len() {
                    self.collapsed[idx] = !self.collapsed[idx];
                }
                Task::none()
            }
            Message::SensorSelected(id) => {
                self.selected_sensor = id;
                Task::none()
            }
        }
    }

    fn apply_snapshot(&mut self, snap: Snapshot) {
        let cores = snap.cpu.cores.len();
        self.hist.ensure_core_buffers(cores);
        if self.caches.cores.len() != cores {
            self.caches.cores = (0..cores)
                .map(|_| iced::widget::canvas::Cache::default())
                .collect();
        }

        for (i, usage) in snap.cpu.cores.iter().enumerate() {
            self.hist.core_total[i].push(usage.total);
            self.hist.core_kernel[i].push(usage.kernel);
        }
        self.hist.cpu_total.push(snap.cpu.overall.total);
        self.hist.cpu_kernel.push(snap.cpu.overall.kernel);
        // CPU 主图温度：只取 CPU 温度传感器（coretemp/k10temp/zhaoxin_cputemp 等）
        // 的峰值，避免混入 NVMe/主板/GPU 温度导致虚线跳到无关温度区间
        let core_temps = perf::cpu_core_temps_from_snap(&snap);
        let temp_max = core_temps
            .iter()
            .map(|(_, v)| *v)
            .fold(0.0f64, f64::max);
        self.hist.cpu_temp_max.push(temp_max as f32);
        // 每核温度历史：按核号匹配（label Core N 或芯片实例号）；该核无温度读数时
        // 保持上一有效值而非推 0（推 0 会把曲线拉到图底，破坏温度曲线动态）
        for (i, buf) in self.hist.core_temp.iter_mut().enumerate().take(cores) {
            let prev = buf.iter().last().copied().unwrap_or(0.0);
            let t = core_temps
                .iter()
                .find(|(idx, _)| *idx as usize == i)
                .map(|(_, v)| *v as f32)
                .filter(|v| *v > 0.0)
                .unwrap_or(prev);
            buf.push(t);
        }
        // 与内存/Swap 标题、侧栏统一 1024 进制（1 GB = 1024³ 字节）
        self.hist
            .mem_used
            .push(snap.memory.used_bytes() as f32 / BYTES_PER_GB as f32);
        // Swap 已用（GB，1024 进制对齐 Win10）：无 Swap 时恒 0，曲线平线
        self.hist.swap_used.push(
            (snap.memory.swap_total_bytes.saturating_sub(snap.memory.swap_free_bytes))
                as f32
                / BYTES_PER_GB as f32,

        );
        // GPU 0 多图指标（无 GPU/读不到时平线 0）
        let gpu = snap.gpus.first();
        self.hist
            .gpu_util
            .push(gpu.and_then(|g| g.utilization).unwrap_or(0.0));
        self.hist
            .gpu_freq
            .push(gpu.and_then(|g| g.freq_mhz).unwrap_or(0) as f32);
        self.hist
            .gpu_temp
            .push(gpu.and_then(|g| g.temp_c).unwrap_or(0.0));
        self.hist
            .gpu_fan
            .push(gpu.and_then(|g| g.fan_pct).unwrap_or(0.0));
        self.hist
            .gpu_vram
            .push(gpu.and_then(|g| g.mem_used_mb).unwrap_or(0.0) as f32);
        // 共享 GPU 内存（核显占用系统内存：以系统已用内存作为口径）
        let shared_mb = snap.memory.used_bytes() as f32 / BYTES_PER_MB as f32;
        self.hist.gpu_shared.push(shared_mb);
        // 多盘历史：先同步数量再推入（USB 热插增减）
        self.hist.ensure_disk_buffers(snap.disks.len());
        if self.caches.disk_act.len() != snap.disks.len() {
            self.caches.disk_act = (0..snap.disks.len())
                .map(|_| iced::widget::canvas::Cache::default())
                .collect();
            self.caches.disk_bps = (0..snap.disks.len())
                .map(|_| iced::widget::canvas::Cache::default())
                .collect();
            self.caches.thumb_disk = (0..snap.disks.len())
                .map(|_| iced::widget::canvas::Cache::default())
                .collect();
        }
        for (i, d) in snap.disks.iter().enumerate() {
            if let Some(h) = self.hist.disks.get_mut(i) {
                h.act.push(d.activity_pct);
                h.bps.push((d.read_bps + d.write_bps) as f32);
            }
        }
        self.hist.net_rx.push(snap.network.rx_bps as f32);
        self.hist.net_tx.push(snap.network.tx_bps as f32);

        for p in &snap.sensors.points {
            let rb = self
                .hist
                .sensors
                .entry(p.id.clone())
                .or_insert_with(|| RingBuffer::with_capacity(self.hist.window));
            rb.push(p.value);
            self.caches.sensor_thumbs.entry(p.id.clone()).or_default();
        }

        // 自动选中第一个传感器
        if self.selected_sensor.is_none() {
            if let Some(first) = snap.sensors.points.first() {
                self.selected_sensor = Some(first.id.clone());
            }
        }

        self.check_alarms(&snap);
        self.check_core_spin(&snap);

        // 清缓存 → 下一次绘制重建
        for c in &self.caches.cores {
            c.clear();
        }
        self.caches.cpu.clear();
        self.caches.mem.clear();
        self.caches.swap.clear();
        for c in &self.caches.gpu {
            c.clear();
        }
        for c in self.caches.disk_act.iter().chain(self.caches.disk_bps.iter()) {
            c.clear();
        }
        self.caches.net.clear();
        self.caches.sensor.clear();
        self.caches.thumb_cpu.clear();
        self.caches.thumb_mem.clear();
        self.caches.thumb_swap.clear();
        self.caches.thumb_gpu.clear();
        for c in self.caches.thumb_disk.iter() {
            c.clear();
        }
        self.caches.thumb_net.clear();
        for c in self.caches.sensor_thumbs.values() {
            c.clear();
        }

        self.snap = snap;
    }

    /// 高温告警：边沿触发 + 每传感器 300s 冷却；占位假值不告警
    fn check_alarms(&mut self, snap: &Snapshot) {
        if !self.config.notify_enabled {
            return;
        }
        let now = snap.timestamp_ms;
        for p in &snap.sensors.points {
            if p.placeholder || p.kind != crate::core::metric::SensorKind::Temperature {
                continue;
            }
            let over = p.value >= self.config.high_temp_threshold
                || p.crit.is_some_and(|c| p.value >= c * 0.95);
            if !over {
                continue;
            }
            let cooldown = 300_000;
            let last = self.last_notify_ms.get(&p.id).copied().unwrap_or(0);
            if now.saturating_sub(last) < cooldown {
                continue;
            }
            self.last_notify_ms.insert(p.id.clone(), now);
            self.notify(
                t("高温告警", "High temperature alert"),
                &tformat!(
                    "{} {} 高于 {:.0}℃（当前 {:.1}℃）", "{} {} above {:.0}°C (currently {:.1}°C)",
                    p.chip, p.label, self.config.high_temp_threshold, p.value
                ),
            );
        }
    }

    fn notify(&self, summary: &str, body: &str) {
        let _ = std::process::Command::new("notify-send")
            .args(["-a", "win10taskmon", summary, body])
            .spawn();
    }

    /// 核心独占告警：critical 紧急级别桌面通知（不被普通免打扰直接静默）
    fn notify_critical(&self, summary: &str, body: &str) {
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("notify-send")
                .args(["-u", "critical", "-t", "20000", "-a", "win10taskmon", summary, body])
                .spawn();
        }
        #[cfg(not(unix))]
        let _ = (summary, body);
    }

    /// 单核死循环独占检查：受 config.core_spin_notify 控制（默认关）。
    /// 正常多核高负荷的排除规则见 core::spin::CoreSpinMonitor。
    /// 归因采用后台线程对目标核上的线程做 utime+stime 双采样实测（不阻塞 UI）。
    fn check_core_spin(&mut self, snap: &Snapshot) {
        if !self.config.core_spin_notify {
            return;
        }
        // 1. 回收已完成的后台线程归因结果
        if let Ok(mut done) = self.spin_attr_ready.lock() {
            for (core, ts, ca) in done.drain(..) {
                self.spin_attr_inflight.remove(&core);
                self.spin_attr_cache.insert(core, (ts, ca));
            }
        }
        self.spin_attr_cache
            .retain(|_, (ts, _)| snap.timestamp_ms.saturating_sub(*ts) <= crate::core::spin::ATTR_CACHE_TTL_MS);

        let core_pct: Vec<f32> = snap.cpu.cores.iter().map(|c| c.total).collect();
        let own_pid = std::process::id();
        let step = self.spin_monitor.update(
            &core_pct,
            snap.cpu.overall.total,
            &snap.processes,
            own_pid,
            snap.timestamp_ms,
            &self.spin_attr_cache,
        );

        // 2. 对满 30s 待归因的核心启动后台双采样线程（每核同一时刻最多一个）
        for core in step.need_attribution {
            if self.spin_attr_inflight.contains(&core) {
                continue;
            }
            self.spin_attr_inflight.insert(core);
            let ready = self.spin_attr_ready.clone();
            std::thread::spawn(move || {
                let ca = crate::core::spin::measure_core_attribution(core, own_pid);
                let ts = crate::core::metric::now_ms();
                if let Ok(mut q) = ready.lock() {
                    q.push((core, ts, ca));
                }
            });
        }

        // 3. 发出显式通知（桌面 critical 通知 + 界面横幅）
        for a in step.alerts {
            let body = if let Some(core_pct) = a.measured_core_pct {
                match a.top_tid {
                    Some(tid) => tformat!(
                        "核心 #{} 持续满载 {} 秒。线程实测归因：{} (PID {}) 的线程 TID {} 占用该核 {:.0}%（该进程共 {} 个活跃线程在此核）。正常多核高负荷已排除。",
                        "Core #{} pinned for {} s. Thread-level attribution: {} (PID {}) thread TID {} uses {:.0}% of this core ({} active threads of this process on it). Normal multi-core load excluded.",
                        a.core + 1,
                        a.seconds,
                        a.proc_name,
                        a.pid.unwrap_or(0),
                        tid,
                        core_pct,
                        a.threads_on_core
                    ),
                    None => tformat!(
                        "核心 #{} 持续满载 {} 秒。归因：{} (PID {}) 实测占用该核 {:.0}%。正常多核高负荷已排除。",
                        "Core #{} pinned for {} s. Attribution: {} (PID {}) uses {:.0}% of this core. Normal multi-core load excluded.",
                        a.core + 1,
                        a.seconds,
                        a.proc_name,
                        a.pid.unwrap_or(0),
                        core_pct
                    ),
                }
            } else {
                tformat!(
                    "核心 #{} 被持续独占 {} 秒（≥95%）。疑似进程：{} (PID {})（未测到单一主导线程）。正常多核高负荷已排除。",
                    "Core #{} pinned for {} s (>=95%). Suspected process: {} (PID {}) (no single dominant thread measured). Normal multi-core load excluded.",
                    a.core + 1,
                    a.seconds,
                    a.proc_name,
                    a.pid.unwrap_or(0)
                )
            };
            self.notify_critical(t("核心独占告警", "Core pinned alert"), &body);
            self.spin_banner = Some(SpinBanner {
                body,
                pid: a.pid,
            });
        }
    }

    /// 弹出一条 3 秒自动消失的提示条
    fn toast_msg(&mut self, msg: String, is_err: bool) -> Task<Message> {
        self.toast = Some((msg, is_err));
        Task::perform(
            futures_timer::Delay::new(Duration::from_millis(3000)),
            |_| Message::ClearToast,
        )
    }

    fn kill_selected(&mut self) -> Task<Message> {
        let Some(pid) = self.selected_process else {
            return Task::none();
        };
        #[cfg(unix)]
        {
            let ancestors = self_ancestors();
            if pid <= 2 || !is_safe_pid(pid) || ancestors.contains(&pid) {
                return self.toast_msg(
                    t(
                        "不能结束系统关键进程或当前程序的父进程",
                        "Cannot end a critical system process or an ancestor of this program",
                    )
                    .to_string(),
                    true,
                );
            }
            let ret = unsafe { libc::kill(pid as i32, libc::SIGTERM) };
            if ret != 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EPERM) {
                    return self.toast_msg(
                        t(
                            "权限不足：需以超级用户运行才能结束该进程",
                            "Permission denied: run as superuser to end this process",
                        )
                        .to_string(),
                        true,
                    );
                }
                if err.raw_os_error() != Some(libc::ESRCH) {
                    return self.toast_msg(format!("结束进程失败：{err}"), true);
                }
            }
        }
        Task::perform(
            async move {
                futures_timer::Delay::new(Duration::from_millis(1500)).await;
                pid
            },
            Message::KillFollowup,
        )
    }

    /// 结束进程树（右键菜单）：自底向上 SIGTERM，1.5s 后对仍存活者（含期间新
    /// 派生的子进程）SIGKILL。
    ///
    /// 逻辑 / 技术 / 权限三重护栏：
    /// 1. **防自杀与防误杀会话**：拒绝 pid ≤ 2（swapper/kthreadd），并计算当前
    ///    进程自身的完整祖先链；若目标树包含自身或任一祖先，整体拒绝执行；
    /// 2. **精确拓扑与竞态**：复用 `parse_proc_stat` 以最后一个 ')' 切分 comm
    ///    （兼容含空格/括号的进程名），BFS 收集整棵子树并按深度降序（先子后父）
    ///    发信号；SIGKILL 阶段按 root 二次补扫 `/proc`，覆盖新派生子进程；
    /// 3. **权限反馈**：逐个检查 `kill(2)` 返回值，忽略 ESRCH（已退出），对
    ///    EPERM（普通用户无权结束他人/root 进程）明确提示需以超级用户运行，
    ///    绝不静默失败或谎报成功。
    fn kill_process_tree(&mut self) -> Task<Message> {
        #[cfg(not(unix))]
        {
            return self.toast_msg(
                t(
                    "Windows 预览版暂不支持结束进程树",
                    "End process tree is unavailable in Windows preview",
                )
                .to_string(),
                true,
            );
        }
        #[cfg(unix)]
        {
            let Some(root) = self.selected_process else {
                return Task::none();
            };
            let ancestors = self_ancestors();
            let proc_root = std::path::Path::new("/proc");
            let tree = collect_tree_with_depth(root, proc_root);
            // 拒绝系统关键进程，以及树中混入自身/任一祖先的拓扑（含 PID 复用防护）
            if root <= 2
                || tree.iter().any(|&(p, _)| p <= 2 || !is_safe_pid(p) || ancestors.contains(&p))
            {
                return self.toast_msg(
                    t(
                        "不能结束系统关键进程或当前程序的父进程",
                        "Cannot end a critical system process or an ancestor of this program",
                    )
                    .to_string(),
                    true,
                );
            }
            // 按深度降序（先 deepest 子进程，再父进程），防止父进程临终前再派生子进程。
            // 同时记录每个 pid 的 starttime，供 1.5s 后核对身份、排除 PID 复用误杀。
            let mut ordered = tree;
            ordered.sort_by_key(|&(_, depth)| std::cmp::Reverse(depth));
            let targets: Vec<(u32, u64)> = ordered
                .into_iter()
                .filter_map(|(p, _)| proc_starttime(p, proc_root).map(|st| (p, st)))
                .collect();
            let root_starttime = proc_starttime(root, proc_root);

            let mut sent = 0usize;
            let mut eperm = 0usize;
            let mut other_err = 0usize;
            unsafe {
                for &(pid, _) in &targets {
                    let ret = libc::kill(pid as i32, libc::SIGTERM);
                    if ret == 0 {
                        sent += 1;
                    } else {
                        match std::io::Error::last_os_error().raw_os_error() {
                            Some(libc::EPERM) => eperm += 1,
                            Some(libc::ESRCH) => {}
                            _ => other_err += 1,
                        }
                    }
                }
            }
            let msg = if eperm > 0 {
                format!(
                    "{}{}：已向 {sent} 个进程发出结束信号，{eperm} 个权限不足（需以超级用户运行）",
                    t("结束进程树", "End process tree"),
                    if other_err > 0 { format!("，{other_err} 个失败") } else { String::new() }
                )
            } else {
                format!(
                    "{}：已向 {sent} 个进程发出结束信号{}",
                    t("结束进程树", "End process tree"),
                    if other_err > 0 { format!("，{other_err} 个失败") } else { String::new() }
                )
            };
            let toast_task = self.toast_msg(msg, eperm > 0 || other_err > 0);
            // 1.5s 后二次补扫（覆盖期间新派生子进程）；仅当 root 身份未变时才补扫，避免 PID 复用误杀
            let followup = Task::perform(
                async move {
                    futures_timer::Delay::new(Duration::from_millis(1500)).await;
                    let proc_root = std::path::Path::new("/proc");
                    let mut all = targets;
                    if root_starttime.is_some()
                        && proc_starttime(root, proc_root) == root_starttime
                    {
                        for (p, _) in collect_tree_with_depth(root, proc_root) {
                            if !all.iter().any(|&(pid, _)| pid == p) {
                                if let Some(st) = proc_starttime(p, proc_root) {
                                    all.push((p, st));
                                }
                            }
                        }
                    }
                    all
                },
                Message::KillTreeFollowup,
            );
            Task::batch([toast_task, followup])
        }
    }

    // ---------------- 视图 ----------------

    /// 打开麒麟 V10 自带的「系统监视器」（对应 Win10 性能页「打开资源监视器」）
    fn open_system_monitor(&mut self) -> Task<Message> {
        for name in [
            "ukui-system-monitor",
            "gnome-system-monitor",
            "ksysguard",
            "xfce4-taskmanager",
            "mate-system-monitor",
        ] {
            match std::process::Command::new(name).spawn() {
                Ok(_) => {
                    return self.toast_msg(format!("{}：{name}", t("已打开", "Opened")), false);
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return self.toast_msg(
                        format!("{}：{e}", t("打开系统监视器失败", "Failed to open System Monitor")),
                        true,
                    );
                }
            }
        }
        self.toast_msg(
            t(
                "未找到系统自带的系统监视器",
                "No built-in System Monitor found",
            )
            .to_string(),
            true,
        )
    }

    /// 全局底部栏（Win10 原版所有页签左下角常驻「^ 简略信息」）：
    /// 性能页额外显示蓝色「打开系统监视器」链接（对应 Win10「打开资源监视器」）。
    fn bottom_bar(&self) -> iced::Element<'_, Message> {
        let mut left: Vec<iced::Element<'_, Message>> = vec![process::win_button(
            t("^ 简略信息", "^ Fewer details"),
            true,
            Message::ProcSummaryToggled(true),
        )];
        if self.page == Page::Performance {
            left.push(Space::new().width(8).into());
            left.push(
                iced::widget::button(
                    row![
                        text("ⓘ ".to_string())
                            .size(12)
                            .font(UI_FONT)
                            .color(theme::ACCENT),
                        text(t("打开系统监视器", "Open System Monitor").to_string())
                            .size(12)
                            .font(UI_FONT)
                            .color(theme::ACCENT),
                    ],
                )
                .on_press(Message::OpenSystemMonitor)
                .padding([2, 4])
                .style(|_, status| iced::widget::button::Style {
                    background: match status {
                        iced::widget::button::Status::Hovered => {
                            Some(iced::Background::Color(theme::ROW_HOVER))
                        }
                        _ => None,
                    },
                    ..Default::default()
                })
                .into(),
            );
        }
        left.push(Space::new().width(Fill).into());
        let content = left
            .into_iter()
            .fold(row![].align_y(iced::alignment::Vertical::Center), |r, e| r.push(e));
        container(content)
            .padding([5, 10])
            .width(Fill)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                border: iced::Border {
                    color: theme::BORDER,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into()
    }

    /// 按菜单种类返回对应下拉菜单内容（供级联叠加复用）
    fn dropdown_for(&self, kind: MenuKind) -> iced::Element<'_, Message> {
        match kind {
            MenuKind::File => self.file_menu(),
            MenuKind::Refresh => self.refresh_menu(),
            MenuKind::UpdateSpeed => self.update_speed_menu(),
            MenuKind::Options => self.options_menu(),
            MenuKind::StartupPage => self.startup_page_menu(),
            MenuKind::About => self.about_menu(),
            _ => iced::widget::Space::new().width(0.0).height(0.0).into(),
        }
    }

    fn view(&self) -> Element<'_, Message> {
        // 性能页图形摘要视图（大图右键进入）：白底单图无统计区
        if self.graph_summary {
            return self.with_spin_banner(perf::graph_summary_view(self));
        }
        // 性能页摘要视图（左侧栏右键进入）：只显示资源列表，无菜单栏/页签
        if self.config.compact {
            return self.with_spin_banner(perf::summary_view(self));
        }
        // 进程页简略信息折叠视图：无菜单栏/页签（真机口径）
        if self.proc_summary {
            return self.with_spin_banner(process::summary_view(self));
        }

        let content: Element<'_, Message> = match self.page {
            Page::Processes => process::view(self),
            Page::Performance => perf::view(self),
            Page::Sensors => sensors::view(self),
            Page::Services => services::view(self),
            Page::Users => users::view(self),
            Page::History => history_page::view(self),
        };
        let page = column![
            self.menu_bar(),
            self.tab_strip(),
            content,
            self.bottom_bar(),
        ]
        .width(Fill)
        .height(Fill);

        // 1px 浅灰窗口内框：让白色内容与窗口外框、侧栏分隔形成清晰层次
        let page: Element<'_, Message> = container(page)
            .width(Fill)
            .height(Fill)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                border: iced::Border {
                    color: theme::BORDER,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .into();

        // 顶部下拉菜单叠加在整页之上（stack 叠层，不影响布局高度）；
        // 右键菜单在打开时的点击位置展开并固定，触碰边缘时翻转。
        // 级联子菜单（StartupPage / UpdateSpeed）打开时，父菜单与子菜单同时显示，
        // 子菜单紧贴父菜单右缘（重叠 2px）、与所属菜单行纵向对齐。
        let dropdown_layers: Vec<(iced::Element<'_, Message>, (f32, f32))> =
            match self.menu_open {
                Some(sub @ (MenuKind::StartupPage | MenuKind::UpdateSpeed)) => {
                    let mut layers = Vec::new();
                    if let Some(parent) = parent_of_submenu(sub) {
                        layers.push((self.dropdown_for(parent), dropdown_position(parent)));
                    }
                    layers.push((self.dropdown_for(sub), dropdown_position(sub)));
                    layers
                }
                // 仅顶部菜单栏下拉走下拉层；右键菜单（ProcessCtx / 性能页各类 Ctx）
                // 保持空，才能进入下方 ctx_menu 固定位置渲染分支
                Some(kind) if is_top_dropdown(kind) => {
                    vec![(self.dropdown_for(kind), dropdown_position(kind))]
                }
                _ => Vec::new(),
            };
        let ctx_menu = match self.menu_open {
            Some(MenuKind::ProcessCtx) => Some(process::ctx_menu(self)),
            _ => perf::floating_ctx_menu(self),
        };
        let base: Element<'_, Message> = if !dropdown_layers.is_empty() {
            let mut s = stack![
                page,
                // 全窗蒙层：点菜单外任何位置（含按钮/曲线）都立即收起；
                // 菜单本体位于更上层，点菜单项不会被蒙层截获
                dismiss_layer(),
            ];
            for (dropdown, pos) in dropdown_layers {
                s = s.push(
                    container(dropdown)
                        .padding(iced::Padding {
                            top: pos.0,
                            left: pos.1,
                            ..Default::default()
                        })
                        .width(Fill)
                        .height(Fill)
                        .align_x(iced::alignment::Horizontal::Left)
                        .align_y(iced::alignment::Vertical::Top),
                );
            }
            s.into()
        } else if let Some((ctx, menu_h)) = ctx_menu {
            // 固定位置展开：默认右下，触碰右/下边界则向左/上翻转
            let menu_w = 180.0;
            let x = if self.ctx_pos.x + menu_w > self.win_size.width {
                (self.ctx_pos.x - menu_w).max(0.0)
            } else {
                self.ctx_pos.x.max(0.0)
            };
            let y = if self.ctx_pos.y + menu_h > self.win_size.height {
                (self.ctx_pos.y - menu_h).max(0.0)
            } else {
                self.ctx_pos.y.max(0.0)
            };
            stack![
                page,
                dismiss_layer(),
                container(ctx)
                    .padding(iced::Padding {
                        top: y,
                        left: x,
                        ..Default::default()
                    })
                    .width(Fill)
                    .height(Fill)
                    .align_x(iced::alignment::Horizontal::Left)
                    .align_y(iced::alignment::Vertical::Top),
            ]
            .into()
        } else {
            page
        };
        self.with_spin_banner(with_toast(&self.toast, base))
    }

    /// 核心独占告警横幅：覆盖层显示在窗口右上角（不改变页面布局），
    /// 带 1px 边框、无阴影（规避 tiny-skia 局部重绘阴影叠加缺陷）
    fn with_spin_banner<'a>(
        &'a self,
        base: Element<'a, Message>,
    ) -> Element<'a, Message> {
        let Some(b) = &self.spin_banner else {
            return base;
        };
        let title_row = row![
            text(t("核心独占告警", "Core pinned alert"))
                .size(13)
                .font(UI_FONT)
                .color(theme::TEXT),
            Space::new().width(Fill),
            button(text("✕".to_string()).size(12).font(UI_FONT))
                .on_press(Message::SpinAlertDismiss)
                .padding([0, 4])
                .style(|_, _| button::Style::default()),
        ]
        .spacing(6)
        .align_y(iced::alignment::Vertical::Center);

        let body_col = column![
            title_row,
            text(b.body.clone())
                .size(12)
                .font(UI_FONT)
                .color(theme::TEXT)
                .wrapping(iced::widget::text::Wrapping::Word),
        ]
        .spacing(6);

        let dismiss_btn = button(
            container(text(t("忽略", "Dismiss")).size(12).font(UI_FONT))
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Center)
                .height(Fill),
        )
        .on_press(Message::SpinAlertDismiss)
        .padding([3, 12])
        .height(24);

        let mut actions = row![Space::new().width(Fill), dismiss_btn]
            .spacing(8)
            .align_y(iced::alignment::Vertical::Center);
        if let Some(pid) = b.pid {
            let locate_btn = button(
                container(text(t("查看进程", "Locate process")).size(12).font(UI_FONT))
                    .align_x(iced::alignment::Horizontal::Center)
                    .align_y(iced::alignment::Vertical::Center)
                    .height(Fill),
            )
            .on_press(Message::SpinAlertOpenProcess(pid))
            .padding([3, 12])
            .height(24);
            actions = actions.push(locate_btn);
        }

        let card = container(body_col.push(actions).width(336))
            .padding(10)
            .width(360)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(iced::Color::from_rgb8(0xff, 0xf4, 0xce))),
                border: iced::Border {
                    color: iced::Color::from_rgb8(0xd4, 0xb1, 0x06),
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            });

        let overlay = container(card)
            .width(Fill)
            .height(Fill)
            .padding(iced::Padding { top: 50.0, right: 14.0, bottom: 0.0, left: 0.0 })
            .align_x(iced::alignment::Horizontal::Right)
            .align_y(iced::alignment::Vertical::Top);

        stack![base, overlay].into()
    }

    /// Win10 风格菜单栏：文件 | 选项 | 查看（白底、黑色 12px 文字、底部 2px 浅灰线）
    fn menu_bar(&self) -> Element<'_, Message> {
        // 超级用户模式显著标志：菜单栏右侧橙红色徽章（仅 root 实例显示）
        let superuser_badge: iced::Element<'_, Message> = if is_superuser() {
            container(
                text(t("超级用户", "Superuser"))
                    .size(11)
                    .font(UI_FONT_BOLD)
                    .color(iced::Color::WHITE),
            )
            .padding(iced::Padding { top: 1.0, right: 7.0, bottom: 1.0, left: 7.0 })
            .style(|_| container::Style {
                background: Some(iced::Background::Color(iced::Color::from_rgb8(0xc7, 0x56, 0x00))),
                border: iced::Border {
                    radius: 2.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .into()
        } else {
            iced::widget::Space::new().width(0.0).height(0.0).into()
        };
        let bar = row![
            self.menu_button(t("文件(F)", "File(F)"), MenuKind::File),
            self.menu_button(t("选项(O)", "Options(O)"), MenuKind::Options),
            self.menu_button(t("查看(V)", "View(V)"), MenuKind::Refresh),
            self.menu_button(t("关于(A)", "About(A)"), MenuKind::About),
            iced::widget::Space::new().width(iced::Length::Fill),
            superuser_badge,
        ];
        // 菜单栏内容区固定 18px + 底部 2px 分隔线 = 20px（真机 y=31..50）
        let row_el = container(bar)
            .padding(iced::Padding { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 })
            .height(18)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                ..Default::default()
            })
            .width(Fill);
        // 真机菜单栏下方 2px 浅灰分隔（#f2f2f2/#f0f0f0）
        let line = container(Space::new().width(Fill).height(2))
            .width(Fill)
            .height(2)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::MENU_BAR_LINE)),
                ..Default::default()
            });
        column![row_el, line].width(Fill).into()
    }

    fn menu_button(&self, label: &str, kind: MenuKind) -> Element<'_, Message> {
        let open = self.menu_open == Some(kind);
        let label_el = container(
            text(label.to_string())
                .size(12)
                .font(UI_FONT)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .height(Fill)
        .align_y(iced::alignment::Vertical::Center);
        button(label_el)
            .padding([0, 7])
            .height(18)
            .on_press(Message::MenuOpened(kind))
            .style(move |_theme, status| {
                let bg = match (open, status) {
                    (true, _) => Some(theme::SELECT_BG),
                    (false, button::Status::Hovered) => Some(theme::ROW_HOVER),
                    _ => None,
                };
                button::Style {
                    background: bg.map(iced::Background::Color),
                    text_color: theme::TEXT,
                    border: iced::Border::default(),
                    ..Default::default()
                }
            })
            .into()
    }

    /// 文件菜单：以超级用户身份运行 / 退出（真实 Win10 项，“运行新任务”只会
    /// 多开一个实例，已按需求移除）
    fn file_menu(&self) -> iced::Element<'_, Message> {
        menu_panel(
            vec![
                menu_item(t("以超级用户身份运行", "Run as superuser"), Message::RunAsAdmin),
                menu_item(t("退出", "Exit"), Message::ExitRequested),
            ],
        )
    }

    /// 关于菜单：显示软件名、版本号、GitHub 仓库链接、版权信息。
    /// 对齐 Win10 任务管理器"关于"语义：只读信息，无交互操作。
    fn about_menu(&self) -> iced::Element<'_, Message> {
        let version = env!("CARGO_PKG_VERSION");
        let github = REPO_URL;
        let copyright = "Copyright (c) 2026 lockingxp · MIT License";

        menu_panel(vec![
            // 软件名 + 版本号（粗体标题）
            container(
                column![
                    text("win10taskmon")
                        .size(14)
                        .font(UI_FONT_BOLD)
                        .color(theme::TEXT),
                    text(format!("v{version}"))
                        .size(11)
                        .font(UI_FONT)
                        .color(theme::TEXT_DIM),
                ]
                .spacing(2),
            )
            .padding(iced::Padding { top: 4.0, right: 12.0, bottom: 4.0, left: 12.0 })
            .width(Fill)
            .into(),
            // 分隔线
            container(Space::new().width(Fill).height(1.0))
                .style(|_| container::Style {
                    background: Some(iced::Background::Color(theme::BORDER)),
                    ..Default::default()
                })
                .width(Fill)
                .into(),
            // GitHub 仓库链接
            container(
                row![
                    text(t("GitHub 仓库", "GitHub Repository"))
                        .size(11)
                        .font(UI_FONT)
                        .color(theme::TEXT_DIM),
                    Space::new().width(Fill),
                    text(github)
                        .size(11)
                        .font(UI_FONT)
                        .color(theme::ACCENT),
                ]
                .align_y(iced::alignment::Vertical::Center),
            )
            .padding(iced::Padding { top: 3.0, right: 12.0, bottom: 3.0, left: 12.0 })
            .width(Fill)
            .into(),
            // 版权
            container(
                text(copyright)
                    .size(10)
                    .font(UI_FONT)
                    .color(theme::TEXT_DIM),
            )
            .padding(iced::Padding { top: 2.0, right: 12.0, bottom: 4.0, left: 12.0 })
            .width(Fill)
            .into(),
        ])
    }

    /// 查看菜单：对齐 Win10「立即刷新 / 更新速度 ▸」的级联结构
    fn refresh_menu(&self) -> iced::Element<'_, Message> {
        menu_panel(vec![
            menu_item(t("立即刷新", "Refresh now"), Message::RefreshNow),
            menu_item_submenu(t("更新速度", "Update speed"), MenuKind::UpdateSpeed),
        ])
    }

    /// 查看 → 更新速度子菜单：高 0.25 秒 / 正常 1 秒 / 低 4 秒 / 暂停
    fn update_speed_menu(&self) -> iced::Element<'_, Message> {
        let item = |label: &str, ms: Option<u64>| {
            let checked = if let Some(ms) = ms {
                !self.config.paused && self.config.sample_interval_ms == ms
            } else {
                self.config.paused
            };
            menu_item_checked_sub(label, Message::RefreshRateSelected(ms), checked)
        };
        menu_panel(vec![
            item(t("高 (0.25 秒)", "High (0.25 sec)"), Some(250)),
            item(t("正常 (1 秒)", "Normal (1 sec)"), Some(1000)),
            item(t("低 (4 秒)", "Low (4 sec)"), Some(4000)),
            item(t("暂停", "Pause"), None),
        ])
    }

    /// 选项菜单：按「原生视图组 → 分隔线 → 复刻扩展组」重排分组。
    /// 原生语义组：精简模式视图 / 任务栏信息窗 / 设置默认选项卡 ▸（对齐 Win10 同名项）；
    /// 扩展功能组：剪贴板历史 / 系统托盘图标 / 核心独占告警 / 显示进程树。
    fn options_menu(&self) -> iced::Element<'_, Message> {
        menu_panel(vec![
            menu_item_checked(
                t("精简模式视图", "Summary view"),
                Message::CompactToggled(!self.config.compact),
                self.config.compact,
            ),
            menu_item_checked(
                t("任务栏信息窗", "Taskbar info panel"),
                Message::TaskbarPanelToggled(!self.config.taskbar_panel),
                self.config.taskbar_panel,
            ),
            menu_item_submenu(t("设置默认选项卡", "Set default tab"), MenuKind::StartupPage),
            menu_separator(),
            menu_item_checked(
                t("剪贴板历史", "Clipboard history"),
                Message::ClipboardToggled(!self.config.clipboard_history),
                self.config.clipboard_history,
            ),
            menu_item_checked(
                t("系统托盘图标", "System tray icon"),
                Message::TrayIconToggled(!self.config.tray_icon),
                self.config.tray_icon,
            ),
            menu_item_checked(
                t("核心独占告警", "Core pinned alert"),
                Message::CoreSpinNotifyToggled(!self.config.core_spin_notify),
                self.config.core_spin_notify,
            ),
            menu_item_checked(
                t("显示进程树", "Show process tree"),
                Message::TreeToggled(!self.config.proc_tree),
                self.config.proc_tree,
            ),
        ])
    }

    /// 打开时默认页面子菜单（选项 → 打开时默认页面）
    fn startup_page_menu(&self) -> iced::Element<'_, Message> {
        let current = Page::from_key(&self.config.startup_page).unwrap_or(Page::Processes);
        menu_panel(
            Page::ALL
                .iter()
                .map(|p| {
                    menu_item_checked_sub(
                        p.title(),
                        Message::StartupPageSelected(*p),
                        *p == current,
                    )
                })
                .collect(),
        )
    }

    /// Win10 页签条（按真机像素测量还原）：
    /// - 选中页签纯白底、比未选中页签高 2px（顶边上移 2px）、底边无边框并与内容区融合；
    /// - 未选中页签 #f0f0f0 底 + #d9d9d9 1px 边框，相邻页签共用一条竖边线；
    /// - 页签行底部 1px #d9d9d9 横线延伸到右边缘（选中页签下方断开）。
    fn tab_strip(&self) -> Element<'_, Message> {
        let n = Page::ALL.len();
        let tabs = Page::ALL
            .iter()
            .enumerate()
            .map(|(i, p)| self.page_tab(*p, i + 1 == n))
            .fold(
                row![]
                    .spacing(-1.0)
                    .align_y(iced::alignment::Vertical::Bottom),
                |r, t| r.push(t),
            );
        // 页签行右侧延伸的底边线（1px #d9d9d9）
        let rule = container(Space::new().width(Fill).height(1))
            .width(Fill)
            .height(1)
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::BORDER)),
                ..Default::default()
            });
        let strip = row![tabs, rule]
            .align_y(iced::alignment::Vertical::Bottom)
            .height(25)
            .width(Fill);

        container(strip)
            .padding(iced::Padding { top: 2.0, right: 0.0, bottom: 0.0, left: 2.0 })
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                ..Default::default()
            })
            .width(Fill)
            .into()
    }

    fn page_tab(&self, page: Page, is_last: bool) -> Element<'_, Message> {
        let selected = self.page == page;
        // 选中页签 25px（顶边与边框），未选中 23px（底边贴齐页签行底部）
        let height = if selected { 25.0 } else { 23.0 };
        let _ = is_last;
        let label = container(
            text(page.title())
                .size(12)
                .font(UI_FONT)
                .wrapping(iced::widget::text::Wrapping::None),
        )
        .height(Fill)
        .align_y(iced::alignment::Vertical::Center);
        let tab = button(label)
            .padding([0, 5])
            .height(height)
            .on_press(Message::PageSelected(page))
            .style(move |_theme, status| {
                // 真机：选中纯白底，未选中浅灰底 #f0f0f0，悬停极浅蓝
                let bg = match (selected, status) {
                    (true, _) => theme::TAB_SELECT_BG,
                    (false, button::Status::Hovered) => theme::ROW_HOVER,
                    (false, _) => theme::TAB_BG,
                };
                button::Style {
                    background: Some(iced::Background::Color(bg)),
                    text_color: theme::TEXT,
                    border: iced::Border {
                        color: theme::BORDER,
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                }
            });
        if selected {
            // 选中页签底边与内容区融合：用同层 canvas 在底边画 1px 白线盖住
            // 按钮的底部边框（canvas 属 primitive 层，晚于 quad 绘制，且文字在最上层）
            let cover = iced::widget::canvas(TabBottomCover)
                .width(Fill)
                .height(Fill);
            stack![tab, cover].into()
        } else {
            tab.into()
        }
    }
}

// ---------------- 下拉菜单构件（Win10 菜单样式） ----------------

/// 选中页签底边遮罩：在页签底部 1px 画白色横线，让选中页签与白色内容区融合
/// （iced 的 Border 只能四边等宽，无法单独去掉底边，故用 primitive 层覆盖）。
struct TabBottomCover;

impl<Message> iced::widget::canvas::Program<Message> for TabBottomCover {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        let mut frame = iced::widget::canvas::Frame::new(renderer, bounds.size());
        if bounds.height >= 1.0 {
            frame.fill_rectangle(
                iced::Point::new(0.0, bounds.height - 1.0),
                iced::Size::new(bounds.width, 1.0),
                theme::TAB_SELECT_BG,
            );
        }
        vec![frame.into_geometry()]
    }
}

/// 菜单项固定高度（px）。与菜单项 button 的 height 一致，用于推算面板总高。
/// 关于菜单展示的本仓库地址（非 Python 版剪贴板仓库）
pub const REPO_URL: &str = "https://github.com/lockingxp/win10taskmon";

pub const MENU_ITEM_H: f32 = 26.0;
/// 菜单面板内边距（px）。
pub const MENU_PAD: f32 = 4.0;
/// 菜单项间距（px）。
pub const MENU_GAP: f32 = 1.0;
/// 顶级菜单面板宽度（px）。
pub const MENU_PANEL_W: f32 = 200.0;
/// 选项菜单「设置默认选项卡」的行索引（0 起），用于级联子菜单定位。
pub const OPTIONS_DEFAULT_TAB_ROW: usize = 2;
/// 查看菜单「更新速度」的行索引（0 起），用于级联子菜单定位。
pub const VIEW_UPDATE_SPEED_ROW: usize = 1;

/// 顶级下拉菜单位置（top, left）。
/// 子菜单的纵向坐标由所属菜单的行索引与菜单项高度常量推算，
/// 重排菜单项或增删分隔线时只需同步行索引常量，避免硬编码像素错位。
/// 级联子菜单所属的父菜单：悬停展开子菜单时父菜单须保持显示。
/// 顶部菜单栏下拉种类；右键菜单须返回 false 以走 ctx_menu 渲染分支
fn is_top_dropdown(kind: MenuKind) -> bool {
    matches!(
        kind,
        MenuKind::File | MenuKind::Options | MenuKind::Refresh | MenuKind::About
    )
}

fn parent_of_submenu(kind: MenuKind) -> Option<MenuKind> {
    match kind {
        MenuKind::StartupPage => Some(MenuKind::Options),
        MenuKind::UpdateSpeed => Some(MenuKind::Refresh),
        _ => None,
    }
}

fn dropdown_position(kind: MenuKind) -> (f32, f32) {
    const MENU_TOP: f32 = 20.0; // 菜单栏高 20px
    const BORDER: f32 = 1.0; // menu_panel_style 1px 边框
    const FILE_LEFT: f32 = 4.0;
    const OPTIONS_LEFT: f32 = 56.0;
    const VIEW_LEFT: f32 = 109.0;
    const ABOUT_LEFT: f32 = 162.0;
    let row_top = |row: usize| {
        MENU_TOP + BORDER + MENU_PAD + row as f32 * (MENU_ITEM_H + MENU_GAP)
    };
    match kind {
        MenuKind::File => (MENU_TOP, FILE_LEFT),
        MenuKind::Options => (MENU_TOP, OPTIONS_LEFT),
        MenuKind::Refresh => (MENU_TOP, VIEW_LEFT),
        MenuKind::About => (MENU_TOP, ABOUT_LEFT),
        // 「设置默认选项卡」在选项菜单右侧级联展开（重叠 2px，与 Win10 一致）
        MenuKind::StartupPage => (
            row_top(OPTIONS_DEFAULT_TAB_ROW),
            OPTIONS_LEFT + MENU_PANEL_W - 2.0,
        ),
        // 「更新速度」在查看菜单右侧级联展开
        MenuKind::UpdateSpeed => (
            row_top(VIEW_UPDATE_SPEED_ROW),
            VIEW_LEFT + MENU_PANEL_W - 2.0,
        ),
        _ => (MENU_TOP, FILE_LEFT),
    }
}

/// 菜单面板样式（白底 + 1px 浅灰边框，禁用阴影规避 tiny-skia 脏矩形叠加缺陷）。
///
/// 说明：tiny-skia 渲染器按 stack 图层顺序逐层绘制（每层先 quads 再 primitives
/// 最后文字），因此上层普通 container 的白底 quad 本来就会盖住下层页面的
/// 图表 canvas，不需要再用 canvas 画背景。改用 quad 后，菜单背景、边框、悬停
/// 高亮都走统一的 quad 通道与脏矩形重绘，避免 canvas 背景在局部重绘下出现
/// 透线/残影，也减少光标移动引起的额外重绘。
pub fn menu_panel_style(_theme: &Theme) -> container::Style {
    container::Style {
        background: Some(iced::Background::Color(theme::WINDOW_BG)),
        border: iced::Border {
            color: iced::Color::from_rgb8(0xd4, 0xd4, 0xd4),
            width: 1.0,
            radius: 0.0.into(),
        },
        shadow: theme::menu_shadow(),
        ..Default::default()
    }
}

/// 右键菜单面板（白底容器 quad + 边框 + 投影，无 canvas 背景）
pub fn ctx_menu_panel<'a>(
    col: iced::widget::Column<'a, Message>,
    panel_h: f32,
) -> iced::Element<'a, Message> {
    container(col)
        .padding(MENU_PAD)
        .width(180)
        .height(panel_h)
        .style(menu_panel_style)
        .into()
}

/// 菜单面板高度（由项高列表精确推算，供右键菜单越界翻转使用）
pub fn menu_panel_height(heights: &[f32]) -> f32 {
    heights.iter().sum::<f32>()
        + (heights.len().saturating_sub(1)) as f32 * MENU_GAP
        + MENU_PAD * 2.0
}

/// 菜单蒙层：覆盖菜单之外的整个区域，捕获左键/右键按下并收起菜单。
/// 位于内容层之上、菜单本体之下，因此点任何按钮/曲线外区域都能优雅收回。
pub fn dismiss_layer() -> iced::Element<'static, Message> {
    mouse_area(iced::widget::Space::new().width(Fill).height(Fill))
        .on_press(Message::MenuClosed)
        .on_right_press(Message::MenuClosed)
        .into()
}

// ---------------- "以超级用户身份运行"辅助 ----------------

/// 在 PATH 中查找可执行文件（返回完整路径）
fn which(cmd: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(cmd);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// "以超级用户身份运行"的实际实现（cfg(unix) 专用）。
/// 返回 iced::Task<()>：成功时当前进程退出（不会返回），失败时返回带 toast 的 Task。
fn run_as_admin_impl(app: &mut App) -> iced::Task<Message> {
    // 1) 检查 pkexec 是否可用
    if which("pkexec").is_none() {
        app.toast = Some((
            "未找到 pkexec：请安装 polkit-extras / polkit-1".to_string(),
            true,
        ));
        return iced::Task::perform(
            futures_timer::Delay::new(std::time::Duration::from_millis(3000)),
            |_| Message::ClearToast,
        );
    }
    // 2) 检查图形认证代理是否可用（无 auth agent 时 pkexec 不会弹认证窗，
    //    用户会以为程序卡死）
    if !auth_agent_available() {
        app.toast = Some((
            "未检测到图形认证代理（polkit-gnome/kde 等），请在图形会话中运行本程序"
                .to_string(),
            true,
        ));
        return iced::Task::perform(
            futures_timer::Delay::new(std::time::Duration::from_millis(3000)),
            |_| Message::ClearToast,
        );
    }
    // 3) 拉起提权实例（pkexec 弹认证窗，通过后以 root 跑本进程）
    let exe = std::env::current_exe()
        .unwrap_or_else(|_| std::path::PathBuf::from("/proc/self/exe"));
    // pkexec 默认净化环境会清掉 DISPLAY 等，导致提权实例 winit 创建事件循环
    // 失败（"neither WAYLAND_DISPLAY nor DISPLAY is set"）。把 GUI 变量写到
    // 运行时文件，由提权实例启动阶段白名单恢复。
    let env_file = crate::taskbar::runtime_dir().join("elevated_env");
    let env_keys = [
        "DISPLAY",
        "XAUTHORITY",
        "WAYLAND_DISPLAY",
        "XDG_SESSION_TYPE",
        "DBUS_SESSION_BUS_ADDRESS",
        "XDG_RUNTIME_DIR",
    ];
    let env_text = env_keys
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| format!("{k}={v}\n")))
        .collect::<String>();
    let _ = std::fs::write(&env_file, env_text);
    match std::process::Command::new("pkexec")
        .arg(&exe)
        .arg("--elevated-env")
        .arg(&env_file)
        .spawn()
    {
        Ok(mut child) => {
            // spawn() 是非阻塞的：返回后 pkexec 还要连接 polkitd、
            // 请求 auth agent 弹认证窗（需数百毫秒）。若当前实例立即
            // exit，iced 回收 X 连接/会话资源，pkexec 认证窗来不及
            // 初始化 → "无弹窗直接退出"。
            // 修复：在后台线程持有并等待 pkexec 子进程，既保持当前
            // 进程存活直到认证完成，又不阻塞 iced UI 主线程。
            // pkexec 认证成功后 execve 为提权实例，故 child 即提权
            // 实例本身：正常退出码 0 → 提权实例已关闭 → 本实例退出；
            // 认证取消/失败（非 0）→ 本实例继续以普通权限运行。
            std::thread::spawn(move || {
                if child.wait().map(|s| s.success()).unwrap_or(false) {
                    std::process::exit(0);
                }
            });
            Task::none()
        }
        Err(e) => {
            let msg = if e.kind() == std::io::ErrorKind::NotFound {
                "pkexec 不可用（未安装 polkit-extras）".to_string()
            } else {
                format!("启动提权实例失败：{e}")
            };
            app.toast = Some((msg, true));
            iced::Task::perform(
                futures_timer::Delay::new(std::time::Duration::from_millis(3000)),
                |_| Message::ClearToast,
            )
        }
    }
}

/// 检查当前会话是否有图形化 polkit 认证代理可用。
/// 判据：XDG_RUNTIME_DIR 存在且 /run/user/<uid> 可访问 —— 这是图形
/// auth agent（polkit-gnome/polkita-kde/sshd 等）存在的必要条件。
/// 无 auth agent 时 pkexec 不会弹认证窗，用户会以为程序卡死。
#[cfg(unix)]
fn auth_agent_available() -> bool {
    let uid = unsafe { libc::getuid() };
    let xdg = std::env::var("XDG_RUNTIME_DIR").unwrap_or_default();
    let run_user = format!("/run/user/{uid}");
    !xdg.is_empty() && std::path::Path::new(&xdg).is_dir()
        || std::path::Path::new(&run_user).is_dir()
}

#[cfg(windows)]
fn auth_agent_available() -> bool {
    false
}

/// Toast 提示覆盖层：顶部固定位置、半透明底 + 左侧色条（错误橙红 / 普通蓝色），
/// 3s 后自动清除（ClearToast）。对齐 Win10 通知横幅语义。
fn with_toast<'a>(toast: &'a Option<(String, bool)>, base: Element<'a, Message>) -> Element<'a, Message> {
    let Some((msg, is_err)) = toast else {
        return base;
    };
    let accent = if *is_err {
        iced::Color::from_rgb8(0xc7, 0x56, 0x00)
    } else {
        iced::Color::from_rgb8(0x00, 0x78, 0xd7)
    };
    let bg = if *is_err {
        iced::Color::from_rgb8(0xfd, 0xf2, 0xec)
    } else {
        iced::Color::from_rgb8(0xf0, 0xf6, 0xff)
    };
    let border_c = if *is_err {
        iced::Color::from_rgb8(0xe8, 0xc9, 0xa8)
    } else {
        iced::Color::from_rgb8(0xcc, 0xe0, 0xf5)
    };
    let inner = container(
        row![
            container(Space::new().width(3.0).height(Fill))
                .style(move |_| container::Style {
                    background: Some(accent.into()),
                    ..Default::default()
                }),
            text(msg.as_str())
                .size(12)
                .font(UI_FONT)
                .color(theme::TEXT),
            Space::new().width(iced::Length::Fill),
            button(text("✕".to_string()).size(11).font(UI_FONT))
                .on_press(Message::ClearToast)
                .padding([0, 4])
                .style(|_, _| button::Style::default()),
        ]
        .spacing(8)
        .align_y(iced::alignment::Vertical::Center),
    )
    .padding(iced::Padding { top: 8.0, right: 12.0, bottom: 8.0, left: 10.0 })
    .width(Fill)
    // 固定提示条高度：外层 stack 容器为 height(Fill)，若不限高，内部
    // height(Fill) 的 3px 色条会把整条提示撑到全窗高并遮住主界面
    .height(34.0);
    let toast_box = container(inner).style(move |_| container::Style {
        background: Some(bg.into()),
        border: iced::Border {
            color: border_c,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    });
    iced::widget::stack![base, container(toast_box).width(iced::Length::Fill).height(iced::Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Top)]
    .into()
}

/// 菜单面板：白底容器 + 1px 浅灰边框，不绘制阴影（规避 tiny-skia 脏矩形阴影叠加缺陷）。
///
/// `heights` 为每项高度（与 button 布局严格一致），用于白底尺寸与
/// 悬停高亮定位。`MENU_ITEM_H` 为普通项，分隔线为 1.0。
fn menu_panel<'a>(
    items: Vec<iced::Element<'static, Message>>,
) -> iced::Element<'a, Message> {
    let col = items
        .into_iter()
        .fold(column![].spacing(MENU_GAP), |c, e| c.push(e));
    container(col)
        .padding(MENU_PAD)
        .width(MENU_PANEL_W)
        .style(menu_panel_style)
        .into()
}

/// 菜单分组分隔线：1px 浅灰横线，上下各留 4px 空白（总高 9px）。
fn menu_separator() -> iced::Element<'static, Message> {
    let line = container(Space::new().width(Fill).height(1))
        .width(Fill)
        .height(1)
        .style(|_| container::Style {
            background: Some(iced::Background::Color(theme::DIVIDER)),
            ..Default::default()
        });
    container(line)
        .width(Fill)
        .height(9)
        .align_y(iced::alignment::Vertical::Center)
        .into()
}

/// 带右侧级联箭头（▸）的菜单项，用于「设置默认选项卡」「更新速度」等子菜单入口。
/// 带子菜单的折叠菜单项：鼠标悬停即自动展开（对齐 Win10 级联行为），
/// 点击行为保持一致；`submenu` 为要展开的子菜单种类。
fn menu_item_submenu(label: &str, submenu: MenuKind) -> iced::Element<'static, Message> {
    mouse_area(
        button(
            row![
                text(label.to_string()).size(12).font(UI_FONT),
                Space::new().width(Fill),
                text("▸".to_string()).size(11).font(UI_FONT),
            ]
            .align_y(iced::alignment::Vertical::Center),
        )
        .padding([5, 12])
        .width(Fill)
        .height(MENU_ITEM_H)
        .on_press(Message::MenuHover(submenu))
        .style(menu_item_style),
    )
    .on_enter(Message::MenuHover(submenu))
    .into()
}

/// 普通菜单项（悬停时收起已展开的级联子菜单）
fn menu_item(label: &str, msg: Message) -> iced::Element<'static, Message> {
    mouse_area(
        button(text(label.to_string()).size(12).font(UI_FONT))
            .padding([5, 12])
            .width(Fill)
            .height(MENU_ITEM_H)
            .on_press(msg)
            .style(menu_item_style),
    )
    .on_enter(Message::SubmenuHoverClose)
    .into()
}

/// 带勾选标记的菜单项（父菜单 / 右键菜单）：悬停即收起已展开的级联子菜单
fn menu_item_checked(
    label: &str,
    msg: Message,
    checked: bool,
) -> iced::Element<'static, Message> {
    mouse_area(
        button(
            row![
                text(if checked { "✓" } else { " " }.to_string())
                    .size(12)
                    .font(UI_FONT),
                iced::widget::Space::new().width(8),
                text(label.to_string()).size(12).font(UI_FONT),
            ]
            .spacing(0),
        )
        .padding([5, 12])
        .width(Fill)
        .height(MENU_ITEM_H)
        .on_press(msg)
        .style(menu_item_style),
    )
    .on_enter(Message::SubmenuHoverClose)
    .into()
}

/// 级联子菜单内部的勾选选项：悬停不收起子菜单本身
fn menu_item_checked_sub(
    label: &str,
    msg: Message,
    checked: bool,
) -> iced::Element<'static, Message> {
    button(
        row![
            text(if checked { "✓" } else { " " }.to_string())
                .size(12)
                .font(UI_FONT),
            iced::widget::Space::new().width(8),
            text(label.to_string()).size(12).font(UI_FONT),
        ]
        .spacing(0),
    )
    .padding([5, 12])
    .width(Fill)
    .height(MENU_ITEM_H)
    .on_press(msg)
    .style(menu_item_style)
    .into()
}

/// 菜单项样式：悬停/按下用浅蓝高亮 quad（在菜单白底 quad 之上绘制）。
fn menu_item_style(_theme: &Theme, status: button::Status) -> button::Style {
    let bg = match status {
        button::Status::Hovered | button::Status::Pressed => Some(theme::ROW_HOVER),
        _ => None,
    };
    button::Style {
        background: bg.map(iced::Background::Color),
        text_color: theme::TEXT,
        border: iced::Border::default(),
        ..Default::default()
    }
}

/// 采样线程：订阅通道内循环采样（UI 线程之外）。
/// 每轮重读配置：刷新时间（查看菜单）即时生效，暂停时不推送新快照
/// （图面冻结，与真机“暂停”行为一致）。
fn sampler() -> impl iced::futures::Stream<Item = Message> {
    stream::channel(
        64,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let cfg = Config::load();
            let mut sources = crate::collectors::build_sources(cfg.enable_hwmon);
            loop {
                let cfg = Config::load();
                if !cfg.paused {
                    let snap = collect_all(&mut sources);
                    // 30 天历史落盘（60s 粒度节流，见 collectors::history）
                    crate::collectors::history::store().append_summary(&snap);
                    if output.send(Message::Tick(Box::new(snap))).await.is_err() {
                        // UI 已关闭
                        break;
                    }
                }
                let interval = Duration::from_millis(cfg.sample_interval_ms.clamp(100, 10_000));
                futures_timer::Delay::new(interval).await;
            }
        },
    )
}

/// 主题：浅色控件 + 自定义字体
pub fn app_theme(_app: &App) -> Theme {
    Theme::Light
}

/// 启动任务栏信息面板（同目录 taskbar_panel / win10taskmon-panel）；
/// 单实例由面板自身 pidfile 保证，重复启动无副作用
#[cfg(unix)]
fn spawn_taskbar_panel() {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };
    let dir = exe.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    for name in ["taskbar_panel", "win10taskmon-panel"] {
        let path = dir.join(name);
        if path.exists() {
            let _ = std::process::Command::new(path)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            return;
        }
    }
    // 开发环境兜底：PATH 里找
    let _ = std::process::Command::new("win10taskmon-panel")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// 停止任务栏信息面板：读 pidfile，校验进程名后发 SIGTERM（防 pid 复用误杀）
#[cfg(unix)]
fn stop_taskbar_panel() {
    let pid_path = taskbar::runtime_dir().join("panel.pid");
    if let Ok(s) = std::fs::read_to_string(&pid_path) {
        if let Ok(pid) = s.trim().parse::<i32>() {
            let comm =
                std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
            if comm.trim().starts_with("taskbar_panel")
                || comm.trim().starts_with("win10taskmon-panel")
            {
                unsafe { libc::kill(pid, libc::SIGTERM); }
            }
        }
    }
}

/// Windows 外观预览：无任务栏贴靠面板
#[cfg(windows)]
fn spawn_taskbar_panel() {}

/// Windows 外观预览：无任务栏贴靠面板
#[cfg(windows)]
fn stop_taskbar_panel() {}

/// pid 能否安全传给 kill(2)：正值、非系统关键进程、且可无损转为 i32
#[cfg(unix)]
fn is_safe_pid(pid: u32) -> bool {
    pid > 2 && pid < i32::MAX as u32
}

/// 读取 /proc/<pid>/stat 的 ppid（复用采集器解析，comm 含空格/括号亦正确）
#[cfg(unix)]
fn ppid_of(pid: u32, proc_root: &std::path::Path) -> Option<u32> {
    let text = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    let (_, ppid, ..) = crate::collectors::proc_stat::parse_proc_stat(&text)?;
    Some(ppid)
}

/// 读取 /proc/<pid>/stat 的 starttime（进程启动时刻，用于排除 1.5s 内的 PID 复用）
#[cfg(unix)]
fn proc_starttime(pid: u32, proc_root: &std::path::Path) -> Option<u64> {
    let text = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    let (_, _, _, _, starttime, _) = crate::collectors::proc_stat::parse_proc_stat(&text)?;
    Some(starttime)
}

/// 当前进程自身的祖先链（含自身）：结束进程树时若目标树命中其中任一 pid，
/// 将拒绝执行，防止误杀本程序或导致整个桌面会话退出。
#[cfg(unix)]
fn self_ancestors() -> std::collections::HashSet<u32> {
    use std::collections::HashSet;
    let mut set = HashSet::new();
    let mut cur = std::process::id();
    let proc_root = std::path::Path::new("/proc");
    for _ in 0..64 {
        if !set.insert(cur) {
            break;
        }
        match ppid_of(cur, proc_root) {
            Some(ppid) if ppid > 0 && ppid != cur => cur = ppid,
            _ => break,
        }
    }
    set
}

/// 从 /proc 构建 ppid → 直接子进程列表
#[cfg(unix)]
fn proc_children(proc_root: &std::path::Path) -> std::collections::HashMap<u32, Vec<u32>> {
    use std::collections::HashMap;
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return children;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(text) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        if let Some((_, ppid, ..)) = crate::collectors::proc_stat::parse_proc_stat(&text) {
            children.entry(ppid).or_default().push(pid);
        }
    }
    children
}

/// BFS 收集以 root 为根的整棵进程树，返回 (pid, 深度)，含 root 自身。
/// visited 保证异常拓扑（环/自指）不死循环。
#[cfg(unix)]
fn collect_tree_with_depth(root: u32, proc_root: &std::path::Path) -> Vec<(u32, u32)> {
    use std::collections::{HashSet, VecDeque};
    let children = proc_children(proc_root);
    let mut out = Vec::new();
    let mut visited = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(root);
    queue.push_back((root, 0u32));
    while let Some((pid, depth)) = queue.pop_front() {
        out.push((pid, depth));
        if let Some(kids) = children.get(&pid) {
            for &kid in kids {
                if visited.insert(kid) {
                    queue.push_back((kid, depth + 1));
                }
            }
        }
    }
    out
}

/// 当前是否以超级用户（root）身份运行
#[cfg(unix)]
pub(crate) fn is_superuser() -> bool {
    unsafe { libc::geteuid() == 0 }
}

#[cfg(windows)]
pub(crate) fn is_superuser() -> bool {
    false
}

/// 主窗口标题：超级用户模式附带显著标识（托盘激活定位共用此标题）
pub(crate) fn window_title_text() -> String {
    if is_superuser() {
        t("任务管理器 [超级用户]", "Task Manager [Superuser]").to_string()
    } else {
        t("任务管理器", "Task Manager").to_string()
    }
}

/// 入口
pub fn run() -> iced::Result {
    let cjk_font = load_cjk_font();    crate::i18n::init(!cjk_font.is_empty());
    let config = Config::load();
    // 上次退出在摘要视图则按摘要默认尺寸启动（真机默认 250x498）
    let (w, h) = if config.compact {
        (COMPACT_WINDOW.width, COMPACT_WINDOW.height)
    } else {
        (FULL_WINDOW.width, FULL_WINDOW.height)
    };
    // Windows 外观预览：WIN10TASKMON_PREVIEW_COMPACT 直接按摘要视图小窗启动
    #[cfg(windows)]
    let (w, h) = if std::env::var("WIN10TASKMON_PREVIEW_COMPACT").is_ok() {
        (COMPACT_WINDOW.width, COMPACT_WINDOW.height)
    } else {
        (w, h)
    };

    // Linux 任务栏分组：iced 0.14 的 window::Settings::platform_specific.application_id
    // 默认为空，iced_winit 会把 "" 同时写进 X11 WM_CLASS（instance/class）与 Wayland
    // app_id。结果运行窗口没有可识别的 WM_CLASS，桌面无法与 win10taskmon.desktop
    // 合并，任务栏显示通用齿轮图标并与固定图标分成两项，点击固定图标也无法聚焦实例。
    // 与 .desktop 的 StartupWMClass=win10taskmon 保持一致；另外两个辅助面板各自使用
    // 独立 application_id，不会被归到同一组。
    // 内嵌原创拟物应用图标（packaging/icon_128.png，与 .desktop/deb 图标同源）：
    // 直接写入窗口 _NET_WM_ICON，即使本机未安装图标主题缓存，标题栏与任务栏
    // 也不会退回系统通用齿轮图标。
    let window_icon = iced::window::icon::from_file_data(
        include_bytes!("../../packaging/icon_128.png"),
        None,
    )
    .ok();
    #[allow(unused_mut)] // 仅 Unix 分支写入 application_id
    let mut window_settings = iced::window::Settings {
        size: iced::Size::new(w, h),
        resizable: true,
        icon: window_icon,
        ..Default::default()
    };
    #[cfg(unix)]
    {
        window_settings.platform_specific.application_id = APP_WM_CLASS.into();
    }
    let mut app = iced::application(App::new, App::update, App::view)
        .subscription(App::subscription)
        .theme(app_theme)
        .title(|_: &App| window_title_text())
        .window(window_settings)
        .centered()
        .default_font(UI_FONT);
    if !cjk_font.is_empty() {
        app = app.font(cjk_font);
    }
    app.run()
}

/// 显式中文字体（优先小体积简体黑体；读取失败则仅依赖 fontdb）
#[cfg(not(windows))]
pub fn load_cjk_font() -> Vec<u8> {
    const CANDIDATES: [&str; 4] = [
        "/usr/share/fonts/cesi/CESI_HT_GB2312.TTF",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/wps-office/FZHTK.TTF",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    ];
    for path in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            return bytes;
        }
    }
    Vec::new()
}

/// Windows 外观预览：加载系统自带的微软雅黑 UI（与原生任务管理器同字体）
#[cfg(windows)]
pub fn load_cjk_font() -> Vec<u8> {
    let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
    for name in ["msyh.ttc", "msyh.ttf", "simhei.ttf"] {
        let path = std::path::Path::new(&windir).join("Fonts").join(name);
        if let Ok(bytes) = std::fs::read(path) {
            return bytes;
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_page_titles() {
        assert_eq!(Page::Processes.title(), "进程");
        assert_eq!(Page::Performance.title(), "性能");
        assert_eq!(Page::Sensors.title(), "传感器");
    }

    #[test]
    fn test_page_key_roundtrip() {
        for p in Page::ALL {
            assert_eq!(Page::from_key(p.key()), Some(p));
        }
        assert_eq!(Page::from_key("unknown"), None);
    }

    /// 桌面入口的 Icon / StartupWMClass 必须与主窗口 WM_CLASS 对齐，
    /// 否则 Linux 任务栏会出现"齿轮 + 正确图标"共存且无法分组控制。
    #[test]
    fn test_desktop_entry_matches_window_class() {
        let desktop = include_str!("../../packaging/win10taskmon.desktop");
        assert!(desktop.contains("Icon=win10taskmon"));
        assert!(desktop.contains(&format!("StartupWMClass={APP_WM_CLASS}")));
        assert!(desktop.contains("Exec=win10taskmon"));
    }

    /// 主窗口内嵌的图标须为原创拟物图标的 128×128 PNG（与 deb/.desktop 同源），
    /// 防止回退到旧的低分辨率图标或系统齿轮图标。
    #[test]
    fn test_embedded_window_icon_is_skeuomorphic_128px() {
        let png = include_bytes!("../../packaging/icon_128.png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "窗口图标应为 PNG");
        let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        assert_eq!((w, h), (128, 128), "窗口内嵌图标应为 128×128");
        // 原创拟物图标 128×128 约 21 KB；旧版 256×256 仅 2.5 KB，可据此防止误回退
        assert!(png.len() > 15_000, "窗口图标疑似回退为旧版低细节图标");
    }

    /// 关于菜单须指向本仓库 win10taskmon，而非 Python 版剪贴板仓库
    #[test]
    fn test_about_menu_links_to_this_repo() {
        assert_eq!(REPO_URL, "https://github.com/lockingxp/win10taskmon");
        assert!(!REPO_URL.contains("winv-clipboard"));
    }

    #[cfg(unix)]
    fn write_fake_proc(dir: &std::path::Path, pid: u32, comm: &str, ppid: u32) {
        let entry = dir.join(pid.to_string());
        std::fs::create_dir_all(&entry).unwrap();
        // rest: [0]=state, [1]=ppid, 后续补足 ≥22 项供 parse_proc_stat 使用
        let stat = format!("{pid} ({comm}) S {ppid} 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0");
        std::fs::write(entry.join("stat"), stat).unwrap();
    }

    /// 进程树收集：comm 含空格/括号时仍正确解析 ppid，并按深度层级收集后代
    #[cfg(unix)]
    #[test]
    fn test_collect_tree_with_depth_parses_comm_and_hierarchy() {
        let dir = std::env::temp_dir().join(format!("win10taskmon_tree_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_fake_proc(&dir, 100, "my app (v2)", 1);
        write_fake_proc(&dir, 200, "child-a", 100);
        write_fake_proc(&dir, 300, "child-a-1", 200);
        write_fake_proc(&dir, 400, "child-b", 100);
        write_fake_proc(&dir, 999, "unrelated", 500);

        let mut tree = collect_tree_with_depth(100, &dir);
        tree.sort_by_key(|&(p, _)| p);
        assert_eq!(tree, vec![(100, 0), (200, 1), (300, 2), (400, 1)]);
        assert_eq!(ppid_of(100, &dir), Some(1));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 异常拓扑（父子互指成环）不得死循环
    #[cfg(unix)]
    #[test]
    fn test_collect_tree_handles_cycle() {
        let dir = std::env::temp_dir().join(format!("win10taskmon_cycle_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write_fake_proc(&dir, 100, "a", 200);
        write_fake_proc(&dir, 200, "b", 100);

        let mut tree = collect_tree_with_depth(100, &dir);
        tree.sort_by_key(|&(p, _)| p);
        assert_eq!(tree, vec![(100, 0), (200, 1)]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 安全护栏：pid≤2 与超 i32 范围的 pid 一律拒绝传给 kill(2)
    #[cfg(unix)]
    #[test]
    fn test_is_safe_pid_rejects_critical_and_overflow() {
        assert!(!is_safe_pid(0));
        assert!(!is_safe_pid(1));
        assert!(!is_safe_pid(2));
        assert!(is_safe_pid(3));
        assert!(!is_safe_pid(i32::MAX as u32 + 1));
    }

    /// 自身祖先链至少包含当前进程自身
    #[cfg(unix)]
    #[test]
    fn test_self_ancestors_contains_current_pid() {
        assert!(self_ancestors().contains(&std::process::id()));
    }

    /// starttime 解析正确，可用于区分 PID 复用
    #[cfg(unix)]
    #[test]
    fn test_proc_starttime_detects_pid_reuse() {
        let dir = std::env::temp_dir().join(format!("win10taskmon_st_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("777")).unwrap();
        // rest[19] = starttime：state/ppid 后 18 个 0，再写 12345
        let stat = "777 (reused (v1)) S 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 12345 0 0 0 0";
        std::fs::write(dir.join("777/stat"), stat).unwrap();
        assert_eq!(proc_starttime(777, &dir), Some(12345));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 级联子菜单与父菜单映射正确：悬停展开时父菜单须保持显示
    #[test]
    fn test_submenu_parent_mapping() {
        assert_eq!(parent_of_submenu(MenuKind::StartupPage), Some(MenuKind::Options));
        assert_eq!(parent_of_submenu(MenuKind::UpdateSpeed), Some(MenuKind::Refresh));
        assert_eq!(parent_of_submenu(MenuKind::Options), None);
        assert_eq!(parent_of_submenu(MenuKind::File), None);
    }

    /// 右键菜单不参与顶部下拉层渲染，否则空下拉层会顶掉 ctx_menu 分支
    #[test]
    fn test_context_menus_not_in_top_dropdown() {
        for kind in [
            MenuKind::ProcessCtx,
            MenuKind::SidebarCtx,
            MenuKind::DetailCtx,
            MenuKind::CpuCtx,
            MenuKind::SummaryCtx,
        ] {
            assert!(!is_top_dropdown(kind), "{kind:?} 不应进入顶部下拉层");
        }
        for kind in [
            MenuKind::File,
            MenuKind::Options,
            MenuKind::Refresh,
            MenuKind::About,
        ] {
            assert!(is_top_dropdown(kind), "{kind:?} 应进入顶部下拉层");
        }
    }
}
