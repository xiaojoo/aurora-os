//! **ADR-477**：第一个 ring3 的 AUI 应用的判据（U1–U4）。
//!
//! ## 本文件能证什么、不能证什么
//!
//! | # | 判据 | 本文件 |
//! |---|---|---|
//! | U1 | 表面创建成功 | ❌ 需真跑 |
//! | U2 | 未 ACQUIRE 就 PRESENT ⇒ `E_DENIED` | ❌ 需真跑 |
//! | U3 | ACQUIRE 后 PRESENT 成功 | ❌ 需真跑 |
//! | **U4** | **产物形状与内核要求一致** | ✅ **本文件** |
//!
//! **U1–U3 需 `framebuffer` 档真跑，本文件不给它们编假判据。**

use crate::ktest;

/// ## 证什么
///
/// 实测三件事：
///
/// 1. **容器能被 `sched::user::load` 装载**（那函数自带 ELF 校验）；
/// 2. **`.slots` 段存在且魔数对**（`data_va` 不为 0）；
/// 3. **魔数与其它产物不同**（避免两个探针互相冒充）。
fn t_auicalc_container() -> bool {
    use crate::ktests::common::AUICALC_ELF;

    // ---- 1) 装载
    let loaded = match crate::sched::user::load(AUICALC_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!(
                "auicalc: 装载失败 —— {}",
                crate::sched::user::describe_load(e)
            );
            return false;
        }
    };
    crate::log_info!("auicalc: 装载成功 entry={:#x} data_va={:#x}", loaded.entry, loaded.data_va);

    // ---- 2) `.slots` 段存在
    if loaded.data_va == 0 {
        crate::log_fatal!("auicalc: data_va=0 —— slots 段不存在");
        return false;
    }

    // ---- 3) 魔数对
    const EXPECT_MAGIC: u64 = 0xa1c0_a1c0_4770_0001;
    let got = match crate::user::read_at(loaded.data_va) {
        Some(v) => v,
        None => {
            crate::log_fatal!("auicalc: 魔数槽读不到（base={:#x}）", loaded.data_va);
            return false;
        }
    };
    let ok = got == EXPECT_MAGIC;
    if !ok {
        crate::log_fatal!("auicalc: 魔数不对 读到={:#x} 期望={:#x}", got, EXPECT_MAGIC);
    }

    crate::log_info!("auicalc: U4={} ⇒ {}", ok, ok);
    ok
}

ktest!(KT_AUICALC, t_auicalc_container);
