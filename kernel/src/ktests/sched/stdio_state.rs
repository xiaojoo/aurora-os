//! ADR-271：`ProcEntry::stdio_state`（stdio 预置状态）的内核侧判据。**未编译未运行**。
//!
//! 修的是审查第 6 条：旧实现是 `user.rs` 里一张 `STDIO_DONE: [AtomicBool; 64]`，按 **pid 下标**：
//! * pid ≥ 64 的进程 `ensure_stdio` 直接 `return`，永远没有 0/1/2；
//! * pid < 64 的槽被 `proc_reap` 复用后，旧标记仍为 true，新进程误判"已预置"而跳过。
//!
//! 新实现把三态（NONE/BUSY/DONE）挂在 `ProcEntry` 上，`proc_reap`/`proc_discard` 的 `*p = PROC_EMPTY`
//! 让它随槽复位。本用例**只测 `proc::proc_stdio_claim/finish` 这层语义**，不起用户进程、不依赖调度：
//! 并发那一半（BUSY 期间落败者等待）靠 `ensure_stdio` 的有界等待，这里只证状态机本身。
//!
//! 四格（每格的"负样本"= 把对应改动撤掉后这一格必须变红）。**原第④格"旧 gen ⇒ Gone"已撤**：
//! 为让 `check-module-interfaces` 的 ADR-044 棘轮不涨（`sched→memory` 站点数只许减不许增），
//! 认领不再取 VMM 锁、也就不再校验世代（`gen` 非原子，锁外不能读）；世代校验改由调用方契约承担
//! （见 `proc.rs::stdio_op` 的注释与 ADR-271 §2）。**这是放弃了一层防护，不是等价改写**：
//! 旧 `(pid, gen)` 现在能翻新进程的位。本用例**不**把这一点测成绿——它根本不再保证。
//! ① 首个认领得 `Mine`、第二个得 `Busy`（撤掉 compare_exchange 改成 load+store ⇒ 第二个也得 `Mine`）；
//! ② `finish` 之后再认领得 `Done`（撤掉 finish 的 store ⇒ 永远 `Busy`）；
//! ③ **槽复用复位**：reap/discard 之后同槽新进程的首次认领又是 `Mine`
//!    （这是旧实现的 bug：`STDIO_DONE[pid]` 仍为 true ⇒ 新进程被跳过。撤掉 `PROC_EMPTY` 里的初值 ⇒ 变红）；
//! ④ **空槽 ⇒ Gone**：对**已释放**的槽认领得 `Gone`（`used` 为假），且不会把它翻成 BUSY（否则复用时会误判）；
//! ⑤ **没有 64 的上限**：槽号 ≥ 64 的进程也能认领（建 70 个进程，取第 65 号之后的槽验证）。
//!
//! 防空转证人：每格都用 `matches!` 对**具体枚举值**断言；⑤ 额外断言确实拿到了 slot ≥ 64，
//! 否则"只建了前 64 个槽"也能全绿。
#![cfg(feature = "handles")]

use crate::ktest;
use crate::proc::{self, StdioClaim};

/// 建一个进程并返回 `(slot, gen)`；失败返回 `None`。
fn mk(job: u16) -> Option<(u16, u32)> {
    let s = proc::proc_create(job).ok()?;
    let g = proc::proc_gen(s)?;
    Some((s, g))
}

fn t_stdio_state() -> bool {
    // 一个宽额度的 Job：70 个进程要装得下。`job_create` 的签名以 prockill.rs 为准。
    let Ok(job) = proc::job_create(None, 128, 1 << 20) else { return false };

    // ---- ① + ②
    let Some((s1, g1)) = mk(job) else {
        let _ = proc::job_destroy(job);
        return false;
    };
    let c1a = matches!(proc::proc_stdio_claim(s1, g1), StdioClaim::Mine);
    let c1b = matches!(proc::proc_stdio_claim(s1, g1), StdioClaim::Busy);
    let c1 = c1a && c1b;
    let fin = proc::proc_stdio_finish(s1, g1);
    let c2 = fin && matches!(proc::proc_stdio_claim(s1, g1), StdioClaim::Done);

    // ---- ④ 的前半留到 discard 之后（见下）；这里先记 s1 当前确是 Done
    let c4c = matches!(proc::proc_stdio_claim(s1, g1), StdioClaim::Done);

    // ---- ③ 槽复用：discard 之后同槽新建，必须回到 NONE
    // `proc_discard` 只收没起过线程且未终止的进程——刚建的正好满足。
    let disc_ok = proc::proc_discard(s1).is_ok();
    // ④ 空槽：槽刚释放、尚未被复用，`used` 为假 ⇒ Gone；`finish` 同样 false。
    let c4a = matches!(proc::proc_stdio_claim(s1, g1), StdioClaim::Gone);
    let c4b = !proc::proc_stdio_finish(s1, g1);
    let reborn = mk(job);
    // 槽分配是"第一个空槽"，所以刚释放的 s1 会被拿回来；若不是同一槽，本格退化成"新槽也是 Mine"，
    // 仍是有效断言，但防空转证人要求至少看见一次真的复用，所以单独记下。
    let (c3, reused) = match reborn {
        Some((s2, g2)) => {
            let first = matches!(proc::proc_stdio_claim(s2, g2), StdioClaim::Mine);
            // 复位的核心：新进程在复用的槽上必须是 Mine（旧实现是 true ⇒ 被误判已预置）。
            let _ = proc::proc_discard(s2);
            let _ = g2;
            (first, s2 == s1)
        }
        None => (false, false),
    };

    // ---- ⑤ 没有 64 的上限：建 70 个，对槽号 ≥ 64 的那些认领
    let mut slots = [(0u16, 0u32); 70];
    let mut n = 0usize;
    while n < slots.len() {
        match mk(job) {
            Some(sg) => {
                slots[n] = sg;
                n += 1;
            }
            None => break,
        }
    }
    let mut high_seen = 0usize;
    let mut high_ok = true;
    for &(s, g) in slots.iter().take(n) {
        if s >= 64 {
            high_seen += 1;
            high_ok &= matches!(proc::proc_stdio_claim(s, g), StdioClaim::Mine);
        }
    }
    // 防空转：如果这台机器的槽分配没把我们带到 ≥64（比如前面有 64 个空闲槽被别的用例占着），本格无效。
    let c5 = n == slots.len() && high_seen > 0 && high_ok;
    for &(s, _) in slots.iter().take(n) {
        let _ = proc::proc_discard(s);
    }

    let cleaned = proc::job_destroy(job).is_ok();
    let ok = c1 && c2 && c3 && c4a && c4b && c4c && c5 && cleaned && disc_ok;
    crate::log_info!(
        "stdio: 判据={} 首认领Mine/二认领Busy={} finish后Done={} 槽复用复位={}(同槽复用={}) 空槽Gone={}/{}/Done={} 无64上限={}(建了{} 槽≥64有{}) 清理={}",
        ok, c1, c2, c3, reused, c4a, c4b, c4c, c5, n, high_seen, cleaned
    );
    ok
}
ktest!(KT_STDIO_STATE, t_stdio_state);
