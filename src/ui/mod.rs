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
use crate::core::metric::{collect_all, Snapshot};
use crate::core::ring::RingBuffer;
use crate::taskbar;

/// 真机完整模式默认约 826x546（2021 真图测量）；考虑 Linux 字体略宽取 830x575
pub const FULL_WINDOW: iced::Size = iced::Size::new(830.0, 575.0);
/// 摘要视图（性能页左侧栏独立小窗）默认窗口：真机图实测 250x498；
/// 用户拖拽后记住（见 config.compact_w/h）
pub const COMPACT_WINDOW: iced::Size = iced::Size::new(250.0, 498.0);
/// 进程页“简略信息”折叠视图默认窗口（真机图实测 365x365）
pub const PROC_SUMMARY_WINDOW: iced::Size = iced::Size::new(365.0, 365.0);
use iced::futures::SinkExt;
use iced::widget::{button, column, container, mouse_area, row, stack, text};
use iced::{stream, window, Element, Fill, Subscription, Task, Theme};
use graph::UI_FONT;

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
    /// 文件菜单（以管理员身份运行 / 退出）
    File,
    /// 查看 → 刷新时间子菜单
    Refresh,
    /// 选项菜单（精简模式视图）
    Options,
    /// 选项 → 打开时默认页面子菜单
    StartupPage,
    /// CPU 页绘图区右键菜单（整体利用率 / 逻辑处理器 / 内核时间）
    CpuCtx,
    /// 性能页侧栏右键菜单（摘要视图）
    SidebarCtx,
    /// 性能页大图区右键菜单（图形摘要视图）
    DetailCtx,
    /// 摘要视图内右键菜单（摘要视图勾选）
    SummaryCtx,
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
    SortSelected(ProcSortKey),
    /// 进程分组折叠切换（应用/后台/系统）
    GroupToggled(usize),
    SensorSelected(Option<String>),
    /// 打开/切换下拉菜单（再点同一项则关闭）
    MenuOpened(MenuKind),
    /// 关闭所有下拉菜单（点击菜单外区域）
    MenuClosed,
    /// 光标在窗口内的实时位置（供右键菜单跟随光标定位）
    CursorMoved(iced::Point),
    /// 刷新时间选择：None = 暂停，Some(毫秒) = 采样间隔
    RefreshRateSelected(Option<u64>),
    /// 文件 → 退出
    ExitRequested,
    /// 文件 → 以管理员身份运行（pkexec 提权重启，解锁 DMI 硬件信息）
    RunAsAdmin,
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
    /// 下拉/右键菜单静态背景缓存（白底、边框、分隔线），
    /// 避免鼠标移动时每次重绘整帧菜单造成卡顿
    pub menu_backdrop: iced::widget::canvas::Cache,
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
    /// 当前打开的下拉菜单
    pub menu_open: Option<MenuKind>,
    /// 光标在窗口内的实时位置（event::listen_with 持续追踪）
    pub cursor: iced::Point,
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
        Self {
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
            menu_open: None,
            cursor: iced::Point::ORIGIN,
            win_size: FULL_WINDOW,
            win_id: None,
            services: Vec::new(),
            selected_service: None,
            sessions: Vec::new(),
            history_days: 1,
            history_points: Vec::new(),
            graph_summary: false,
            proc_summary: false,
        }
    }

    // ---------------- 订阅（采样线程） ----------------

    fn subscription(&self) -> Subscription<Message> {
        Subscription::batch([
            Subscription::run(sampler),
            // 窗口 resize 事件：拿主窗口 Id + 精简模式记住拖拽大小
            window::resize_events().map(|(id, size)| Message::WinResized(id, size)),
            // 光标位置追踪：右键菜单跟随光标定位（iced mouse_area 回调不带坐标）
            iced::event::listen_with(|event, _status, _id| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => {
                    Some(Message::CursorMoved(position))
                }
                _ => None,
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
                self.menu_open = if self.menu_open == Some(kind) {
                    None
                } else {
                    Some(kind)
                };
                Task::none()
            }
            Message::MenuClosed => {
                self.menu_open = None;
                Task::none()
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
                // pkexec 提权重启（麒麟/主流发行版的“以管理员身份运行”）
                let _ = std::process::Command::new("pkexec")
                    .arg("/proc/self/exe")
                    .spawn();
                self.menu_open = None;
                Task::none()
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
            Message::CursorMoved(position) => {
                self.cursor = position;
                Task::none()
            }
            Message::ExitRequested => iced::exit(),
            Message::ProcessSelected(pid) => {
                self.selected_process = pid;
                Task::none()
            }
            Message::KillSelected => self.kill_selected(),
            Message::KillFollowup(pid) => {
                let alive = self.snap.processes.iter().any(|p| p.pid == pid);
                if alive {
                    // 1.5s 后仍存活 → 强制结束
                    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
                Task::none()
            }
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
        // CPU 温度：取全部温度传感器最大值（每核取峰值，btop canonical 口径）；
        // 无温度源时推 0，曲线侧由 show_cpu_temp 与非零判断隐藏
        let temp_max = snap
            .sensors
            .points
            .iter()
            .filter(|p| p.kind == crate::core::metric::SensorKind::Temperature)
            .map(|p| p.value)
            .fold(0.0f64, f64::max);
        self.hist.cpu_temp_max.push(temp_max as f32);
        // 每核温度历史：按核序对齐（温度点芯片实例号即核序），无该核温度则推 0，
        // 供每核瓦片绘制独立温度虚线曲线
        let core_temps = perf::cpu_core_temps_from_snap(&snap);
        for (i, buf) in self.hist.core_temp.iter_mut().enumerate().take(cores) {
            let t = core_temps
                .iter()
                .find(|(idx, _)| *idx as usize == i)
                .map(|(_, v)| *v as f32)
                .unwrap_or(0.0);
            buf.push(t);
        }
        self.hist
            .mem_used
            .push(snap.memory.used_bytes() as f32 / 1e9);
        // Swap 已用（GB）：无 Swap 时恒 0，曲线平线
        self.hist.swap_used.push(
            (snap.memory.swap_total_bytes.saturating_sub(snap.memory.swap_free_bytes)) as f32 / 1e9,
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
        let shared_mb = snap.memory.used_bytes() as f32 / 1_000_000.0;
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

    fn kill_selected(&mut self) -> Task<Message> {
        let Some(pid) = self.selected_process else {
            return Task::none();
        };
        // 先 SIGTERM
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        Task::perform(
            async move {
                futures_timer::Delay::new(Duration::from_millis(1500)).await;
                pid
            },
            Message::KillFollowup,
        )
    }

    // ---------------- 视图 ----------------

    fn view(&self) -> Element<'_, Message> {
        // 性能页图形摘要视图（大图右键进入）：白底单图无统计区
        if self.graph_summary {
            return perf::graph_summary_view(self);
        }
        // 性能页摘要视图（左侧栏右键进入）：只显示资源列表，无菜单栏/页签
        if self.config.compact {
            return perf::summary_view(self);
        }
        // 进程页简略信息折叠视图：无菜单栏/页签（真机口径）
        if self.proc_summary {
            return process::summary_view(self);
        }

        let content: Element<'_, Message> = match self.page {
            Page::Processes => process::view(self),
            Page::Performance => perf::view(self),
            Page::Sensors => sensors::view(self),
            Page::Services => services::view(self),
            Page::Users => users::view(self),
            Page::History => history_page::view(self),
        };
        let page = column![self.menu_bar(), self.tab_strip(), content]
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
        // 右键上下文菜单统一在顶层按光标定位，跟随鼠标位置并做越界翻转。
        let dropdown: Option<iced::Element<'_, Message>> = match self.menu_open {
            Some(MenuKind::File) => Some(self.file_menu()),
            Some(MenuKind::Refresh) => Some(self.refresh_menu()),
            Some(MenuKind::Options) => Some(self.options_menu()),
            Some(MenuKind::StartupPage) => Some(self.startup_page_menu()),
            _ => None,
        };
        let ctx_menu = perf::floating_ctx_menu(self);
        match (dropdown, ctx_menu) {
            (Some(dropdown), _) => stack![
                page,
                // 全窗蒙层：点菜单外任何位置（含按钮/曲线）都立即收起；
                // 菜单本体位于更上层，点菜单项不会被蒙层截获
                dismiss_layer(),
                // 定位到菜单栏正下方（栏高约 26px）
                container(dropdown)
                    .padding(iced::Padding {
                        top: 26.0,
                        left: 4.0,
                        ..Default::default()
                    })
                    .width(Fill)
                    .height(Fill)
                    .align_x(iced::alignment::Horizontal::Left)
                    .align_y(iced::alignment::Vertical::Top),
            ]
            .into(),
            (None, Some((ctx, menu_h))) => {
                // 菜单跟随光标：默认右下展开，触碰右/下边界则向左/上翻转
                let menu_w = 180.0;
                let x = if self.cursor.x + menu_w > self.win_size.width {
                    (self.cursor.x - menu_w).max(0.0)
                } else {
                    self.cursor.x.max(0.0)
                };
                let y = if self.cursor.y + menu_h > self.win_size.height {
                    (self.cursor.y - menu_h).max(0.0)
                } else {
                    self.cursor.y.max(0.0)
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
            }
            (None, None) => page,
        }
    }

    /// Win10 风格菜单栏：文件 | 查看（真实任务管理器还有选项菜单，
    /// 其“窗口置顶”在 iced 0.14 无运行时 API，暂不提供）
    fn menu_bar(&self) -> Element<'_, Message> {
        let bar = row![
            self.menu_button(t("文件(F)", "File(F)"), MenuKind::File),
            self.menu_button(t("选项(O)", "Options(O)"), MenuKind::Options),
            self.menu_button(t("查看(V)", "View(V)"), MenuKind::Refresh),
        ];

        container(bar)
            .padding([2, 4])
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                border: iced::Border {
                    color: theme::STRIP_BG,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .width(Fill)
            .into()
    }

    fn menu_button(&self, label: &str, kind: MenuKind) -> Element<'_, Message> {
        let open = self.menu_open == Some(kind);
        button(text(label.to_string()).size(12).font(UI_FONT))
            .padding([2, 8])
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

    /// 文件菜单：以管理员身份运行 / 退出（真实 Win10 项，“运行新任务”只会
    /// 多开一个实例，已按需求移除）
    fn file_menu(&self) -> iced::Element<'_, Message> {
        menu_panel(
            &self.caches.menu_backdrop,
            vec![
                menu_item(t("以管理员身份运行", "Run as administrator"), Message::RunAsAdmin),
                menu_item(t("退出", "Exit"), Message::ExitRequested),
            ],
            vec![MENU_ITEM_H, MENU_ITEM_H],
        )
    }

    /// 查看 → 刷新时间子菜单：高 0.25 秒 / 正常 1 秒 / 低 4 秒 / 暂停
    fn refresh_menu(&self) -> iced::Element<'_, Message> {
        let item = |label: &str, ms: Option<u64>| {
            let checked = if let Some(ms) = ms {
                !self.config.paused && self.config.sample_interval_ms == ms
            } else {
                self.config.paused
            };
            menu_item_checked(label, Message::RefreshRateSelected(ms), checked)
        };
        menu_panel(
            &self.caches.menu_backdrop,
            vec![
                item(t("高 (0.25 秒)", "High (0.25 sec)"), Some(250)),
                item(t("正常 (1 秒)", "Normal (1 sec)"), Some(1000)),
                item(t("低 (4 秒)", "Low (4 sec)"), Some(4000)),
                item(t("暂停", "Pause"), None),
            ],
            vec![MENU_ITEM_H; 4],
        )
    }

    /// 选项菜单：精简模式视图 + 任务栏信息窗（真实 Win10 项 + 扩展项）
    fn options_menu(&self) -> iced::Element<'_, Message> {
        menu_panel(
            &self.caches.menu_backdrop,
            vec![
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
                t("显示进程树", "Show process tree"),
                Message::TreeToggled(!self.config.proc_tree),
                self.config.proc_tree,
            ),
            menu_item(t("打开时默认页面", "Default page on startup"), Message::MenuOpened(MenuKind::StartupPage)),
        ],
        vec![MENU_ITEM_H; 6],
    )
    }

    /// 打开时默认页面子菜单（选项 → 打开时默认页面）
    fn startup_page_menu(&self) -> iced::Element<'_, Message> {
        let current = Page::from_key(&self.config.startup_page).unwrap_or(Page::Processes);
        menu_panel(
            &self.caches.menu_backdrop,
            Page::ALL
                .iter()
                .map(|p| {
                    menu_item_checked(
                        p.title(),
                        Message::StartupPageSelected(*p),
                        *p == current,
                    )
                })
                .collect(),
            vec![MENU_ITEM_H; Page::ALL.len()],
        )
    }

    /// Win10 风格页签条：白底、每个页签 1px #d9d9d9 灰框，
    /// 选中页签浅灰底 #f0f0f0 并向下与内容区融合（真机 1903+ 原图采样）
    fn tab_strip(&self) -> Element<'_, Message> {
        let tabs = Page::ALL
            .iter()
            .map(|p| self.page_tab(*p))
            .fold(row![].spacing(0), |r, t| r.push(t));

        container(tabs)
            .padding(iced::Padding { top: 3.0, right: 4.0, bottom: 0.0, left: 4.0 })
            .style(|_| container::Style {
                background: Some(iced::Background::Color(theme::WINDOW_BG)),
                border: iced::Border {
                    color: theme::BORDER,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            })
            .width(Fill)
            .into()
    }

    fn page_tab(&self, page: Page) -> Element<'_, Message> {
        let selected = self.page == page;
        button(text(page.title()).size(13).font(UI_FONT))
            .padding([4, 14])
            .on_press(Message::PageSelected(page))
            .style(move |_theme, status| {
                // 真机：选中浅灰底 + 浅灰框，底边与内容区融合；
                // 未选中白底 + 浅灰框，悬停极浅蓝
                let bg = match (selected, status) {
                    (true, _) => theme::TAB_SELECT_BG,
                    (false, button::Status::Hovered) => theme::ROW_HOVER,
                    (false, _) => theme::WINDOW_BG,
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
            })
            .into()
    }
}

// ---------------- 下拉菜单构件（Win10 菜单样式） ----------------

/// 菜单项固定高度（px）。与菜单项 button 的 height 一致，
/// 背景画布按此公式推算悬停高亮位置。
pub const MENU_ITEM_H: f32 = 26.0;
/// 菜单面板内边距（px）。
pub const MENU_PAD: f32 = 4.0;
/// 菜单项间距（px）。
pub const MENU_GAP: f32 = 1.0;

/// 菜单背景画布：白底 + 边框 + 悬停高亮 + 分隔线，全部在 primitive 层绘制。
///
/// # 为什么背景不用 container（quad）
///
/// iced tiny_skia 0.14 的渲染管线**按图元类型分组**：整帧先画全部
/// quad（面板/按钮背景），再画全部 primitive（canvas 曲线/边框），
/// 最后画文字。因此 stack 叠层中，下层 canvas 的曲线会浮到上层
/// container 白底**之上**（实测：文件菜单/右键菜单上可见 CPU 缩略图
/// 边框与曲线穿透）。背景改由 canvas 绘制（与曲线同层、按 push 顺序
/// 后画即覆盖），文字在 text 层天然最上；悬停高亮若保留 button 的
/// hover quad 也会被曲线盖住，故同样画进本层。
pub struct MenuBackdrop<'a> {
    /// 每项高度（与菜单项 button 布局严格一致；分隔线为 1.0）
    pub item_heights: Vec<f32>,
    /// 静态背景缓存（在 App 中长期持有；鼠标移动时只重绘悬停高亮）
    pub cache: &'a iced::widget::canvas::Cache,
}

impl<Message> iced::widget::canvas::Program<Message> for MenuBackdrop<'_> {
    type State = ();

    fn draw(
        &self,
        _state: &Self::State,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: iced::Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas;

        // 静态部分（白底、边框、分隔线）走缓存，鼠标移动时不重建
        let base = self.cache.draw(renderer, bounds.size(), |frame| {
            let size = bounds.size();
            frame.fill_rectangle(iced::Point::ORIGIN, size, iced::Color::WHITE);

            let mut b = canvas::path::Builder::new();
            b.rectangle(iced::Point::ORIGIN, size);
            frame.stroke(
                &b.build(),
                canvas::Stroke::default()
                    .with_color(theme::BORDER)
                    .with_width(1.0),
            );

            let mut y = MENU_PAD;
            for &h in &self.item_heights {
                if h < MENU_ITEM_H {
                    let mut lb = canvas::path::Builder::new();
                    let ly = y + h / 2.0;
                    lb.move_to(iced::Point::new(MENU_PAD, ly));
                    lb.line_to(iced::Point::new(size.width - MENU_PAD, ly));
                    frame.stroke(
                        &lb.build(),
                        canvas::Stroke::default()
                            .with_color(theme::DIVIDER)
                            .with_width(1.0),
                    );
                }
                y += h + MENU_GAP;
            }
        });

        // 悬停高亮单独成层，只在光标所在项变化时重绘一个小矩形
        let hover = cursor.position_in(bounds).and_then(|p| {
            let mut y = MENU_PAD;
            for &h in &self.item_heights {
                if h >= MENU_ITEM_H && p.y >= y && p.y < y + h {
                    let mut frame = canvas::Frame::new(renderer, bounds.size());
                    frame.fill_rectangle(
                        iced::Point::new(MENU_PAD, y),
                        iced::Size::new(bounds.width - MENU_PAD * 2.0, h),
                        theme::ROW_HOVER,
                    );
                    return Some(frame.into_geometry());
                }
                y += h + MENU_GAP;
            }
            None
        });

        match hover {
            Some(h) => vec![base, h],
            None => vec![base],
        }
    }
}

/// 菜单蒙层：覆盖菜单之外的整个区域，捕获左键/右键按下并收起菜单。
/// 位于内容层之上、菜单本体之下，因此点任何按钮/曲线外区域都能优雅收回。
pub fn dismiss_layer() -> iced::Element<'static, Message> {
    mouse_area(iced::widget::Space::new().width(Fill).height(Fill))
        .on_press(Message::MenuClosed)
        .on_right_press(Message::MenuClosed)
        .into()
}

/// 菜单面板：白底 + 浅灰边框（真实 Win10 下拉菜单样式）。
/// 背景由 [`MenuBackdrop`]（canvas）绘制，正确覆盖底下的曲线图元。
///
/// `heights` 为每项高度（与 button 布局严格一致），用于白底尺寸与
/// 悬停高亮定位。`MENU_ITEM_H` 为普通项，分隔线为 1.0。
fn menu_panel<'a>(
    cache: &'a iced::widget::canvas::Cache,
    items: Vec<iced::Element<'static, Message>>,
    heights: Vec<f32>,
) -> iced::Element<'a, Message> {
    let panel_h: f32 = heights.iter().sum::<f32>()
        + (heights.len().saturating_sub(1)) as f32 * MENU_GAP
        + MENU_PAD * 2.0;
    let col = items
        .into_iter()
        .fold(column![].spacing(MENU_GAP), |c, e| c.push(e));
    stack![
        iced::widget::canvas(MenuBackdrop {
            item_heights: heights,
            cache,
        })
        .width(200)
        .height(panel_h),
        container(col)
            .padding(MENU_PAD)
            .width(200),
    ]
    .width(200)
    .into()
}

/// 普通菜单项
fn menu_item(label: &str, msg: Message) -> iced::Element<'static, Message> {
    button(text(label.to_string()).size(12).font(UI_FONT))
        .padding([5, 12])
        .width(Fill)
        .height(MENU_ITEM_H)
        .on_press(msg)
        .style(menu_item_style)
        .into()
}

/// 带勾选标记的菜单项（刷新时间当前档 / 右键菜单选项）
fn menu_item_checked(label: &str, msg: Message, checked: bool) -> iced::Element<'static, Message> {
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

/// 菜单项样式：悬停高亮由 [`MenuBackdrop`]（canvas）绘制，
/// 按钮自身保持全透明（hover quad 会被底下的曲线图元盖住，不可用）。
fn menu_item_style(_theme: &Theme, _status: button::Status) -> button::Style {
    button::Style {
        background: None,
        text_color: theme::TEXT,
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

/// 入口
pub fn run() -> iced::Result {
    let cjk_font = load_cjk_font();
    crate::i18n::init(!cjk_font.is_empty());
    let config = Config::load();
    // 上次退出在摘要视图则按摘要默认尺寸启动（真机默认 250x498）
    let (w, h) = if config.compact {
        (COMPACT_WINDOW.width, COMPACT_WINDOW.height)
    } else {
        (FULL_WINDOW.width, FULL_WINDOW.height)
    };

    let mut app = iced::application(App::new, App::update, App::view)
        .subscription(App::subscription)
        .theme(app_theme)
        .title(t("任务管理器", "Task Manager"))
        .window_size(iced::Size::new(w, h))
        .resizable(true)
        .centered()
        .default_font(UI_FONT);
    if !cjk_font.is_empty() {
        app = app.font(cjk_font);
    }
    app.run()
}

/// 显式中文字体（优先小体积简体黑体；读取失败则仅依赖 fontdb）
fn load_cjk_font() -> Vec<u8> {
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
}
