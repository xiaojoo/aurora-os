//! 任务监视器的模拟数据:CPU/内存曲线、进程表、排序、结束进程。
//! 纯逻辑,确定性(线性同余),可单元测试。

pub const HISTORY_LEN: usize = 40;

/// 受保护进程:内核与桌面自身不可结束。
pub const PID_KERNEL: i32 = 1;
pub const PID_DESKTOP: i32 = 52;

#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub pid: i32,
    pub name: &'static str,
    pub cpu: f32,
    pub mem_mb: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Pid,
    Name,
    Cpu,
    Mem,
}

impl SortKey {
    pub fn from_code(code: i32) -> SortKey {
        match code {
            0 => SortKey::Pid,
            1 => SortKey::Name,
            3 => SortKey::Mem,
            _ => SortKey::Cpu,
        }
    }

    pub fn code(self) -> i32 {
        match self {
            SortKey::Pid => 0,
            SortKey::Name => 1,
            SortKey::Cpu => 2,
            SortKey::Mem => 3,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    procs: Vec<Process>,
    cpu_history: Vec<f32>,
    mem_history: Vec<f32>,
    seed: u32,
    key: SortKey,
    ascending: bool,
    selected: Option<i32>,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        let procs = vec![
            Process { pid: 1, name: "aurora-kernel", cpu: 2.1, mem_mb: 96 },
            Process { pid: 14, name: "AuroraFS 守护进程", cpu: 1.0, mem_mb: 44 },
            Process { pid: 31, name: "网络服务", cpu: 0.6, mem_mb: 28 },
            Process { pid: 52, name: "aurora-desktop", cpu: 4.2, mem_mb: 182 },
            Process { pid: 77, name: "终端", cpu: 0.2, mem_mb: 18 },
            Process { pid: 93, name: "文件", cpu: 0.4, mem_mb: 36 },
            Process { pid: 118, name: "索引服务", cpu: 0.9, mem_mb: 52 },
        ];
        let mut monitor = Self {
            procs,
            cpu_history: Vec::new(),
            mem_history: Vec::new(),
            seed: 7,
            key: SortKey::Cpu,
            ascending: false,
            selected: None,
        };
        // 预热满 40 个点,打开窗口时曲线就是满的
        for _ in 0..HISTORY_LEN {
            monitor.tick();
        }
        monitor
    }

    /// 线性同余,返回 [-0.5, 0.5)。
    fn noise(&mut self) -> f32 {
        self.seed = (self.seed.wrapping_mul(1103).wrapping_add(12345)) % 10007;
        self.seed as f32 / 10007.0 - 0.5
    }

    pub fn total_cpu(&self) -> f32 {
        self.procs.iter().map(|p| p.cpu).sum()
    }

    pub fn cpu_now(&self) -> f32 {
        self.cpu_history.last().copied().unwrap_or(0.0)
    }

    pub fn mem_now(&self) -> f32 {
        self.mem_history.last().copied().unwrap_or(0.0)
    }

    pub fn cpu_history(&self) -> &[f32] {
        &self.cpu_history
    }

    pub fn mem_history(&self) -> &[f32] {
        &self.mem_history
    }

    fn push(history: &mut Vec<f32>, value: f32) {
        if history.len() >= HISTORY_LEN {
            history.remove(0);
        }
        history.push(value);
    }

    /// 推进一秒:进程 CPU 抖动,曲线追加新点。
    pub fn tick(&mut self) {
        let noise = self.noise();
        for p in &mut self.procs {
            if p.pid == PID_KERNEL {
                continue;
            }
            let swing = if p.pid == PID_DESKTOP { 2.0 } else { 0.4 };
            p.cpu = (p.cpu + noise * swing).clamp(0.1, 35.0);
        }
        let cpu = (self.total_cpu() / 40.0 + 0.12 + noise * 0.08).clamp(0.02, 0.98);
        let mem_base = self.mem_history.last().copied().unwrap_or(0.38);
        let mem = (mem_base + noise * 0.01).clamp(0.2, 0.9);
        Self::push(&mut self.cpu_history, cpu);
        Self::push(&mut self.mem_history, mem);
    }

    pub fn sort_key(&self) -> SortKey {
        self.key
    }

    pub fn ascending(&self) -> bool {
        self.ascending
    }

    /// 点同一列切换方向,点新列用默认方向(PID/名称升序,其余降序)。
    pub fn set_sort(&mut self, key: SortKey) {
        if self.key == key {
            self.ascending = !self.ascending;
        } else {
            self.key = key;
            self.ascending = matches!(key, SortKey::Pid | SortKey::Name);
        }
    }

    /// 按当前排序返回进程(稳定:相等时按 PID)。
    pub fn sorted(&self) -> Vec<Process> {
        let mut rows = self.procs.clone();
        rows.sort_by(|a, b| {
            let ordering = match self.key {
                SortKey::Pid => a.pid.cmp(&b.pid),
                SortKey::Name => a.name.cmp(b.name),
                SortKey::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(std::cmp::Ordering::Equal),
                SortKey::Mem => a.mem_mb.cmp(&b.mem_mb),
            };
            let ordering = if self.ascending { ordering } else { ordering.reverse() };
            ordering.then(a.pid.cmp(&b.pid))
        });
        rows
    }

    pub fn selected(&self) -> Option<i32> {
        self.selected
    }

    pub fn select(&mut self, pid: i32) {
        if self.procs.iter().any(|p| p.pid == pid) {
            self.selected = Some(pid);
        }
    }

    pub fn can_end_selected(&self) -> bool {
        matches!(self.selected, Some(pid) if pid != PID_KERNEL && pid != PID_DESKTOP)
    }

    /// 结束选中的进程;受保护进程返回 false。
    pub fn end_selected(&mut self) -> bool {
        if !self.can_end_selected() {
            return false;
        }
        let Some(pid) = self.selected.take() else {
            return false;
        };
        self.procs.retain(|p| p.pid != pid);
        true
    }

    pub fn process_count(&self) -> usize {
        self.procs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::{Monitor, SortKey, HISTORY_LEN, PID_DESKTOP, PID_KERNEL};

    #[test]
    fn history_is_prefilled_and_capped() {
        let mut m = Monitor::new();
        assert_eq!(m.cpu_history().len(), HISTORY_LEN);
        for _ in 0..100 {
            m.tick();
        }
        assert_eq!(m.cpu_history().len(), HISTORY_LEN);
        assert_eq!(m.mem_history().len(), HISTORY_LEN);
        assert!(m.cpu_history().iter().all(|v| (0.0..=1.0).contains(v)));
    }

    #[test]
    fn simulation_is_deterministic() {
        let a = Monitor::new();
        let b = Monitor::new();
        assert_eq!(a.cpu_history(), b.cpu_history());
    }

    #[test]
    fn default_sort_is_cpu_descending() {
        let m = Monitor::new();
        let rows = m.sorted();
        assert!(rows.windows(2).all(|w| w[0].cpu >= w[1].cpu));
    }

    #[test]
    fn same_column_toggles_direction_new_column_resets_it() {
        let mut m = Monitor::new();
        m.set_sort(SortKey::Cpu);
        assert!(m.ascending());
        m.set_sort(SortKey::Pid);
        assert!(m.ascending());
        let rows = m.sorted();
        assert!(rows.windows(2).all(|w| w[0].pid <= w[1].pid));
        m.set_sort(SortKey::Mem);
        assert!(!m.ascending());
        let rows = m.sorted();
        assert!(rows.windows(2).all(|w| w[0].mem_mb >= w[1].mem_mb));
    }

    #[test]
    fn protected_processes_cannot_be_ended() {
        let mut m = Monitor::new();
        m.select(PID_KERNEL);
        assert!(!m.can_end_selected());
        assert!(!m.end_selected());
        m.select(PID_DESKTOP);
        assert!(!m.end_selected());
        assert_eq!(m.process_count(), 7);
    }

    #[test]
    fn ending_a_process_removes_it_and_clears_selection() {
        let mut m = Monitor::new();
        m.select(77);
        assert!(m.can_end_selected());
        assert!(m.end_selected());
        assert_eq!(m.process_count(), 6);
        assert_eq!(m.selected(), None);
        assert!(m.sorted().iter().all(|p| p.pid != 77));
    }

    #[test]
    fn selecting_unknown_pid_is_ignored() {
        let mut m = Monitor::new();
        m.select(9999);
        assert_eq!(m.selected(), None);
    }
}
