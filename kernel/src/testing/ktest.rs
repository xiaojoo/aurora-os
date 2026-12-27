//! 内核内测试表（手册 §12.2 的段注册方案）。
//!
//! 稳定版没有自定义测试框架，因此用 `.ktests` 段收集 `&'static KTest`，
//! 由链接脚本提供的 `__ktests_start/__ktests_end` 定界。
//!
//! **表为空必须判失败**：否则“一条用例都没注册进来”和“全部通过”长得一样，
//! 这就是§12.3 R19 说要防的“绿而无效”。

use crate::serial;

#[repr(C)]
pub struct KTest {
    pub name: &'static str,
    pub run: fn() -> bool,
}

/// 注册一条内核用例。测试体写成具名函数，避免闭包转 fn 指针在 static 初始化的限制。
#[macro_export]
macro_rules! ktest {
    ($static_name:ident, $fn_name:ident) => {
        // `#[link_section]` 是 **unsafe attribute**，所以它会触发 `unsafe_code` lint。
        // 这里显式 allow 一行，是为了让"注册用例"这件事不被算成模块使用了 unsafe：
        // 清零文件（如 `filesystem/block_io`）用 `#![deny(unsafe_code)]` 守着，
        // 没有这一行时连注册都会红。**注意**：`#![forbid(unsafe_code)]` 不吃这一行
        // （forbid 比 allow 硬），所以带 `crate::ktest!` 的文件只能用 `deny`。
        #[allow(unsafe_code)]
        #[used]
        #[link_section = ".ktests"]
        static $static_name: $crate::ktest::KTest = $crate::ktest::KTest {
            name: stringify!($fn_name),
            run: $fn_name,
        };
    };
}

/// 依赖全局时钟/APIC 等晚初始化基础设施的用例；排在普通 `.ktests` 之后。
#[macro_export]
macro_rules! ktest_late {
    ($static_name:ident, $fn_name:ident) => {
        // 同 `ktest!`：`link_section` 是 unsafe attribute，注册不等于用 unsafe。
        #[allow(unsafe_code)]
        #[used]
        #[link_section = ".ktests_late"]
        static $static_name: $crate::ktest::KTest = $crate::ktest::KTest {
            name: stringify!($fn_name),
            run: $fn_name,
        };
    };
}

extern "C" {
    static __ktests_start: u8;
    static __ktests_end: u8;
}

pub struct Summary {
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    /// 表不可用（空、或长度不按 KTest 对齐）——与“失败”区分
    pub table_invalid: bool,
}

/// `checkpoint` 由 integration 传入：每跑完一条用例问一次"收尾不变量还成立吗"。
/// 返回 false 时记一条失败但**继续跑**——上一版在这里 `break`，结果判定变成
/// `QEMU-EXIT-0`（后半程收尾路径从没被这样跑过），比原来的形状更难读（§108）。
/// 用回调而不是让框架直接查调度器：`ktest` 不该为了查不变量去引用 `sched`，
/// 那等于给 `testing` 加一条产品依赖边（ADR-045 的口径）。
pub fn run_all(checkpoint: fn(&'static str) -> bool) -> Summary {
    let start = &raw const __ktests_start as usize;
    let end = &raw const __ktests_end as usize;
    let bytes = end.saturating_sub(start);
    let size = core::mem::size_of::<KTest>();

    if bytes == 0 || !bytes.is_multiple_of(size) {
        serial::line("fatal", format_args!("ktest table invalid: start={:#x} end={:#x} bytes={}", start, end, bytes));
        return Summary { total: 0, passed: 0, failed: 0, table_invalid: true };
    }

    // SAFETY: 地址与长度取自链接脚本给出的段边界，且上面已确认长度是 KTest 大小的整数倍；
    // 段内每个条目都由 ktest! 宏生成的合法 KTest。
    let tests = unsafe { core::slice::from_raw_parts(start as *const KTest, bytes / size) };

    // ADR-879：core-probe 只跑本片的 `t_core_*` 用例后独立退出（QEMU 33/35），
    // 不卷入其它模块随 `.ktests` 链接顺序变化的既有用例。
    #[cfg(feature = "core-probe")]
    {
        let mut p_ok = 0usize;
        let mut p_bad = 0usize;
        let mut p_total = 0usize;
        for t in tests {
            if !t.name.starts_with("t_core_") {
                continue;
            }
            p_total += 1;
            serial::line("ktest", format_args!("next {}", t.name));
            let ok = (t.run)();
            if ok {
                p_ok += 1;
            } else {
                p_bad += 1;
            }
            serial::line(if ok { "test" } else { "FAIL" }, format_args!("{} -> {}", t.name, if ok { "ok" } else { "failed" }));
            if !checkpoint(t.name) {
                p_bad += 1;
            }
        }
        crate::serial::line("ktest", format_args!("core-probe total={} passed={} failed={}", p_total, p_ok, p_bad));
        crate::exit::finish(if p_total == 2 && p_bad == 0 { crate::exit::Code::Success } else { crate::exit::Code::Failed })
    }

    // ADR-880：sig-rt-probe 只跑本片的 `t_sig_rt_*` 用例后独立退出（QEMU 33/35）。
    #[cfg(feature = "sig-rt-probe")]
    {
        let mut p_ok = 0usize;
        let mut p_bad = 0usize;
        let mut p_total = 0usize;
        for t in tests {
            if !t.name.starts_with("t_sig_rt_") {
                continue;
            }
            p_total += 1;
            serial::line("ktest", format_args!("next {}", t.name));
            let ok = (t.run)();
            if ok {
                p_ok += 1;
            } else {
                p_bad += 1;
            }
            serial::line(if ok { "test" } else { "FAIL" }, format_args!("{} -> {}", t.name, if ok { "ok" } else { "failed" }));
            if !checkpoint(t.name) {
                p_bad += 1;
            }
        }
        crate::serial::line("ktest", format_args!("sig-rt-probe total={} passed={} failed={}", p_total, p_ok, p_bad));
        crate::exit::finish(if p_total == 3 && p_bad == 0 { crate::exit::Code::Success } else { crate::exit::Code::Failed })
    }

    // C12：sig-stress-probe 只跑本档并发压力用例后独立退出（QEMU 33/35）。
    #[cfg(feature = "sig-stress-probe")]
    {
        let mut p_ok = 0usize;
        let mut p_bad = 0usize;
        let mut p_total = 0usize;
        for t in tests {
            if !t.name.starts_with("t_sig_stress_") {
                continue;
            }
            p_total += 1;
            serial::line("ktest", format_args!("next {}", t.name));
            let ok = (t.run)();
            if ok {
                p_ok += 1;
            } else {
                p_bad += 1;
            }
            serial::line(if ok { "test" } else { "FAIL" }, format_args!("{} -> {}", t.name, if ok { "ok" } else { "failed" }));
            if !checkpoint(t.name) {
                p_bad += 1;
            }
        }
        crate::serial::line("ktest", format_args!("sig-stress-probe total={} passed={} failed={}", p_total, p_ok, p_bad));
        crate::exit::finish(if p_total == 1 && p_bad == 0 { crate::exit::Code::Success } else { crate::exit::Code::Failed })
    }

    #[cfg(not(any(feature = "core-probe", feature = "sig-rt-probe", feature = "sig-stress-probe")))]
    let mut passed = 0usize;
    #[cfg(not(any(feature = "core-probe", feature = "sig-rt-probe", feature = "sig-stress-probe")))]
    let mut failed = 0usize;
    #[cfg(not(any(feature = "core-probe", feature = "sig-rt-probe", feature = "sig-stress-probe")))]
    for t in tests {
        // **ADR-735**：无条件打 —— 与 `[test]` 配对，区分「跑批器停住」与「用例内部停住」。
        serial::line("ktest", format_args!("next {}", t.name));
        #[cfg(feature = "ktest-trace")]
        serial::line("ktest", format_args!("start {}", t.name));
        let ok = (t.run)();
        if ok {
            passed += 1;
        } else {
            failed += 1;
        }
        serial::line(if ok { "test" } else { "FAIL" }, format_args!("{} -> {}", t.name, if ok { "ok" } else { "failed" }));
        if !checkpoint(t.name) {
            failed += 1;
        }
    }
    #[cfg(not(any(feature = "core-probe", feature = "sig-rt-probe", feature = "sig-stress-probe")))]
    Summary { total: tests.len(), passed, failed, table_invalid: false }
}
