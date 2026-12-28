//! 持久状态区与启动循环保护用例（T0.1 纯搬移）。

use crate::{ahci, boot_guard, state_store, user};
use crate::ktest;

/// M6-a①：§9.4/§9.7/ADR-011-临时 的共同地基 —— 一块跨重启保留的记录区。
///
/// 判据分两层，故意的：**格式判据不碰盘**（纯函数，跑一百次都一样），
/// **现场判据必须碰盘**（不碰盘就证明不了"下一次启动还看得见"）。
/// 1 `encode`→`decode` 往返：六个字段 + kind + seq 都要原样回来
/// 2 全 0 缓冲 ⇒ 判为"读不到"（这就是全新镜像那 4 KiB 的形状）
/// 3 payload 中间翻一个字节 ⇒ 判为"读不到"，**不许**读出一个看似合法的中间值
/// 4 `size` 被改成超出缓冲 ⇒ 必须挡住（它会让校验和指着缓冲外面）
/// 5 `version` 不认识 ⇒ 单独一种错误，不猜字段含义
/// 6 抹掉整块区域后 `read()` 必须是 `NoValidSlot`（最坏情况的入口）
/// 7 写→读要一致，且第二次写的 `seq` 严格 +1、槽位轮转
/// 8 **把最新那个槽弄坏，`read()` 必须退回上一槽的旧记录**——轮转只毁一个槽的全部意义
/// 9 全坏之后重新写：从 `seq=1` 起（坏记录不会把状态机永久卡住）
/// 10 跨种类（M6-b①）：区里只有一种记录时另一种必须读不到；写进第三种记录 `KIND_PROBE` 之后
///    `seq` 仍按**整块区**单调；`read(种类)` 取的是该种类自己的最新，不是"区里最新那条"
/// 11 弄坏"全局最新那一条"⇒ 只许毁它自己那一格：同种类的退回旧记录，隔壁种类一条不少
fn t_state_store() -> bool {
    use state_store as ss;
    let s1 = ss::BootState {
        failed_boots: 2,
        good_slot: 1,
        bad_slot: 3,
        last_vector: 14,
        last_cpu: 1,
        last_rip: 0xffff_8000_1234_5678,
    };
    // 1 往返
    let buf = ss::encode(ss::KIND_BOOT, 7, &s1);
    let back = ss::decode(0, &buf);
    let round_trip = matches!(back, Ok((kind, seq, ref st)) if kind == ss::KIND_BOOT && seq == 7 && *st == s1);
    // 2 全 0
    let zeroed = [0u8; ss::SLOT_BYTES];
    let blank_rejected = matches!(ss::decode(1, &zeroed), Err(ss::StoreError::Torn { slot: 1, .. }));
    // 3 撕裂：翻 payload 里的一个字节 ⇒ 校验和必须挡；翻校验和本身也一样
    let mut torn = buf;
    torn[30] ^= 0xFF;
    let torn_rejected = matches!(ss::decode(0, &torn), Err(ss::StoreError::Torn { .. }));
    let mut cut_sum = buf;
    cut_sum[52] ^= 0x80;
    let sum_rejected = matches!(ss::decode(0, &cut_sum), Err(ss::StoreError::Torn { .. }));
    // 3b 校验和**只覆盖头部 + payload**：翻填充区（第 256 字节）记录照旧可解。
    // 这一条不是说"那样也行"，是把保护范围写成能判的事实 —— 半条记录落在保护范围外
    // 的那种撕裂，本来就得靠"长度字段 + 校验和"这两个一起挡（上面两条已挡）。
    let mut padded = buf;
    padded[256] ^= 0xFF;
    let outside_range_ok = matches!(ss::decode(0, &padded), Ok((_, 7, _)));
    // 4 size 越界（把首字段改成 4000，仍保留原校验和位置 ⇒ 必须先在界检查上被挡）
    let mut huge = buf;
    huge[0..4].copy_from_slice(&4000u32.to_le_bytes());
    let size_rejected = matches!(ss::decode(0, &huge), Err(ss::StoreError::Torn { .. }));
    // 5 版本
    let mut future = buf;
    future[8..12].copy_from_slice(&7u32.to_le_bytes());
    let version_rejected = matches!(ss::decode(0, &future), Err(ss::StoreError::Version(7)));

    // 以下必须碰盘。先确保设备已认领（`.ktests` 顺序由链接器决定，不能假设别人跑过）
    if ahci::init().is_err() {
        crate::log_fatal!("state: AHCI 没认领上，现场判据没法做");
        return false;
    }
    let port = match ahci::boot_port() {
        Ok(p) => p,
        Err(e) => {
            crate::log_fatal!("state: 找不到引导盘 {:?}", e);
            return false;
        }
    };
    // **先存下启动时那条记录**：用例要在盘上折腾，最后必须原样放回。
    // 不放回会怎样是实测到的：本用例写的 `failed_boots=2` 留在盘上，下一次启动读到 2、
    // 再下一次还是 2 —— 跨重启的计数被用例冻住，而每一跑都"全绿"。
    let saved = ss::read(ss::KIND_BOOT).ok();
    let wiped = ss::wipe().is_ok();
    let empty_is_worst_case = matches!(ss::read(ss::KIND_BOOT), Err(ss::StoreError::NoValidSlot));

    let w1 = ss::write(ss::KIND_BOOT, &s1);
    let s2 = ss::BootState { failed_boots: 5, ..s1 };
    let w2 = ss::write(ss::KIND_BOOT, &s2);
    let (slot1, seq1) = match w1 {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("state: 第一次写失败 {:?}", e);
            return false;
        }
    };
    let (slot2, seq2) = match w2 {
        Ok(v) => v,
        Err(e) => {
            crate::log_fatal!("state: 第二次写失败 {:?}", e);
            return false;
        }
    };
    let read2 = ss::read(ss::KIND_BOOT);
    let persisted = matches!(read2, Ok((_, seq, ref st)) if seq == seq2 && st.failed_boots == 5 && st.good_slot == 1);
    let rotated = slot2 != slot1 && seq2 == seq1 + 1;
    // 8 把最新的槽弄坏 ⇒ 必须退回上一槽（seq1 那条，failed_boots=2）
    let mut broken = [0u8; ss::SLOT_BYTES];
    broken[3] = 0xE5;
    let corrupted = ahci::write_bytes(port, ss::slot_lba(slot2), &broken).is_ok();
    let fell_back = matches!(ss::read(ss::KIND_BOOT), Ok((slot, seq, ref st)) if slot == slot1 && seq == seq1 && st.failed_boots == s1.failed_boots);
    // 9 两个槽全坏 ⇒ NoValidSlot，然后重新写得起来（seq 从 1 重新开始）
    let _ = ahci::write_bytes(port, ss::slot_lba(slot1), &broken);
    let all_broken = matches!(ss::read(ss::KIND_BOOT), Err(ss::StoreError::NoValidSlot));
    let w3 = ss::write(ss::KIND_BOOT, &s1);
    let recovered = matches!(w3, Ok((_, 1)));
    let readable_after_recover = matches!(ss::read(ss::KIND_BOOT), Ok((_, _, ref st)) if st.failed_boots == s1.failed_boots);
    // 10 两种记录共用一块区 ⇒ `seq` 必须按**整块区**单调，"最新"必须按种类各取各的。
    //    这是 §9.7 崩溃记录（第二种 `kind`）的硬前置：各数各的 `seq` 时"谁新"没有定义。
    let (slot3, seq3) = match w3 { Ok(v) => v, Err(_) => (0, 0) };
    let crash_absent = matches!(ss::read(ss::KIND_PROBE), Err(ss::StoreError::NoValidSlot))
        && matches!(ss::read(ss::KIND_BOOT), Ok((_, seq, _)) if seq == seq3);
    let s_probe = ss::BootState { last_vector: 13, last_cpu: 2, ..s1 };
    let w4 = ss::write(ss::KIND_PROBE, &s_probe);
    let w5 = ss::write(ss::KIND_BOOT, &s2);
    let (slot4, seq4) = match w4 { Ok(v) => v, Err(_) => (0, 0) };
    let (slot5, seq5) = match w5 { Ok(v) => v, Err(_) => (0, 0) };
    let cross_seq_monotonic = seq4 == seq3 + 1 && seq5 == seq4 + 1;
    let per_kind_latest = matches!(ss::read(ss::KIND_BOOT), Ok((s, seq, ref st)) if s == slot5 && seq == seq5 && st.failed_boots == 5)
        && matches!(ss::read(ss::KIND_PROBE), Ok((s, seq, ref st)) if s == slot4 && seq == seq4 && st.last_vector == 13);
    // 11 弄坏"全局最新那一条"（它恰好是 boot 记录）⇒ boot 退回自己那条旧的，崩溃记录一条不少。
    //    这一格把"轮转只毁一个槽"从同种类的说法升级成跨种类的说法：撕裂不许把隔壁种类也带走。
    let _ = ahci::write_bytes(port, ss::slot_lba(slot5), &broken);
    let one_slot_only = matches!(ss::read(ss::KIND_BOOT), Ok((s, seq, ref st)) if s == slot3 && seq == seq3 && st.failed_boots == s1.failed_boots)
        && matches!(ss::read(ss::KIND_PROBE), Ok((s, seq, _)) if s == slot4 && seq == seq4);
    // 收尾：把盘放回启动时那条记录，然后按**放回之后的现场**打印对账用的那一行。
    // 顺序很重要：宿主机那台仪器读的是跑完之后的镜像，所以它必须看到这一行说的槽。
    ss::wipe().ok();
    let rest = match saved {
        Some((_, _, st)) => ss::write(ss::KIND_BOOT, &st),
        None => Ok((0u8, 0u64)),
    };
    let (final_slot, final_seq, final_failed) = match &rest {
        Ok((slot, seq)) => (*slot, *seq, saved.map(|(_, _, st)| st.failed_boots).unwrap_or(0)),
        Err(_) => (0, 0, 0),
    };
    let put_back = rest.is_ok()
        && matches!(ss::read(ss::KIND_BOOT), Ok((_, _, ref st)) if saved.map(|(_, _, s)| s.failed_boots == st.failed_boots).unwrap_or(true));

    crate::log_info!(
        "state: 格式判据 往返={} 全0拒={} 撕裂拒={}/{}（payload/校验和） 界外照解={} size拒={} 版本拒={}",
        round_trip,
        blank_rejected,
        torn_rejected,
        sum_rejected,
        outside_range_ok,
        size_rejected,
        version_rejected
    );
    crate::log_info!(
        "state: 现场判据 抹掉={} 空区按最坏={} 写后读回={} 轮转(槽{}→{} seq{}→{})={} 弄坏最新仍读旧的={} 全坏={} 重新写起={}/{}",
        wiped,
        empty_is_worst_case,
        persisted,
        slot1,
        slot2,
        seq1,
        seq2,
        rotated,
        corrupted && fell_back,
        all_broken,
        recovered,
        readable_after_recover
    );
    crate::log_info!(
        "state: 跨种类判据 只有一种时另一种读不到={} seq全局单调({}→{}→{})={} 各取各的最新={} 撕裂只毁一个种类={}",
        crash_absent,
        seq3,
        seq4,
        seq5,
        cross_seq_monotonic,
        per_kind_latest,
        one_slot_only
    );
    // 宿主机那台仪器要用的一行：**放回之后**留在盘上的那条记录是哪一槽、seq、failed 多少
    crate::log_info!(
        "state: 落盘 区LBA={} 槽={} 槽字节={} seq={} failed={} 种类={} 放回={}",
        ss::STATE_START_LBA,
        final_slot,
        ss::SLOT_BYTES,
        final_seq,
        final_failed,
        ss::KIND_BOOT,
        put_back
    );
    let ok = round_trip
        && blank_rejected
        && torn_rejected
        && sum_rejected
        && outside_range_ok
        && size_rejected
        && version_rejected
        && wiped
        && empty_is_worst_case
        && persisted
        && rotated
        && corrupted
        && fell_back
        && all_broken
        && recovered
        && readable_after_recover
        && crash_absent
        && cross_seq_monotonic
        && per_kind_latest
        && one_slot_only
        && put_back;
    if !ok {
        crate::log_fatal!("state: 状态区判据不成立（上面四行是全部读数）");
    }
    ok
}
ktest!(KT_STATE_STORE, t_state_store);

/// M6-a②：§9.4 的决策与"安全模式真的有后果"。四格：
/// 1 纯函数：阈值之下是正常、达到阈值是安全模式（`u32::MAX` 也要给安全模式，不许回绕）
/// 2 启动时那条决定自洽：模式 == `mode_for(读到的数)`；而"读不到"那次必须落在安全模式
/// 3 模式对外可见：`sys_abi_info()` 的 `F_SAFE_MODE` 位与内核内部状态一致（不一致就是装饰位）
/// 4 后果：安全模式下 AHCI 只起到第一块有盘的口；还原成正常模式后口数必须回到全数
fn t_boot_guard() -> bool {
    use boot_guard as bg;
    let pure = bg::mode_for(0) == bg::BootMode::Normal
        && bg::mode_for(bg::MAX_FAILED_BOOTS - 1) == bg::BootMode::Normal
        && bg::mode_for(bg::MAX_FAILED_BOOTS) == bg::BootMode::Safe
        && bg::mode_for(u32::MAX) == bg::BootMode::Safe;
    let decided_ok = bg::decided()
        && bg::mode() == bg::mode_for(bg::failed_seen())
        && (!bg::read_failed() || bg::mode() == bg::BootMode::Safe);
    let abi_agrees = (user::abi_word() & user::F_SAFE_MODE != 0) == (bg::mode() == bg::BootMode::Safe);

    let ports_all = ahci::info().map(|i| usize::from(i.ports)).unwrap_or(0);
    // 基线要在**已知的模式**下量：启动时的模式可能是安全模式（那正是第 3、4 格的现场），
    // 拿它当"正常模式的口数"会把两条判据混成一个数
    let pre = bg::mode();
    let _ = bg::force_for_test(bg::BootMode::Normal);
    let normal = ahci::enumerate();
    let _ = bg::force_for_test(bg::BootMode::Safe);
    let safe = ahci::enumerate();
    let _ = bg::force_for_test(pre);
    let after_restore = ahci::enumerate();
    let (n_normal, d_normal) = normal.as_ref().map(|e| (e.n, e.n_disks)).unwrap_or((0, 0));
    let (n_safe, d_safe) = safe.as_ref().map(|e| (e.n, e.n_disks)).unwrap_or((0, 0));
    let consequence = normal.is_ok()
        && safe.is_ok()
        && n_normal == ports_all
        && d_normal >= 1
        && n_safe == 1
        && d_safe >= 1;
    // 还原格比的是"回到进入时那个模式之后，口数是否等于**那个模式**的应有值"。
    // 上一版拿正常模式的基线去比安全模式下的还原现场 ⇒ 一次偶发的"状态区读不到"
    // 会把这台机器永久锁在安全模式里：那遍启动因此永远不健康、计数永远清不掉（BACKLOG ㊿）。
    let expect_after = if pre == bg::BootMode::Normal { n_normal } else { n_safe };
    let restored = bg::mode() == pre && after_restore.map(|e| e.n) == Ok(expect_after);

    crate::log_info!(
        "guard: 模式={:?} 读到的计数={} 读不到={} ABI位={} | 正常模式口={}/{} 盘={} 安全模式口={} 盘={} 还原={}/{} 期望口={}",
        bg::mode(),
        bg::failed_seen(),
        bg::read_failed(),
        user::abi_word() & user::F_SAFE_MODE != 0,
        n_normal,
        ports_all,
        d_normal,
        n_safe,
        d_safe,
        restored,
        after_restore.map(|e| e.n).unwrap_or(0),
        expect_after
    );
    let ok = pure && decided_ok && abi_agrees && consequence && restored;
    if !ok {
        crate::log_fatal!(
            "guard: 判据不成立 纯函数={} 决定自洽={} 可见={} 后果={} 还原={}",
            pure,
            decided_ok,
            abi_agrees,
            consequence,
            restored
        );
    }
    ok
}
ktest!(KT_BOOT_GUARD, t_boot_guard);

/// **ADR-342 决策 4（2026-12-05）**：`KIND_TUF_SEED` 这一格的格式与现场判据。
///
/// 这一格记的是「签名方用过的 `(role, version)`」，**不是「验过哪些 version」** ——
/// 后者是错的判据：同一份镜像每次启动的 `(role, version)` 都相同，
/// 拿它当「重复用 seed」会让这台机器只能启动一次（实施时撞到过，见 ADR-342 补记 3）。
///
/// 判据分两层，与 `t_state_store` 同一条纪律：
/// 1 编解码往返：3 条记录（含 `role` 与 64 位 `version` 的高位）原样回来；
/// 2 条数超上限 ⇒ `Err(TooMany)`，**不静默截断**；
/// 3 空列表 ⇒ 往返回来 `n=0`（不是「读不到」）；
/// 4 种类不对（拿 `KIND_BOOT` 的槽喂 `decode_tuf_seed`）⇒ `Err(Kind)`；
/// 5 现场：写→读要一致，且**第二次写的 `seq` 严格 +1**；
/// 6 现场：写完必须 `wipe` 掉，不给后续用例留残留（`.ktests` 顺序由链接器决定）。
fn t_tuf_seed_store() -> bool {
    use state_store as ss;
    // ---- 格式层（不碰盘）----
    // version 受 u32 限制（这一格复用 V1 的 28 字节正文，见 encode_tuf_seed 的注释）
    let recs = [
        ss::TufSeedRecord { role: 2, version: 7 },
        ss::TufSeedRecord { role: 3, version: 0xABCD_1234 },
        ss::TufSeedRecord { role: 4, version: u32::MAX as u64 },
    ];
    let round_trip = match ss::encode_tuf_seed(11, &recs) {
        Ok(buf) => match ss::decode_tuf_seed(0, &buf) {
            Ok((seq, back, n)) => seq == 11 && n == 3 && back[..3] == recs[..],
            Err(_) => false,
        },
        Err(_) => false,
    };
    // 2 超上限：4 条（上限是 3）
    let too_many = {
        let four = [recs[0], recs[1], recs[2], ss::TufSeedRecord { role: 1, version: 1 }];
        matches!(ss::encode_tuf_seed(1, &four), Err(ss::StoreError::TooMany))
    };
    // 3 空列表
    let empty_ok = match ss::encode_tuf_seed(5, &[]) {
        Ok(buf) => matches!(ss::decode_tuf_seed(0, &buf), Ok((5, _, 0))),
        Err(_) => false,
    };
    // 4 种类不对：KIND_BOOT 的槽喂给 decode_tuf_seed
    let wrong_kind = {
        let boot = ss::encode(ss::KIND_BOOT, 9, &ss::BootState::default());
        matches!(ss::decode_tuf_seed(0, &boot), Err(ss::StoreError::Kind))
    };
    // 4b version 超过 u32 ⇒ 显式拒绝（第一版静默截断，往返当场红）
    let version_too_large = {
        let big = [ss::TufSeedRecord { role: 1, version: u64::from(u32::MAX) + 1 }];
        matches!(ss::encode_tuf_seed(1, &big), Err(ss::StoreError::VersionTooLarge))
    };
    // 4c **第二台仪器**：Python `tools/tuf_sign.py` 独立编码的一条记录，
    //    内核必须逐字节一致地解出来。夹具由 Python 生成并提交。
    //    与 `pkg_*` / `tuf-region.bin` 同一条纪律：两台实现各算一遍，不互相抄。
    let py_fixture: &[u8] = include_bytes!("../../../fixtures/tuf-seed-slot.bin");
    let cross_lang = if py_fixture.len() != ss::SLOT_BYTES {
        false
    } else {
        let mut slot = [0u8; ss::SLOT_BYTES];
        slot.copy_from_slice(py_fixture);
        match ss::decode_tuf_seed(0, &slot) {
            Ok((seq, back, n)) => {
                seq == 11
                    && n == 3
                    && back[0] == ss::TufSeedRecord { role: 2, version: 7 }
                    && back[1] == ss::TufSeedRecord { role: 3, version: 1234 }
                    && back[2] == ss::TufSeedRecord { role: 4, version: 0xFFFF_FFFF }
            }
            Err(_) => false,
        }
    };
    let pure = round_trip && too_many && empty_ok && wrong_kind && version_too_large && cross_lang;

    // ---- 现场层（必须碰盘）----
    // **先存下当前 KIND_BOOT**：这个用例会 wipe，抹掉 boot_guard 启动时写的那条。
    // 宿主机侧的内容对账按「内核报的数」比盘上的数，抹掉就对不上（CONTENT-MISMATCH，实测撞过）。
    // 与 t_state_store 同一约定：动过盘就必须还原。
    let saved = ss::read(ss::KIND_BOOT).ok();
    let _ = ss::wipe();
    let first = ss::write_tuf_seed(&recs[..2]);
    let read_back = ss::read_tuf_seed();
    let live_ok = matches!(
        (&first, &read_back),
        (Ok((_, s1)), Ok((_, s2, back, 2))) if s1 == s2 && back[..2] == recs[..2]
    );
    // 5 第二次写：seq 严格 +1
    let second = ss::write_tuf_seed(&recs[..1]);
    let seq_monotonic = matches!(
        (&first, &second),
        (Ok((_, s1)), Ok((_, s2))) if *s2 == s1.wrapping_add(1)
    );
    // 6 还原：把进来时那条 KIND_BOOT 写回去（不是「抹掉就算干净」——
    //   boot_guard 的启动计数是产品状态，用例无权销毁它）
    let _ = ss::wipe();
    let restored = match saved {
        Some((_, _, st)) => ss::write(ss::KIND_BOOT, &st).is_ok()
            && matches!(ss::read(ss::KIND_BOOT), Ok((_, _, back)) if back == st),
        None => ss::read(ss::KIND_BOOT).is_err(),
    };
    let cleaned = restored;

    crate::log_info!(
        "tuf-seed: 往返={} 超限拒={} 空表={} 种类拒={} version超限拒={} 跨语言={} 现场={} seq单调={} 还原={}",
        round_trip, too_many, empty_ok, wrong_kind, version_too_large, cross_lang, live_ok, seq_monotonic, cleaned
    );
    let ok = pure && live_ok && seq_monotonic && cleaned;
    if !ok {
        crate::log_fatal!(
            "tuf-seed: 判据不成立 纯={} 现场={} seq单调={} 还原={}",
            pure, live_ok, seq_monotonic, cleaned
        );
    }
    ok
}
ktest!(KT_TUF_SEED_STORE, t_tuf_seed_store);
/// **ADR-342 补记 5 的负样本**：seed 专属槽不会被 boot_guard 的轮转写入挤掉。
///
/// 修之前：8 个槽全参与轮转，写 8 次 KIND_BOOT 必然落在 seed 那一槽，
/// `read_tuf_seed()` 返回 `NoValidSlot`（实测在真镜像上撞过）。
/// 修之后：轮转游标跳过 `TUF_SEED_SLOT`，seed 记录必须活下来。
///
/// 判据：
/// 1 写一条 seed 记录到专属槽；
/// 2 连续写 `N_SLOTS` 条 KIND_BOOT（足够绕满原来的环）；
/// 3 seed 记录仍读得到，且内容一致、**槽号仍是专属槽**；
/// 4 专属槽的 raw header 仍是 KIND_TUF_SEED（不是被 KIND_BOOT 覆盖）；
/// 5 还原启动记录。
fn t_tuf_seed_not_evicted() -> bool {
    use state_store as ss;
    // 先存后动盘（与 t_tuf_seed_store 同一约定）
    let saved = ss::read(ss::KIND_BOOT).ok();
    let _ = ss::wipe();

    let recs = [ss::TufSeedRecord { role: 2, version: 7 }];
    let wrote = ss::write_tuf_seed(&recs).expect("写 seed 记录");
    let (seed_slot, _) = wrote;
    let slot_ok = seed_slot == ss::TUF_SEED_SLOT;

    // 连续写 N_SLOTS 条 KIND_BOOT —— 修之前这会覆盖 seed 槽
    let st = ss::BootState { failed_boots: 1, ..Default::default() };
    for _ in 0..ss::N_SLOTS {
        let _ = ss::write(ss::KIND_BOOT, &st);
    }

    // seed 记录必须还在
    let survived = match ss::read_tuf_seed() {
        Ok((slot, _, back, n)) => slot == ss::TUF_SEED_SLOT && n == 1 && back[0] == recs[0],
        Err(_) => false,
    };
    // raw header 仍是 KIND_TUF_SEED（不是 KIND_BOOT）
    let header_ok = match ss::read_body(ss::TUF_SEED_SLOT) {
        Ok(buf) => matches!(ss::decode(ss::TUF_SEED_SLOT, &buf), Ok((k, _, _)) if k == ss::KIND_TUF_SEED),
        Err(_) => false,
    };

    // 还原
    let _ = ss::wipe();
    let restored = match saved {
        Some((_, _, s)) => ss::write(ss::KIND_BOOT, &s).is_ok()
            && matches!(ss::read(ss::KIND_BOOT), Ok((_, _, back)) if back == s),
        None => ss::read(ss::KIND_BOOT).is_err(),
    };

    crate::log_info!(
        "tuf-evict: 专属槽={} 槽号对={} 写{}次后存活={} 头未变={} 还原={}",
        seed_slot, slot_ok, ss::N_SLOTS, survived, header_ok, restored
    );
    let ok = slot_ok && survived && header_ok && restored;
    if !ok {
        crate::log_fatal!("tuf-evict: 判据不成立 槽号={} 存活={} 头={} 还原={}", slot_ok, survived, header_ok, restored);
    }
    ok
}
ktest!(KT_TUF_SEED_NOT_EVICTED, t_tuf_seed_not_evicted);
/// ADR-884：裸状态窗口纯判据与状态宿主三态绑定（不发真实状态 I/O，测后恢复原绑定）。
fn t_state_host_window_binding() -> bool {
    use crate::filesystem::gpt::state_window_free as wf;
    let mut ok = true;
    // first_usable=34, last_usable=9990；窗口 [100, 108)
    if !wf(34, 9990, 100, 8, false)
        || wf(34, 9990, 30, 8, false)
        || !wf(34, 9990, 9983, 8, false)
        || wf(34, 9990, 9984, 8, false)
        || wf(34, 9990, 100, 8, true)
        || wf(34, 9990, 100, 0, false)
        || wf(34, 9990, u64::MAX - 3, 8, false)
    {
        crate::log_fatal!("state-window: 纯判据格不符");
        ok = false;
    }
    let old = state_store::binding();
    state_store::bind_host(2);
    if state_store::binding() != (1, 2) {
        ok = false;
    }
    state_store::disable_host();
    // 禁用态下 read/write 必须在发起 AHCI I/O 前返回 NoValidSlot（非 Io）
    if !matches!(state_store::read(state_store::KIND_BOOT), Err(state_store::StoreError::NoValidSlot)) {
        crate::log_fatal!("state-window: disable_host 后 read 未返回 NoValidSlot");
        ok = false;
    }
    if !matches!(state_store::write(state_store::KIND_BOOT, &state_store::BootState::default()), Err(state_store::StoreError::NoValidSlot)) {
        crate::log_fatal!("state-window: disable_host 后 write 未返回 NoValidSlot");
        ok = false;
    }
    state_store::restore_binding(old.0, old.1);
    if state_store::binding() != old {
        ok = false;
    }
    // 真实环境选口器：若找到了宿主，该口必须确为含 ESP 的 GPT 盘
    if let Some(p) = crate::filesystem::gpt::find_state_host_port(&[0], state_store::STATE_START_LBA, 8) {
        if crate::ahci::state(p) != crate::ahci::State::Running {
            ok = false;
        }
    }
    crate::log_info!("state-host-window: 纯判据与三态绑定 ok={}", ok);
    ok
}
ktest!(KT_STATE_HOST_WINDOW_BINDING, t_state_host_window_binding);
