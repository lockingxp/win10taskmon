```text
                    _
 _ __ ___  __ _  __| |_ __ ___   ___
| '__/ _ \/ _` |/ _` | '_ ` _ \ / _ \
| | |  __/ (_| | (_| | | | | | |  __/
|_|  \___|\__,_|\__,_|_| |_| |_|\___|
```

# win10taskmon — Win10 风格统一系统监视器

任务管理器（每核 CPU 曲线、进程管理、内存/磁盘/网络、CPU 温度）、任务栏信息展示面板与剪贴板历史一体化的桌面应用，为**银河麒麟桌面 V10**与**兆芯 KX-7000** 平台适配，纯 Rust 实现。

![license](https://img.shields.io/badge/license-MIT-blue)

## 功能

界面严格对齐 Windows 10 原生任务管理器（浅色主题）：

- **进程页（默认）**：应用/后台进程/系统进程三组可折叠列表（默认关闭进程树，可在「选项」菜单切换）；列头带全机聚合值与迷你进度条，点击排序；CPU/内存/磁盘列热力图（白→黄→橙→红，占用越高颜色越深）；底部右侧 Win10 标准灰按钮「结束任务」（先 SIGTERM，1.5 秒后仍存活则 SIGKILL）。
- **性能页**：左侧资源栏（CPU/内存/磁盘/网络，白底序列色缩略图+当前值），右侧白底大图（30 秒滑动窗口、浅灰网格、底部 30 秒/0 时间轴，对齐 Win10 真机口径）；CPU 总占用浅蓝面积 + 内核时间灰蓝虚线 + 温度虚线曲线（右键「温度」开关）；每核视图为 8 块白底细框瓦片，**每核温度标注在瓦片右上角**（如「67℃」，与温度曲线同受右键菜单控制）；下方两列统计（利用率/速度/进程/线程/正常运行时间等）。
- **CPU 温度**：不单设传感器页，温度已并入性能页 CPU 视图（总占用曲线的温度虚线 + 每核瓦片右上角标注，见上条与右键「温度」开关）。温度识别不绑定硬件：驱动名（zhaoxin_cputemp/coretemp/k10temp/zenpower）、chip 名含 cpu、label 语义（Core/CPU/Package/Tdie/Tctl）三层规则；**实际可见项取决于 sysfs 是否导出**，目标平台兆芯 `zhaoxin_cputemp` 仅提供温度，无传感器时优雅降级，不影响其它页面。
- **GPU 页**：2×2 网格 + 底部条形布局（利用率 / 核心频率 / 温度 / 风扇转速 / 专用 GPU 内存 / 共享 GPU 内存），各图标题右侧显示**实时采样值**而非写死的量程上限；频率/温度/风扇采用「窗口峰值 ×1.15」动态纵轴量程，避免低幅数据被压成贴底平线。GPU 编号按「连接显示器的卡排 GPU 0、核显排 GPU 1」（依据 `/sys/class/drm/cardN-*/status = connected`）。采集兼容兆芯 `sysdbg.0/gpu_static_info`、通用 sysfs 与 `nvidia-smi`；无实时遥测时优雅降级并保留型号与共享显存显示。
- **右键上下文菜单**：四类右键菜单（侧栏/详情/CPU 绘图区/图形摘要）统一在顶层渲染，打开瞬间读取光标位置后**固定定位**（不随光标移动漂移，避免划过菜单项时误触），贴近右/下边界时自动翻转保证完整可见；不绘制阴影（规避 tiny-skia 脏矩形阴影叠加缺陷），仅以 1px 浅灰边框分隔层次，顶层蒙层防穿透。
- **任务栏信息展示面板**（`taskbar_panel`）：停靠屏幕底部的紧凑信息条，实时显示 CPU / 内存 / Swap / 磁盘占用与网络上下行速率；右键菜单可切换各项显示、调整刷新间隔、呼出主程序与选项。通过「选项」菜单开关，随主程序自启。窗口以 X11 `override_redirect` 创建（绕过窗口管理器映射，不进 `_NET_CLIENT_LIST`），任务栏不将其识别为普通窗口——无窗口按钮、无默认齿轮图标、无悬停预览。
- **剪贴板历史**（`clipboard_history`）：X11 `CLIPBOARD` 后台采集（`Super+V` 全局热键呼出/收起，与原版 Win+V 语义一致），**面板跟随光标弹出**（光标为左上角锚点，越界自动翻转保证完整可见；点击面板外或按 Esc 收起），最多 50 条、80 ms 合并去重、全历史重排序、四类内容（文本/图片/文件/链接），真实图片缩略图（72×44 / 168×54 等比缩放）、SVG 图标，选中条目原格式粘回；提供**两种面板样式**（Win10 原生精简 380×560 单列灰底 70px 行 / 增强版 648×440 三列 186×110 卡片 + 5 分类页签 + 搜索 + 状态栏 + 数字徽章），对齐 [winv-clipboard](https://github.com/lockingxp/winv-clipboard)（Python 版 Win10 风格剪贴板，GTK3/X11 零第三方依赖）尺寸与配色，可在设置内切换。采集采用「`CLIPBOARD` owner 变化即时抓取 + 每约 3 秒主动 `TARGETS→UTF8_STRING` 轮询 + 内容 hash 去重」，兼容 UKUI 剪贴板代理长期持有固定 owner 窗口导致复制时不换 owner 的场景，新复制内容始终能被入库。面板头部「⚙ 设置」入口提供与 Python 版一致的完整配置：界面样式、全局快捷键、历史上限、历史策略三选一（保存磁盘 / 仅本次会话 / 隐私模式，互斥）、重启清空、自动清除分钟、排除应用（WM_CLASS）、登录自启，即时写回主配置。**默认启用**（占有 Win+V 热键），可经「选项」菜单或设置视图关闭（关闭时热键随连接释放）。
- **系统托盘图标**：SNI（StatusNotifierItem / D-Bus）协议，零新依赖实现。图标为**12×13 点阵槽负载位图**（逐像素对标 Win10 真机通知区域图标：上/左 `#808080` 暗边、下/右 `#FFFFFF` 亮边，内部 10×11 未填充区为 `#414851` 灰底 + 2×2 间距 `#131E2B` 点阵，5 列 × 4 行；16×16 槽位内整体偏下 1px，按整数倍缩放输出 16/22/32 三档），填充从底部升起、颜色按负载分级（蓝 <70%，取样 `#57C0FF`；黄 70%~<90%，`#B87700`；红 ≥90%，`#DA4453`）；CPU 变化 ≥1% 发 `NewIcon`、CPU 或内存变化 ≥1% 发 `NewToolTip`；悬浮提示实时显示 CPU / 内存占用，单击激活并置前主窗口。可经「选项 → 系统托盘图标」开关。
- **菜单栏与分组**：顶部 `文件(F) | 选项(O) | 查看(V)` 对齐 Win10 原生顺序。
  - 文件(F)：以管理员身份运行 / 退出（Win10 原生「运行新任务」在本复刻中会多开实例，故按需求替换为提权重启）。
  - 选项(O)：按「原生视图组 → 1px 分隔线 → 扩展功能组」分组；原生组为精简模式视图 / 任务栏信息窗 / **设置默认选项卡 ▸**（对齐 Win10 同名项，子菜单选择启动页：进程 / 性能 / 服务 / 用户 / 历史，持久化到 `startup_page`），扩展组为剪贴板历史 / 系统托盘图标 / 核心独占告警 / 显示进程树。
  - 查看(V)：对齐 Win10 级联结构「立即刷新 / 更新速度 ▸」，更新速度子菜单为高 (0.25 秒) / 正常 (1 秒) / 低 (4 秒) / 暂停。级联子菜单纵向位置按所属菜单行索引与 `MENU_ITEM_H` 推算，重排后不错位。
- **热键**：`Ctrl+Shift+Esc` 全局唤出主程序（对齐 Win10；未运行时启动、已运行时置前），经 UKUI 自定义快捷键（dconf `/org/ukui/desktop/keybindings/`）注册；`Super+V`（Win+V）呼出剪贴板历史面板，由剪贴板采集线程以 `grab_key` 注册（含大小写/数字/滚动锁 8 组合，`clipboard_history` 默认 `true` 即占有热键）。
- **容量单位口径**：内存 / Swap / 显存 / 共享 GPU 内存 / 用户内存统一按 1024 进制（`BYTES_PER_GB = 2³⁰`、`BYTES_PER_MB = 2²⁰`）换算并标注 `GB`/`MB`，对齐 Win10 任务管理器（避免十进制 `1e9` 把 15.6 GiB 显示成 16.8 GB）；网络速率按十进制 SI（`Kbps`/`Mbps`/`Gbps`）。
- **诊断子命令**：`win10taskmon diagnose` 只读输出 CPU 身份、内核配置、传感器清单、lockdown/MSR 状态。

## 构建

```bash
cargo build --release        # 产物 target/release/win10taskmon
cargo test                   # 单元测试
cargo clippy -- -D warnings  # 静态检查
```

### Linux 目标机回归（必跑）

本项目按 `cfg(unix)` / `cfg(windows)` 拆分了平台分层，Windows 侧仅用于本机外观预览；完整单元测试与 release 产物需在 Linux 目标机执行：

```bash
cd win10taskmon
cargo test --target x86_64-unknown-linux-gnu
cargo build --release --target x86_64-unknown-linux-gnu
```

依赖（均为纯 Rust，无系统库编译依赖）：

| crate | 许可证 | 用途 |
|---|---|---|
| iced 0.14.0（tiny-skia 软件渲染 + x11/wayland + canvas） | MIT | GUI。选稳定版而非 0.15-dev：0.14 的软件渲染器为 tiny-skia，vello-cpu 仅存在于未发布 master；两者均满足"纯软件光栅化、绕开 OpenGL 限制"的约束 |
| procfs 0.18.0 | MIT OR Apache-2.0 | `/proc/stat` 每核 CPU 时间（user/nice/system/idle/iowait/irq/softirq/steal） |
| futures-timer 3.0 | MIT OR Apache-2.0 | 采样循环异步延时 |
| libc 0.2 | MIT OR Apache-2.0 | SIGTERM/SIGKILL |
| x11rb 0.13 | MIT | 剪贴板 X11 协议客户端：采集 `CLIPBOARD` selection、`Super+V` 热键 `grab_key`、粘回时充当 selection owner；托盘激活窗口 |

进程采集为自研轻量 `/proc/<pid>/stat` 单次解析，不依赖 sysinfo，CPU 开销降低一个数量级。

Release 配置：`opt-level="s"`、`lto=true`、`strip=true`、`codegen-units=1`。

## 打包（.deb）

```bash
cargo install cargo-deb
cargo deb
```

生成 `target/debian/win10taskmon_0.1.0-1_amd64.deb`，含 `/usr/bin/win10taskmon`、`taskbar_panel`、`clipboard_panel`、桌面入口、五档图标与 polkit 策略。三个架构均以 glibc 2.28 sysroot 链接，依赖 `libc6 (>= 2.28)`，覆盖银河麒麟 V10 SP1（2.28）及 2403/SP2（2.31）及以上：

```bash
cargo deb                                        # amd64（x86_64）
cargo deb --target aarch64-unknown-linux-gnu     # arm64
cargo deb --target loongarch64-unknown-linux-gnu # loong64
```

## 国产平台适配矩阵

程序主体无内联汇编、无 `cpuid`/`rdmsr` 直读，硬件信息全部经 `/proc`、`/sys/class/hwmon`、`/sys/devices/system/cpu` 等标准 Linux 接口采集，与指令集架构解耦；依赖均为纯 Rust（iced/tiny-skia 在非 x86/ARM 架构退回 scalar 渲染，x11rb 走纯 Rust X11 协议）。因此同一套代码可交叉编译到多个国产架构，差异仅在于 Rust 目标三元组与 glibc 基线。

| 平台 | 指令集架构 | Rust target | 适配状态 | 说明 |
|---|---|---|---|---|
| 兆芯 Zhaoxin | x86_64 | `x86_64-unknown-linux-gnu` | 已适配（`amd64` 包） | 主要目标平台 KX-7000；温度取 `zhaoxin_cputemp`，详见下方适配边界 |
| 海光 Hygon | x86_64 | `x86_64-unknown-linux-gnu` | 已适配（`amd64` 包直接可用） | 海光基于 x86_64（AMD Zen 授权），与兆芯同属 x86-64 ABI，`amd64` 包无需改动即可安装；CPU 温度走通用 `coretemp`/`k10temp` 等主线 hwmon 驱动，程序按驱动名自适应，无需平台特化 |
| 飞腾 Phytium / 鲲鹏 Kunpeng | ARM64 | `aarch64-unknown-linux-gnu` | 已适配（`arm64` 包） | 标准 AArch64 Linux ABI |
| 龙芯 LoongArch（3A5000/3C5000/3A6000） | LoongArch64 | `loongarch64-unknown-linux-gnu`（Tier 2） | 已适配（`loong64` 包） | 自主指令集，Rust 官方 Tier 2 支持；以龙芯官方 Loongnix 源 glibc 2.28 sysroot 交叉构建，CPU 架构名在性能页显示为 `LoongArch64` |
| 申威 Sunway | SW64 | 无 | **不适配** | 申威为自主 SW64 指令集，Rust 官方工具链与上游 crates（iced/tiny-skia/x11rb 等）均无 SW64 目标支持，且无对应交叉工具链与系统级 X11/GNOME 生态；需要为 Rust 编译器新增后端并改造全部依赖的底层汇编/原子操作，工作量与风险远超本项目范围，故不提供该架构构建 |

**依赖基线**：所有包统一以 glibc 2.28 sysroot 链接（Debian buster / 龙芯 Loongnix 官方源），`Depends: libc6 (>= 2.28)`，可覆盖麒麟 V10 SP1 及更新版本。交叉构建方式见仓库历史中的免 root sysroot 流程（下载交叉编译器与目标 libc 包解压为独立 sysroot，通过 `--sysroot` + 前置 `-L` 链接，避免宿主高版本 libc 串入）。

**验证边界（重要）**：

- `amd64`：在本机（兆芯 x86_64，银河麒麟 V10）完成编译、单元测试与实机运行验证。
- `arm64` 与 `loong64`：由于构建机为 x86_64，且没有对应架构的真机或 QEMU 系统镜像，这两个包**仅完成「编译通过 + ELF 架构与符号版本（GLIBC_2.28）校验 + deb 元数据与依赖校验」**，**无法做实机运行验证**。其运行时行为（如硬件传感器/sysfs 路径、X11 与剪贴板交互）需在目标真机上首次部署时确认；如发现问题请反馈具体平台与日志。

## 配置

`~/.config/win10taskmon/win10taskmon.conf`（UI 内开关会即时写回）：

```ini
enable_hwmon = true          # 硬件传感器采集开关
sample_interval_ms = 1000    # 采样间隔（100–10000）
window_points = 60           # 曲线窗口点数（10–600）
high_temp_threshold = 90     # 高温告警阈值 °C（40–120）
notify_enabled = true        # 桌面通知（notify-send）
show_kernel_time = true      # CPU 页显示内核时间
per_core = true              # CPU 页每核视图（每核温度标注在瓦片右上角）
proc_tree = false            # 进程页树形显示（默认关闭）
startup_page = processes     # 启动默认页面：processes/performance/services/users/history
show_cpu_temp = false        # CPU 温度显示（温度曲线 + 每核温度标注，右键菜单同开关）
taskbar_panel = false        # 任务栏信息展示面板（override_redirect，不占窗口列表）
tray_icon = true             # 系统托盘图标（SNI 12×13 点阵负载三色）
clipboard_history = true     # 剪贴板历史（默认启用，注册 Super+V 热键）
clipboard_privacy = false    # 剪贴板隐私模式（不记录）
clipboard_exclude_apps =     # 不采集的 WM_CLASS 列表（逗号分隔）
clipboard_hotkey = Super+V   # 全局热键（重启生效）
clipboard_max_items = 50     # 历史上限（1..=500）
clipboard_persist = true     # 磁盘持久化（与隐私模式互斥）
clipboard_clear_on_reboot = false  # 启动时清空未固定条目
clipboard_auto_clear_minutes = 0   # 自动清除分钟（0=关闭）
clipboard_autostart = false  # 登录自启
```

任务栏停靠位置、显示项与刷新间隔另存于 `~/.config/win10taskmon/panel.conf`；剪贴板历史存于 `~/.local/share/win10taskmon/clipboard/index.jsonl`，面板样式存于 `~/.config/win10taskmon/clipboard_panel.conf`。

## 数据来源与 sysfs 口径

- **CPU 每核时间**：`/proc/stat`（procfs crate）。差分算法：用户 = Δ(user+nice)/Δtotal；内核 = Δ(system+irq+softirq+steal)/Δtotal；iowait 计入空闲；guest 已含在 user/nice，不重复累加；Δtotal ≤ 0 跳过。聚合行本身即全机口径（100% = 全部逻辑核满载），与 Win10 一致。
- **进程 CPU 口径**：自研轻量 `/proc/<pid>/stat` 单次解析（替代 sysinfo 的每进程多文件扫描，CPU 开销降一个数量级），进程 ΔCPU 时间 / 全机 Δtotal 得 Win10 全机口径（占满 1 核 = 100/N%，整机满载 = 100%），进程页/用户页/列头聚合共享同一口径。
- **温度**：`/sys/class/hwmon/hwmonN/tempM_input`，毫摄氏度 ÷1000；若 hwmonN/ 下无属性，回退扫描其 `device` 符号链接指向的目录（兼容旧式驱动布局，如麒麟内核 zhaoxin_cputemp 3.0.0）。`/sys/class/thermal/thermal_zoneZ/temp` 同口径。恒定 `25000`/`27000` m°C 的 ACPI 热区视为固件占位假值，标记并排除告警。
- **风扇/电压/功率/电流/能量（采集器口径，界面仅呈现 CPU 温度）**：`fanM_input` RPM 原始值；`inM_input` 毫伏 ÷1000；`powerM_input` 微瓦 ÷10⁶；`currM_input` 毫安 ÷1000；`energyM_input` 微焦 ÷10⁶。
- **内存**：`/proc/meminfo`（已用 = MemTotal − MemAvailable，Win10 口径）。
- **磁盘**：`/proc/diskstats`（仅物理盘 sd*/vd*/nvme*/hd*/mmcblk*，扇区 ×512）。
- **网络**：`/proc/net/dev`（排除 lo）。
- **频率**：优先 `scaling_cur_freq`（kHz），回退 `/proc/cpuinfo` 的 `cpu MHz`。

## 兆芯 KX-7000 适配边界（重要）

1. **主线 `coretemp` 硬性无效**：`drivers/hwmon/coretemp.c` 仅匹配 Intel（`X86_MATCH_VENDOR_FEATURE(INTEL, X86_FEATURE_DTHERM)`）；KX-7000 报 `CentaurHauls Family 7`，不是 Intel Family 6。不要按"modprobe coretemp"类教程操作。
2. **CPU 温度正确来源**：兆芯专用驱动 `zhaoxin_cputemp`（`CONFIG_SENSORS_ZHAOXIN_CPUTEMP`，未进主线，见 openEuler PR #9110）。**本机（银河麒麟桌面 V10 教育版，内核 5.4.18-125-generic）已确认编入为模块且已加载**：`/sys/class/hwmon/hwmon0..7` 共 8 个 `zhaoxin_cputemp` 实例；注意该驱动（v3.0.0）把 tempN_input 等属性挂在平台设备目录 `/sys/devices/platform/zhaoxin_cputemp.0/`（非标准 hwmon 布局，libsensors 显示为 isa 适配器），本程序已自动兼容该布局，每核温度实测 46–72 °C（crit=120 °C）。
   驱动读私有 MSR `0x1423`，换算 `EAX[23:0] × 1000` m°C（**直接摄氏温度值**，非 Intel `0x19C` 的 TjMax 差值）；crit/max MSR 为 `0x175b`/`0x175a`（model 0x6b/0x7b）或 `0x1416`/`0x1415`。
3. **ACPI 兜底**：`thermal_zone` 毫摄氏度，须防 `25000`/`27000` 固件占位假值；`CONFIG_THERMAL_HWMON` 生效时会桥接为 hwmon 项被自动读取。
4. **风扇/电压：采集器已实现、本机无数据源（适配边界）**：采集层支持 `fanM_input`（RPM）与 `inM_input`（V），但界面未接入（传感器页已取消）；即便驱动导出，数据是否出现仍取决于主板 Super-I/O 驱动是否向 sysfs 导出。`zhaoxin_cputemp` **本身不提供**风扇/电压；唯一来源是主板 Super-I/O（`nct6775`/`it87`，内核 5.4 主线内置），须 **root 手动执行 `sensors-detect`** 加载发行版已签名模块后才会出现在 sysfs。当前开发/验证环境的 `/sys/class/hwmon` 无此类节点（`win10taskmon diagnose` 实测为空），目标平台在未加载 Super-I/O 驱动前亦仅显示温度；因此风扇/电压在缺少主板 Super-I/O 驱动时无法呈现，属硬件/驱动前提而非应用缺陷。猜错驱动存在风扇控制风险，勿盲目加载。
5. **MSR 直读仅用于排障**：`modprobe msr && rdmsr -p 0 0x1423`，用完 `rmmod msr`。Secure Boot + lockdown 开启时 `/dev/cpu/*/msr` 被阻断。

## 合规与安全红线

- 本程序**主进程不执行** `modprobe`、`sensors-detect`、`rdmsr` 等任何提权/内核态操作；此类能力仅通过 `win10taskmon diagnose` 的文字提示或用户手动执行。
- **许可证**：本项目 MIT。依赖 iced/procfs/futures-timer/libc/x11rb 均为 MIT（或 MIT OR Apache-2.0），不随包分发系统 GTK/Cairo 等库。
- **功能思想参照**：界面与交互思想参照 Windows 10 任务管理器、Win10 风格开源任务管理器（TuxManager、Mission Center、Argus 等均未复制其源码、QML/图标/文案/截图；其中 TuxManager/Mission Center 为 GPL-3.0、Argus 为 AGPL-3.0，均按独立设计实现）。**未复用微软截图/图标/字体，不宣称官方兼容 Windows。**
- 只读本机系统信息；进程结束操作须用户主动触发；不采集/上传用户数据。
- 内核模块加载与 MSR 访问仅限自有或授权设备，并经单位信息化管理部门许可；严禁在涉密/内网执法办公机安装树外驱动或长期开放 MSR 权限。

## 线程与资源模型

- 采样在 iced 订阅的异步执行器线程上进行（与 UI 线程分离），1 Hz 采样、按需重绘；无 60 fps 全量重绘。进程采集由自研 `/proc/<pid>/stat` 单次解析完成，避免每进程多文件扫描；静态硬件信息（NIC 名称、DMI 等）仅采集一次并缓存，全系统 fd 计数降频。
- 各采集器实现同一 `MetricSource` trait，由 `collect_all` 统一驱动并做**独立异常捕获**（任一后端 panic 不影响任务管理器页面）；读取失败静默降级。
- 全部历史为定长 `RingBuffer`（默认 60 点）：8 核 × 60 点 × 2 序列 × 4 字节 < 4 KB；剪贴板历史定长 50 条；无无界增长。
- 无 WebView、无 GTK4、无 Vulkan/wgpu 依赖（tiny-skia 纯 CPU 软件渲染）。
- 中文字体：运行时加载 CESI 黑体（GB2312，2.8MB，`/usr/share/fonts/cesi/CESI_HT_GB2312.TTF`，麒麟自带）；按候选列表自动回退（wqy-microhei → 方正黑体 → Noto Sans CJK）。cosmic-text 的 fontdb 不扫描系统字体，故显式加载字体字节是必需的；逐字符回退保证族名不匹配时中文仍可渲染。
- **英文兜底（i18n）**：界面文案全量双语化（约 264 处），英文术语对齐 Windows 10 任务管理器英文版（Processes / Performance / Services / Users / End task / Utilization / Dedicated GPU memory / Scaling governor 等）与 Linux 标准术语（Swap / Cores / Logical processors / Ethernet / MAC address 等）。系统在**英文 locale 或缺少中文字体**时自动切换英文，避免中文渲染成方块；可用环境变量 `WIN10TASKMON_LANG=en|zh` 显式覆盖（优先级最高），未设置时按 `LANG`/`LC_ALL`/`LC_MESSAGES` 与中文字体可用性自动判定。主程序、任务栏面板、剪贴板面板、托盘提示四处入口统一初始化语言。
- **实测常驻内存：VmRSS ≈ 32 MB**（`/proc/<pid>/status` 实测，优化后），远优于 <100 MB 目标；主采样线程常驻 CPU 约 0.6%（单核口径）。
- 任务栏信息面板、剪贴板面板、托盘图标均为独立轻量进程/线程：面板通过 `panel.conf` 与启动参数传递菜单态（不持久化运行时态，避免重启自动弹菜单）；托盘 SNI 服务端直接读写 D-Bus 会话总线 Unix socket，零新依赖。

## 目录结构

```
src/
├── main.rs            入口与 CLI 分发
├── lib.rs             模块导出
├── config.rs          配置（key = value，无第三方依赖）
├── diagnose.rs        只读诊断子命令
├── tray.rs            系统托盘图标（SNI / D-Bus 零依赖服务端）
├── tray_icon.rs       托盘 12×13 点阵负载位图渲染（蓝/黄/红三色，整数倍缩放）
├── dbus_wire.rs       D-Bus 复合类型线格式编解码（绝对偏移对齐）
├── core/
│   ├── metric.rs      MetricPoint / Snapshot / MetricSource trait / SensorKind
│   └── ring.rs        定长环形缓冲与统计
├── collectors/
│   ├── proc_stat.rs   CPU/内存/磁盘/网络/进程采集（自研 /proc 解析）
│   ├── hwmon.rs       hwmon + thermal 采集（可注入根目录，可测试）
│   ├── gpu.rs         GPU 占用与温度
│   ├── services.rs    systemd 服务列表
│   ├── users.rs       登录用户会话
│   └── history.rs     历史落盘
├── clipboard/
│   ├── mod.rs         历史存储（index.jsonl）/ 类型 / 容量与去重
│   ├── monitor.rs     X11 采集 + Super+V 热键 + 粘回 selection owner
│   └── panel.rs       双样式剪贴板面板（Win10 精简 / 增强三列）
├── taskbar/
│   ├── mod.rs         摘要导出（taskbar.json）
│   ├── export.rs      信息面板数据桥接
│   └── panel.rs       任务栏信息展示面板与右键菜单
├── bin/
│   ├── taskbar_panel.rs   任务栏信息面板进程入口
│   └── clipboard_panel.rs 剪贴板历史面板进程入口
└── ui/
    ├── mod.rs         App 状态、订阅采样、更新与骨架（含选项菜单）
    ├── theme.rs       Win10 风格配色与菜单投影
    ├── graph.rs       深色时序图 canvas 组件（大图/缩略图两态）
    ├── perf.rs        性能页（资源栏 + 详情 + 温度叠加曲线）
    ├── process.rs     进程页（分组 + 热力图）
    ├── sensors.rs     传感器页（已停用，代码保留、未接入页签）
    ├── services.rs    服务页
    ├── users.rs       用户页
    └── history_page.rs 历史页
packaging/             .desktop 与图标
```
