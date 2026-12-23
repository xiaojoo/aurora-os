//! AUI 任务监视器 / 资源管理器模型。
//!
//! 参考 WinRust `rtaskmgr` 的性能页（CPU/内存/磁盘/网络历史 + 进程表）与
//! host-ui `monitor.rs` 的演示数据口径；固定容量、`no_std`、零堆。

/// 每条性能历史曲线的采样点数。
pub const MON_HIST: usize = 40;
/// 进程表最大条目数。
pub const PROC_MAX: usize = 12;
pub const PROC_INIT: usize = 7;
pub const MON_NOTICE_CAP: usize = 56;

/// 进程排序键：名称。
pub const MON_SORT_NAME: u8 = 0;
/// 进程排序键：CPU 占用。
pub const MON_SORT_CPU: u8 = 1;
/// 进程排序键：内存占用。
pub const MON_SORT_MEM: u8 = 2;
/// 进程排序键：PID。
pub const MON_SORT_PID: u8 = 3;

/// 进程状态：运行。
pub const PROC_RUNNING: u8 = 0;
/// 进程状态：睡眠。
pub const PROC_SLEEPING: u8 = 1;

/// 进程行（固定 32 字节左右）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u16,
    pub cpu_x10: u16,
    pub mem_mb: u16,
    base_cpu: u16,
    pub status: u8,
    pub protected: bool,
    pub name: &'static str,
}

impl Proc {
    pub const fn cpu_pct(&self) -> u16 {
        self.cpu_x10 / 10
    }

    pub const fn cpu_frac(&self) -> u8 {
        let p = self.cpu_x10 / 10;
        if p > 100 {
            100
        } else {
            p as u8
        }
    }

    pub const fn status_label(&self) -> &'static str {
        if self.status == PROC_SLEEPING {
            "睡眠"
        } else {
            "运行"
        }
    }
}

/// 资源管理器状态：性能双页（进程 / 性能）+ 四条历史曲线。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorState {
    procs: [Proc; PROC_MAX],
    /// 当前进程数。
    pub proc_len: u8,
    /// CPU 利用率历史（百分比）。
    pub cpu_hist: [u8; MON_HIST],
    /// 内存占用历史（百分比）。
    pub mem_hist: [u8; MON_HIST],
    /// 磁盘活动历史（百分比）。
    pub disk_hist: [u8; MON_HIST],
    /// 网络吞吐历史（百分比）。
    pub net_hist: [u8; MON_HIST],
    /// 四个核心的当前利用率。
    pub cores: [u8; 4],
    seed: u32,
    /// 0 = 进程页，1 = 性能页。
    pub tab: u8,
    /// 进程表当前排序键（`MON_SORT_*`）。
    pub sort_key: u8,
    /// 进程表是否升序。
    pub sort_asc: bool,
    /// 选中的 PID（0 表示未选中）。
    pub sel_pid: u16,
    /// 进程列表滚动首行偏移。
    pub scroll: u8,
    /// 底栏通知文本缓冲区。
    pub notice: [u8; MON_NOTICE_CAP],
    /// 底栏通知文本长度。
    pub notice_len: u8,
}

const EMPTY_PROC: Proc = Proc {
    pid: 0,
    cpu_x10: 0,
    mem_mb: 0,
    base_cpu: 0,
    status: PROC_SLEEPING,
    protected: false,
    name: "",
};

impl MonitorState {
    /// 构造带初始进程与历史数据的监视器状态。
    pub fn new() -> Self {
        let mut s = Self {
            procs: [EMPTY_PROC; PROC_MAX],
            proc_len: 0,
            cpu_hist: [0u8; MON_HIST],
            mem_hist: [0u8; MON_HIST],
            disk_hist: [0u8; MON_HIST],
            net_hist: [0u8; MON_HIST],
            cores: [20, 19, 24, 21],
            seed: 0x5EED_2026,
            tab: 0,
            sort_key: MON_SORT_CPU,
            sort_asc: false,
            sel_pid: 0,
            scroll: 0,
            notice: [0u8; MON_NOTICE_CAP],
            notice_len: 0,
        };
        let initial = [
            (
                1u16,
                "aurora-kernel",
                91u16,
                104u16,
                91u16,
                true,
                PROC_RUNNING,
            ),
            (14, "AuroraFS 服务", 34, 48, 34, false, PROC_SLEEPING),
            (31, "网络服务", 21, 28, 21, false, PROC_SLEEPING),
            (52, "aurora-desktop", 68, 188, 68, true, PROC_RUNNING),
            (77, "终端", 14, 18, 14, false, PROC_RUNNING),
            (98, "文件管理", 9, 36, 9, false, PROC_SLEEPING),
            (118, "索引服务", 4, 52, 4, false, PROC_SLEEPING),
        ];
        for (i, (pid, name, cpu, mem, base, protected, status)) in initial.into_iter().enumerate() {
            s.procs[i] = Proc {
                pid,
                cpu_x10: cpu,
                mem_mb: mem,
                base_cpu: base,
                status,
                protected,
                name,
            };
        }
        s.proc_len = PROC_INIT as u8;
        // 预热 40 个采样点（与 host-ui 初始 40 格历史同口径，但带确定性波动以形成曲线）。
        let mut i = 0usize;
        while i < MON_HIST {
            let a = ((i * 7 + 3) % 11) as u8;
            let b = ((i * 5 + 1) % 7) as u8;
            let cpu = (17 + a + b + (i % 4) as u8).min(39);
            let mem = 36 + ((i * 3 + 2) % 5) as u8;
            let disk = 8 + ((i * 9 + 4) % 22) as u8;
            let net = 4 + ((i * 13 + 5) % 19) as u8;
            s.cpu_hist[i] = cpu;
            s.mem_hist[i] = mem;
            s.disk_hist[i] = disk;
            s.net_hist[i] = net;
            s.cores = [
                (cpu + ((i * 3) % 9) as u8).min(99),
                (cpu / 2 + 6 + ((i * 5) % 11) as u8).min(99),
                (cpu / 2 + 8 + ((i * 7) % 9) as u8).min(99),
                (cpu / 2 + 5 + ((i * 4) % 10) as u8).min(99),
            ];
            i += 1;
        }
        s
    }

    fn next_rand(&mut self) -> u32 {
        self.seed = self.seed.wrapping_mul(1664525).wrapping_add(1013904223);
        self.seed
    }

    /// 推进一拍：更新历史曲线、核心利用率与进程占用。
    pub fn tick(&mut self) {
        let mut total_x10 = 0u32;
        let mut i = 0usize;
        while i < self.proc_len as usize {
            let r = self.next_rand();
            let noise = ((r % 9) as i32) - 4;
            let p = &mut self.procs[i];
            let base = p.base_cpu as i32;
            let cur = p.cpu_x10 as i32;
            let pull = (base - cur) / 6;
            let mut next = cur + noise + pull;
            let low = if p.protected { (base - 20).max(4) } else { 1 };
            let high = base + 36;
            next = next.clamp(low, high);
            p.cpu_x10 = next.min(999) as u16;
            let mem_noise = if r & 0x10 != 0 { 1i32 } else { -1i32 };
            let mem = p.mem_mb as i32 + mem_noise;
            p.mem_mb = mem.clamp(12, 511) as u16;
            if (r >> 8).is_multiple_of(5) {
                p.status = if p.cpu_x10 >= 30 {
                    PROC_RUNNING
                } else {
                    PROC_SLEEPING
                };
            }
            if p.pid == 1 || p.pid == 52 {
                p.status = PROC_RUNNING;
            }
            total_x10 += p.cpu_x10 as u32;
            i += 1;
        }
        let cpu = ((total_x10 / 10) as u16).min(99) as u8;
        let r = self.next_rand();
        let mem = (self.mem_now() as i16 + ((r % 5) as i16) - 2).clamp(34, 47) as u8;
        let disk = (self.disk_now() as i16 + ((r >> 4) % 9) as i16 - 4).clamp(3, 48) as u8;
        let net = (self.net_now() as i16 + ((r >> 8) % 13) as i16 - 6).clamp(1, 38) as u8;
        push_hist(&mut self.cpu_hist, cpu);
        push_hist(&mut self.mem_hist, mem);
        push_hist(&mut self.disk_hist, disk);
        push_hist(&mut self.net_hist, net);
        self.cores = [
            (cpu as u16 + (r % 5) as u16).min(99) as u8,
            (cpu as u16 / 2 + 5 + ((r >> 3) % 7) as u16).min(99) as u8,
            (cpu as u16 / 2 + 8 + ((r >> 7) % 6) as u16).min(99) as u8,
            (cpu as u16 / 2 + 4 + ((r >> 11) % 8) as u16).min(99) as u8,
        ];
        // 通知只由下一次显式操作清除，不随每秒刷新吞掉（否则用户看不到“受保护/已结束”）。
    }

    /// 返回当前 CPU 利用率（百分比）。
    pub const fn cpu_now(&self) -> u8 {
        self.cpu_hist[MON_HIST - 1]
    }

    /// 返回当前内存利用率（百分比）。
    pub const fn mem_now(&self) -> u8 {
        self.mem_hist[MON_HIST - 1]
    }

    /// 返回当前磁盘活动百分比。
    pub const fn disk_now(&self) -> u8 {
        self.disk_hist[MON_HIST - 1]
    }

    /// 返回当前网络吞吐百分比。
    pub const fn net_now(&self) -> u8 {
        self.net_hist[MON_HIST - 1]
    }

    /// 内存已用量的 0.1 GB 计数（16 GB 总量）。
    pub const fn mem_used_tenths_gb(&self) -> u16 {
        self.mem_now() as u16 * 160 / 100
    }

    /// 内存可用量的 0.1 GB 计数。
    pub const fn mem_free_tenths_gb(&self) -> u16 {
        160u16.saturating_sub(self.mem_used_tenths_gb())
    }

    /// 网络下行 0.1 MB/s（把 0..100 历史值映射为 0..10 MB/s）。
    pub const fn net_tenths_mbps(&self) -> u16 {
        self.net_now() as u16
    }

    /// 返回当前上行速率（0.1 MB/s 单位）。
    pub const fn net_up_tenths_mbps(&self) -> u16 {
        let v = self.net_now() as u16 / 8;
        if v == 0 {
            1
        } else {
            v
        }
    }

    /// 系统盘已用/总量（GB，演示值，与 host-ui 同口径）。
    pub const fn disk_used_gb(&self) -> u16 {
        412
    }

    /// 返回磁盘总容量（GB）。
    pub const fn disk_total_gb(&self) -> u16 {
        512
    }

    /// 返回磁盘已用百分比。
    pub const fn disk_used_pct(&self) -> u8 {
        80
    }

    /// 切换页签（0 = 进程，1 = 性能）。
    pub fn set_tab(&mut self, tab: u8) {
        let t = if tab == 0 { 0 } else { 1 };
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

    /// 返回按当前排序规则排好序的进程下标。
    pub fn view(&self) -> ([u8; PROC_MAX], usize) {
        let mut idx = [0u8; PROC_MAX];
        let n = self.proc_len as usize;
        let mut i = 0usize;
        while i < n {
            idx[i] = i as u8;
            i += 1;
        }
        // 插入排序（≤12 项）。
        let mut i = 1usize;
        while i < n {
            let mut j = i;
            while j > 0 {
                let a = self.procs[idx[j - 1] as usize];
                let b = self.procs[idx[j] as usize];
                let mut ord = match self.sort_key {
                    MON_SORT_CPU => a.cpu_x10.cmp(&b.cpu_x10),
                    MON_SORT_MEM => a.mem_mb.cmp(&b.mem_mb),
                    MON_SORT_PID => a.pid.cmp(&b.pid),
                    _ => cmp_name(a.name, b.name),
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

    /// 按可见行号取得进程副本。
    pub fn row_proc(&self, row: usize) -> Option<Proc> {
        let (idx, n) = self.view();
        if row < n {
            Some(self.procs[idx[row] as usize])
        } else {
            None
        }
    }

    /// 按视图下标取得进程副本。
    pub fn row_at_index(&self, view_idx: usize) -> Option<Proc> {
        self.row_proc(view_idx)
    }

    /// 返回当前选中的进程。
    pub fn selected_proc(&self) -> Option<Proc> {
        if self.sel_pid == 0 {
            return None;
        }
        let mut i = 0usize;
        while i < self.proc_len as usize {
            if self.procs[i].pid == self.sel_pid {
                return Some(self.procs[i]);
            }
            i += 1;
        }
        None
    }

    /// 选中可见行对应的进程。
    pub fn click_row(&mut self, row: usize) -> bool {
        let Some(p) = self.row_proc(row) else {
            return false;
        };
        self.sel_pid = p.pid;
        self.clear_notice();
        true
    }

    /// 结束当前选中进程；受保护或未选中时只写提示。
    pub fn end_selected(&mut self) -> bool {
        let Some(p) = self.selected_proc() else {
            self.set_notice("请先选择一个进程");
            return false;
        };
        if p.protected {
            self.set_notice("受保护进程不能结束");
            return false;
        }
        let mut i = 0usize;
        let n = self.proc_len as usize;
        let mut found = false;
        while i < n {
            if self.procs[i].pid == p.pid {
                found = true;
                let mut k = i;
                while k + 1 < n {
                    self.procs[k] = self.procs[k + 1];
                    k += 1;
                }
                self.procs[n - 1] = EMPTY_PROC;
                self.proc_len = (n - 1) as u8;
                break;
            }
            i += 1;
        }
        if found {
            self.sel_pid = 0;
            self.scroll = 0;
            let mut buf = [0u8; MON_NOTICE_CAP];
            let mut len = 0usize;
            for b in "已结束 ".as_bytes() {
                buf[len] = *b;
                len += 1;
            }
            for b in p.name.as_bytes() {
                if len < MON_NOTICE_CAP {
                    buf[len] = *b;
                    len += 1;
                }
            }
            let s = core::str::from_utf8(&buf[..len]).unwrap_or("已结束进程");
            self.set_notice(s);
            true
        } else {
            self.sel_pid = 0;
            false
        }
    }

    /// 返回当前进程数。
    pub fn proc_count(&self) -> u8 {
        self.proc_len
    }

    /// 返回所有进程占用的内存合计（MB）。
    pub fn total_mem_mb(&self) -> u16 {
        let mut sum = 0u16;
        let mut i = 0usize;
        while i < self.proc_len as usize {
            sum = sum.saturating_add(self.procs[i].mem_mb);
            i += 1;
        }
        sum
    }

    /// 返回处于运行状态的进程数。
    pub fn running_count(&self) -> u8 {
        let mut n = 0u8;
        let mut i = 0usize;
        while i < self.proc_len as usize {
            if self.procs[i].status == PROC_RUNNING {
                n += 1;
            }
            i += 1;
        }
        n
    }
}

impl Default for MonitorState {
    fn default() -> Self {
        Self::new()
    }
}

fn push_hist(h: &mut [u8; MON_HIST], v: u8) {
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
