//! AUI 任务监视器模型（ADR-829：参考 Argus 重写；数据来自内核 `taskmon` 接口）。
//!
//! 固定容量、`no_std`、零堆。
//!
//! - **演示模式**（[`MonitorState::new`] / [`MonitorState::design_default`]）：保留 7 条
//!   演示任务与预热的 40 拍历史，只在宿主机测试或内核尚未回填时占位；
//! - **live 模式**：一旦 [`MonitorState::apply_snapshot`] 被调用，所有读数来自内核快照
//!   （[`TaskSnapshot`]），`tick()` 空转、不再随机游走。
//!
//! CPU 占比由本层按 `(gidx, tid)` 匹配上一拍、用 `Δcycles / Δtsc` 环比计算（内核只给
//! 单调累计的 `cycles`）；任务名、状态、内存、线程数直接来自快照行。

/// 单次快照最多任务行（= 内核 `taskmon::TASKMON_ROWS`）。
pub const MON_TASKS: usize = 64;
/// 最多 CPU 核心数（= 内核 `arch::x86_64::cpu::MAX_CPUS`）。
pub const MON_CORES: usize = 8;
/// 任务名最大字节数（= 内核 `taskmon::TASKMON_NAME`）。
pub const MON_NAME_CAP: usize = 20;
/// 性能 / 历史页采样点数。
pub const MON_HIST: usize = 40;
/// ADR-848：历史页最近视图可选窗口（秒），与 1 秒 1 拍的 40 槽环形缓冲对应。
pub const HIST_WINDOWS: [u16; 4] = [40, 30, 20, 10];
/// 底栏通知文本容量。
pub const MON_NOTICE_CAP: usize = 56;

/// 进程排序键：名称。
pub const MON_SORT_NAME: u8 = 0;
/// 进程排序键：CPU 占用。
pub const MON_SORT_CPU: u8 = 1;
/// 进程排序键：内存占用。
pub const MON_SORT_MEM: u8 = 2;
/// 进程排序键：PID。
pub const MON_SORT_PID: u8 = 3;

/// 页签：进程。
pub const MON_TAB_PROCS: u8 = 0;
/// 页签：性能。
pub const MON_TAB_PERF: u8 = 1;
/// 页签：服务（演示数据，ADR-832）。
pub const MON_TAB_SERVICES: u8 = 2;
/// 页签：启动（演示数据，ADR-832）。
pub const MON_TAB_STARTUP: u8 = 3;
/// 页签：连接（演示数据，ADR-832）。
pub const MON_TAB_CONNS: u8 = 4;
/// 页签：历史。
pub const MON_TAB_HIST: u8 = 5;
/// 页签：组件（ADR-835）。
pub const MON_TAB_COMPONENTS: u8 = 6;
/// 页签：设置（ADR-835）。
pub const MON_TAB_SETTINGS: u8 = 7;
/// 页签：关于（ADR-835）。
pub const MON_TAB_ABOUT: u8 = 8;
/// 页签总数（进程 / 性能 / 服务 / 启动 / 连接 / 历史 / 组件 / 设置 / 关于）。
pub const MON_TAB_COUNT: usize = 9;
/// 九个页签的标题（顺序与 `MON_TAB_*` 一致）。
pub const MON_TAB_LABELS: [&str; MON_TAB_COUNT] = [
    "进程", "性能", "服务", "启动", "连接", "历史", "组件", "设置", "关于",
];
/// 30 天历史的天数（演示数据，ADR-832）。
pub const MON_DAYS: usize = 30;
/// 优先级：低（演示数据）。
pub const MON_PRIO_LOW: u8 = 0;
/// 优先级：中。
pub const MON_PRIO_MID: u8 = 1;
/// 优先级：高。
pub const MON_PRIO_HIGH: u8 = 2;
/// 优先级：实时。
pub const MON_PRIO_REALTIME: u8 = 3;
/// 优先级中文标签（下标 = `MON_PRIO_*`）。
pub const MON_PRIO_LABELS: [&str; 4] = ["低", "中", "高", "实时"];
/// ADR-845：右键菜单演示扩展位——`prio[i]` 低 2 位是 CPU 优先级，bits2..3 是 I/O 优先级，
/// bits4..5 是内存优先级，bit6 = 效率模式，bit7 = 观察中（全部在演示模式生效）。
pub const MON_IO_SHIFT: u8 = 2;
/// 内存优先级在 `prio[i]` 里的位移。
pub const MON_MEM_SHIFT: u8 = 4;
/// 效率模式位。
pub const MON_EFF_BIT: u8 = 1 << 6;
/// 观察进程位。
pub const MON_WATCH_BIT: u8 = 1 << 7;
/// 演示 `prio[i]` 默认值：CPU 中 / I/O 正常 / 内存中。
pub const MON_PRIO_DEFAULT: u8 = MON_PRIO_MID | (1 << MON_IO_SHIFT) | (1 << MON_MEM_SHIFT);
/// I/O 优先级中文标签（下标 = 0..=3）。默认 1（正常）。
pub const MON_IO_LABELS: [&str; 4] = ["低", "正常", "高", "极高"];
/// 内存优先级中文标签（下标 = 0..=3）。默认 1（中）。
pub const MON_MEM_LABELS: [&str; 4] = ["低", "中", "高", "非常高"];
/// CPU 亲和性预设循环（对 4 核机器：`0-3 → 0 → 0-1 → 2-3 → 0,2`）。
pub const MON_AFF_PRESETS: [u8; 5] = [0x0F, 0x01, 0x03, 0x0C, 0x05];
/// 启动影响标签（0=高 1=中 2=低 3=无）。
pub const MOCK_STARTUP_IMPACT: [&str; 4] = ["高", "中", "低", "无"];

/// 任务状态码：空闲槽（快照里不出现，编码与内核 `taskmon::TS_FREE` 对齐）。
pub const TS_FREE: u8 = 0;
/// 任务状态码：就绪。
pub const TS_RUNNABLE: u8 = 1;
/// 任务状态码：正在运行。
pub const TS_RUNNING: u8 = 2;
/// 任务状态码：阻塞等待。
pub const TS_BLOCKED: u8 = 3;
/// 任务状态码：已结束、等回收。
pub const TS_DONE: u8 = 4;

/// 任务种类：内核任务。
pub const TK_KERNEL: u8 = 0;
/// 任务种类：用户任务。
pub const TK_USER: u8 = 1;

/// 任务标志：常驻内核任务。
pub const TF_RESIDENT: u8 = 0x01;
/// 任务标志：受保护（不可结束）。
pub const TF_PROTECTED: u8 = 0x02;
/// 任务标志：当前在某个 CPU 上运行。
pub const TF_CURRENT: u8 = 0x04;
/// 任务标志：该 CPU 的 idle 任务。
pub const TF_IDLE: u8 = 0x08;

// ---------------------------------------------------------------------------
// ADR-832：mock 数据（服务 / 启动 / 连接 / GPU 温度 / 网络吞吐 / 30 天历史）
// 全部是只读静态表 + `MonitorState` 里的小位图；界面显式标注「演示」，
// 不冒充内核读数，也不进入内核 `taskmon` 接口。
// ---------------------------------------------------------------------------

/// 服务页演示数据行（静态表，运行状态由 `MonitorState::svc_run` 位图维护）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MockService {
    /// 服务显示名。
    pub name: &'static str,
    /// 服务代号（`名称` 列，ADR-835）。
    pub code: &'static str,
    /// 一句话说明（底栏选中时显示 / 描述列）。
    pub desc: &'static str,
    /// 启动类型：0 手动，1 自动，2 自动（延迟启动）。
    pub auto: u8,
    /// 初始是否运行？
    pub running0: bool,
    /// 运行时的演示 PID（0 = 无）。
    pub pid: u16,
}

/// 启动类型列文本。
pub fn service_start_label(auto: u8) -> &'static str {
    match auto {
        0 => "手动",
        1 => "自动",
        _ => "自动（延迟启动）",
    }
}

/// 服务页演示行数。
pub const MOCK_SVC_COUNT: usize = 8;

/// 服务页演示表（ADR-832，ADR-835 补代号 / 启动类型三档 / 描述）。
pub const MOCK_SERVICES: [MockService; MOCK_SVC_COUNT] = [
    MockService {
        name: "AuroraFS 存储服务",
        code: "AuroraFS",
        desc: "根卷与用户数据读写、快照与校验",
        auto: 1,
        running0: true,
        pid: 101,
    },
    MockService {
        name: "网络服务",
        code: "AuroraNet",
        desc: "网卡、DHCP 与 DNS 解析",
        auto: 1,
        running0: true,
        pid: 102,
    },
    MockService {
        name: "音频服务",
        code: "AuroraAudio",
        desc: "音频设备与音量控制",
        auto: 1,
        running0: true,
        pid: 103,
    },
    MockService {
        name: "打印服务",
        code: "AuroraPrint",
        desc: "打印队列与后台假脱机",
        auto: 0,
        running0: false,
        pid: 0,
    },
    MockService {
        name: "时间同步服务",
        code: "AuroraTime",
        desc: "从网络校准系统时钟",
        auto: 2,
        running0: true,
        pid: 104,
    },
    MockService {
        name: "系统日志服务",
        code: "AuroraLog",
        desc: "收集内核与用户态日志",
        auto: 1,
        running0: true,
        pid: 105,
    },
    MockService {
        name: "电源管理服务",
        code: "AuroraPower",
        desc: "睡眠、唤醒与电池策略",
        auto: 2,
        running0: true,
        pid: 106,
    },
    MockService {
        name: "系统更新服务",
        code: "AuroraUpdate",
        desc: "检查并安装系统更新",
        auto: 0,
        running0: false,
        pid: 0,
    },
];

/// 启动页演示数据行（静态表，启用状态由 `MonitorState::start_on` 位图维护）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MockStartup {
    /// 启动项名称。
    pub name: &'static str,
    /// 发布者。
    pub publisher: &'static str,
    /// 启动影响（下标进 [`MOCK_STARTUP_IMPACT`]；ADR-835 起界面不再显示，字段保留）。
    pub impact: u8,
    /// 初始是否启用？
    pub enabled0: bool,
    /// 位置（ADR-835）。
    pub location: &'static str,
    /// 触发器（ADR-835）。
    pub trigger: &'static str,
    /// 命令（ADR-835）。
    pub command: &'static str,
    /// 可执行文件不存在（界面标黄，ADR-835）。
    pub missing: bool,
}

/// 启动页演示行数。
pub const MOCK_STARTUP_COUNT: usize = 8;

/// 启动页演示表（ADR-832，ADR-835 补位置 / 触发器 / 命令 / 文件不存在）。
pub const MOCK_STARTUP: [MockStartup; MOCK_STARTUP_COUNT] = [
    MockStartup {
        name: "Aurora 桌面",
        publisher: "Aurora OS",
        impact: 0,
        enabled0: true,
        location: "注册表（当前用户）",
        trigger: "登录时",
        command: "C:\\Aurora\\desktop.exe",
        missing: false,
    },
    MockStartup {
        name: "终端会话",
        publisher: "Aurora OS",
        impact: 2,
        enabled0: true,
        location: "启动文件夹",
        trigger: "开机",
        command: "C:\\Aurora\\shell.exe --login",
        missing: false,
    },
    MockStartup {
        name: "系统更新检查",
        publisher: "Aurora OS",
        impact: 1,
        enabled0: true,
        location: "任务计划程序",
        trigger: "每天 03:00",
        command: "C:\\Aurora\\update.exe --check",
        missing: false,
    },
    MockStartup {
        name: "云同步客户端",
        publisher: "Aurora Labs",
        impact: 1,
        enabled0: false,
        location: "注册表（当前用户）",
        trigger: "登录时",
        command: "C:\\AuroraLabs\\sync.exe --tray",
        missing: false,
    },
    MockStartup {
        name: "打印队列",
        publisher: "Aurora OS",
        impact: 2,
        enabled0: false,
        location: "任务计划程序",
        trigger: "开机 · 延迟 30 秒",
        command: "C:\\Aurora\\spooler.exe",
        missing: false,
    },
    MockStartup {
        name: "快速启动助手",
        publisher: "第三方",
        impact: 0,
        enabled0: false,
        location: "注册表（当前用户）",
        trigger: "开机",
        command: "C:\\Program Files\\Contoso\\updater.exe",
        missing: true,
    },
    MockStartup {
        name: "输入法",
        publisher: "Aurora OS",
        impact: 2,
        enabled0: true,
        location: "启动文件夹",
        trigger: "登录时",
        command: "C:\\Aurora\\ime.exe",
        missing: false,
    },
    MockStartup {
        name: "备份代理",
        publisher: "第三方",
        impact: 2,
        enabled0: false,
        location: "任务计划程序",
        trigger: "每周日 02:00",
        command: "C:\\Program Files\\Aurora\\backup.exe --quiet",
        missing: false,
    },
];

/// 连接页演示数据行（静态表，活动状态由 `MonitorState::conn_on` 位图维护）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MockConn {
    /// 所属进程名（演示）。
    pub proc_name: &'static str,
    /// 所属进程 PID（演示）。
    pub pid: u16,
    /// 协议（TCP / UDP）。
    pub proto: &'static str,
    /// 是否 IPv6（协议列加 `v6` 徽标）。
    pub v6: bool,
    /// 本地地址。
    pub local: &'static str,
    /// 本地端口。
    pub lport: &'static str,
    /// 远程地址（无则 `—`）。
    pub remote: &'static str,
    /// 远程端口（无则 `—`）。
    pub rport: &'static str,
    /// 状态：监听 / 已连接 / 关闭中。
    pub state: &'static str,
}

/// 连接页演示行数。
pub const MOCK_CONN_COUNT: usize = 12;

/// 连接页演示表（ADR-835：拆地址与端口、加进程列与 IPv6 标记）。
pub const MOCK_CONNS: [MockConn; MOCK_CONN_COUNT] = [
    MockConn {
        proc_name: "sshd",
        pid: 201,
        proto: "TCP",
        v6: false,
        local: "0.0.0.0",
        lport: "22",
        remote: "0.0.0.0",
        rport: "0",
        state: "监听",
    },
    MockConn {
        proc_name: "aurora-browser",
        pid: 202,
        proto: "TCP",
        v6: false,
        local: "127.0.0.1",
        lport: "8080",
        remote: "127.0.0.1",
        rport: "52344",
        state: "已连接",
    },
    MockConn {
        proc_name: "web",
        pid: 204,
        proto: "TCP",
        v6: true,
        local: "::",
        lport: "443",
        remote: "::",
        rport: "0",
        state: "监听",
    },
    MockConn {
        proc_name: "mdnsd",
        pid: 203,
        proto: "UDP",
        v6: true,
        local: "::",
        lport: "5353",
        remote: "—",
        rport: "—",
        state: "监听",
    },
    MockConn {
        proc_name: "web",
        pid: 204,
        proto: "TCP",
        v6: false,
        local: "0.0.0.0",
        lport: "443",
        remote: "0.0.0.0",
        rport: "0",
        state: "监听",
    },
    MockConn {
        proc_name: "dhcp",
        pid: 205,
        proto: "UDP",
        v6: false,
        local: "0.0.0.0",
        lport: "68",
        remote: "192.168.1.1",
        rport: "67",
        state: "已连接",
    },
    MockConn {
        proc_name: "aurora-browser",
        pid: 202,
        proto: "TCP",
        v6: false,
        local: "192.168.1.10",
        lport: "49812",
        remote: "93.184.216.34",
        rport: "443",
        state: "已连接",
    },
    MockConn {
        proc_name: "aurora-browser",
        pid: 202,
        proto: "TCP",
        v6: true,
        local: "2408:8207::10",
        lport: "49813",
        remote: "2606:2800:220:1::1946",
        rport: "443",
        state: "已连接",
    },
    MockConn {
        proc_name: "dbd",
        pid: 206,
        proto: "TCP",
        v6: false,
        local: "127.0.0.1",
        lport: "3306",
        remote: "127.0.0.1",
        rport: "45212",
        state: "已连接",
    },
    MockConn {
        proc_name: "终端",
        pid: 207,
        proto: "TCP",
        v6: true,
        local: "::1",
        lport: "50022",
        remote: "::1",
        rport: "50021",
        state: "已连接",
    },
    MockConn {
        proc_name: "时间同步",
        pid: 208,
        proto: "UDP",
        v6: false,
        local: "192.168.1.10",
        lport: "51514",
        remote: "203.0.113.10",
        rport: "123",
        state: "已连接",
    },
    MockConn {
        proc_name: "sshd",
        pid: 201,
        proto: "TCP",
        v6: false,
        local: "192.168.1.10",
        lport: "22",
        remote: "192.168.1.25",
        rport: "50110",
        state: "关闭中",
    },
];

/// 确定性伪随机历史（0..=100）：`base + v*amp/100`，`const fn` 便于只读段生成。
const fn mock_hist(seed: u32, base: u16, amp: u16) -> [u8; MON_HIST] {
    let mut a = [0u8; MON_HIST];
    let mut i = 0usize;
    while i < MON_HIST {
        let v = seed
            .wrapping_mul(i as u32 + 1)
            .wrapping_add(seed / 3)
            % 101;
        let x = base + (v as u16) * amp / 100;
        a[i] = if x > 100 { 100 } else { x as u8 };
        i += 1;
    }
    a
}

/// 性能页 10 个设备的 40 拍演示历史（0..=100，下标与 [`MOCK_DEVICES`] 一致；0=CPU 由状态历史代替）。
pub const MOCK_DEV_HIST: [[u8; MON_HIST]; 10] = [
    mock_hist(3, 17, 22),
    mock_hist(11, 38, 8),
    mock_hist(5, 3, 14),
    mock_hist(7, 4, 10),
    mock_hist(17, 8, 30),
    mock_hist(19, 12, 40),
    mock_hist(23, 30, 30),
    mock_hist(31, 6, 24),
    mock_hist(43, 20, 50),
    mock_hist(59, 62, 24),
];

/// 某设备（[`MOCK_DEVICES`] 下标）的演示历史。
pub fn mock_device_hist(kind: u8) -> &'static [u8; MON_HIST] {
    &MOCK_DEV_HIST[(kind as usize).min(9)]
}

/// CPU 温度演示历史（摄氏度，右轴 30–70°C）。
pub const MOCK_TEMP_HIST: [u8; MON_HIST] = mock_hist(13, 50, 16);

/// CPU 功耗演示历史（瓦特，55–95 W，详情页右图）。
pub const MOCK_CPU_POWER_W: [u8; MON_HIST] = mock_hist(37, 55, 40);

/// 磁盘吞吐演示历史（0..=100 → 0..15 MB/s，末值约 3.7 MB/s）。
pub const MOCK_DISK_MBS_HIST: [u8; MON_HIST] = mock_hist(29, 14, 14);

/// 性能页「详情」页传感器 / 详细指标分组。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfMetricGroup {
    /// 分组标题。
    pub title: &'static str,
    /// 组内 `(名称, 值)`。
    pub rows: &'static [(&'static str, &'static str)],
}

/// 性能页「详情」页静态设备档案（与实时快照分层：缺失接口字段在此明确以演示值呈现）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfDetail {
    /// 标题栏右侧型号标签。
    pub chip: &'static str,
    /// 第一张卡片标题（CPU 为「处理器信息」）。
    pub info_title: &'static str,
    /// 设备档案行（最多读取 5 行）。
    pub info: &'static [(&'static str, &'static str)],
    /// 指令集 / 能力标签。
    pub tags: &'static [&'static str],
    /// 双曲线区标题。
    pub chart_title: &'static str,
    /// 双曲线区右上说明。
    pub chart_sub: &'static str,
    /// 左侧曲线 `(标题, 单位)`。
    pub chart_a: (&'static str, &'static str),
    /// 右侧曲线 `(标题, 单位)`。
    pub chart_b: (&'static str, &'static str),
    /// 底部卡片标题。
    pub sensor_title: &'static str,
    /// 底部卡片右上摘要。
    pub sensor_summary: &'static str,
    /// 底部卡片 4 列指标组。
    pub sensor_groups: &'static [PerfMetricGroup],
}

/// 性能页左侧设备栏 / 右侧面板的演示规格。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfDevice {
    /// 设备名。
    pub name: &'static str,
    /// 当前读数。
    pub value: &'static str,
    /// 副标题。
    pub sub: &'static str,
    /// 历史下标（[`MOCK_DEV_HIST`]，同时决定设备类别）。
    pub kind: u8,
    /// 规格网格：`(名称, 值)`（不足 12 格补 `—`）。
    pub stats: &'static [(&'static str, &'static str)],
    /// 详情页档案 / 曲线 / 传感器说明。
    pub detail: &'static PerfDetail,
}

/// 性能页设备数（live 与演示模式统一 10 项，实时快照覆盖前 4 类设备）。
pub const MOCK_DEV_COUNT: usize = 10;

const CPU_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "功耗与限制",
        rows: &[
            ("内存功耗", "2.0 W"),
            ("平台功耗", "69.6 W"),
            ("长时功耗上限 (PL1)", "100.0 W"),
            ("短时功耗上限 (PL2)", "157.0 W"),
        ],
    },
    PerfMetricGroup {
        title: "电压与电流",
        rows: &[
            ("核心 VID", "1.234 V"),
            ("核心电流", "42.6 A"),
            ("输入电压", "12.1 V"),
            ("输入电流", "5.8 A"),
        ],
    },
    PerfMetricGroup {
        title: "频率",
        rows: &[
            ("Ring 频率", "3584 MHz"),
            ("Ring 最低频率限制", "796 MHz"),
            ("Ring 最高频率限制", "4281 MHz"),
            ("Ring 倍频", "36.00x"),
        ],
    },
    PerfMetricGroup {
        title: "温度",
        rows: &[
            ("封装温度", "58 °C"),
            ("核心最高温度", "65 °C"),
            ("温度上限", "100 °C"),
            ("热设计功耗", "55 W"),
        ],
    },
];

const CPU_DETAIL: PerfDetail = PerfDetail {
    chip: "Intel Core i5-13500HX",
    info_title: "处理器信息",
    info: &[
        ("厂商", "GenuineIntel"),
        ("家族 / 型号 / 步进", "0x6 / 0xBF / 2"),
        ("微码版本", "0x4122"),
        ("温度来源", "处理器内部传感器（演示）"),
        ("内核传感器", "未连接"),
    ],
    tags: &[
        "SSE", "SSE2", "SSE3", "SSSE3", "SSE4.1", "SSE4.2", "AVX", "AVX2", "FMA", "AES",
        "SHA", "BMI1", "BMI2", "AVX-VNNI",
    ],
    chart_title: "温度与功耗曲线",
    chart_sub: "最近 40 秒：50 – 66 °C · 55 – 95 W",
    chart_a: ("温度", "°C"),
    chart_b: ("功耗", "W"),
    sensor_title: "内部传感器",
    sensor_summary: "温度 58 °C · 核心 VID 1.234 V · 封装功耗 59.7 W",
    sensor_groups: CPU_GROUPS,
};

const MEM_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "使用与容量",
        rows: &[
            ("使用中", "13.3 GB"),
            ("可用", "18.7 GB"),
            ("已提交", "16.1 GB"),
            ("已缓存", "3.9 GB"),
        ],
    },
    PerfMetricGroup {
        title: "分页与缓冲",
        rows: &[
            ("分页缓冲池", "412 MB"),
            ("非分页缓冲池", "188 MB"),
            ("空闲零页", "1.2 GB"),
            ("备用内存", "2.4 GB"),
        ],
    },
    PerfMetricGroup {
        title: "速度与时序",
        rows: &[
            ("速度", "4800 MT/s"),
            ("时序", "CL40"),
            ("插槽", "2 / 2"),
            ("通道", "双通道"),
        ],
    },
    PerfMetricGroup {
        title: "健康状态",
        rows: &[
            ("工作温度", "34 °C"),
            ("可纠正错误", "0"),
            ("不可纠正错误", "0"),
            ("刷新模式", "自动"),
        ],
    },
];

const MEM_DETAIL: PerfDetail = PerfDetail {
    chip: "32 GB DDR5 · 4800 MT/s",
    info_title: "内存信息",
    info: &[
        ("类型", "DDR5 SDRAM"),
        ("容量", "32 GB"),
        ("速度", "4800 MT/s"),
        ("插槽", "2 / 2 已占用"),
        ("通道", "双通道"),
    ],
    tags: &["DDR5", "4800 MT/s", "双通道", "64-bit"],
    chart_title: "内存与缓存曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("内存使用率", "%"),
    chart_b: ("缓存占比", "%"),
    sensor_title: "内存详情",
    sensor_summary: "已用 13.3 GB · 可用 18.7 GB · 缓存 3.9 GB",
    sensor_groups: MEM_GROUPS,
};

const DISK0_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "吞吐与活动",
        rows: &[
            ("活动时间", "4%"),
            ("读取", "2.1 MB/s"),
            ("写入", "1.2 MB/s"),
            ("平均响应", "1.8 ms"),
        ],
    },
    PerfMetricGroup {
        title: "容量",
        rows: &[
            ("总容量", "512 GB"),
            ("已用", "308 GB"),
            ("可用", "204 GB"),
            ("已用占比", "60%"),
        ],
    },
    PerfMetricGroup {
        title: "读写寿命",
        rows: &[
            ("累计读取", "1.8 TB"),
            ("累计写入", "742 GB"),
            ("通电时间", "1,284 小时"),
            ("健康度", "97%"),
        ],
    },
    PerfMetricGroup {
        title: "温度与接口",
        rows: &[
            ("温度", "38 °C"),
            ("接口速率", "PCIe 4.0 x4"),
            ("队列深度", "32"),
            ("固件", "1.4.2"),
        ],
    },
];

const DISK0_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora NVMe SSD 512 GB",
    info_title: "磁盘信息",
    info: &[
        ("型号", "Aurora NVMe SSD"),
        ("接口", "NVMe · PCIe 4.0 x4"),
        ("容量", "512 GB"),
        ("固件", "1.4.2"),
        ("健康状态", "良好（97%）"),
    ],
    tags: &["NVMe", "PCIe 4.0", "TRIM", "SMART"],
    chart_title: "活动与空间曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("活动时间", "%"),
    chart_b: ("可用空间", "%"),
    sensor_title: "存储指标",
    sensor_summary: "活动 4% · 读取 2.1 MB/s · 写入 1.2 MB/s",
    sensor_groups: DISK0_GROUPS,
};

const DISK1_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "吞吐与活动",
        rows: &[
            ("活动时间", "2%"),
            ("读取", "0.4 MB/s"),
            ("写入", "0.2 MB/s"),
            ("平均响应", "0.9 ms"),
        ],
    },
    PerfMetricGroup {
        title: "容量",
        rows: &[
            ("总容量", "1.0 TB"),
            ("已用", "388 GB"),
            ("可用", "612 GB"),
            ("已用占比", "39%"),
        ],
    },
    PerfMetricGroup {
        title: "读写寿命",
        rows: &[
            ("累计读取", "2.6 TB"),
            ("累计写入", "1.1 TB"),
            ("通电时间", "1,960 小时"),
            ("健康度", "99%"),
        ],
    },
    PerfMetricGroup {
        title: "温度与接口",
        rows: &[
            ("温度", "34 °C"),
            ("接口速率", "SATA 6 Gbps"),
            ("队列深度", "32"),
            ("固件", "2.1.0"),
        ],
    },
];

const DISK1_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora SATA SSD 1 TB",
    info_title: "磁盘信息",
    info: &[
        ("型号", "Aurora SATA SSD"),
        ("接口", "SATA 3.0 · AHCI"),
        ("容量", "1.0 TB"),
        ("固件", "2.1.0"),
        ("健康状态", "良好（99%）"),
    ],
    tags: &["SATA 3.0", "AHCI", "TRIM", "SMART"],
    chart_title: "活动与空间曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("活动时间", "%"),
    chart_b: ("可用空间", "%"),
    sensor_title: "存储指标",
    sensor_summary: "活动 2% · 读取 0.4 MB/s · 写入 0.2 MB/s",
    sensor_groups: DISK1_GROUPS,
};

const WLAN_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "链路与信号",
        rows: &[
            ("信号强度", "86%"),
            ("链路速度", "866 Mbps"),
            ("频段", "5 GHz"),
            ("频道", "36"),
        ],
    },
    PerfMetricGroup {
        title: "吞吐",
        rows: &[
            ("接收", "10.8 MB/s"),
            ("发送", "7.4 MB/s"),
            ("总吞吐", "18.2 MB/s"),
            ("峰值", "42.0 MB/s"),
        ],
    },
    PerfMetricGroup {
        title: "网络",
        rows: &[
            ("SSID", "Aurora-Lab"),
            ("IPv4", "192.168.1.10"),
            ("网关", "192.168.1.1"),
            ("DNS", "192.168.1.1"),
        ],
    },
    PerfMetricGroup {
        title: "安全与硬件",
        rows: &[
            ("安全", "WPA3-Personal"),
            ("MAC", "9C:6B:00:4E:2A:18"),
            ("蓝牙", "5.3"),
            ("功耗", "2.1 W"),
        ],
    },
];

const WLAN_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora Wi-Fi 6E AX211",
    info_title: "无线网卡信息",
    info: &[
        ("型号", "Aurora Wi-Fi 6E AX211"),
        ("接口", "PCIe"),
        ("驱动", "iwlwifi 6.8"),
        ("MAC", "9C:6B:00:4E:2A:18"),
        ("状态", "已连接到 Aurora-Lab"),
    ],
    tags: &["Wi-Fi 6E", "802.11ax", "2.4/5/6 GHz", "蓝牙 5.3"],
    chart_title: "收发吞吐曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("接收吞吐", "%"),
    chart_b: ("发送吞吐", "%"),
    sensor_title: "无线详情",
    sensor_summary: "信号 86% · 链路 866 Mbps · 频道 5 GHz",
    sensor_groups: WLAN_GROUPS,
};

const VETH_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "虚拟链路",
        rows: &[
            ("模式", "NAT"),
            ("链路速度", "10 Gbps"),
            ("MTU", "1500"),
            ("状态", "已连接"),
        ],
    },
    PerfMetricGroup {
        title: "吞吐",
        rows: &[
            ("接收", "0.9 MB/s"),
            ("发送", "0.5 MB/s"),
            ("总吞吐", "1.4 MB/s"),
            ("队列", "多队列"),
        ],
    },
    PerfMetricGroup {
        title: "网络",
        rows: &[
            ("IPv4", "172.24.16.1"),
            ("子网掩码", "255.255.240.0"),
            ("网关", "172.24.16.1"),
            ("DHCP", "关闭"),
        ],
    },
    PerfMetricGroup {
        title: "驱动信息",
        rows: &[
            ("驱动", "netvsc 6.8"),
            ("虚拟交换机", "Aurora VSwitch"),
            ("VLAN", "未设置"),
            ("校验和卸载", "已启用"),
        ],
    },
];

const VETH_DETAIL: PerfDetail = PerfDetail {
    chip: "Hyper-V Virtual Ethernet",
    info_title: "虚拟网卡信息",
    info: &[
        ("型号", "Hyper-V Virtual Ethernet Adapter"),
        ("模式", "NAT"),
        ("IPv4", "172.24.16.1"),
        ("链路速度", "10 Gbps"),
        ("状态", "已连接"),
    ],
    tags: &["虚拟交换机", "NAT", "IPv4", "10 Gbps"],
    chart_title: "收发吞吐曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("接收吞吐", "%"),
    chart_b: ("发送吞吐", "%"),
    sensor_title: "虚拟网卡指标",
    sensor_summary: "状态 已连接 · 链路 10 Gbps · 模式 NAT",
    sensor_groups: VETH_GROUPS,
};

const GPU0_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "使用情况",
        rows: &[
            ("利用率", "37%"),
            ("显存", "1.8 / 8.0 GB"),
            ("进程", "3"),
            ("状态", "活动"),
        ],
    },
    PerfMetricGroup {
        title: "频率",
        rows: &[
            ("核心频率", "1860 MHz"),
            ("显存频率", "7000 MHz"),
            ("核心电压", "0.925 V"),
            ("风扇", "38%"),
        ],
    },
    PerfMetricGroup {
        title: "温度与功耗",
        rows: &[
            ("温度", "52 °C"),
            ("热点温度", "61 °C"),
            ("功耗", "25 W"),
            ("功耗上限", "75 W"),
        ],
    },
    PerfMetricGroup {
        title: "图形 API",
        rows: &[
            ("DirectX", "12 Ultimate"),
            ("Vulkan", "1.3"),
            ("OpenGL", "4.6"),
            ("驱动", "AuroraGPU 1.4"),
        ],
    },
];

const GPU0_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora Graphics 8 GB",
    info_title: "显卡信息",
    info: &[
        ("型号", "Aurora Graphics 8 GB"),
        ("架构", "Aurora G2"),
        ("驱动", "AuroraGPU 1.4"),
        ("显存", "8 GB GDDR6"),
        ("状态", "活动"),
    ],
    tags: &["DirectX 12", "Vulkan 1.3", "OpenGL 4.6", "Video Decode"],
    chart_title: "利用率与显存曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("利用率", "%"),
    chart_b: ("显存占用", "%"),
    sensor_title: "图形详情",
    sensor_summary: "利用率 37% · 温度 52 °C · 功耗 25 W",
    sensor_groups: GPU0_GROUPS,
};

const GPU1_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "使用情况",
        rows: &[
            ("利用率", "13%"),
            ("显存", "0.4 / 4.0 GB"),
            ("进程", "1"),
            ("状态", "空闲"),
        ],
    },
    PerfMetricGroup {
        title: "频率",
        rows: &[
            ("核心频率", "900 MHz"),
            ("显存频率", "5000 MHz"),
            ("核心电压", "0.780 V"),
            ("风扇", "0%"),
        ],
    },
    PerfMetricGroup {
        title: "温度与功耗",
        rows: &[
            ("温度", "41 °C"),
            ("热点温度", "46 °C"),
            ("功耗", "6 W"),
            ("功耗上限", "45 W"),
        ],
    },
    PerfMetricGroup {
        title: "图形 API",
        rows: &[
            ("DirectX", "12 Ultimate"),
            ("Vulkan", "1.3"),
            ("OpenGL", "4.6"),
            ("驱动", "AuroraGPU 1.4"),
        ],
    },
];

const GPU1_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora Graphics Lite 4 GB",
    info_title: "显卡信息",
    info: &[
        ("型号", "Aurora Graphics Lite 4 GB"),
        ("架构", "Aurora G2"),
        ("驱动", "AuroraGPU 1.4"),
        ("显存", "4 GB GDDR6"),
        ("状态", "空闲"),
    ],
    tags: &["DirectX 12", "Vulkan 1.3", "OpenGL 4.6"],
    chart_title: "利用率与显存曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("利用率", "%"),
    chart_b: ("显存占用", "%"),
    sensor_title: "图形详情",
    sensor_summary: "利用率 13% · 温度 41 °C · 功耗 6 W",
    sensor_groups: GPU1_GROUPS,
};

const NPU_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "使用情况",
        rows: &[
            ("利用率", "0%"),
            ("温度", "38 °C"),
            ("功耗", "2 W"),
            ("模型", "未加载"),
        ],
    },
    PerfMetricGroup {
        title: "算力",
        rows: &[
            ("INT8", "16 TOPS"),
            ("FP16", "8 TOPS"),
            ("带宽", "64 GB/s"),
            ("任务队列", "0"),
        ],
    },
    PerfMetricGroup {
        title: "频率与电压",
        rows: &[
            ("核心频率", "1200 MHz"),
            ("加速频率", "1800 MHz"),
            ("电压", "0.80 V"),
            ("功耗上限", "15 W"),
        ],
    },
    PerfMetricGroup {
        title: "内存与状态",
        rows: &[
            ("内存", "共享"),
            ("已用内存", "0 MB"),
            ("模型缓存", "0 MB"),
            ("状态", "空闲"),
        ],
    },
];

const NPU_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora NPU 0 · 16 TOPS",
    info_title: "NPU 信息",
    info: &[
        ("型号", "Aurora NPU 0"),
        ("架构", "Aurora AI"),
        ("驱动", "AuroraNPU 1.0"),
        ("算力", "16 TOPS"),
        ("模型", "未加载"),
    ],
    tags: &["INT8", "FP16", "ONNX", "低功耗"],
    chart_title: "利用率与内存曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("利用率", "%"),
    chart_b: ("内存占用", "%"),
    sensor_title: "NPU 详情",
    sensor_summary: "利用率 0% · 温度 38 °C · 空闲",
    sensor_groups: NPU_GROUPS,
};

const BATTERY_GROUPS: &[PerfMetricGroup] = &[
    PerfMetricGroup {
        title: "电量",
        rows: &[
            ("当前电量", "83%"),
            ("剩余时间", "4 小时 12 分"),
            ("状态", "放电中"),
            ("健康度", "92%"),
        ],
    },
    PerfMetricGroup {
        title: "容量与寿命",
        rows: &[
            ("设计容量", "62 Wh"),
            ("满充容量", "57.0 Wh"),
            ("循环次数", "184"),
            ("累计充电", "2,416 Wh"),
        ],
    },
    PerfMetricGroup {
        title: "电压与温度",
        rows: &[
            ("电压", "12.4 V"),
            ("电流", "-0.68 A"),
            ("温度", "31 °C"),
            ("热状态", "正常"),
        ],
    },
    PerfMetricGroup {
        title: "充电",
        rows: &[
            ("当前功率", "8.4 W"),
            ("充电功率", "0 W"),
            ("快充", "支持"),
            ("适配器", "65 W"),
        ],
    },
];

const BATTERY_DETAIL: PerfDetail = PerfDetail {
    chip: "Aurora 4-cell Li-ion 62 Wh",
    info_title: "电池信息",
    info: &[
        ("型号", "Aurora 4-cell Li-ion"),
        ("设计容量", "62 Wh"),
        ("当前容量", "51.5 Wh"),
        ("循环次数", "184"),
        ("状态", "放电中"),
    ],
    tags: &["Li-ion", "4-cell", "快充", "WM-BAT"],
    chart_title: "电量与放电曲线",
    chart_sub: "最近 40 秒 · 演示曲线",
    chart_a: ("电量", "%"),
    chart_b: ("放电速率", "%"),
    sensor_title: "电池详情",
    sensor_summary: "电量 83% · 剩余 4 小时 12 分 · 31 °C",
    sensor_groups: BATTERY_GROUPS,
};

/// 性能页设备表（ADR-835 对齐 Argus 截图 2；详情页 ADR-847 补齐档案与传感器）。
pub const MOCK_DEVICES: [PerfDevice; MOCK_DEV_COUNT] = [
    PerfDevice {
        name: "CPU",
        value: "22%",
        sub: "3.65 GHz",
        kind: 0,
        stats: &[
            ("利用率", "22%"),
            ("速度", "3.65 GHz"),
            ("温度", "55°C"),
            ("功耗", "51 W"),
            ("性能核", "14"),
            ("能效核", "6"),
            ("基准速度", "2.40 GHz"),
            ("插槽", "1"),
            ("内核", "20"),
            ("线程", "20"),
            ("逻辑处理器", "20"),
            ("虚拟化", "已启用"),
        ],
        detail: &CPU_DETAIL,
    },
    PerfDevice {
        name: "内存",
        value: "13.3 GB",
        sub: "41%",
        kind: 1,
        stats: &[
            ("使用中", "13.3 GB"),
            ("可用", "18.7 GB"),
            ("已提交", "16.1 GB"),
            ("已缓存", "3.9 GB"),
            ("分页缓冲池", "412 MB"),
            ("非分页缓冲池", "188 MB"),
            ("速度", "4800 MT/s"),
            ("插槽", "2 / 2"),
        ],
        detail: &MEM_DETAIL,
    },
    PerfDevice {
        name: "磁盘 0 (C:)",
        value: "3.3 MB/s",
        sub: "活动 4%",
        kind: 2,
        stats: &[
            ("活动时间", "4%"),
            ("读取", "2.1 MB/s"),
            ("写入", "1.2 MB/s"),
            ("平均响应", "1.8 ms"),
            ("容量", "512 GB"),
            ("可用", "204 GB"),
        ],
        detail: &DISK0_DETAIL,
    },
    PerfDevice {
        name: "磁盘 1 (D:)",
        value: "0.6 MB/s",
        sub: "活动 2%",
        kind: 3,
        stats: &[
            ("活动时间", "2%"),
            ("读取", "0.4 MB/s"),
            ("写入", "0.2 MB/s"),
            ("平均响应", "0.9 ms"),
            ("容量", "1.0 TB"),
            ("可用", "612 GB"),
        ],
        detail: &DISK1_DETAIL,
    },
    PerfDevice {
        name: "WLAN",
        value: "18.2 MB/s",
        sub: "Wi-Fi 6E",
        kind: 4,
        stats: &[
            ("发送", "7.4 MB/s"),
            ("接收", "10.8 MB/s"),
            ("信号", "86%"),
            ("SSID", "Aurora-Lab"),
            ("链路速度", "866 Mbps"),
            ("IPv4", "192.168.1.10"),
        ],
        detail: &WLAN_DETAIL,
    },
    PerfDevice {
        name: "vEthernet (WSL)",
        value: "1.4 MB/s",
        sub: "已连接",
        kind: 5,
        stats: &[
            ("发送", "0.5 MB/s"),
            ("接收", "0.9 MB/s"),
            ("链路速度", "10 Gbps"),
            ("IPv4", "172.24.16.1"),
            ("模式", "NAT"),
            ("状态", "已连接"),
        ],
        detail: &VETH_DETAIL,
    },
    PerfDevice {
        name: "GPU 0",
        value: "37%",
        sub: "52°C · 25 W",
        kind: 6,
        stats: &[
            ("利用率", "37%"),
            ("温度", "52°C"),
            ("功耗", "25 W"),
            ("显存", "1.8 / 8.0 GB"),
            ("核心频率", "1860 MHz"),
            ("显存频率", "7000 MHz"),
            ("进程", "3"),
            ("驱动", "AuroraGPU 1.4"),
        ],
        detail: &GPU0_DETAIL,
    },
    PerfDevice {
        name: "GPU 1",
        value: "13%",
        sub: "41°C",
        kind: 7,
        stats: &[
            ("利用率", "13%"),
            ("温度", "41°C"),
            ("功耗", "6 W"),
            ("显存", "0.4 / 4.0 GB"),
            ("核心频率", "900 MHz"),
            ("显存频率", "5000 MHz"),
        ],
        detail: &GPU1_DETAIL,
    },
    PerfDevice {
        name: "NPU 0",
        value: "0%",
        sub: "空闲",
        kind: 8,
        stats: &[
            ("利用率", "0%"),
            ("温度", "38°C"),
            ("功耗", "2 W"),
            ("算力", "16 TOPS"),
            ("模型", "未加载"),
        ],
        detail: &NPU_DETAIL,
    },
    PerfDevice {
        name: "电池",
        value: "83%",
        sub: "剩余 4 小时 12 分",
        kind: 9,
        stats: &[
            ("电量", "83%"),
            ("状态", "放电中"),
            ("剩余时间", "4 小时 12 分"),
            ("设计容量", "62 Wh"),
            ("循环次数", "184"),
            ("温度", "31°C"),
        ],
        detail: &BATTERY_DETAIL,
    },
];

/// 历史页「最新的进程」演示行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LatestProc {
    /// 进程名。
    pub name: &'static str,
    /// 副标题（发布者）。
    pub detail: &'static str,
    /// CPU 读数（百分比文本）。
    pub cpu: &'static str,
    /// 内存文本。
    pub mem: &'static str,
    /// 磁盘文本。
    pub disk: &'static str,
    /// 网络文本。
    pub net: &'static str,
    /// GPU 文本。
    pub gpu: &'static str,
    /// 电源使用情况。
    pub power: &'static str,
    /// 迷你折线种子（0..=4）。
    pub spark: u8,
}

/// 历史页最新进程行数。
pub const MOCK_LATEST_COUNT: usize = 5;

/// 历史页「最新的进程」演示表（ADR-835）。
pub const MOCK_LATEST_PROCS: [LatestProc; MOCK_LATEST_COUNT] = [
    LatestProc {
        name: "aurora-kernel",
        detail: "Aurora OS",
        cpu: "18.2",
        mem: "104 MB",
        disk: "0 KB/s",
        net: "0 KB/s",
        gpu: "—",
        power: "高",
        spark: 0,
    },
    LatestProc {
        name: "aurora-desktop",
        detail: "Aurora OS",
        cpu: "6.4",
        mem: "1.82 GB",
        disk: "113 KB/s",
        net: "6.3 MB/s",
        gpu: "9.8",
        power: "中",
        spark: 1,
    },
    LatestProc {
        name: "AuroraFS 服务",
        detail: "Aurora OS",
        cpu: "1.1",
        mem: "48 MB",
        disk: "2.1 MB/s",
        net: "—",
        gpu: "—",
        power: "低",
        spark: 2,
    },
    LatestProc {
        name: "终端",
        detail: "Aurora OS",
        cpu: "0.4",
        mem: "18 MB",
        disk: "0 KB/s",
        net: "12 KB/s",
        gpu: "—",
        power: "低",
        spark: 3,
    },
    LatestProc {
        name: "网络服务",
        detail: "Aurora OS",
        cpu: "0.3",
        mem: "28 MB",
        disk: "0 KB/s",
        net: "1.4 MB/s",
        gpu: "—",
        power: "低",
        spark: 4,
    },
];

/// 组件 / 设置页的通用配置行控件类型（ADR-835）。
pub const CFG_TOGGLE: u8 = 0;
/// 下拉 / 分段循环。
pub const CFG_CYCLE: u8 = 1;
/// 按钮。
pub const CFG_BUTTON: u8 = 2;
/// 只读值。
pub const CFG_VALUE: u8 = 3;
/// 多选清单（仅组件 › 桌面监控 › 显示的读数，6 项）。
pub const CFG_CHECKS: u8 = 4;

/// 通用配置行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CfgRow {
    /// 标题。
    pub title: &'static str,
    /// 说明。
    pub desc: &'static str,
    /// 控件类型（`CFG_*`）。
    pub kind: u8,
    /// 选项文本（`CFG_BUTTON` 用 `opts[0]`；`CFG_VALUE` 用 `opts[0]`）。
    pub opts: &'static [&'static str],
    /// 默认值：开关 1=开；下拉/分段 = 选项下标。
    pub init: u8,
}

/// 组件 / 设置页分类（左侧导航）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CfgCat {
    /// 分类名。
    pub name: &'static str,
    /// 该分类的卡片行。
    pub rows: &'static [CfgRow],
}

/// 组件页分类数。
pub const COMP_CAT_COUNT: usize = 5;
/// 组件页分类导航名。
pub const COMP_CAT_NAMES: [&str; COMP_CAT_COUNT] = ["托盘", "桌面监控", "任务栏监控", "阈值", "更多组件"];
/// 组件页最大行数（`comp_vals` 容量）。
pub const COMP_ROW_MAX: usize = 24;
/// 组件页「显示的读数」复选框文本。
pub const COMP_CHECK_LABELS: [&str; 6] = [
    "CPU 利用率",
    "CPU 温度",
    "CPU 频率",
    "CPU 功耗",
    "内存 占比",
    "内存 用量",
];

/// 组件页演示卡片表。
pub const COMP_CATS: [CfgCat; COMP_CAT_COUNT] = [
    CfgCat {
        name: "托盘",
        rows: &[
            CfgRow {
                title: "托盘图标",
                desc: "选择任务栏托盘里显示的图标样式",
                kind: CFG_CYCLE,
                opts: &["应用图标", "默认图标", "纯色圆点"],
                init: 0,
            },
            CfgRow {
                title: "悬停卡片",
                desc: "指针停在托盘图标上时显示读数摘要",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "右键单击托盘图标",
                desc: "决定了右键时打开的界面",
                kind: CFG_CYCLE,
                opts: &["快捷面板", "菜单"],
                init: 0,
            },
            CfgRow {
                title: "关闭窗口后继续在后台运行",
                desc: "关闭监视器窗口时保留采样与托盘图标",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "从托盘打开",
                desc: "再次打开窗口时恢复的位置",
                kind: CFG_CYCLE,
                opts: &["保留当前页面", "首页", "进程页"],
                init: 0,
            },
            CfgRow {
                title: "后台常驻时的刷新间隔",
                desc: "窗口隐藏时刷新托盘读数与迷你图的频率",
                kind: CFG_CYCLE,
                opts: &["每 5 秒", "每 10 秒", "每 30 秒"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "桌面监控",
        rows: &[
            CfgRow {
                title: "桌面监控",
                desc: "在桌面上常驻显示硬件读数",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "显示的读数",
                desc: "选择桌面监控里出现的项目，拖动可调整顺序",
                kind: CFG_CHECKS,
                opts: &[],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "任务栏监控",
        rows: &[
            CfgRow {
                title: "启用任务栏监控",
                desc: "在任务栏上显示紧凑读数",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "任务栏显示的内容",
                desc: "选择任务栏上显示的读数组合",
                kind: CFG_CYCLE,
                opts: &["CPU · 内存 · 网络", "仅 CPU", "全部读数"],
                init: 0,
            },
            CfgRow {
                title: "窗口最小化到托盘",
                desc: "最小化时隐藏任务栏按钮",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "任务栏刷新间隔",
                desc: "任务栏读数的刷新频率",
                kind: CFG_CYCLE,
                opts: &["每 1 秒", "每 2 秒", "每 5 秒"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "阈值",
        rows: &[
            CfgRow {
                title: "CPU 利用率",
                desc: "超过第一档变黄，超过第二档变红并提示",
                kind: CFG_CYCLE,
                opts: &["50% / 70%", "60% / 80%", "70% / 90%"],
                init: 2,
            },
            CfgRow {
                title: "CPU 温度",
                desc: "温度阈值的告警档位",
                kind: CFG_CYCLE,
                opts: &["70°C / 85°C", "75°C / 90°C", "80°C / 95°C"],
                init: 0,
            },
            CfgRow {
                title: "内存占用",
                desc: "内存使用率的告警档位",
                kind: CFG_CYCLE,
                opts: &["70% / 90%", "75% / 90%", "80% / 95%"],
                init: 0,
            },
            CfgRow {
                title: "网络速率",
                desc: "网络吞吐的告警档位",
                kind: CFG_CYCLE,
                opts: &["50 MB/s / 80 MB/s", "100 MB/s / 200 MB/s"],
                init: 0,
            },
            CfgRow {
                title: "提示方式",
                desc: "达到阈值时如何提醒",
                kind: CFG_CYCLE,
                opts: &["仅变色", "变色并通知", "仅通知"],
                init: 1,
            },
        ],
    },
    CfgCat {
        name: "更多组件",
        rows: &[
            CfgRow {
                title: "网络流量监控",
                desc: "按连接统计收发吞吐",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "磁盘健康",
                desc: "显示 SMART 与温度摘要",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "电源与电池",
                desc: "显示电量、功耗与剩余时间",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "硬件传感器",
                desc: "显示主板与风扇传感器",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "组件目录",
                desc: "打开已安装的监视器组件列表",
                kind: CFG_BUTTON,
                opts: &["打开组件目录"],
                init: 0,
            },
            CfgRow {
                title: "刷新组件列表",
                desc: "重新扫描可用组件",
                kind: CFG_BUTTON,
                opts: &["刷新组件列表"],
                init: 0,
            },
        ],
    },
];

/// 设置页分类数。
pub const SET_CAT_COUNT: usize = 9;
/// 设置页分类导航名。
pub const SET_CAT_NAMES: [&str; SET_CAT_COUNT] = [
    "语言与外观",
    "启动与后台",
    "快捷键",
    "权限",
    "动画",
    "数据与历史",
    "AI 访问",
    "规则",
    "更新",
];
/// 设置页最大行数（`set_vals` 容量）。
pub const SET_ROW_MAX: usize = 48;

/// 设置页演示卡片表（ADR-835，逐条对齐 Argus 截图 8）。
pub const SET_CATS: [CfgCat; SET_CAT_COUNT] = [
    CfgCat {
        name: "语言与外观",
        rows: &[
            CfgRow {
                title: "界面语言",
                desc: "菜单、提示与读数的显示语言",
                kind: CFG_CYCLE,
                opts: &["简体中文", "English"],
                init: 0,
            },
            CfgRow {
                title: "主题",
                desc: "跟随系统，或固定使用浅色 / 深色界面",
                kind: CFG_CYCLE,
                opts: &["跟随系统", "浅色", "深色"],
                init: 0,
            },
            CfgRow {
                title: "导航栏位置",
                desc: "把九页签导航放在窗口侧边或顶部",
                kind: CFG_CYCLE,
                opts: &["侧边", "顶部"],
                init: 0,
            },
            CfgRow {
                title: "界面缩放",
                desc: "整体放大或缩小界面元素",
                kind: CFG_CYCLE,
                opts: &["100 %", "90 %", "110 %", "125 %"],
                init: 0,
            },
            CfgRow {
                title: "字体大小",
                desc: "正文与表格的基础字号",
                kind: CFG_CYCLE,
                opts: &["13 px", "12 px", "14 px"],
                init: 0,
            },
            CfgRow {
                title: "进程概况带",
                desc: "在进程页顶部显示 5 张仪表卡",
                kind: CFG_CYCLE,
                opts: &["自动", "始终显示", "隐藏"],
                init: 0,
            },
            CfgRow {
                title: "系统进程隐藏规则",
                desc: "指定哪些系统进程不出现在列表里",
                kind: CFG_BUTTON,
                opts: &["编辑隐藏规则"],
                init: 0,
            },
            CfgRow {
                title: "按用户分组进程",
                desc: "把同一用户的进程折叠成一组",
                kind: CFG_CYCLE,
                opts: &["自动", "始终", "从不"],
                init: 0,
            },
            CfgRow {
                title: "指针悬停时暂停排序",
                desc: "指针停在进程表上时冻结行顺序",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "资源泄漏提示",
                desc: "句柄或内存持续增长时在底栏提示",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
        ],
    },
    CfgCat {
        name: "启动与后台",
        rows: &[
            CfgRow {
                title: "开机自动启动",
                desc: "登录后自动运行任务监视器",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "启动时最小化到托盘",
                desc: "开机启动后不弹出主窗口",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "启动延迟",
                desc: "开机后等待一段时间再开始采样",
                kind: CFG_CYCLE,
                opts: &["即时", "5 秒", "15 秒"],
                init: 0,
            },
            CfgRow {
                title: "退出时确认",
                desc: "关闭监视器前询问是否停止后台采样",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
        ],
    },
    CfgCat {
        name: "快捷键",
        rows: &[
            CfgRow {
                title: "呼出窗口",
                desc: "全局快捷键：显示并聚焦监视器",
                kind: CFG_VALUE,
                opts: &["Ctrl+Alt+M"],
                init: 0,
            },
            CfgRow {
                title: "暂停刷新",
                desc: "冻结当前读数与曲线",
                kind: CFG_VALUE,
                opts: &["Ctrl+P"],
                init: 0,
            },
            CfgRow {
                title: "快速搜索",
                desc: "跳转到进程搜索框",
                kind: CFG_VALUE,
                opts: &["Ctrl+F"],
                init: 0,
            },
            CfgRow {
                title: "历史快照",
                desc: "保存当前历史视图为快照",
                kind: CFG_VALUE,
                opts: &["Ctrl+S"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "权限",
        rows: &[
            CfgRow {
                title: "以管理员身份运行",
                desc: "显示全部进程信息与系统级操作",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "服务管理权限提示",
                desc: "启动 / 停止服务前请求确认",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "驱动加载确认",
                desc: "加载读数驱动前显示确认对话框",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "结束进程二次确认",
                desc: "结束任务前再确认一次",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
        ],
    },
    CfgCat {
        name: "动画",
        rows: &[
            CfgRow {
                title: "页面切换动画",
                desc: "页签与分类切换时淡入",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "图表过渡动画",
                desc: "新采样点加入曲线时平滑过渡",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "减弱动态效果",
                desc: "尽量减少界面动效",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "数据与历史",
        rows: &[
            CfgRow {
                title: "采样间隔",
                desc: "刷新并记录读数的频率",
                kind: CFG_CYCLE,
                opts: &["每 1 秒", "每 2 秒", "每 5 秒"],
                init: 0,
            },
            CfgRow {
                title: "历史保留",
                desc: "历史曲线与日汇总保留多久",
                kind: CFG_CYCLE,
                opts: &["30 天", "7 天", "90 天"],
                init: 0,
            },
            CfgRow {
                title: "记录进程历史",
                desc: "为每个进程保存 CPU / 内存趋势",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "清理历史数据",
                desc: "删除本机保存的全部演示历史",
                kind: CFG_BUTTON,
                opts: &["立即清理"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "AI 访问",
        rows: &[
            CfgRow {
                title: "允许 AI 读取实时读数",
                desc: "把当前读数提供给本机 AI 功能",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "允许 AI 读取历史",
                desc: "把历史曲线与进程趋势提供给本机 AI",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "允许 AI 执行操作",
                desc: "允许结束进程、切换服务等演示操作",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "本地模型端点",
                desc: "用于解读读数与异常的本机模型地址",
                kind: CFG_VALUE,
                opts: &["未配置"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "规则",
        rows: &[
            CfgRow {
                title: "高 CPU 提醒",
                desc: "进程持续占满 CPU 时在底栏提示",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "新进程提醒",
                desc: "出现新进程时记录一条提示",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "进程退出提醒",
                desc: "进程结束时在底栏记录",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 0,
            },
            CfgRow {
                title: "管理规则",
                desc: "编辑自定义的提醒与处理规则",
                kind: CFG_BUTTON,
                opts: &["编辑规则"],
                init: 0,
            },
        ],
    },
    CfgCat {
        name: "更新",
        rows: &[
            CfgRow {
                title: "自动检查更新",
                desc: "启动后在后台检查新版本",
                kind: CFG_TOGGLE,
                opts: &[],
                init: 1,
            },
            CfgRow {
                title: "更新通道",
                desc: "选择稳定版或预览版更新",
                kind: CFG_CYCLE,
                opts: &["稳定版", "预览版"],
                init: 0,
            },
            CfgRow {
                title: "当前版本",
                desc: "界面参考的 Argus 版本（演示）",
                kind: CFG_VALUE,
                opts: &["v0.9.2（演示）"],
                init: 0,
            },
            CfgRow {
                title: "检查更新",
                desc: "立即检查是否有新版本",
                kind: CFG_BUTTON,
                opts: &["检查更新"],
                init: 0,
            },
        ],
    },
];

/// GPU 温度演示历史（摄氏度，末值 = 当前 52°C）。
pub const MOCK_GPU_HIST: [u8; MON_HIST] = [
    52, 53, 55, 56, 56, 55, 54, 52, 50, 47, 45, 44, 44, 44, 45, 46, 48, 50, 51, 52, 53, 52, 51, 49,
    47, 46, 45, 44, 45, 46, 48, 50, 52, 54, 56, 56, 56, 55, 54, 52,
];

/// 网络吞吐演示历史（相对 50 MB/s 的百分比，末值 31 ⇒ 15.5 MB/s）。
pub const MOCK_NET_HIST: [u8; MON_HIST] = [
    25, 24, 24, 25, 26, 28, 30, 32, 35, 37, 38, 38, 38, 37, 35, 33, 30, 27, 23, 21, 19, 17, 17, 17,
    19, 21, 24, 28, 31, 35, 38, 41, 42, 43, 43, 42, 40, 37, 34, 31,
];

/// 30 天历史演示数据：下标 0 = 今天，29 = 29 天前。
pub const MOCK_DAY_CPU: [u8; MON_DAYS] = [
    30, 37, 42, 39, 39, 30, 26, 22, 14, 15, 13, 19, 26, 27, 31, 27, 25, 23, 15, 14, 11, 15, 22, 26,
    34, 36, 39, 40, 33, 30,
];
/// 30 天历史演示数据：内存占用（%）。
pub const MOCK_DAY_MEM: [u8; MON_DAYS] = [
    39, 41, 42, 42, 41, 40, 39, 39, 40, 43, 45, 46, 46, 45, 44, 43, 43, 44, 47, 49, 50, 50, 49, 48,
    47, 47, 48, 51, 53, 55,
];
/// 30 天历史演示数据：磁盘占用（%）。
pub const MOCK_DAY_DISK: [u8; MON_DAYS] = [
    61, 61, 61, 61, 61, 62, 62, 62, 62, 63, 63, 63, 63, 63, 64, 64, 64, 64, 65, 65, 65, 65, 66, 66,
    66, 66, 66, 67, 67, 67,
];
/// 30 天历史演示数据：任务数。
pub const MOCK_DAY_TASKS: [u16; MON_DAYS] = [
    11, 9, 14, 12, 10, 8, 13, 11, 9, 14, 12, 10, 8, 13, 11, 9, 14, 12, 10, 8, 13, 11, 9, 14, 12,
    10, 8, 13, 11, 9,
];

/// 网络演示吞吐（0.1 MB/s 单位）：末值 31 × 5 = 155 ⇒ 15.5 MB/s。
pub fn mock_net_tenths_mbps() -> u16 {
    (MOCK_NET_HIST[MON_HIST - 1] as u16).saturating_mul(5)
}

/// 把 CPU 亲和性掩码格式化成 `0-3` / `0,2` / `0`（只写 ASCII）；返回写入长度。
/// 从位图中删掉第 `idx` 位（后续位右移一位；用于 tasks[] 删行后同步展开/暂停/规则位图）。
pub fn shift_remove_bit(mask: u64, idx: usize) -> u64 {
    if idx >= 63 {
        return mask & ((1u64 << 63) - 1);
    }
    let lo = if idx == 0 { 0u64 } else { (1u64 << idx) - 1 };
    (mask & lo) | ((mask >> (idx + 1)) << idx)
}

/// 把 CPU 亲和性掩码格式化为 "0-3" / "0,2" 形式；返回写入长度。
pub fn fmt_affinity(mask: u8, out: &mut [u8; 12]) -> usize {
    let mut len = 0usize;
    let mut first = true;
    let mut c = 0u8;
    while c < 8 {
        if mask & (1 << c) != 0 {
            // 找连续段 [c, d]。
            let mut d = c;
            while d + 1 < 8 && mask & (1 << (d + 1)) != 0 {
                d += 1;
            }
            if !first && len < out.len() {
                out[len] = b',';
                len += 1;
            }
            first = false;
            if len < out.len() {
                out[len] = b'0' + c;
                len += 1;
            }
            if d > c {
                if len < out.len() {
                    out[len] = b'-';
                    len += 1;
                }
                if len < out.len() {
                    out[len] = b'0' + d;
                    len += 1;
                }
            }
            c = d + 1;
        } else {
            c += 1;
        }
    }
    if len == 0 && !out.is_empty() {
        out[0] = b'-';
        len = 1;
    }
    len
}

/// 一条任务行（显示用）。`cpu_permille` 是 AUI 环比算出来的 0..=1000（1000 = 占满一个核）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonTask {
    /// 全局任务索引（`0..MAX_TASKS_TOTAL`，同一次快照里稳定）。
    pub gidx: u16,
    /// 任务 ID（`sched::tid`，与 gidx 一起作为跨快照身份）。
    pub tid: u32,
    /// 所属进程号（内核任务为 0）。
    pub pid: u16,
    /// 父进程号（ADR-837；内核任务/无父为 `0xFFFF`）。
    pub ppid: u16,
    /// 所在 CPU 编号。
    pub cpu: u8,
    /// 状态码（`TS_*`）。
    pub state: u8,
    /// 种类（`TK_*`）。
    pub kind: u8,
    /// 标志位（`TF_*`）。
    pub flags: u8,
    /// 名称有效字节数（≤ `MON_NAME_CAP`）。
    pub name_len: u8,
    /// 名称原始字节（内核生成 ASCII）。
    pub name: [u8; MON_NAME_CAP],
    /// 同一 pid 下的活动任务数（用户任务；内核任务为 0）。
    pub threads: u16,
    /// 占用物理内存（KiB，按页数 × 4 粗算）。
    pub mem_kb: u32,
    /// AUI 环比算出的千分比占用（1000 = 占满一个核）。
    pub cpu_permille: u16,
    /// 内核 `task_cpu_cycles` 读数（累计 TSC 周期）。
    pub cycles: u64,
    /// 内核被调度上 CPU 的次数。
    pub runs: u64,
}

impl MonTask {
    /// 空行占位（`[MonTask::EMPTY; MON_TASKS]` 用）。
    pub const EMPTY: Self = Self {
        gidx: 0,
        tid: 0,
        pid: 0,
        ppid: 0xFFFF,
        cpu: 0,
        state: TS_FREE,
        kind: TK_KERNEL,
        flags: 0,
        name_len: 0,
        name: [0u8; MON_NAME_CAP],
        threads: 0,
        mem_kb: 0,
        cpu_permille: 0,
        cycles: 0,
        runs: 0,
    };

    /// 任务名（UTF-8；内核侧只生成 ASCII，非法字节回退 `?`）。
    pub fn name(&self) -> &str {
        let n = (self.name_len as usize).min(MON_NAME_CAP);
        core::str::from_utf8(&self.name[..n]).unwrap_or("?")
    }

    /// 用户任务？
    pub const fn is_user(&self) -> bool {
        self.kind == TK_USER
    }

    /// 该 CPU 的 idle 任务？
    pub const fn is_idle(&self) -> bool {
        self.flags & TF_IDLE != 0
    }

    /// 当前正在某个 CPU 上运行？
    pub const fn is_current(&self) -> bool {
        self.flags & TF_CURRENT != 0
    }

    /// 受保护（不可结束）？
    pub const fn is_protected(&self) -> bool {
        self.flags & TF_PROTECTED != 0
    }

    /// 状态码是「运行」？
    pub const fn is_running(&self) -> bool {
        self.state == TS_RUNNING
    }

    /// CPU 百分比整数部分（`cpu_permille / 10`，100 = 占满一个核）。
    pub const fn cpu_pct(&self) -> u16 {
        self.cpu_permille / 10
    }

    /// 状态中文标签（idle 任务显示「空闲」）。
    pub const fn state_label(&self) -> &'static str {
        if self.is_idle() {
            "空闲"
        } else {
            match self.state {
                TS_RUNNING => "运行",
                TS_RUNNABLE => "就绪",
                TS_BLOCKED => "阻塞",
                TS_DONE => "已结束",
                _ => "—",
            }
        }
    }
}

/// 内核一秒一拍回填的完整快照（零堆固定容量，Copy）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskSnapshot {
    /// 采样时刻的 TSC 读数。
    pub tsc: u64,
    /// 开机毫秒数。
    pub uptime_ms: u64,
    /// 在线 CPU 数。
    pub cores_online: u8,
    /// 物理内存总页数。
    pub mem_total_pages: u64,
    /// 物理内存空闲页数。
    pub mem_free_pages: u64,
    /// 非空闲任务总数。
    pub tasks_total: u16,
    /// 正在运行的任务数。
    pub tasks_running: u16,
    /// 就绪任务数。
    pub tasks_runnable: u16,
    /// 阻塞任务数。
    pub tasks_blocked: u16,
    /// `rows` 中有效行数。
    pub row_len: u8,
    /// 任务行（按 gidx 升序；超出 `MON_TASKS` 的截断，见 `tasks_total`）。
    pub rows: [MonTask; MON_TASKS],
}

impl TaskSnapshot {
    /// 全零快照（内核桥接层先填标量再逐行写入）。
    pub const EMPTY: Self = Self {
        tsc: 0,
        uptime_ms: 0,
        cores_online: 0,
        mem_total_pages: 0,
        mem_free_pages: 0,
        tasks_total: 0,
        tasks_running: 0,
        tasks_runnable: 0,
        tasks_blocked: 0,
        row_len: 0,
        rows: [MonTask::EMPTY; MON_TASKS],
    };
}

/// 连接页真实快照行上限（ADR-837；与内核 `socket::CONN_ROW_CAP` 同值，固定容量）。
pub const MON_CONN_CAP: usize = 16;

/// 内核 `socket::snapshot_conns` 的单行原始快照（零堆、定长）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnRow {
    /// 0 = UDP，1 = TCP。
    pub proto: u8,
    /// 是否 IPv6。
    pub v6: bool,
    /// 本地地址字节（IPv4 取前 4 字节，网络字节序）。
    pub local: [u8; 16],
    /// 本地端口（主机字节序）。
    pub lport: u16,
    /// 对端地址字节（未连接全 0）。
    pub remote: [u8; 16],
    /// 对端端口（主机字节序；未连接为 0）。
    pub rport: u16,
    /// TCP 状态码（0 LISTEN / 1 SYN_SENT / 2 SYN_RCVD / 3 ESTABLISHED / 4..9 关闭中 / 0xFF UDP）。
    pub state: u8,
}

impl ConnRow {
    /// 空行占位。
    pub const EMPTY: Self = Self {
        proto: 0,
        v6: false,
        local: [0u8; 16],
        lport: 0,
        remote: [0u8; 16],
        rport: 0,
        state: 0xFF,
    };
}

/// 内核每拍回填的连接快照（ADR-837）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConnSnapshot {
    /// `rows` 中有效行数。
    pub len: u8,
    /// 内核存活 socket 总数（可能大于 `len`，超出截断）。
    pub total: u16,
    /// 固定容量连接行。
    pub rows: [ConnRow; MON_CONN_CAP],
}

impl ConnSnapshot {
    /// 空快照。
    pub const EMPTY: Self = Self {
        len: 0,
        total: 0,
        rows: [ConnRow::EMPTY; MON_CONN_CAP],
    };
}

/// ADR-839：内核性能快照（每核累计忙碌周期 + 内存 + 根卷 + 网络累计；零堆定长）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerfSnapshot {
    /// 采样 TSC。
    pub tsc: u64,
    /// 开机毫秒数。
    pub uptime_ms: u64,
    /// 在线 CPU 数。
    pub cores_online: u8,
    /// 每核累计忙碌 TSC 周期（只计非 idle 任务）。
    pub core_busy: [u64; MON_CORES],
    /// 物理内存总页数。
    pub mem_total_pages: u64,
    /// 物理内存空闲页数。
    pub mem_free_pages: u64,
    /// 根卷是否挂载成功。
    pub root_mounted: bool,
    /// 根卷是否只读。
    pub root_read_only: bool,
    /// 根卷总容量（字节）。
    pub root_total_bytes: u64,
    /// 根卷已用数据字节（目录项 size 之和）。
    pub root_used_bytes: u64,
    /// 根卷普通文件数。
    pub root_files: u32,
    /// 根卷子目录数。
    pub root_dirs: u32,
    /// 是否检测到已绑定网卡。
    pub net_present: bool,
    /// 累计接收字节（L2 帧）。
    pub net_rx_bytes: u64,
    /// 累计发送字节（L2 帧）。
    pub net_tx_bytes: u64,
    /// 累计接收帧数。
    pub net_rx_packets: u64,
    /// 累计发送帧数。
    pub net_tx_packets: u64,
    /// 网卡 IPv4 地址（网络字节序；无地址全 0）。
    pub net_ip: [u8; 4],
    /// 网卡 MAC。
    pub net_mac: [u8; 6],
}

impl PerfSnapshot {
    /// 全零快照。
    pub const EMPTY: Self = Self {
        tsc: 0,
        uptime_ms: 0,
        cores_online: 0,
        core_busy: [0u64; MON_CORES],
        mem_total_pages: 0,
        mem_free_pages: 0,
        root_mounted: false,
        root_read_only: true,
        root_total_bytes: 0,
        root_used_bytes: 0,
        root_files: 0,
        root_dirs: 0,
        net_present: false,
        net_rx_bytes: 0,
        net_tx_bytes: 0,
        net_rx_packets: 0,
        net_tx_packets: 0,
        net_ip: [0u8; 4],
        net_mac: [0u8; 6],
    };
}

/// ADR-840：内核事件/内置服务注册表状态位图（bit i = `LIVE_SERVICES[i]` 在线）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServiceSnapshot {
    /// bit i = 第 i 项内核服务在线。
    pub running_mask: u8,
    /// 内核登记的服务总数（≤ `LIVE_SVC_COUNT`）。
    pub total: u8,
}

impl ServiceSnapshot {
    /// 空快照。
    pub const EMPTY: Self = Self {
        running_mask: 0,
        total: 0,
    };
}

/// ADR-840：内核启动阶段状态位图（bit i = `LIVE_STARTUPS[i]` 本次已激活）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartupSnapshot {
    /// bit i = 第 i 项启动阶段已激活。
    pub active_mask: u8,
    /// 本次登记的启动阶段数（≤ `LIVE_STARTUP_COUNT`）。
    pub len: u8,
}

impl StartupSnapshot {
    /// 空快照。
    pub const EMPTY: Self = Self {
        active_mask: 0,
        len: 0,
    };
}

/// ADR-840：一条 30 天历史日记录（AUI 紧凑视图：6 字节，仅显示所需字段）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    /// 会话日序号（1..=65535；0 = 空槽）。
    pub day: u16,
    /// 当日平均 CPU%。
    pub cpu_pct: u8,
    /// 当日平均内存占用%。
    pub mem_pct: u8,
    /// 当日平均根卷占用%。
    pub disk_pct: u8,
    /// 当日平均任务数（饱和到 255）。
    pub tasks: u8,
}

/// 空日记录。
pub const HISTORY_ROW_EMPTY: HistoryRow = HistoryRow {
    day: 0,
    cpu_pct: 0,
    mem_pct: 0,
    disk_pct: 0,
    tasks: 0,
};

/// ADR-840：30 天历史快照（按 day 升序，旧→新）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistorySnapshot {
    /// 有效行数（0..=30）。
    pub len: u8,
    /// 30 格日记录。
    pub rows: [HistoryRow; MON_DAYS],
    /// `/w` 是否可挂载（有可写卷）。
    pub writable: bool,
    /// 最近一次落盘是否成功。
    pub persisted: bool,
}

impl HistorySnapshot {
    /// 空快照。
    pub const EMPTY: Self = Self {
        len: 0,
        rows: [HISTORY_ROW_EMPTY; MON_DAYS],
        writable: false,
        persisted: false,
    };
}

/// live 性能页设备数（CPU / 内存 / 根卷 / 网络）。
pub const LIVE_PERF_COUNT: usize = 4;

/// 内核服务注册表固定条目（ADR-840；live 模式下与内核位图配对显示）。
/// `(代号, 名称, 说明, 启动类型)`；下标与 `ServiceSnapshot::running_mask` 位序一致。
pub const LIVE_SERVICES: [(&str, &str, &str, u8); 4] = [
    ("AuroraFS", "AuroraFS 存储服务", "根卷只读挂载与用量统计", 1),
    ("AuroraNet", "网络服务", "网卡绑定、收发计数与协议栈", 1),
    ("AuroraDisplay", "显示服务", "帧缓冲与 AUI 桌面合成", 1),
    ("AuroraClock", "时钟服务", "TSC 标定与开机计时", 1),
];
/// 内核服务注册表条目数（= `ServiceSnapshot::running_mask` 位宽）。
pub const LIVE_SVC_COUNT: usize = LIVE_SERVICES.len();

/// 内核启动阶段固定条目（ADR-840；下标与 `StartupSnapshot::active_mask` 位序一致）。
/// `(名称, 发布者, 说明)`。
pub const LIVE_STARTUPS: [(&str, &str, &str); 5] = [
    ("根卷挂载", "AuroraFS", "只读根卷挂载与目录枚举"),
    ("网络初始化", "AuroraNet", "网卡绑定与协议栈初始化"),
    ("桌面外壳", "AuroraUI", "帧缓冲、输入与桌面事件循环"),
    ("时钟标定", "AuroraClock", "TSC 频率标定与开机计时"),
    ("可写卷挂载", "AuroraFS", "FAT32 可写卷 /w 挂载"),
];
/// 内核启动阶段条目数（= `StartupSnapshot::active_mask` 位宽）。
pub const LIVE_STARTUP_COUNT: usize = LIVE_STARTUPS.len();

fn push_dec(out: &mut [u8], n: &mut usize, mut v: u32) {
    let mut tmp = [0u8; 10];
    let mut k = 10usize;
    loop {
        k -= 1;
        tmp[k] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while k < 10 && *n < out.len() {
        out[*n] = tmp[k];
        *n += 1;
        k += 1;
    }
}

/// 无符号十进制格式化（返回写进 `out` 的文本切片）。
pub fn fmt_u32(v: u32, out: &mut [u8; 12]) -> &str {
    let mut n = 0usize;
    push_dec(out, &mut n, v);
    core::str::from_utf8(&out[..n]).unwrap_or("0")
}

fn format_ip(bytes: &[u8; 16], v6: bool, out: &mut [u8; 40]) -> u8 {
    let mut n = 0usize;
    if v6 {
        let mut g = 0usize;
        while g < 8 {
            if g > 0 && n < out.len() {
                out[n] = b':';
                n += 1;
            }
            let hi = bytes[g * 2] as u32;
            let lo = bytes[g * 2 + 1] as u32;
            let mut shift = 12i32;
            while shift >= 0 && n < out.len() {
                let d = ((hi << 8 | lo) >> shift) & 0xF;
                out[n] = if d < 10 { b'0' + d as u8 } else { b'a' + (d - 10) as u8 };
                n += 1;
                shift -= 4;
            }
            g += 1;
        }
    } else {
        let mut i = 0usize;
        while i < 4 {
            if i > 0 && n < out.len() {
                out[n] = b'.';
                n += 1;
            }
            push_dec(out, &mut n, bytes[i] as u32);
            i += 1;
        }
    }
    n as u8
}

fn live_str(bytes: &[u8], len: usize) -> &str {
    core::str::from_utf8(&bytes[..len.min(bytes.len())]).unwrap_or("?")
}

fn copy_ascii(out: &mut [u8], s: &str) -> u8 {
    let b = s.as_bytes();
    let n = b.len().min(out.len());
    out[..n].copy_from_slice(&b[..n]);
    n as u8
}

fn conn_state_label(proto: u8, code: u8) -> &'static str {
    if proto == 0 {
        "监听"
    } else {
        match code {
            0 => "监听",
            3 => "已连接",
            1 | 2 | 4 | 5 | 6 | 7 | 8 | 9 => "关闭中",
            _ => "关闭中",
        }
    }
}

/// 连接页一行显示视图（按需格式化；live 取真实快照，演示取 `MOCK_CONNS`）。
pub struct ConnDisplay {
    pub proc_name: &'static str,
    /// `0xFFFF` 表示未知（live 无属主）。
    pub pid: u16,
    pub proto: &'static str,
    pub v6: bool,
    pub state: &'static str,
    local: [u8; 40],
    local_len: u8,
    lport: [u8; 6],
    lport_len: u8,
    remote: [u8; 40],
    remote_len: u8,
    rport: [u8; 6],
    rport_len: u8,
}

impl ConnDisplay {
    pub fn local(&self) -> &str {
        live_str(&self.local, self.local_len as usize)
    }
    pub fn lport(&self) -> &str {
        live_str(&self.lport, self.lport_len as usize)
    }
    pub fn remote(&self) -> &str {
        live_str(&self.remote, self.remote_len as usize)
    }
    pub fn rport(&self) -> &str {
        live_str(&self.rport, self.rport_len as usize)
    }
}

/// 监视器向内核请求的动作（AUI→内核方向）。本片只有一个动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MonitorAction {
    /// 结束 `gidx` 对应的任务（内核 `taskmon::kill_task` 会再做保护/当前任务校验）。
    KillTask {
        /// 目标任务的全局索引。
        gidx: u16,
    },
}

/// 任务监视器状态：三页（进程 / 性能 / 历史）+ 固定容量历史。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorState {
    tasks: [MonTask; MON_TASKS],
    task_len: u8,
    live: bool,
    has_prev: bool,
    prev_tsc: u64,
    cpu_hist: [u8; MON_HIST],
    mem_hist: [u8; MON_HIST],
    disk_hist: [u8; MON_HIST],
    tasks_hist: [u16; MON_HIST],
    time_hist: [u32; MON_HIST],
    hist_len: u8,
    cores: [u8; MON_CORES],
    core_len: u8,
    mem_total_pages: u64,
    mem_free_pages: u64,
    cores_online: u8,
    uptime_secs: u32,
    tasks_total: u16,
    tasks_running: u16,
    tasks_runnable: u16,
    tasks_blocked: u16,
    disk_pct: u8,
    disk_used_mib: u32,
    disk_total_mib: u32,
    disk_known: bool,
    seed: u32,
    /// 0 = 进程页，1 = 性能页，2 = 历史页。
    pub tab: u8,
    /// 进程表当前排序键（`MON_SORT_*`）。
    pub sort_key: u8,
    /// 进程表是否升序。
    pub sort_asc: bool,
    /// 选中任务：`(gidx, tid)` + 有效位（gidx 0 是合法任务，不能用 0 当哨兵）。
    pub sel_gidx: u16,
    /// 选中任务的任务 ID（与 `sel_gidx` 一起校验选中行仍存在）。
    pub sel_tid: u32,
    sel_valid: bool,
    /// 当前页列表滚动首行偏移。
    pub scroll: u8,
    /// 底栏通知文本缓冲区。
    pub notice: [u8; MON_NOTICE_CAP],
    /// 底栏通知文本长度。
    pub notice_len: u8,
    /// 已发出 `KillTask` 的任务名（等内核回执时写通知用）。
    kill_name: [u8; MON_NAME_CAP],
    kill_name_len: u8,
    // ---- ADR-832：mock 数据页状态（只存小位图/下标；静态表在模块常量里）----
    /// 进程页树状模式开关（默认开；live 模式下有真实 ppid 父链才生效）。
    tree_on: bool,
    /// live 快照里至少有一行的 ppid 命中同拍其他行（ADR-837）。
    live_has_parent: bool,
    /// 树的展开位图（bit i = 第 i 条任务展开）。
    expanded: u64,
    /// 演示任务的优先级（`MON_PRIO_*`）、CPU 亲和性掩码、父任务下标（`0xFF`=根）。
    prio: [u8; MON_TASKS],
    aff: [u8; MON_TASKS],
    parent: [u8; MON_TASKS],
    /// 历史页是否显示 30 天视图（false = 最近 40 拍）。
    pub hist30: bool,
    /// ADR-848：历史页最近视图的时间窗口下标（0..=3 → 40/30/20/10 秒）。
    hist_win: u8,
    /// ADR-848：历史页时间窗口下拉是否展开。
    hist_win_open: bool,
    /// 服务 / 启动 / 连接页选中下标（`0xFF` = 未选）。
    svc_sel: u8,
    start_sel: u8,
    conn_sel: u8,
    /// 服务运行位图 / 启动项启用位图 / 连接活动位图（演示数据）。
    svc_run: u16,
    start_on: u16,
    conn_on: u16,
    /// ADR-837：内核连接快照（live 后替代 `MOCK_CONNS`）。
    live_conns: [ConnRow; MON_CONN_CAP],
    conn_len: u8,
    conn_total: u16,
    conns_live: bool,
    // ---- ADR-839：性能快照 live 状态（固定容量，保证 MonitorState 仍 ≤ 6144 B）----
    perf_live: bool,
    perf_has_prev: bool,
    perf_prev_tsc: u64,
    perf_prev_ms: u64,
    perf_prev_busy: [u64; MON_CORES],
    root_mounted: bool,
    root_read_only: bool,
    root_total_kib: u32,
    root_used_kib: u32,
    root_files: u16,
    root_dirs: u16,
    net_present: bool,
    net_ip: [u8; 4],
    net_mac: [u8; 6],
    net_rx_bytes: u64,
    net_tx_bytes: u64,
    net_rx_packets: u32,
    net_tx_packets: u32,
    net_rx_kib: u16,
    net_tx_kib: u16,
    net_rx_hist: [u16; MON_HIST],
    net_tx_hist: [u16; MON_HIST],
    // ---- ADR-840：内核服务/启动注册表 live 位图与 30 天历史紧凑视图 ----
    services_live: bool,
    svc_mask: u8,
    svc_total: u8,
    startups_live: bool,
    startup_mask: u8,
    startup_len: u8,
    hist_live: bool,
    hist_writable: bool,
    hist_persisted: bool,
    hist_day_len: u8,
    hist_rows: [HistoryRow; MON_DAYS],
    // ---- ADR-835：Argus 全页界面状态（设备选中 / 组件 / 设置的演示值）----
    /// 性能页左侧设备栏选中下标（`MOCK_DEVICES`）。
    perf_dev: u8,
    /// 性能页右侧视图：0 = 概览，1 = 详情（ADR-847）。
    perf_view: u8,
    /// 组件页分类下标。
    comp_cat: u8,
    /// 组件页各分类行拼接后的下拉/开关初值（按分类顺序扁平存储）。
    comp_vals: [u8; COMP_ROW_MAX],
    comp_on: u64,
    comp_checks: u16,
    /// 设置页分类下标。
    set_cat: u8,
    /// 设置页各分类行拼接后的下拉/开关初值。
    set_vals: [u8; SET_ROW_MAX],
    set_on: u64,
    /// ADR-855：设置 / 组件页当前展开的 CFG_CYCLE 下拉行（0xFF = 未展开）。
    cfg_dd_open: bool,
    cfg_dd_row: u8,
    // ---- ADR-845：进程右键菜单演示状态（按 `tasks[]` 下标置位；位图风格与 expanded 一致）----
    /// 暂停位图（bit i = 第 i 条任务处于「暂停进程」）。
    susp: u64,
    /// 规则位图：CPU 高于 80% 提醒 / 内存高于 256 MB 提醒。
    rule_cpu: u64,
    rule_mem: u64,
    /// 「详细信息」浮层是否打开。
    detail_open: bool,
}

impl MonitorState {
    /// 构造带演示任务与预热历史的监视器状态（等价 [`Self::design_default`]）。
    pub fn new() -> Self {
        Self::design_default()
    }

    /// 宿主机演示数据：7 条演示任务 + 预热的 40 拍历史，仅供测试与首帧占位；
    /// 一旦 [`Self::apply_snapshot`] 成功即为 live，不再随机游走。
    pub fn design_default() -> Self {
        let mut s = Self {
            tasks: [MonTask::EMPTY; MON_TASKS],
            task_len: 0,
            live: false,
            has_prev: false,
            prev_tsc: 0,
            cpu_hist: [0u8; MON_HIST],
            mem_hist: [0u8; MON_HIST],
            disk_hist: [0u8; MON_HIST],
            tasks_hist: [0u16; MON_HIST],
            time_hist: [0u32; MON_HIST],
            hist_len: MON_HIST as u8,
            cores: [0u8; MON_CORES],
            core_len: 4,
            mem_total_pages: 16384 * 256,
            mem_free_pages: 8192 * 256,
            cores_online: 4,
            uptime_secs: 0,
            tasks_total: 7,
            tasks_running: 3,
            tasks_runnable: 0,
            tasks_blocked: 4,
            disk_pct: 80,
            disk_used_mib: 412 * 1024,
            disk_total_mib: 512 * 1024,
            disk_known: true,
            seed: 0x5EED_2026,
            tab: MON_TAB_PROCS,
            sort_key: MON_SORT_CPU,
            sort_asc: false,
            sel_gidx: 0,
            sel_tid: 0,
            sel_valid: false,
            scroll: 0,
            notice: [0u8; MON_NOTICE_CAP],
            notice_len: 0,
            kill_name: [0u8; MON_NAME_CAP],
            kill_name_len: 0,
            tree_on: true,
            live_has_parent: false,
            expanded: (1u64 << 0) | (1u64 << 3) | (1u64 << 5),
            prio: [MON_PRIO_DEFAULT; MON_TASKS],
            aff: [0x0F; MON_TASKS],
            parent: [0xFF; MON_TASKS],
            hist30: false,
            hist_win: 0,
            hist_win_open: false,
            svc_sel: 0xFF,
            start_sel: 0xFF,
            conn_sel: 0xFF,
            svc_run: 0,
            start_on: 0,
            conn_on: 0,
            live_conns: [ConnRow::EMPTY; MON_CONN_CAP],
            conn_len: 0,
            conn_total: 0,
            conns_live: false,
            perf_live: false,
            perf_has_prev: false,
            perf_prev_tsc: 0,
            perf_prev_ms: 0,
            perf_prev_busy: [0u64; MON_CORES],
            root_mounted: false,
            root_read_only: true,
            root_total_kib: 0,
            root_used_kib: 0,
            root_files: 0,
            root_dirs: 0,
            net_present: false,
            net_ip: [0u8; 4],
            net_mac: [0u8; 6],
            net_rx_bytes: 0,
            net_tx_bytes: 0,
            net_rx_packets: 0,
            net_tx_packets: 0,
            net_rx_kib: 0,
            net_tx_kib: 0,
            net_rx_hist: [0u16; MON_HIST],
            net_tx_hist: [0u16; MON_HIST],
            services_live: false,
            svc_mask: 0,
            svc_total: 0,
            startups_live: false,
            startup_mask: 0,
            startup_len: 0,
            hist_live: false,
            hist_writable: false,
            hist_persisted: false,
            hist_day_len: 0,
            hist_rows: [HISTORY_ROW_EMPTY; MON_DAYS],
            perf_dev: 0,
            perf_view: 0,
            comp_cat: 0,
            comp_vals: [0u8; COMP_ROW_MAX],
            comp_on: 0,
            comp_checks: (1 << 0) | (1 << 4),
            set_cat: 0,
            set_vals: [0u8; SET_ROW_MAX],
            set_on: 0,
            cfg_dd_open: false,
            cfg_dd_row: 0,
            susp: 0,
            rule_cpu: 0,
            rule_mem: 0,
            detail_open: false,
        };
        s.init_cfg_defaults();
        // (pid, name, cpu_permille, mem_mb, kind, protected, state)
        let initial: [(u16, &str, u16, u16, u8, bool, u8); 7] = [
            (1, "aurora-kernel", 910, 104, TK_KERNEL, true, TS_RUNNING),
            (14, "AuroraFS 服务", 340, 48, TK_USER, false, TS_BLOCKED),
            (31, "网络服务", 210, 28, TK_USER, false, TS_BLOCKED),
            (52, "aurora-desktop", 680, 188, TK_USER, true, TS_RUNNING),
            (77, "终端", 140, 18, TK_USER, false, TS_RUNNING),
            (98, "文件管理", 90, 36, TK_USER, false, TS_BLOCKED),
            (118, "索引服务", 40, 52, TK_USER, false, TS_BLOCKED),
        ];
        for (i, (pid, name, cpu, mem_mb, kind, protected, state)) in initial.into_iter().enumerate() {
            let mut t = MonTask::EMPTY;
            t.gidx = i as u16;
            t.tid = i as u32 + 1;
            t.pid = pid;
            t.cpu = (i % 4) as u8;
            t.state = state;
            t.kind = kind;
            if protected {
                t.flags |= TF_PROTECTED;
            }
            let b = name.as_bytes();
            let n = b.len().min(MON_NAME_CAP);
            t.name[..n].copy_from_slice(&b[..n]);
            t.name_len = n as u8;
            t.threads = 1;
            t.mem_kb = mem_mb as u32 * 1024;
            t.cpu_permille = cpu;
            t.cycles = cpu as u64 * 100;
            t.runs = 100 + i as u64;
            s.tasks[i] = t;
        }
        s.task_len = 7;
        // ADR-832：演示树的父子关系 / 优先级 / 亲和性（下标与 `initial` 一致）。
        let parents: [u8; 7] = [0xFF, 0, 0, 0, 3, 3, 5];
        let prios: [u8; 7] = [
            MON_PRIO_REALTIME,
            MON_PRIO_HIGH,
            MON_PRIO_MID,
            MON_PRIO_HIGH,
            MON_PRIO_MID,
            MON_PRIO_MID,
            MON_PRIO_LOW,
        ];
        let affs: [u8; 7] = [0x0F, 0x0F, 0x03, 0x0F, 0x0C, 0x0F, 0x01];
        let mut mi = 0usize;
        while mi < 7 {
            s.parent[mi] = parents[mi];
            s.prio[mi] = (s.prio[mi] & !0x03) | (prios[mi] & 0x03);
            s.aff[mi] = affs[mi];
            mi += 1;
        }
        // 服务 / 启动 / 连接的演示位图初值（静态表的 `*_0` 字段）。
        let mut mi = 0usize;
        while mi < MOCK_SVC_COUNT {
            if MOCK_SERVICES[mi].running0 {
                s.svc_run |= 1 << mi;
            }
            mi += 1;
        }
        let mut mi = 0usize;
        while mi < MOCK_STARTUP_COUNT {
            if MOCK_STARTUP[mi].enabled0 {
                s.start_on |= 1 << mi;
            }
            mi += 1;
        }
        s.conn_on = (1u16 << MOCK_CONN_COUNT) - 1;
        // 预热 40 拍：与 ADR-800 同口径的确定性波动，只作占位展示。
        let mut i = 0usize;
        while i < MON_HIST {
            let a = ((i * 7 + 3) % 11) as u8;
            let b = ((i * 5 + 1) % 7) as u8;
            let cpu = (17 + a + b + (i % 4) as u8).min(39);
            let mem = 36 + ((i * 3 + 2) % 5) as u8;
            s.cpu_hist[i] = cpu;
            s.mem_hist[i] = mem;
            s.disk_hist[i] = 80;
            s.tasks_hist[i] = 7;
            s.time_hist[i] = i as u32;
            s.cores[0] = (cpu + ((i * 3) % 9) as u8).min(99);
            s.cores[1] = (cpu / 2 + 6 + ((i * 5) % 11) as u8).min(99);
            s.cores[2] = (cpu / 2 + 8 + ((i * 7) % 9) as u8).min(99);
            s.cores[3] = (cpu / 2 + 5 + ((i * 4) % 10) as u8).min(99);
            i += 1;
        }
        s
    }

    fn next_rand(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        self.seed
    }

    fn recount(&mut self) {
        let mut run = 0u16;
        let mut blocked = 0u16;
        let mut i = 0usize;
        while i < self.task_len as usize {
            match self.tasks[i].state {
                TS_RUNNING => run = run.saturating_add(1),
                TS_BLOCKED => blocked = blocked.saturating_add(1),
                _ => {}
            }
            i += 1;
        }
        self.tasks_running = run;
        self.tasks_blocked = blocked;
        self.tasks_runnable = (self.task_len as u16).saturating_sub(run).saturating_sub(blocked);
        self.tasks_total = self.task_len as u16;
    }

    /// 推进一拍：演示模式继续随机游走；live 模式空转（真实数据只由 [`Self::apply_snapshot`] 驱动）。
    pub fn tick(&mut self) {
        if self.live {
            return;
        }
        let mut total_permille = 0u32;
        let susp = self.susp;
        let mut i = 0usize;
        while i < self.task_len as usize {
            // ADR-845：被「暂停进程」的演示任务冻结读数（CPU 不变，但计入总占用）。
            if susp & (1u64 << i) != 0 {
                total_permille += self.tasks[i].cpu_permille as u32;
                i += 1;
                continue;
            }
            let r = self.next_rand();
            let noise = ((r % 91) as i32) - 45;
            let p = &mut self.tasks[i];
            let low = if p.is_protected() { 200i32 } else { 5i32 };
            let next = (p.cpu_permille as i32 + noise).clamp(low, 990);
            p.cpu_permille = next as u16;
            let mem_noise = if r & 0x10 != 0 { 1024i32 } else { -1024i32 };
            let mem = p.mem_kb as i32 + mem_noise;
            p.mem_kb = mem.clamp(12 * 1024, 511 * 1024) as u32;
            if (r >> 8).is_multiple_of(5) {
                p.state = if p.cpu_permille >= 300 { TS_RUNNING } else { TS_BLOCKED };
            }
            if p.is_protected() {
                p.state = TS_RUNNING;
            }
            total_permille += p.cpu_permille as u32;
            i += 1;
        }
        let core_n = self.core_len.max(1) as u32;
        let cpu = ((total_permille / (10 * core_n)) as u16).min(99) as u8;
        let r = self.next_rand();
        let mem = (self.mem_now() as i16 + ((r % 5) as i16) - 2).clamp(34, 47) as u8;
        push_u8(&mut self.cpu_hist, cpu);
        push_u8(&mut self.mem_hist, mem);
        push_u8(&mut self.disk_hist, self.disk_pct);
        self.tasks_total = self.task_len as u16;
        push_u16(&mut self.tasks_hist, self.tasks_total);
        self.time_hist[MON_HIST - 1] = self.uptime_secs;
        self.cores[0] = (cpu as u16 + (r % 5) as u16).min(99) as u8;
        self.cores[1] = (cpu as u16 / 2 + 5 + ((r >> 3) % 7) as u16).min(99) as u8;
        self.cores[2] = (cpu as u16 / 2 + 8 + ((r >> 7) % 6) as u16).min(99) as u8;
        self.cores[3] = (cpu as u16 / 2 + 4 + ((r >> 11) % 8) as u16).min(99) as u8;
        self.recount();
        // 通知只由下一次显式操作清除，不随每秒刷新吞掉（否则用户看不到「受保护/已结束」）。
    }

    /// 用内核快照回填：按 `(gidx, tid)` 匹配上一拍，按 `Δcycles / Δtsc` 算每行
    /// `cpu_permille`、每核占用与总 CPU%，并把内存/磁盘/任务数/时间压入历史。
    ///
    /// 返回是否有可见变化（用于决定是否提交脏矩形）。
    pub fn apply_snapshot(&mut self, snap: &TaskSnapshot) -> bool {
        let was_live = self.live;
        if !was_live {
            // 首次 live：清掉演示任务与预热历史，不把占位数据混进真实曲线。
            self.tasks = [MonTask::EMPTY; MON_TASKS];
            self.task_len = 0;
            self.cpu_hist = [0u8; MON_HIST];
            self.mem_hist = [0u8; MON_HIST];
            self.disk_hist = [0u8; MON_HIST];
            self.tasks_hist = [0u16; MON_HIST];
            self.time_hist = [0u32; MON_HIST];
            self.hist_len = 0;
            self.has_prev = false;
            self.prev_tsc = 0;
            self.sel_valid = false;
            self.scroll = 0;
            // ADR-837：live 快照按同拍 ppid 重建父链；不再强制当根。
            self.parent = [0xFF; MON_TASKS];
            self.live_has_parent = false;
            self.expanded = u64::MAX;
            self.prio = [MON_PRIO_DEFAULT; MON_TASKS];
            self.aff = [0x0F; MON_TASKS];
            self.susp = 0;
            self.rule_cpu = 0;
            self.rule_mem = 0;
            self.detail_open = false;
        }
        let new_len = (snap.row_len as usize).min(MON_TASKS);
        let dt = snap.tsc.saturating_sub(self.prev_tsc);
        let have_prev = self.has_prev && dt > 0;
        let old_cpu = self.cpu_now();
        let old_mem = self.mem_now();
        let old_tasks = self.tasks_total;
        let old_core0 = self.cores[0];
        let mut changed =
            !was_live || old_tasks != snap.tasks_total || self.task_len as usize != new_len;

        let mut core_busy = [0u64; MON_CORES];
        let mut busy_total = 0u64;
        let old_len = self.task_len as usize;
        let mut old_j = 0usize;
        let mut i = 0usize;
        // 新旧行都按 gidx 升序：旧下标只前进，写入位置 i ≤ old_j（old_j 指向的旧行先读后写）。
        while i < new_len {
            let mut t = snap.rows[i];
            t.cpu_permille = 0;
            let gi = t.gidx;
            let mut matched = false;
            while old_j < old_len && self.tasks[old_j].gidx < gi {
                old_j += 1;
            }
            if old_j < old_len && self.tasks[old_j].gidx == gi && self.tasks[old_j].tid == t.tid {
                let old = self.tasks[old_j];
                matched = true;
                if have_prev {
                    let dc = t.cycles.saturating_sub(old.cycles);
                    let pm = ((dc as u128 * 1000) / dt as u128).min(1000) as u16;
                    t.cpu_permille = pm;
                    if t.flags & TF_IDLE == 0 {
                        let c = t.cpu as usize;
                        if c < MON_CORES {
                            core_busy[c] = core_busy[c].saturating_add(dc);
                        }
                        busy_total = busy_total.saturating_add(dc);
                    }
                }
                if old.state != t.state
                    || old.mem_kb != t.mem_kb
                    || old.cycles != t.cycles
                    || old.flags != t.flags
                    || old.threads != t.threads
                    || old.name_len != t.name_len
                    || old.ppid != t.ppid
                {
                    changed = true;
                }
                old_j += 1;
            }
            if !matched {
                changed = true;
            }
            self.tasks[i] = t;
            i += 1;
        }
        while i < old_len {
            self.tasks[i] = MonTask::EMPTY;
            i += 1;
        }
        self.task_len = new_len as u8;

        // ADR-837：按同拍 ppid 建父下标（pid 重复取最靠前的用户行；找不到/成环由 parent_opt 兜底）。
        self.live_has_parent = false;
        let mut pi = 0usize;
        while pi < new_len {
            self.parent[pi] = 0xFF;
            let ppid = self.tasks[pi].ppid;
            if ppid != 0xFFFF && self.tasks[pi].kind == TK_USER && ppid != self.tasks[pi].pid {
                let mut pj = 0usize;
                while pj < new_len {
                    if pj != pi && self.tasks[pj].kind == TK_USER && self.tasks[pj].pid == ppid {
                        self.parent[pi] = pj as u8;
                        self.live_has_parent = true;
                        break;
                    }
                    pj += 1;
                }
            }
            pi += 1;
        }
        while pi < MON_TASKS {
            self.parent[pi] = 0xFF;
            pi += 1;
        }

        // 每核 / 总 CPU 占用（百分比 0..100；idle 任务不算忙）。
        let online = snap.cores_online.min(MON_CORES as u8);
        self.cores_online = snap.cores_online;
        self.core_len = online;
        let mut cpu_pct = 0u8;
        if have_prev {
            let mut c = 0usize;
            while c < MON_CORES {
                let v = if c < online as usize {
                    ((core_busy[c] as u128 * 100) / dt as u128).min(100) as u8
                } else {
                    0
                };
                self.cores[c] = v;
                c += 1;
            }
            let denom = dt as u128 * (online.max(1) as u128);
            cpu_pct = ((busy_total as u128 * 100) / denom).min(100) as u8;
        } else {
            for c in 0..MON_CORES {
                self.cores[c] = 0;
            }
        }
        push_u8(&mut self.cpu_hist, cpu_pct);
        if old_cpu != cpu_pct || old_core0 != self.cores[0] {
            changed = true;
        }

        // 内存 / 磁盘 / 任务数 / 时间。
        self.mem_total_pages = snap.mem_total_pages;
        self.mem_free_pages = snap.mem_free_pages.min(snap.mem_total_pages);
        let mem_pct = self.mem_used_pct();
        push_u8(&mut self.mem_hist, mem_pct);
        push_u8(&mut self.disk_hist, self.disk_pct);
        self.tasks_total = snap.tasks_total;
        self.tasks_running = snap.tasks_running;
        self.tasks_runnable = snap.tasks_runnable;
        self.tasks_blocked = snap.tasks_blocked;
        push_u16(&mut self.tasks_hist, snap.tasks_total);
        self.uptime_secs = (snap.uptime_ms / 1000).min(u32::MAX as u64) as u32;
        push_u32(&mut self.time_hist, self.uptime_secs);
        if (self.hist_len as usize) < MON_HIST {
            self.hist_len += 1;
        }
        if old_mem != mem_pct || old_tasks != snap.tasks_total {
            changed = true;
        }

        self.prev_tsc = snap.tsc;
        self.has_prev = true;
        self.live = true;

        // 选中项已消失（被回收）时清掉选择位，避免底栏按钮对着不存在的行发动作。
        if self.sel_valid && self.selected_task().is_none() {
            self.sel_valid = false;
        }
        changed
    }

    /// ADR-837：用内核 socket 快照回填连接页（首次成功即进入 live，不再显示演示行）。
    /// 返回是否有可见变化（用于决定脏矩形）。
    pub fn apply_conn_snapshot(&mut self, snap: &ConnSnapshot) -> bool {
        let mut changed = !self.conns_live
            || self.conn_len as usize != (snap.len as usize).min(MON_CONN_CAP)
            || self.conn_total != snap.total;
        let n = (snap.len as usize).min(MON_CONN_CAP);
        let mut i = 0usize;
        while i < n {
            let r = snap.rows[i];
            if self.live_conns[i] != r {
                changed = true;
            }
            self.live_conns[i] = r;
            i += 1;
        }
        while i < MON_CONN_CAP {
            if self.live_conns[i] != ConnRow::EMPTY {
                changed = true;
            }
            self.live_conns[i] = ConnRow::EMPTY;
            i += 1;
        }
        self.conn_len = n as u8;
        self.conn_total = snap.total;
        self.conns_live = true;
        if self.conn_sel as usize >= n {
            self.conn_sel = 0xFF;
        }
        changed
    }

    /// ADR-839：用内核性能快照回填（每核占用、内存、根卷、网络速率与累计）。
    /// 首次回填即 `perf_live=true`；返回是否有可见变化。
    pub fn apply_perf_snapshot(&mut self, snap: &PerfSnapshot) -> bool {
        let first = !self.perf_live;
        let mut changed = first
            || self.cores_online != snap.cores_online
            || self.mem_total_pages != snap.mem_total_pages
            || self.mem_free_pages != snap.mem_free_pages.min(snap.mem_total_pages)
            || self.root_mounted != snap.root_mounted
            || self.root_read_only != snap.root_read_only
            || self.net_present != snap.net_present
            || self.net_rx_bytes != snap.net_rx_bytes
            || self.net_tx_bytes != snap.net_tx_bytes
            || self.net_rx_packets != snap.net_rx_packets.min(u32::MAX as u64) as u32
            || self.net_tx_packets != snap.net_tx_packets.min(u32::MAX as u64) as u32
            || self.net_ip != snap.net_ip
            || self.net_mac != snap.net_mac;
        if first {
            self.perf_has_prev = false;
            self.perf_prev_tsc = 0;
            self.perf_prev_ms = 0;
            self.perf_prev_busy = [0u64; MON_CORES];
            self.net_rx_hist = [0u16; MON_HIST];
            self.net_tx_hist = [0u16; MON_HIST];
            self.net_rx_kib = 0;
            self.net_tx_kib = 0;
        }
        let dt = snap.tsc.saturating_sub(self.perf_prev_tsc);
        let have_prev = self.perf_has_prev && dt > 0;
        let online = snap.cores_online.min(MON_CORES as u8);
        self.cores_online = snap.cores_online;
        self.core_len = online;
        let mut delta_total = 0u64;
        let mut c = 0usize;
        while c < MON_CORES {
            let pct = if have_prev && c < online as usize {
                let db = snap.core_busy[c].saturating_sub(self.perf_prev_busy[c]);
                delta_total = delta_total.saturating_add(db);
                ((db as u128 * 100) / dt as u128).min(100) as u8
            } else if c < online as usize && !first && !have_prev {
                self.cores[c]
            } else {
                0
            };
            if self.cores[c] != pct {
                self.cores[c] = pct;
                changed = true;
            }
            c += 1;
        }
        if have_prev && self.hist_len > 0 {
            let denom = dt as u128 * online.max(1) as u128;
            let cpu = ((delta_total as u128 * 100) / denom).min(100) as u8;
            if self.cpu_hist[MON_HIST - 1] != cpu {
                self.cpu_hist[MON_HIST - 1] = cpu;
                changed = true;
            }
        }
        // 内存（与 TaskSnapshot 同源；重复回填保持幂等）。
        self.mem_total_pages = snap.mem_total_pages;
        self.mem_free_pages = snap.mem_free_pages.min(snap.mem_total_pages);
        if self.hist_len > 0 {
            let mp = self.mem_used_pct();
            if self.mem_hist[MON_HIST - 1] != mp {
                self.mem_hist[MON_HIST - 1] = mp;
                changed = true;
            }
        }
        // 根卷（字节口径来自 `root_usage()`；未知时清零，不保留旧值）。
        let total_kib = if snap.root_mounted {
            (snap.root_total_bytes >> 10).min(u32::MAX as u64) as u32
        } else {
            0
        };
        let used_kib = if snap.root_mounted {
            (snap.root_used_bytes >> 10).min(u32::MAX as u64) as u32
        } else {
            0
        };
        let files = if snap.root_mounted {
            snap.root_files.min(u16::MAX as u32) as u16
        } else {
            0
        };
        let dirs = if snap.root_mounted {
            snap.root_dirs.min(u16::MAX as u32) as u16
        } else {
            0
        };
        if self.root_mounted != snap.root_mounted
            || self.root_read_only != snap.root_read_only
            || self.root_total_kib != total_kib
            || self.root_used_kib != used_kib
            || self.root_files != files
            || self.root_dirs != dirs
        {
            changed = true;
        }
        self.root_mounted = snap.root_mounted;
        self.root_read_only = snap.root_read_only;
        self.root_total_kib = total_kib;
        self.root_used_kib = used_kib;
        self.root_files = files;
        self.root_dirs = dirs;
        if snap.root_mounted {
            changed |= self.set_disk_usage(snap.root_used_bytes, snap.root_total_bytes);
        } else {
            changed |= self.set_disk_usage(0, 0);
        }
        // 网络：Δbytes / Δms 换算 KiB/s（无网卡/无时间差为 0）。
        let dms = snap.uptime_ms.saturating_sub(self.perf_prev_ms);
        let (rx_kib, tx_kib) = if snap.net_present && self.perf_has_prev && dms > 0 {
            let drx = snap.net_rx_bytes.saturating_sub(self.net_rx_bytes);
            let dtx = snap.net_tx_bytes.saturating_sub(self.net_tx_bytes);
            (
                ((drx as u128 * 1000) / (dms as u128 * 1024)).min(u16::MAX as u128) as u16,
                ((dtx as u128 * 1000) / (dms as u128 * 1024)).min(u16::MAX as u128) as u16,
            )
        } else if snap.net_present && !first && dms == 0 {
            (self.net_rx_kib, self.net_tx_kib)
        } else {
            (0, 0)
        };
        if self.net_rx_kib != rx_kib || self.net_tx_kib != tx_kib {
            changed = true;
        }
        self.net_present = snap.net_present;
        self.net_ip = if snap.net_present { snap.net_ip } else { [0u8; 4] };
        self.net_mac = if snap.net_present { snap.net_mac } else { [0u8; 6] };
        self.net_rx_bytes = snap.net_rx_bytes;
        self.net_tx_bytes = snap.net_tx_bytes;
        self.net_rx_packets = snap.net_rx_packets.min(u32::MAX as u64) as u32;
        self.net_tx_packets = snap.net_tx_packets.min(u32::MAX as u64) as u32;
        self.net_rx_kib = rx_kib;
        self.net_tx_kib = tx_kib;
        push_u16(&mut self.net_rx_hist, rx_kib);
        push_u16(&mut self.net_tx_hist, tx_kib);
        self.perf_prev_tsc = snap.tsc;
        self.perf_prev_ms = snap.uptime_ms;
        self.perf_prev_busy = snap.core_busy;
        self.perf_has_prev = true;
        self.perf_live = true;
        changed
    }

    /// ADR-840：回填内核服务注册表位图（首次即进入 live，覆盖演示 8 行）。
    pub fn apply_service_snapshot(&mut self, snap: &ServiceSnapshot) -> bool {
        let total = snap.total.min(LIVE_SVC_COUNT as u8);
        let mask = snap.running_mask & ((1u8 << LIVE_SVC_COUNT) - 1);
        if self.services_live && self.svc_mask == mask && self.svc_total == total {
            return false;
        }
        self.services_live = true;
        self.svc_mask = mask;
        self.svc_total = total;
        if self.svc_sel != 0xFF && self.svc_sel as usize >= total as usize {
            self.svc_sel = 0xFF;
        }
        true
    }

    /// ADR-840：回填内核启动阶段位图（首次即进入 live，覆盖演示 8 行）。
    pub fn apply_startup_snapshot(&mut self, snap: &StartupSnapshot) -> bool {
        let len = snap.len.min(LIVE_STARTUP_COUNT as u8);
        let mask = snap.active_mask & ((1u8 << LIVE_STARTUP_COUNT) - 1);
        if self.startups_live && self.startup_mask == mask && self.startup_len == len {
            return false;
        }
        self.startups_live = true;
        self.startup_mask = mask;
        self.startup_len = len;
        if self.start_sel != 0xFF && self.start_sel as usize >= len as usize {
            self.start_sel = 0xFF;
        }
        true
    }

    /// ADR-840：回填 30 天落盘历史（首次即进入 live，覆盖 30 天演示表）。
    pub fn apply_history_snapshot(&mut self, snap: &HistorySnapshot) -> bool {
        let n = (snap.len as usize).min(MON_DAYS);
        let mut changed = !self.hist_live
            || self.hist_writable != snap.writable
            || self.hist_persisted != snap.persisted
            || self.hist_day_len as usize != n;
        let mut i = 0usize;
        while i < MON_DAYS {
            let r = if i < n { snap.rows[i] } else { HISTORY_ROW_EMPTY };
            if self.hist_rows[i] != r {
                changed = true;
            }
            self.hist_rows[i] = r;
            i += 1;
        }
        self.hist_live = true;
        self.hist_writable = snap.writable;
        self.hist_persisted = snap.persisted;
        self.hist_day_len = n as u8;
        changed
    }

    /// 由 `Desktop::apply_storage_info` 回填真实根卷用量（字节）；`total == 0` 视为未知。
    /// 返回是否有变化。
    pub fn set_disk_usage(&mut self, used_bytes: u64, total_bytes: u64) -> bool {
        let known = total_bytes > 0;
        let pct = if known {
            ((used_bytes.min(total_bytes) as u128 * 100) / total_bytes as u128).min(100) as u8
        } else {
            0
        };
        let used_mib = (used_bytes >> 20).min(u32::MAX as u64) as u32;
        let total_mib = (total_bytes >> 20).min(u32::MAX as u64) as u32;
        let changed = self.disk_known != known
            || self.disk_pct != pct
            || self.disk_used_mib != used_mib
            || self.disk_total_mib != total_mib;
        self.disk_known = known;
        self.disk_pct = pct;
        self.disk_used_mib = used_mib;
        self.disk_total_mib = total_mib;
        if (self.hist_len as usize) > 0 {
            self.disk_hist[MON_HIST - 1] = pct;
        }
        changed
    }

    /// 返回当前 CPU 利用率（百分比，所有核平均）。
    pub fn cpu_now(&self) -> u8 {
        self.cpu_hist[MON_HIST - 1]
    }

    /// 返回当前内存利用率（百分比）。
    pub fn mem_now(&self) -> u8 {
        self.mem_hist[MON_HIST - 1]
    }

    /// 返回当前磁盘已用百分比。
    pub fn disk_now(&self) -> u8 {
        self.disk_hist[MON_HIST - 1]
    }

    /// 内存已用 / 总量（MiB）。
    pub fn mem_used_mib(&self) -> u32 {
        let used = self.mem_total_pages.saturating_sub(self.mem_free_pages);
        (used >> 8).min(u32::MAX as u64) as u32
    }

    /// 物理内存总量（MiB）。
    pub fn mem_total_mib(&self) -> u32 {
        (self.mem_total_pages >> 8).min(u32::MAX as u64) as u32
    }

    /// 物理内存已用百分比（0..=100；总量未知时为 0）。
    pub fn mem_used_pct(&self) -> u8 {
        if self.mem_total_pages == 0 {
            return 0;
        }
        let used = self.mem_total_pages.saturating_sub(self.mem_free_pages);
        ((used as u128 * 100) / self.mem_total_pages as u128).min(100) as u8
    }

    /// 磁盘已用 / 总量（MiB）与是否已知。
    pub fn disk_used_mib(&self) -> u32 {
        self.disk_used_mib
    }

    /// 磁盘总量（MiB）。
    pub fn disk_total_mib(&self) -> u32 {
        self.disk_total_mib
    }

    /// 磁盘是否已知（根卷挂载成功且总量非 0）。
    pub fn disk_known(&self) -> bool {
        self.disk_known
    }

    /// 返回磁盘已用百分比。
    pub fn disk_used_pct(&self) -> u8 {
        self.disk_pct
    }

    /// 每核占用（百分比 0..100），长度 = [`Self::core_count`]。
    pub fn cores(&self) -> &[u8] {
        let n = (self.core_len as usize).min(MON_CORES);
        &self.cores[..n]
    }

    /// 在线核数（0..=MON_CORES）。
    pub fn core_count(&self) -> u8 {
        self.core_len.min(MON_CORES as u8)
    }

    /// 内核上报的在线 CPU 数（未截断到 `MON_CORES`）。
    pub fn cores_online(&self) -> u8 {
        self.cores_online
    }

    /// 最近一次快照的开机秒数（`uptime_ms / 1000`）。
    pub fn uptime_secs(&self) -> u32 {
        self.uptime_secs
    }

    /// 是否已进入 live 模式（收到过内核快照）。
    pub fn is_live(&self) -> bool {
        self.live
    }

    /// 历史采样点数（0..=MON_HIST）。
    pub fn hist_len(&self) -> u8 {
        self.hist_len
    }

    /// CPU 历史环形缓冲区（末槽最新；`hist_len` 之前有效）。
    pub fn hist_cpu(&self) -> &[u8; MON_HIST] {
        &self.cpu_hist
    }

    /// 内存占用百分比历史。
    pub fn hist_mem(&self) -> &[u8; MON_HIST] {
        &self.mem_hist
    }

    /// 磁盘占用百分比历史。
    pub fn hist_disk(&self) -> &[u8; MON_HIST] {
        &self.disk_hist
    }

    /// 任务数历史。
    pub fn hist_tasks(&self) -> &[u16; MON_HIST] {
        &self.tasks_hist
    }

    /// 采样时间历史（开机秒数）。
    pub fn hist_time(&self) -> &[u32; MON_HIST] {
        &self.time_hist
    }

    /// 把「新→旧」的历史行号（0 = 最新）换算成环形缓冲区下标；越界返回 `None`。
    pub fn hist_row_index(&self, newest_row: usize) -> Option<usize> {
        if newest_row < self.hist_len as usize {
            Some(MON_HIST - 1 - newest_row)
        } else {
            None
        }
    }

    /// 切换页签（`MON_TAB_*`：0 进程，1 性能，2 服务，3 启动，4 连接，5 历史，6 组件，7 设置，8 关于）。
    pub fn set_tab(&mut self, tab: u8) {
        let t = tab.min(MON_TAB_ABOUT);
        self.cfg_dd_open = false;
        if self.tab != t {
            self.tab = t;
            self.scroll = 0;
            self.clear_notice();
        }
    }

    /// 清空底栏通知。
    pub fn clear_notice(&mut self) {
        self.notice_len = 0;
    }

    /// 设置底栏通知。
    pub fn set_notice(&mut self, s: &str) {
        let b = s.as_bytes();
        let n = b.len().min(MON_NOTICE_CAP);
        self.notice[..n].copy_from_slice(&b[..n]);
        self.notice_len = n as u8;
    }

    fn set_notice_prefixed(&mut self, prefix: &str, name: &str) {
        self.set_notice_parts(prefix, name, "", "");
    }

    /// 把 4 段文本拼进通知缓冲区（超过 `MON_NOTICE_CAP` 截断）。
    pub fn set_notice_parts(&mut self, a: &str, b: &str, c: &str, d: &str) {
        let mut buf = [0u8; MON_NOTICE_CAP];
        let mut len = 0usize;
        for part in [a, b, c, d] {
            for &byte in part.as_bytes() {
                if len < MON_NOTICE_CAP {
                    buf[len] = byte;
                    len += 1;
                }
            }
        }
        self.notice[..len].copy_from_slice(&buf[..len]);
        self.notice_len = len as u8;
    }

    /// 返回底栏通知文本。
    pub fn notice_str(&self) -> &str {
        core::str::from_utf8(&self.notice[..self.notice_len as usize]).unwrap_or("")
    }

    /// 切换排序键；同键再次调用翻转方向。
    pub fn set_sort(&mut self, key: u8) {
        let k = key.min(MON_SORT_PID);
        if self.sort_key == k {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_key = k;
            self.sort_asc = k == MON_SORT_NAME || k == MON_SORT_PID;
        }
        self.scroll = 0;
        self.clear_notice();
    }

    /// 当前任务下标按排序键排好序（前 `n` 项有效；不含树结构）。
    fn sorted_indices(&self) -> ([u8; MON_TASKS], usize) {
        let mut idx = [0u8; MON_TASKS];
        let n = (self.task_len as usize).min(MON_TASKS);
        let mut i = 0usize;
        while i < n {
            idx[i] = i as u8;
            i += 1;
        }
        // 插入排序（≤64 项）。
        let mut i = 1usize;
        while i < n {
            let mut j = i;
            while j > 0 {
                let a = self.tasks[idx[j - 1] as usize];
                let b = self.tasks[idx[j] as usize];
                let mut ord = match self.sort_key {
                    MON_SORT_CPU => a.cpu_permille.cmp(&b.cpu_permille),
                    MON_SORT_MEM => a.mem_kb.cmp(&b.mem_kb),
                    MON_SORT_PID => a.pid.cmp(&b.pid),
                    _ => cmp_name(a.name(), b.name()),
                };
                if !self.sort_asc {
                    ord = ord.reverse();
                }
                if ord == core::cmp::Ordering::Greater {
                    idx.swap(j - 1, j);
                    j -= 1;
                } else {
                    break;
                }
            }
            i += 1;
        }
        (idx, n)
    }

    /// 当前是否真正按树显示：树状开关打开且不是 live（live 没有父进程信息）。
    pub fn tree_active(&self) -> bool {
        self.tree_on && (!self.live || self.live_has_parent)
    }

    /// 第 `i` 条任务的父下标；无效 / 自己 / 成环时返回 `None`（当根处理）。
    fn parent_opt(&self, i: usize, n: usize) -> Option<usize> {
        let p = self.parent[i] as usize;
        if p == 0xFF || p >= n || p == i {
            return None;
        }
        let mut cur = p;
        let mut steps = 0usize;
        while steps < 8 {
            if cur == i {
                return None;
            }
            let q = self.parent[cur] as usize;
            if q == 0xFF || q >= n || q == cur {
                return Some(p);
            }
            cur = q;
            steps += 1;
        }
        None
    }

    fn tree_emit(
        &self,
        idx: usize,
        sorted: &[u8; MON_TASKS],
        n: usize,
        out: &mut [u8; MON_TASKS],
        out_len: &mut usize,
        visited: &mut u64,
    ) {
        if *out_len >= MON_TASKS || *visited & (1u64 << idx) != 0 {
            return;
        }
        *visited |= 1u64 << idx;
        out[*out_len] = idx as u8;
        *out_len += 1;
        if self.expanded & (1u64 << idx) == 0 {
            return;
        }
        let mut k = 0usize;
        while k < n {
            let j = sorted[k] as usize;
            if j != idx && self.parent_opt(j, n) == Some(idx) {
                self.tree_emit(j, sorted, n, out, out_len, visited);
            }
            k += 1;
        }
    }

    /// 树状模式下按「同层按当前排序键排好序」做 DFS；展开位决定是否深入子节点，
    /// 折叠的子节点不进可见列表。成环任务 `parent_opt` 判为 `None`，按根处理不丢行。
    fn tree_order(&self, sorted: &[u8; MON_TASKS], n: usize) -> ([u8; MON_TASKS], usize) {
        let mut out = [0u8; MON_TASKS];
        let mut out_len = 0usize;
        let mut visited = 0u64;
        let mut k = 0usize;
        while k < n {
            let idx = sorted[k] as usize;
            if self.parent_opt(idx, n).is_none() {
                self.tree_emit(idx, sorted, n, &mut out, &mut out_len, &mut visited);
            }
            k += 1;
        }
        (out, out_len)
    }

    /// 返回当前可见的任务下标（前 `n` 项有效）：树状模式做 DFS，否则即排序序。
    pub fn view(&self) -> ([u8; MON_TASKS], usize) {
        let (sorted, n) = self.sorted_indices();
        if !self.tree_active() {
            return (sorted, n);
        }
        self.tree_order(&sorted, n)
    }

    /// 进程表可见行数（树折叠后小于快照行数）。
    pub fn row_count(&self) -> u8 {
        self.view().1 as u8
    }

    /// 可见行在树里的缩进深度（0 = 根；树状关闭或 live 时恒 0）。
    pub fn row_depth(&self, view_row: usize) -> u8 {
        if !self.tree_active() {
            return 0;
        }
        let (idx, vn) = self.view();
        if view_row >= vn {
            return 0;
        }
        let n = self.task_len as usize;
        let mut cur = idx[view_row] as usize;
        let mut depth = 0u8;
        while depth < 8 {
            match self.parent_opt(cur, n) {
                Some(p) => {
                    depth += 1;
                    cur = p;
                }
                None => break,
            }
        }
        depth
    }

    fn has_children(&self, ti: usize) -> bool {
        let n = self.task_len as usize;
        let mut j = 0usize;
        while j < n {
            if j != ti && self.parent_opt(j, n) == Some(ti) {
                return true;
            }
            j += 1;
        }
        false
    }

    /// 可见行是否有子节点（可折叠箭头）。
    pub fn row_has_children(&self, view_row: usize) -> bool {
        if !self.tree_active() {
            return false;
        }
        let (idx, vn) = self.view();
        if view_row >= vn {
            return false;
        }
        self.has_children(idx[view_row] as usize)
    }

    /// 可见行是否已展开。
    pub fn row_expanded(&self, view_row: usize) -> bool {
        if !self.tree_active() {
            return false;
        }
        let (idx, vn) = self.view();
        if view_row >= vn {
            return false;
        }
        self.expanded & (1u64 << (idx[view_row] as usize)) != 0
    }

    /// 点击可见行的折叠箭头：有子节点则翻转展开位并返回 `true`，否则 `false`。
    pub fn click_row_arrow(&mut self, view_row: usize) -> bool {
        if !self.tree_active() {
            return false;
        }
        let (idx, vn) = self.view();
        if view_row >= vn {
            return false;
        }
        let ti = idx[view_row] as usize;
        if !self.has_children(ti) {
            return false;
        }
        self.expanded ^= 1u64 << ti;
        self.clear_notice();
        true
    }

    /// 树状 / 平铺切换（重置滚动与通知）。
    pub fn toggle_tree(&mut self) {
        self.tree_on = !self.tree_on;
        self.scroll = 0;
        self.clear_notice();
    }

    /// 当前是否树状模式开关打开。
    pub fn tree_on(&self) -> bool {
        self.tree_on
    }

    /// 按 `(gidx, tid)` 找任务在 `tasks[]` 里的下标。
    fn index_of_task(&self, t: &MonTask) -> Option<usize> {
        let mut i = 0usize;
        while i < self.task_len as usize {
            if self.tasks[i].gidx == t.gidx && self.tasks[i].tid == t.tid {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// 任务的优先级档位（`MON_PRIO_*`）；live 模式 / 非演示任务返回 `None`。
    pub fn prio_of(&self, t: &MonTask) -> Option<u8> {
        if self.live {
            return None;
        }
        self.index_of_task(t)
            .map(|i| self.prio[i] & 0x03)
    }

    /// ADR-845：I/O 优先级（0 低 / 1 正常 / 2 高 / 3 极高）；live 返回 `None`。
    pub fn io_prio_of(&self, t: &MonTask) -> Option<u8> {
        if self.live {
            return None;
        }
        self.index_of_task(t)
            .map(|i| (self.prio[i] >> MON_IO_SHIFT) & 0x03)
    }

    /// ADR-845：内存优先级（0 低 / 1 中 / 2 高 / 3 非常高）；live 返回 `None`。
    pub fn mem_prio_of(&self, t: &MonTask) -> Option<u8> {
        if self.live {
            return None;
        }
        self.index_of_task(t)
            .map(|i| (self.prio[i] >> MON_MEM_SHIFT) & 0x03)
    }

    /// 任务是否处于「效率模式」（演示位）。
    pub fn efficiency_of(&self, t: &MonTask) -> bool {
        !self.live && self.index_of_task(t).is_some_and(|i| self.prio[i] & MON_EFF_BIT != 0)
    }

    /// 任务是否被「暂停进程」（演示位）。
    pub fn suspended_of(&self, t: &MonTask) -> bool {
        !self.live && self.index_of_task(t).is_some_and(|i| self.susp & (1u64 << i) != 0)
    }

    /// 任务是否被「观察进程」（演示位）。
    pub fn watching_of(&self, t: &MonTask) -> bool {
        !self.live && self.index_of_task(t).is_some_and(|i| self.prio[i] & MON_WATCH_BIT != 0)
    }

    /// 是否给该任务添加了「CPU 高于 80% 时提醒」规则。
    pub fn rule_cpu_of(&self, t: &MonTask) -> bool {
        !self.live && self.index_of_task(t).is_some_and(|i| self.rule_cpu & (1u64 << i) != 0)
    }

    /// 是否给该任务添加了「内存高于 256 MB 时提醒」规则。
    pub fn rule_mem_of(&self, t: &MonTask) -> bool {
        !self.live && self.index_of_task(t).is_some_and(|i| self.rule_mem & (1u64 << i) != 0)
    }

    /// 弹出「需要先选任务」的底栏提示并返回 `None`。
    fn need_selected(&mut self) -> Option<(MonTask, usize)> {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return None;
        };
        let Some(i) = self.index_of_task(&t) else {
            return None;
        };
        Some((t, i))
    }

    /// 右键菜单设置 CPU 优先级（演示；live 只写通知）。
    pub fn set_prio_selected(&mut self, p: u8) -> bool {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return false;
        };
        if self.live {
            self.set_notice("内核未提供优先级接口（演示）");
            return false;
        }
        let Some(i) = self.index_of_task(&t) else {
            return false;
        };
        let p = p.min(MON_PRIO_REALTIME);
        self.prio[i] = (self.prio[i] & !0x03) | p;
        self.set_notice_parts(t.name(), " 优先级：", MON_PRIO_LABELS[p as usize], "（演示）");
        true
    }

    /// 右键菜单设置 I/O 优先级（`MON_IO_LABELS` 下标；演示）。
    pub fn set_io_prio_selected(&mut self, p: u8) -> bool {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return false;
        };
        if self.live {
            self.set_notice("内核未提供 I/O 优先级接口（演示）");
            return false;
        }
        let Some(i) = self.index_of_task(&t) else {
            return false;
        };
        let p = p.min(3);
        self.prio[i] = (self.prio[i] & !(0x03 << MON_IO_SHIFT)) | (p << MON_IO_SHIFT);
        self.set_notice_parts(t.name(), " I/O 优先级：", MON_IO_LABELS[p as usize], "（演示）");
        true
    }

    /// 右键菜单设置内存优先级（`MON_MEM_LABELS` 下标；演示）。
    pub fn set_mem_prio_selected(&mut self, p: u8) -> bool {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return false;
        };
        if self.live {
            self.set_notice("内核未提供内存优先级接口（演示）");
            return false;
        }
        let Some(i) = self.index_of_task(&t) else {
            return false;
        };
        let p = p.min(3);
        self.prio[i] = (self.prio[i] & !(0x03 << MON_MEM_SHIFT)) | (p << MON_MEM_SHIFT);
        self.set_notice_parts(t.name(), " 内存优先级：", MON_MEM_LABELS[p as usize], "（演示）");
        true
    }

    /// 切换选中任务的「效率模式」（演示：开启时把演示 CPU 读数降至约 60%）。
    pub fn toggle_efficiency_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供效率模式接口（演示）");
            return false;
        }
        let on = self.prio[i] & MON_EFF_BIT == 0;
        if on {
            self.prio[i] |= MON_EFF_BIT;
            let c = self.tasks[i].cpu_permille;
            self.tasks[i].cpu_permille = ((c * 6) / 10).max(5);
            self.set_notice_parts(t.name(), " 效率模式：", "已开启", "（演示）");
        } else {
            self.prio[i] &= !MON_EFF_BIT;
            self.set_notice_parts(t.name(), " 效率模式：", "已关闭", "（演示）");
        }
        true
    }

    /// 暂停 / 恢复选中任务（演示位图；暂停期间 `tick` 不再改动该行读数）。
    pub fn toggle_suspend_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供暂停/恢复接口（演示）");
            return false;
        }
        let now_susp = self.susp & (1u64 << i) == 0;
        if now_susp {
            self.susp |= 1u64 << i;
            self.set_notice_parts(t.name(), " 已暂停", "", "（演示）");
        } else {
            self.susp &= !(1u64 << i);
            self.set_notice_parts(t.name(), " 已恢复", "", "（演示）");
        }
        true
    }

    /// 开始 / 取消观察选中任务（演示位）。
    pub fn set_watch_selected(&mut self, on: bool) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供进程订阅接口（演示）");
            return false;
        }
        if on {
            self.prio[i] |= MON_WATCH_BIT;
            self.set_notice_parts("已开始观察 ", t.name(), "", "（演示）");
        } else {
            self.prio[i] &= !MON_WATCH_BIT;
            self.set_notice_parts("已取消观察 ", t.name(), "", "（演示）");
        }
        true
    }

    /// 切换「CPU 高于 80% 时提醒」规则（演示位图）。
    pub fn toggle_rule_cpu_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供规则订阅接口（演示）");
            return false;
        }
        let on = self.rule_cpu & (1u64 << i) == 0;
        if on {
            self.rule_cpu |= 1u64 << i;
            self.set_notice_parts("已添加规则：", t.name(), " CPU > 80%", "（演示）");
        } else {
            self.rule_cpu &= !(1u64 << i);
            self.set_notice_parts("已移除规则：", t.name(), " CPU > 80%", "（演示）");
        }
        true
    }

    /// 切换「内存高于 256 MB 时提醒」规则（演示位图）。
    pub fn toggle_rule_mem_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供规则订阅接口（演示）");
            return false;
        }
        let on = self.rule_mem & (1u64 << i) == 0;
        if on {
            self.rule_mem |= 1u64 << i;
            self.set_notice_parts("已添加规则：", t.name(), " 内存 > 256 MB", "（演示）");
        } else {
            self.rule_mem &= !(1u64 << i);
            self.set_notice_parts("已移除规则：", t.name(), " 内存 > 256 MB", "（演示）");
        }
        true
    }

    /// 清除选中任务的全部提醒规则。
    pub fn clear_rules_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if self.live {
            self.set_notice("内核未提供规则订阅接口（演示）");
            return false;
        }
        self.rule_cpu &= !(1u64 << i);
        self.rule_mem &= !(1u64 << i);
        self.set_notice_parts("已清除规则：", t.name(), "", "（演示）");
        true
    }

    /// 右键「展开 / 折叠」是否可用；`Some(已展开)` 表示可用。
    pub fn proc_menu_expand_state(&self) -> Option<bool> {
        if !self.tree_active() {
            return None;
        }
        let t = self.selected_task()?;
        let i = self.index_of_task(&t)?;
        if !self.has_children(i) {
            return None;
        }
        Some(self.expanded & (1u64 << i) != 0)
    }

    /// 右键「展开 / 折叠」：翻转选中任务的展开位。
    pub fn toggle_expand_selected(&mut self) -> bool {
        let Some((t, i)) = self.need_selected() else {
            return false;
        };
        if !self.tree_active() || !self.has_children(i) {
            self.set_notice("当前任务没有可展开的子进程");
            return false;
        }
        let open = self.expanded & (1u64 << i) == 0;
        if open {
            self.expanded |= 1u64 << i;
            self.set_notice_parts("已展开 ", t.name(), "", "（演示）");
        } else {
            self.expanded &= !(1u64 << i);
            self.set_notice_parts("已折叠 ", t.name(), "", "（演示）");
        }
        true
    }

    /// 选中任务子树里可结束的任务数（不含受保护 / 已结束 / idle；live 只算选中项本身）。
    pub fn end_group_count(&self, t: &MonTask) -> u16 {
        if self.live {
            return if t.is_protected() || t.state == TS_DONE || t.is_idle() { 0 } else { 1 };
        }
        let Some(idx) = self.index_of_task(t) else {
            return 0;
        };
        let (mask, _) = self.subtree_mask(idx);
        let n = self.task_len as usize;
        let mut c = 0u16;
        let mut i = 0usize;
        while i < n {
            if mask & (1u64 << i) != 0 {
                let x = self.tasks[i];
                if !x.is_protected() && !x.is_idle() && x.state != TS_DONE {
                    c = c.saturating_add(1);
                }
            }
            i += 1;
        }
        c
    }

    fn subtree_mask(&self, root: usize) -> (u64, u16) {
        let n = self.task_len as usize;
        let mut mask = 0u64;
        if root >= n {
            return (0, 0);
        }
        let mut stack = [0u8; MON_TASKS];
        let mut sp = 0usize;
        stack[0] = root as u8;
        sp = 1;
        mask |= 1u64 << root;
        let mut cnt = 1u16;
        while sp > 0 {
            sp -= 1;
            let cur = stack[sp] as usize;
            let mut j = 0usize;
            while j < n {
                if mask & (1u64 << j) == 0 && self.parent_opt(j, n) == Some(cur) {
                    mask |= 1u64 << j;
                    cnt = cnt.saturating_add(1);
                    if sp < MON_TASKS {
                        stack[sp] = j as u8;
                        sp += 1;
                    }
                }
                j += 1;
            }
        }
        (mask, cnt)
    }

    /// 右键「结束全部 N 个进程」：演示删除整个可结束子树；live 只把选中任务交给内核。
    pub fn request_end_group_selected(&mut self) -> Option<MonitorAction> {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return None;
        };
        if self.live {
            return self.request_end_selected();
        }
        let Some(root) = self.index_of_task(&t) else {
            return None;
        };
        let (mask, _) = self.subtree_mask(root);
        let n = self.task_len as usize;
        let mut count = 0u16;
        let mut i = 0usize;
        while i < n {
            if mask & (1u64 << i) != 0 {
                let x = self.tasks[i];
                if !x.is_protected() && !x.is_idle() && x.state != TS_DONE {
                    count = count.saturating_add(1);
                }
            }
            i += 1;
        }
        if count == 0 {
            self.set_notice("受保护任务不能结束");
            return None;
        }
        // 倒序删除：低位下标与掩码位不受影响，删完后再修正父下标。
        let mut i = n;
        while i > 0 {
            i -= 1;
            if mask & (1u64 << i) != 0 {
                let x = self.tasks[i];
                if !x.is_protected() && !x.is_idle() && x.state != TS_DONE {
                    self.remove_task_index(i);
                }
            }
        }
        self.sel_valid = false;
        self.scroll = 0;
        let mut nb = [0u8; 12];
        let ns = fmt_u32(count as u32, &mut nb);
        self.set_notice_parts("已结束 ", ns, " 个进程", "（演示）");
        self.recount();
        None
    }

    /// 删除 `tasks[]` 第 `idx` 行并修补父下标 / 展开位 / 右键元数据位图。
    fn remove_task_index(&mut self, idx: usize) {
        let n = self.task_len as usize;
        if idx >= n {
            return;
        }
        let old_parent = self.parent[idx];
        let mut k = idx;
        while k + 1 < n {
            self.tasks[k] = self.tasks[k + 1];
            self.prio[k] = self.prio[k + 1];
            self.aff[k] = self.aff[k + 1];
            self.parent[k] = self.parent[k + 1];
            k += 1;
        }
        self.tasks[n - 1] = MonTask::EMPTY;
        self.prio[n - 1] = MON_PRIO_DEFAULT;
        self.aff[n - 1] = 0x0F;
        self.parent[n - 1] = 0xFF;
        let new_len = n - 1;
        let mut k = 0usize;
        while k < new_len {
            let mut p = self.parent[k];
            if p as usize == idx {
                p = old_parent;
            }
            if p != 0xFF && p as usize > idx {
                p -= 1;
            }
            self.parent[k] = p;
            k += 1;
        }
        self.expanded = shift_remove_bit(self.expanded, idx);
        self.susp = shift_remove_bit(self.susp, idx);
        self.rule_cpu = shift_remove_bit(self.rule_cpu, idx);
        self.rule_mem = shift_remove_bit(self.rule_mem, idx);
        self.task_len = new_len as u8;
        self.sel_valid = false;
        self.scroll = 0;
    }

    /// 「详细信息」浮层是否打开。
    pub fn detail_open(&self) -> bool {
        self.detail_open
    }

    /// 打开选中任务的详细信息浮层。
    pub fn open_detail_selected(&mut self) -> bool {
        if self.selected_task().is_none() {
            self.set_notice("请先选择一个任务");
            return false;
        }
        self.detail_open = true;
        true
    }

    /// 关闭详细信息浮层。
    pub fn close_detail(&mut self) {
        self.detail_open = false;
    }

    /// 任务的 CPU 亲和性掩码；live 模式返回 `None`。
    pub fn aff_of(&self, t: &MonTask) -> Option<u8> {
        if self.live {
            return None;
        }
        self.index_of_task(t).map(|i| self.aff[i])
    }

    /// 选中任务优先级循环到下一档（演示）；返回是否有变化并写通知。
    pub fn cycle_priority_selected(&mut self) -> bool {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return false;
        };
        if self.live {
            self.set_notice("内核未提供优先级接口（演示）");
            return false;
        }
        let Some(i) = self.index_of_task(&t) else {
            return false;
        };
        let next = (self.prio[i] + 1) & 0x03;
        self.prio[i] = (self.prio[i] & !0x03) | next;
        let label = MON_PRIO_LABELS[next as usize];
        self.set_notice_parts(t.name(), " 优先级：", label, "（演示）");
        true
    }

    /// 选中任务 CPU 亲和性按预设循环到下一档（演示）；返回是否有变化并写通知。
    pub fn cycle_affinity_selected(&mut self) -> bool {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return false;
        };
        if self.live {
            self.set_notice("内核未提供亲和性接口（演示）");
            return false;
        }
        let Some(i) = self.index_of_task(&t) else {
            return false;
        };
        let cur = self.aff[i];
        let mut next = MON_AFF_PRESETS[0];
        let mut k = 0usize;
        while k < MON_AFF_PRESETS.len() {
            if MON_AFF_PRESETS[k] == cur {
                next = MON_AFF_PRESETS[(k + 1) % MON_AFF_PRESETS.len()];
                break;
            }
            k += 1;
        }
        self.aff[i] = next;
        let mut ab = [0u8; 12];
        let al = fmt_affinity(next, &mut ab);
        let s = core::str::from_utf8(&ab[..al]).unwrap_or("—");
        self.set_notice_parts(t.name(), " 亲和性：", s, "（演示）");
        true
    }

    // ---- 服务页（演示 / live 内核注册表双模式，ADR-840）----

    /// 服务页当前行数（live = 内核登记数；演示 = `MOCK_SVC_COUNT`）。
    pub fn service_count(&self) -> usize {
        if self.services_live {
            (self.svc_total as usize).min(LIVE_SVC_COUNT)
        } else {
            MOCK_SVC_COUNT
        }
    }

    /// 第 `i` 个服务名称（live 取固定内核组件表）。
    pub fn service_name(&self, i: usize) -> &'static str {
        if self.services_live {
            LIVE_SERVICES.get(i).map_or("—", |s| s.1)
        } else {
            MOCK_SERVICES.get(i).map_or("—", |s| s.name)
        }
    }

    /// 第 `i` 个服务代号。
    pub fn service_code(&self, i: usize) -> &'static str {
        if self.services_live {
            LIVE_SERVICES.get(i).map_or("—", |s| s.0)
        } else {
            MOCK_SERVICES.get(i).map_or("—", |s| s.code)
        }
    }

    /// 第 `i` 个服务描述。
    pub fn service_desc(&self, i: usize) -> &'static str {
        if self.services_live {
            LIVE_SERVICES.get(i).map_or("—", |s| s.2)
        } else {
            MOCK_SERVICES.get(i).map_or("—", |s| s.desc)
        }
    }

    /// 第 `i` 个服务启动类型（0 手动 / 1 自动 / 2 自动延迟）。
    pub fn service_auto(&self, i: usize) -> u8 {
        if self.services_live {
            LIVE_SERVICES.get(i).map_or(0, |s| s.3)
        } else {
            MOCK_SERVICES.get(i).map_or(0, |s| s.auto)
        }
    }

    /// 第 `i` 个服务当前是否在运行（live 取内核位图；演示取本地翻转位图）。
    pub fn service_running(&self, i: usize) -> bool {
        if self.services_live {
            i < self.svc_total as usize && i < LIVE_SVC_COUNT && (self.svc_mask & (1 << i)) != 0
        } else {
            i < MOCK_SVC_COUNT && (self.svc_run & (1 << i)) != 0
        }
    }

    /// 运行中的服务数。
    pub fn service_running_count(&self) -> u16 {
        let n = self.service_count();
        let mut c = 0u16;
        let mut i = 0usize;
        while i < n {
            if self.service_running(i) {
                c += 1;
            }
            i += 1;
        }
        c
    }

    /// 服务页选中下标。
    pub fn service_selected(&self) -> Option<usize> {
        let i = self.svc_sel as usize;
        if i < self.service_count() {
            Some(i)
        } else {
            None
        }
    }

    /// 选中服务的说明（底栏显示）。
    pub fn service_selected_desc(&self) -> Option<&'static str> {
        self.service_selected().map(|i| self.service_desc(i))
    }

    /// 选中服务页第 `i` 行。
    pub fn click_service_row(&mut self, i: usize) -> bool {
        if i < self.service_count() {
            self.svc_sel = i as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// 启动 / 停止选中的服务：live 只读（桌面档无用户态服务监督器），演示翻转位图。
    pub fn toggle_service_selected(&mut self) -> bool {
        let Some(i) = self.service_selected() else {
            self.set_notice("请先选择一个服务");
            return false;
        };
        if self.services_live {
            self.set_notice("内核服务注册表只读，未接入启停控制");
            return false;
        }
        self.svc_run ^= 1 << i;
        let run = self.service_running(i);
        self.set_notice_parts(
            if run { "已启动 " } else { "已停止 " },
            MOCK_SERVICES[i].name,
            "（演示）",
            "",
        );
        true
    }

    /// 右键「重新启动服务」：live 只读；演示强制拉到运行位并写通知。
    pub fn restart_service_selected(&mut self) -> bool {
        let Some(i) = self.service_selected() else {
            self.set_notice("请先选择一个服务");
            return false;
        };
        if self.services_live {
            self.set_notice("内核服务注册表只读，未接入启停控制");
            return false;
        }
        self.svc_run |= 1 << i;
        self.set_notice_parts("已重新启动 ", MOCK_SERVICES[i].name, "（演示）", "");
        true
    }

    // ---- 启动页（演示 / live 内核启动阶段双模式，ADR-840）----

    /// 启动页当前行数（live = 内核登记阶段数；演示 = `MOCK_STARTUP_COUNT`）。
    pub fn startup_count(&self) -> usize {
        if self.startups_live {
            (self.startup_len as usize).min(LIVE_STARTUP_COUNT)
        } else {
            MOCK_STARTUP_COUNT
        }
    }

    /// 第 `i` 个启动项名称。
    pub fn startup_name(&self, i: usize) -> &'static str {
        if self.startups_live {
            LIVE_STARTUPS.get(i).map_or("—", |s| s.0)
        } else {
            MOCK_STARTUP.get(i).map_or("—", |s| s.name)
        }
    }

    /// 第 `i` 个启动项发布者。
    pub fn startup_publisher(&self, i: usize) -> &'static str {
        if self.startups_live {
            LIVE_STARTUPS.get(i).map_or("—", |s| s.1)
        } else {
            MOCK_STARTUP.get(i).map_or("—", |s| s.publisher)
        }
    }

    /// 第 `i` 个启动项说明（live 取阶段描述）。
    pub fn startup_desc(&self, i: usize) -> &'static str {
        if self.startups_live {
            LIVE_STARTUPS.get(i).map_or("—", |s| s.2)
        } else {
            MOCK_STARTUP.get(i).map_or("—", |s| s.command)
        }
    }

    /// 第 `i` 个启动项当前是否启用/已激活（live 取内核位图；演示取位图）。
    pub fn startup_enabled(&self, i: usize) -> bool {
        if self.startups_live {
            i < self.startup_len as usize
                && i < LIVE_STARTUP_COUNT
                && (self.startup_mask & (1 << i)) != 0
        } else {
            i < MOCK_STARTUP_COUNT && (self.start_on & (1 << i)) != 0
        }
    }

    /// 已启用的启动项数。
    pub fn startup_enabled_count(&self) -> u16 {
        let n = self.startup_count();
        let mut c = 0u16;
        let mut i = 0usize;
        while i < n {
            if self.startup_enabled(i) {
                c += 1;
            }
            i += 1;
        }
        c
    }

    /// 启动页选中下标。
    pub fn startup_selected(&self) -> Option<usize> {
        let i = self.start_sel as usize;
        if i < self.startup_count() {
            Some(i)
        } else {
            None
        }
    }

    /// 选中启动页第 `i` 行。
    pub fn click_startup_row(&mut self, i: usize) -> bool {
        if i < self.startup_count() {
            self.start_sel = i as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// 启用 / 禁用选中的启动项：live 只读，演示翻转位图。
    pub fn toggle_startup_selected(&mut self) -> bool {
        let Some(i) = self.startup_selected() else {
            self.set_notice("请先选择一个启动项");
            return false;
        };
        if self.startups_live {
            self.set_notice("内核启动注册表只读，未接入自启控制");
            return false;
        }
        self.start_on ^= 1 << i;
        let on = self.startup_enabled(i);
        self.set_notice_parts(
            if on { "已启用 " } else { "已禁用 " },
            MOCK_STARTUP[i].name,
            "（演示）",
            "",
        );
        true
    }

    // ---- 连接页（演示 / live 双模式）----

    /// 连接页是否已由内核快照接管（ADR-837）。
    pub fn conns_live(&self) -> bool {
        self.conns_live
    }

    /// 第 `i` 条连接是否仍活动（live 取真实行数；演示取位图）。
    pub fn conn_active(&self, i: usize) -> bool {
        if self.conns_live {
            i < self.conn_len as usize
        } else {
            i < MOCK_CONN_COUNT && (self.conn_on & (1 << i)) != 0
        }
    }

    /// 可见连接数。
    pub fn conn_visible_count(&self) -> usize {
        if self.conns_live {
            return self.conn_len as usize;
        }
        let mut c = 0usize;
        let mut i = 0usize;
        while i < MOCK_CONN_COUNT {
            if self.conn_active(i) {
                c += 1;
            }
            i += 1;
        }
        c
    }

    /// 连接页第 `row` 个可见行对应的表下标。
    pub fn conn_visible_index(&self, row: usize) -> Option<usize> {
        if self.conns_live {
            return if row < self.conn_len as usize { Some(row) } else { None };
        }
        let mut seen = 0usize;
        let mut i = 0usize;
        while i < MOCK_CONN_COUNT {
            if self.conn_active(i) {
                if seen == row {
                    return Some(i);
                }
                seen += 1;
            }
            i += 1;
        }
        None
    }

    /// 当前选中的连接下标；该连接已消失时返回 `None`。
    pub fn conn_selected(&self) -> Option<usize> {
        let i = self.conn_sel as usize;
        if self.conn_active(i) {
            Some(i)
        } else {
            None
        }
    }

    /// 取连接页一行显示视图（live 用真实 socket 数据，演示用静态表）。
    pub fn conn_display(&self, idx: usize) -> ConnDisplay {
        if self.conns_live {
            let c = self.live_conns[idx.min(MON_CONN_CAP - 1)];
            let mut d = ConnDisplay {
                proc_name: "—",
                pid: 0xFFFF,
                proto: if c.proto == 1 { "TCP" } else { "UDP" },
                v6: c.v6,
                state: conn_state_label(c.proto, c.state),
                local: [0u8; 40],
                local_len: 0,
                lport: [0u8; 6],
                lport_len: 0,
                remote: [0u8; 40],
                remote_len: 0,
                rport: [0u8; 6],
                rport_len: 0,
            };
            d.local_len = format_ip(&c.local, c.v6, &mut d.local);
            let mut pn = 0usize;
            push_dec(&mut d.lport, &mut pn, c.lport as u32);
            d.lport_len = pn as u8;
            d.remote_len = format_ip(&c.remote, c.v6, &mut d.remote);
            pn = 0;
            push_dec(&mut d.rport, &mut pn, c.rport as u32);
            d.rport_len = pn as u8;
            d
        } else {
            let m = MOCK_CONNS[idx.min(MOCK_CONN_COUNT - 1)];
            let mut d = ConnDisplay {
                proc_name: m.proc_name,
                pid: m.pid,
                proto: m.proto,
                v6: m.v6,
                state: m.state,
                local: [0u8; 40],
                local_len: 0,
                lport: [0u8; 6],
                lport_len: 0,
                remote: [0u8; 40],
                remote_len: 0,
                rport: [0u8; 6],
                rport_len: 0,
            };
            d.local_len = copy_ascii(&mut d.local, m.local);
            d.lport_len = copy_ascii(&mut d.lport, m.lport);
            d.remote_len = copy_ascii(&mut d.remote, m.remote);
            d.rport_len = copy_ascii(&mut d.rport, m.rport);
            d
        }
    }

    /// 选中连接页第 `row` 个可见行。
    pub fn click_conn_row(&mut self, row: usize) -> bool {
        if let Some(i) = self.conn_visible_index(row) {
            self.conn_sel = i as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// 断开选中的连接（live 不伪造成功；演示清活动位）。
    pub fn disconnect_selected(&mut self) -> bool {
        let Some(i) = self.conn_selected() else {
            self.set_notice("请先选择一条连接");
            return false;
        };
        if self.conns_live {
            self.set_notice("连接由所属进程管理，未接入内核断开接口");
            return false;
        }
        self.conn_on &= !(1 << i);
        self.set_notice_parts("已断开 ", MOCK_CONNS[i].local, "（演示）", "");
        true
    }

    /// 右键连接「结束所属进程」：按 PID 找任务并复用结束流程；找不到只写通知。
    pub fn end_process_by_pid(&mut self, pid: u16) -> Option<MonitorAction> {
        if pid == 0xFFFF || pid == 0 {
            self.set_notice("该连接没有所属进程");
            return None;
        }
        let mut i = 0usize;
        let n = self.task_len as usize;
        let mut hit = None;
        while i < n {
            let t = self.tasks[i];
            if t.is_user() && t.pid == pid {
                hit = Some(t);
                break;
            }
            i += 1;
        }
        let Some(t) = hit else {
            let mut pb = [0u8; 12];
            let ps = fmt_u32(pid as u32, &mut pb);
            self.set_notice_parts("未找到 PID ", ps, " 的任务", "（演示）");
            return None;
        };
        self.sel_gidx = t.gidx;
        self.sel_tid = t.tid;
        self.sel_valid = true;
        self.request_end_selected()
    }

    /// 活动连接里某状态（"监听" / "已连接"）的条数。
    pub fn conn_state_count(&self, state: &str) -> u16 {
        let mut c = 0u16;
        let mut i = 0usize;
        while self.conn_active(i) {
            let st = if self.conns_live {
                conn_state_label(self.live_conns[i].proto, self.live_conns[i].state)
            } else {
                MOCK_CONNS[i].state
            };
            if st == state {
                c += 1;
            }
            i += 1;
        }
        c
    }

    /// 活动连接里 UDP 的条数。
    pub fn conn_udp_count(&self) -> u16 {
        let mut c = 0u16;
        let mut i = 0usize;
        while self.conn_active(i) {
            let is_udp = if self.conns_live {
                self.live_conns[i].proto == 0
            } else {
                MOCK_CONNS[i].proto == "UDP"
            };
            if is_udp {
                c = c.saturating_add(1);
            }
            i += 1;
        }
        c
    }

    /// 历史页切换最近 / 30 天视图。
    pub fn set_hist30(&mut self, on: bool) {
        self.hist_win_open = false;
        if self.hist30 != on {
            self.hist30 = on;
            self.scroll = 0;
            self.clear_notice();
        }
    }

    /// ADR-848：历史页当前时间窗口下标（0..=3 → 40/30/20/10 秒）。
    pub fn hist_window_index(&self) -> usize {
        (self.hist_win as usize).min(HIST_WINDOWS.len() - 1)
    }

    /// ADR-848：历史页当前时间窗口长度（秒）。
    pub fn hist_window_secs(&self) -> u16 {
        HIST_WINDOWS[self.hist_window_index()]
    }

    /// ADR-848：历史页时间窗口下拉是否展开。
    pub fn hist_window_open(&self) -> bool {
        self.hist_win_open
    }

    /// ADR-848：展开/收起历史页时间窗口下拉。
    pub fn toggle_hist_window(&mut self) {
        if !self.hist30 {
            self.hist_win_open = !self.hist_win_open;
        }
    }

    /// ADR-848：收起历史页时间窗口下拉；返回是否原本处于展开状态。
    pub fn close_hist_window(&mut self) -> bool {
        let was = self.hist_win_open;
        self.hist_win_open = false;
        was
    }

    /// ADR-848：选择历史页时间窗口（0..=3）；返回是否发生变化。
    pub fn set_hist_window(&mut self, idx: usize) -> bool {
        if idx >= HIST_WINDOWS.len() {
            return false;
        }
        let changed = self.hist_win as usize != idx;
        self.hist_win = idx as u8;
        self.hist_win_open = false;
        changed
    }

    // ---- ADR-835：Argus 全页界面（设备栏 / 组件 / 设置）----

    fn init_cfg_defaults(&mut self) {
        let mut flat = 0usize;
        let mut c = 0usize;
        while c < COMP_CAT_COUNT {
            for r in COMP_CATS[c].rows {
                if flat < COMP_ROW_MAX {
                    if r.kind == CFG_TOGGLE {
                        if r.init != 0 {
                            self.comp_on |= 1 << flat;
                        }
                    } else {
                        self.comp_vals[flat] = r.init;
                    }
                }
                flat += 1;
            }
            c += 1;
        }
        let mut flat = 0usize;
        let mut c = 0usize;
        while c < SET_CAT_COUNT {
            for r in SET_CATS[c].rows {
                if flat < SET_ROW_MAX {
                    if r.kind == CFG_TOGGLE {
                        if r.init != 0 {
                            self.set_on |= 1 << flat;
                        }
                    } else {
                        self.set_vals[flat] = r.init;
                    }
                }
                flat += 1;
            }
            c += 1;
        }
    }

    fn cfg_flat(cats: &[CfgCat], cat: usize, row: usize) -> Option<usize> {
        if cat >= cats.len() || row >= cats[cat].rows.len() {
            return None;
        }
        let mut base = 0usize;
        let mut i = 0usize;
        while i < cat {
            base += cats[i].rows.len();
            i += 1;
        }
        Some(base + row)
    }

    /// 性能页选中的设备下标（统一 10 项；实时快照覆盖其中 CPU/内存/根卷/网络）。
    pub fn perf_dev(&self) -> u8 {
        self.perf_dev.min((self.perf_device_count() - 1) as u8)
    }

    /// 性能页设备数：live 与演示模式统一为 10 项（参考 Argus 设备列表）。
    pub fn perf_device_count(&self) -> usize {
        MOCK_DEV_COUNT
    }

    /// 性能页右侧视图：0 = 概览，1 = 详情。
    pub fn perf_view(&self) -> u8 {
        if self.perf_view == 0 { 0 } else { 1 }
    }

    /// 设置性能页右侧视图（0 = 概览，1 = 详情）；变化返回 true。
    pub fn set_perf_view(&mut self, view: u8) -> bool {
        let v = if view == 0 { 0 } else { 1 };
        if self.perf_view == v {
            false
        } else {
            self.perf_view = v;
            true
        }
    }

    /// 点性能页左侧设备栏第 `i` 项。
    pub fn click_perf_device(&mut self, i: usize) -> bool {
        if i < self.perf_device_count() {
            self.perf_dev = i as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// ADR-847：进程页顶部第 `gauge` 张指标卡跳到性能页对应设备。
    /// 顺序：CPU→0，内存→1，磁盘→2，网络→4(WLAN)，GPU→6(GPU 0)。
    pub fn open_perf_from_gauge(&mut self, gauge: usize) -> bool {
        let dev = match gauge {
            0 => 0usize,
            1 => 1,
            2 => 2,
            3 => 4,
            4 => 6,
            _ => return false,
        };
        self.tab = MON_TAB_PERF;
        self.perf_dev = dev as u8;
        self.clear_notice();
        true
    }

    /// ADR-839：性能页是否已进入 live（收到过 `PerfSnapshot`）。
    pub fn perf_live(&self) -> bool {
        self.perf_live
    }

    /// 根卷是否挂载（live 性能快照）。
    pub fn root_mounted(&self) -> bool {
        self.root_mounted
    }

    /// 根卷是否只读。
    pub fn root_read_only(&self) -> bool {
        self.root_read_only
    }

    /// 根卷已用 KiB。
    pub fn root_used_kib(&self) -> u32 {
        self.root_used_kib
    }

    /// 根卷总量 KiB。
    pub fn root_total_kib(&self) -> u32 {
        self.root_total_kib
    }

    /// 根卷文件数。
    pub fn root_files(&self) -> u16 {
        self.root_files
    }

    /// 根卷目录数。
    pub fn root_dirs(&self) -> u16 {
        self.root_dirs
    }

    /// 是否检测到网卡。
    pub fn net_present(&self) -> bool {
        self.net_present
    }

    /// 网卡 IPv4（网络字节序）。
    pub fn net_ip(&self) -> [u8; 4] {
        self.net_ip
    }

    /// 网卡 MAC。
    pub fn net_mac(&self) -> [u8; 6] {
        self.net_mac
    }

    /// 累计接收字节。
    pub fn net_rx_bytes(&self) -> u64 {
        self.net_rx_bytes
    }

    /// 累计发送字节。
    pub fn net_tx_bytes(&self) -> u64 {
        self.net_tx_bytes
    }

    /// 累计接收帧数。
    pub fn net_rx_packets(&self) -> u32 {
        self.net_rx_packets
    }

    /// 累计发送帧数。
    pub fn net_tx_packets(&self) -> u32 {
        self.net_tx_packets
    }

    /// 接收速率（KiB/s）。
    pub fn net_rx_kib(&self) -> u16 {
        self.net_rx_kib
    }

    /// 发送速率（KiB/s）。
    pub fn net_tx_kib(&self) -> u16 {
        self.net_tx_kib
    }

    /// 接收速率历史（KiB/s，末槽最新）。
    pub fn net_rx_hist(&self) -> &[u16; MON_HIST] {
        &self.net_rx_hist
    }

    /// 发送速率历史（KiB/s，末槽最新）。
    pub fn net_tx_hist(&self) -> &[u16; MON_HIST] {
        &self.net_tx_hist
    }

    /// 内核服务注册表是否 live。
    pub fn services_live(&self) -> bool {
        self.services_live
    }

    /// 内核服务在线位图（bit i 对应 `LIVE_SERVICES[i]`）。
    pub fn svc_running_mask(&self) -> u8 {
        self.svc_mask
    }

    /// 内核服务登记数。
    pub fn svc_total(&self) -> u8 {
        self.svc_total
    }

    /// 内核启动阶段是否 live。
    pub fn startups_live(&self) -> bool {
        self.startups_live
    }

    /// 内核启动阶段激活位图（bit i 对应 `LIVE_STARTUPS[i]`）。
    pub fn startup_active_mask(&self) -> u8 {
        self.startup_mask
    }

    /// 内核启动阶段登记数。
    pub fn startup_len(&self) -> u8 {
        self.startup_len
    }

    /// 30 天历史是否 live（收到过 `HistorySnapshot`）。
    pub fn hist_live(&self) -> bool {
        self.hist_live
    }

    /// `/w` 是否可挂载。
    pub fn hist_writable(&self) -> bool {
        self.hist_writable
    }

    /// 最近一次历史落盘是否成功。
    pub fn hist_persisted(&self) -> bool {
        self.hist_persisted
    }

    /// 真实历史日记录数。
    pub fn hist_day_len(&self) -> u8 {
        self.hist_day_len
    }

    /// 真实 30 天日记录（旧→新）。
    pub fn hist_rows(&self) -> &[HistoryRow; MON_DAYS] {
        &self.hist_rows
    }

    /// 组件页当前分类下标。
    pub fn comp_cat(&self) -> u8 {
        self.comp_cat.min((COMP_CAT_COUNT - 1) as u8)
    }

    /// 切组件页分类。
    pub fn set_comp_cat(&mut self, cat: usize) -> bool {
        self.cfg_dd_open = false;
        if cat < COMP_CAT_COUNT && self.comp_cat != cat as u8 {
            self.comp_cat = cat as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// 设置页当前分类下标。
    pub fn set_cat(&self) -> u8 {
        self.set_cat.min((SET_CAT_COUNT - 1) as u8)
    }

    /// 切设置页分类。
    pub fn set_set_cat(&mut self, cat: usize) -> bool {
        self.cfg_dd_open = false;
        if cat < SET_CAT_COUNT && self.set_cat != cat as u8 {
            self.set_cat = cat as u8;
            self.clear_notice();
            true
        } else {
            false
        }
    }

    /// 组件页当前分类的配置行。
    pub fn comp_rows(&self) -> &'static [CfgRow] {
        COMP_CATS[self.comp_cat() as usize].rows
    }

    /// 设置页当前分类的配置行。
    pub fn set_rows(&self) -> &'static [CfgRow] {
        SET_CATS[self.set_cat() as usize].rows
    }

    /// 第 `row` 行是否处于「开 / 当前下拉选项下标」（组件页）。
    pub fn comp_row_state(&self, row: usize) -> (u8, bool) {
        let Some(f) = Self::cfg_flat(&COMP_CATS, self.comp_cat() as usize, row) else {
            return (0, false);
        };
        let rows = self.comp_rows();
        if rows[row].kind == CFG_TOGGLE {
            (0, (self.comp_on >> f) & 1 != 0)
        } else {
            (self.comp_vals[f.min(COMP_ROW_MAX - 1)], false)
        }
    }

    /// 第 `row` 行是否处于「开 / 当前下拉选项下标」（设置页）。
    pub fn set_row_state(&self, row: usize) -> (u8, bool) {
        let Some(f) = Self::cfg_flat(&SET_CATS, self.set_cat() as usize, row) else {
            return (0, false);
        };
        let rows = self.set_rows();
        if rows[row].kind == CFG_TOGGLE {
            (0, (self.set_on >> f) & 1 != 0)
        } else {
            (self.set_vals[f.min(SET_ROW_MAX - 1)], false)
        }
    }

    /// 组件页「显示的读数」第 `k` 个复选框是否勾选。
    pub fn comp_check(&self, k: usize) -> bool {
        k < 6 && (self.comp_checks >> k) & 1 != 0
    }

    /// 点组件页「显示的读数」第 `k` 个复选框（演示）。
    pub fn click_comp_check(&mut self, k: usize) -> bool {
        if k >= 6 {
            return false;
        }
        self.comp_checks ^= 1 << k;
        let on = self.comp_check(k);
        self.set_notice_parts(
            if on { "已选择 " } else { "已取消 " },
            COMP_CHECK_LABELS[k],
            "（演示）",
            "",
        );
        true
    }

    /// 点组件页第 `row` 行：下拉行展开/收起菜单；开关翻转 / 按钮写演示通知；只读值不响应。
    pub fn click_comp_row(&mut self, row: usize) -> bool {
        let Some(f) = Self::cfg_flat(&COMP_CATS, self.comp_cat() as usize, row) else {
            return false;
        };
        let r = self.comp_rows()[row];
        if r.kind == CFG_CYCLE {
            return self.toggle_cfg_dropdown(row);
        }
        self.cfg_dd_open = false;
        self.click_cfg_row(r, f, false)
    }

    /// 点设置页第 `row` 行：下拉行展开/收起菜单，其余同组件页。
    pub fn click_set_row(&mut self, row: usize) -> bool {
        let Some(f) = Self::cfg_flat(&SET_CATS, self.set_cat() as usize, row) else {
            return false;
        };
        let r = self.set_rows()[row];
        if r.kind == CFG_CYCLE {
            return self.toggle_cfg_dropdown(row);
        }
        self.cfg_dd_open = false;
        self.click_cfg_row(r, f, true)
    }

    /// ADR-855：组件 / 设置页是否展开下拉选项菜单。
    pub fn cfg_dropdown_open(&self) -> bool {
        self.cfg_dd_open
    }

    /// ADR-855：当前展开下拉的行下标（仅 `cfg_dropdown_open()` 为真时有效）。
    pub fn cfg_dropdown_row(&self) -> usize {
        self.cfg_dd_row as usize
    }

    /// ADR-855：收起下拉选项菜单；返回是否原本处于展开状态。
    pub fn close_cfg_dropdown(&mut self) -> bool {
        let was = self.cfg_dd_open;
        self.cfg_dd_open = false;
        was
    }

    fn toggle_cfg_dropdown(&mut self, row: usize) -> bool {
        if self.cfg_dd_open && self.cfg_dd_row as usize == row {
            self.cfg_dd_open = false;
        } else {
            self.cfg_dd_open = true;
            self.cfg_dd_row = row.min(u8::MAX as usize) as u8;
        }
        true
    }

    /// ADR-855：在组件页下拉中选择第 `row` 行第 `opt` 项。
    pub fn pick_comp_option(&mut self, row: usize, opt: usize) -> bool {
        let Some(f) = Self::cfg_flat(&COMP_CATS, self.comp_cat() as usize, row) else {
            return false;
        };
        let r = self.comp_rows()[row];
        self.pick_cfg_option(r, f, false, opt)
    }

    /// ADR-855：在设置页下拉中选择第 `row` 行第 `opt` 项。
    pub fn pick_set_option(&mut self, row: usize, opt: usize) -> bool {
        let Some(f) = Self::cfg_flat(&SET_CATS, self.set_cat() as usize, row) else {
            return false;
        };
        let r = self.set_rows()[row];
        self.pick_cfg_option(r, f, true, opt)
    }

    fn pick_cfg_option(&mut self, r: CfgRow, flat: usize, is_set: bool, opt: usize) -> bool {
        if r.kind != CFG_CYCLE || opt >= r.opts.len() {
            return false;
        }
        if is_set {
            self.set_vals[flat.min(SET_ROW_MAX - 1)] = opt as u8;
        } else {
            self.comp_vals[flat.min(COMP_ROW_MAX - 1)] = opt as u8;
        }
        self.cfg_dd_open = false;
        self.set_notice_parts(r.title, "：", r.opts[opt], "（演示）");
        true
    }

    fn click_cfg_row(&mut self, r: CfgRow, flat: usize, is_set: bool) -> bool {
        match r.kind {
            CFG_TOGGLE => {
                if is_set {
                    if flat >= 64 {
                        return false;
                    }
                    self.set_on ^= 1 << flat;
                    let on = (self.set_on >> flat) & 1 != 0;
                    self.set_notice_parts(
                        r.title,
                        if on { "：已开启（演示）" } else { "：已关闭（演示）" },
                        "",
                        "",
                    );
                } else {
                    if flat >= 64 {
                        return false;
                    }
                    self.comp_on ^= 1 << flat;
                    let on = (self.comp_on >> flat) & 1 != 0;
                    self.set_notice_parts(
                        r.title,
                        if on { "：已开启（演示）" } else { "：已关闭（演示）" },
                        "",
                        "",
                    );
                }
                true
            }
            CFG_BUTTON => {
                let label = r.opts.first().copied().unwrap_or(r.title);
                self.set_notice_parts(label, "（演示）", "", "");
                true
            }
            _ => false,
        }
    }

    /// 历史页是否 30 天视图。
    pub fn hist30_on(&self) -> bool {
        self.hist30
    }

    /// 演示进程的磁盘读取（KB/s，ADR-835 派生）。
    pub fn mock_proc_disk_read(pid: u16) -> u32 {
        let h = (pid as u32).wrapping_mul(2654435761) >> 16;
        match pid {
            1 => 0,
            52 => 28 + h % 90,
            14 => 640 + h % 900,
            _ => h % 48,
        }
    }

    /// 演示进程的磁盘写入（KB/s）。
    pub fn mock_proc_disk_write(pid: u16) -> u32 {
        let h = (pid as u32).wrapping_mul(40503) >> 8;
        match pid {
            1 => 0,
            52 => 40 + h % 80,
            14 => 160 + h % 600,
            _ => h % 36,
        }
    }

    /// 演示进程的 GPU 占用（%）。
    pub fn mock_proc_gpu(pid: u16) -> u8 {
        match pid {
            1 => 3,
            52 => 37,
            77 => 8,
            _ => 0,
        }
    }

    /// 演示进程的网络吞吐（KB/s）。
    pub fn mock_proc_net_kbps(pid: u16) -> u32 {
        let h = (pid as u32).wrapping_mul(2246822519) >> 18;
        match pid {
            1 => 0,
            31 => 4200 + h % 1600,
            52 => 1800 + h % 1200,
            77 => h % 40,
            _ => 0,
        }
    }

    /// 按可见行号取得任务副本（已按当前排序键排序）。
    pub fn row_task(&self, view_row: usize) -> Option<MonTask> {
        let (idx, n) = self.view();
        if view_row < n {
            Some(self.tasks[idx[view_row] as usize])
        } else {
            None
        }
    }

    /// 返回当前选中的任务。
    pub fn selected_task(&self) -> Option<MonTask> {
        if !self.sel_valid {
            return None;
        }
        let mut i = 0usize;
        while i < self.task_len as usize {
            let t = self.tasks[i];
            if t.gidx == self.sel_gidx && t.tid == self.sel_tid {
                return Some(t);
            }
            i += 1;
        }
        None
    }

    /// 选中可见行对应的任务。
    pub fn click_row(&mut self, row: usize) -> bool {
        let Some(t) = self.row_task(row) else {
            return false;
        };
        self.sel_gidx = t.gidx;
        self.sel_tid = t.tid;
        self.sel_valid = true;
        self.clear_notice();
        true
    }

    /// 请求结束当前选中任务。
    ///
    /// - 未选中 / 受保护 / 已结束：只写通知并返回 `None`；
    /// - live 模式：返回 [`MonitorAction::KillTask`] 并写「已请求结束 X」，等内核回执
    ///   （[`Self::note_kill_result`]）；
    /// - 演示模式：直接删本地行并写「已结束 X」。
    pub fn request_end_selected(&mut self) -> Option<MonitorAction> {
        let Some(t) = self.selected_task() else {
            self.set_notice("请先选择一个任务");
            return None;
        };
        if t.is_protected() {
            self.set_notice("受保护任务不能结束");
            return None;
        }
        if t.state == TS_DONE {
            self.set_notice("任务已结束");
            return None;
        }
        self.kill_name = t.name;
        self.kill_name_len = t.name_len.min(MON_NAME_CAP as u8);
        if self.live {
            self.set_notice_prefixed("已请求结束 ", t.name());
            Some(MonitorAction::KillTask { gidx: t.gidx })
        } else {
            let Some(idx) = self.index_of_task(&t) else {
                self.set_notice("任务不存在");
                return None;
            };
            // ADR-845：删行逻辑收敛到 remove_task_index，同步修补父下标与展开/暂停/规则位图。
            self.remove_task_index(idx);
            self.set_notice_prefixed("已结束 ", t.name());
            self.recount();
            None
        }
    }

    /// 内核回执：写成功 / 失败通知。
    pub fn note_kill_result(&mut self, ok: bool) {
        let n = (self.kill_name_len as usize).min(MON_NAME_CAP);
        let mut name_buf = [0u8; MON_NAME_CAP];
        name_buf[..n].copy_from_slice(&self.kill_name[..n]);
        let name = core::str::from_utf8(&name_buf[..n]).unwrap_or("");
        if ok {
            self.set_notice_prefixed("已结束 ", name);
            self.sel_valid = false;
        } else {
            self.set_notice_prefixed("内核拒绝结束 ", name);
        }
    }

    /// 内核上报的任务总数（state != Free 的全量计数）。
    pub fn tasks_total(&self) -> u16 {
        self.tasks_total
    }

    /// 运行中的任务数（内核计数）。
    pub fn running_count(&self) -> u16 {
        self.tasks_running
    }

    /// 就绪任务数（内核计数）。
    pub fn runnable_count(&self) -> u16 {
        self.tasks_runnable
    }

    /// 阻塞任务数（内核计数）。
    pub fn blocked_count(&self) -> u16 {
        self.tasks_blocked
    }

    /// 快照行里的内核任务数（截断时只数可见行）。
    pub fn kernel_count(&self) -> u16 {
        let mut c = 0u16;
        let mut i = 0usize;
        while i < self.task_len as usize {
            if self.tasks[i].kind == TK_KERNEL {
                c = c.saturating_add(1);
            }
            i += 1;
        }
        c
    }

    /// 快照行里的用户任务数（截断时只数可见行）。
    pub fn user_count(&self) -> u16 {
        (self.task_len as u16).saturating_sub(self.kernel_count())
    }

    /// 任务行是否被 64 行上限截断（`tasks_total > row_count`）。
    pub fn truncated(&self) -> bool {
        self.tasks_total > self.task_len as u16
    }

    /// 返回快照行占用的内存合计（KB）。
    pub fn total_mem_kb(&self) -> u32 {
        let mut sum = 0u32;
        let mut i = 0usize;
        while i < self.task_len as usize {
            sum = sum.saturating_add(self.tasks[i].mem_kb);
            i += 1;
        }
        sum
    }
}

impl Default for MonitorState {
    fn default() -> Self {
        Self::new()
    }
}

fn push_u8(h: &mut [u8; MON_HIST], v: u8) {
    h.copy_within(1..MON_HIST, 0);
    h[MON_HIST - 1] = v;
}

fn push_u16(h: &mut [u16; MON_HIST], v: u16) {
    h.copy_within(1..MON_HIST, 0);
    h[MON_HIST - 1] = v;
}

fn push_u32(h: &mut [u32; MON_HIST], v: u32) {
    h.copy_within(1..MON_HIST, 0);
    h[MON_HIST - 1] = v;
}

fn cmp_name(a: &str, b: &str) -> core::cmp::Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut i = 0usize;
    while i < ab.len() && i < bb.len() {
        let x = ab[i].to_ascii_lowercase();
        let y = bb[i].to_ascii_lowercase();
        if x != y {
            return x.cmp(&y);
        }
        i += 1;
    }
    ab.len().cmp(&bb.len())
}

/// 30 天历史「日期」列文本（`今天` / `昨天` / `N 天前`，纯 ASCII 数字 + 中文），写入 `out` 返回长度。
pub fn day_label(days_ago: usize, out: &mut [u8; 16]) -> usize {
    let mut len = 0usize;
    let text: &[u8] = if days_ago == 0 {
        "今天".as_bytes()
    } else if days_ago == 1 {
        "昨天".as_bytes()
    } else {
        let mut digits = [0u8; 4];
        let mut dn = 0usize;
        let mut v = days_ago;
        while v > 0 && dn < digits.len() {
            digits[dn] = b'0' + (v % 10) as u8;
            dn += 1;
            v /= 10;
        }
        // 先写数字（倒序取出），再写后缀；用同一个循环直接写进 out。
        let mut i = dn;
        while i > 0 {
            i -= 1;
            if len < out.len() {
                out[len] = digits[i];
                len += 1;
            }
        }
        for &b in " 天前".as_bytes() {
            if len < out.len() {
                out[len] = b;
                len += 1;
            }
        }
        return len;
    };
    for &b in text {
        if len < out.len() {
            out[len] = b;
            len += 1;
        }
    }
    len
}