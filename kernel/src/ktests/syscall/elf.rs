//! ELF 容器解析、装载与运行用例（T0.1 纯搬移）。

use crate::arch::x86_64::{apic, trap};
use crate::{acpi, elf, mm, sched, tsc, user};
use crate::ktests::common::{HELLO_ELF, P7_CALLS};
use crate::ktest;
use crate::scratch::Scratch;

/// 用例的可变副本缓冲。**这里不能用 `Vec`**：本内核的分配器上限是
/// `heap::LARGE_MAX = 2048` 字节（`t_heap_rejects_oversize` 验的就是这条），
/// 而真产物有 18 KB —— 本用例第一版写的是 `HELLO_ELF.to_vec()`，
/// 第一次分配就走 `handle_alloc_error`，整机构成 39：
/// `kernel panic at /rustc/.../library/alloc/src/alloc.rs`。
/// 这条不是测试的小修补，它是 M4-2 的一条硬约束：**加载器不许按段大小分配内存**，
/// 只能从文件缓冲区流式取字节（已记 BACKLOG）。
const ELF_SCRATCH: usize = 32 * 1024;
/// ADR-760 第二十六片：原来是 `ElfScratch(UnsafeCell<..>)` + `unsafe impl Sync` +
/// 一句"不同时存在两份可变引用"。换成 `Scratch` 之后那句约定由 `with` 的独占保证。
static ELF_BUF: Scratch<[u8; ELF_SCRATCH]> = Scratch::new([0u8; ELF_SCRATCH]);

/// 把夹具拷进静态缓冲，交出一个**只在这次调用内活着**的可变切片。
/// 返回 `None` = 缓冲不够大。那是一种"用例自己失效"的状态，必须逐条算失败，
/// 绝不能让"跳过这条负样本"读成"这条负样本通过了"。
fn with_elf_copy<R>(f: impl FnOnce(&mut [u8]) -> R) -> Option<R> {
    let n = HELLO_ELF.len();
    if n > ELF_SCRATCH {
        return None;
    }
    // `with` 的返回值就是 `Option<R>`，与原来的签名一致；`None` 两义合并成一种
    // （缓冲不够大 / 已被占用），调用方本来就把它当"这条用例自己失效"。
    ELF_BUF.with(|buf| {
        buf[..n].copy_from_slice(HELLO_ELF);
        f(&mut buf[..n])
    })
}

fn put16(v: &mut [u8], at: usize, x: u16) {
    v[at..at + 2].copy_from_slice(&x.to_le_bytes());
}
fn put32(v: &mut [u8], at: usize, x: u32) {
    v[at..at + 4].copy_from_slice(&x.to_le_bytes());
}
fn put64(v: &mut [u8], at: usize, x: u64) {
    v[at..at + 8].copy_from_slice(&x.to_le_bytes());
}
fn get16(v: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([v[at], v[at + 1]])
}
fn get64(v: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&v[at..at + 8]);
    u64::from_le_bytes(a)
}

/// 一条负样本必须命中**它自己那一格**错误码。
///
/// 只要求"解析失败"的话，任何一条提前生效的检查都能让其余的门看起来像在工作——
/// 这正是 §12.4.1 规则 3 要防的那种绿。所以这里比对具体变体，
/// 并把没命中的那条单独打一行（`want`/`got` 两边都给名字，不给数字）。
fn rejects(name: &str, want: elf::ElfError, mutate: impl FnOnce(&mut [u8]), ok: &mut usize, bad: &mut usize) {
    let Some(r) = with_elf_copy(|v| {
        mutate(v);
        elf::parse(v)
    }) else {
        *bad += 1;
        crate::log_fatal!(
            "elf 负样本 {name}: 夹具 {}B 超出用例缓冲 {ELF_SCRATCH}B（本条没跑成，不算通过）",
            HELLO_ELF.len()
        );
        return;
    };
    match r {
        Err(got) if got == want => *ok += 1,
        Err(got) => {
            *bad += 1;
            crate::log_fatal!(
                "elf 负样本 {name}: 期望 {} 实际 {}",
                elf::describe(want),
                elf::describe(got)
            );
        }
        Ok(_) => {
            *bad += 1;
            crate::log_fatal!("elf 负样本 {name}: 期望被拒绝（{}）但通过了", elf::describe(want));
        }
    }
}

/// M4-2 第一段：ELF64 程序头解析。判据两层——正样本收下真产物，
/// 二十来条负样本每条各命中一格拒绝理由。
fn t_elf_container() -> bool {
    // 头部字段**直接从夹具读**：`elf::parse` 不改动输入，只有负样本需要副本
    // （而副本走静态缓冲，理由见 `ELF_SCRATCH` 那段——一次 `to_vec()` 就是把整机打到 39）。
    let h: &[u8] = HELLO_ELF;
    if h.len() > ELF_SCRATCH {
        crate::log_fatal!("elf: 夹具 {}B 超出用例缓冲 {ELF_SCRATCH}B", h.len());
        return false;
    }
    let phoff = get64(h, 32) as usize;
    let phent = get16(h, 54) as usize;
    let phnum = get16(h, 56) as usize;
    if phent < 56 || phnum < 2 {
        crate::log_fatal!("elf: 夹具本身不像预期（phent={} phnum={}）", phent, phnum);
        return false;
    }
    // ELF64 的程序头是定长 56 字节，字段偏移写在一处，下面十几条负样本共用
    let (i_type, i_flags, i_off, i_vaddr, i_filesz, i_memsz, i_align) = (0usize, 4, 8, 16, 32, 40, 48);

    let p = match elf::parse(h) {
        Ok(p) => p,
        Err(e) => {
            crate::log_fatal!("elf: 真产物被拒绝 —— {}", elf::describe(e));
            return false;
        }
    };
    // **正样本的不变量**。不写死地址与长度：那些随 `user/hello` 的改动而变，
    // 写死会让"改了用户程序"与"解析器坏了"读起来是同一件事。
    let segs = p.segments();
    let entry_in_text = segs.iter().any(|s| s.contains_va(p.entry) && s.executable && s.readable);
    let congruent = segs
        .iter()
        .all(|s| s.vaddr % mm::PAGE as u64 == s.offset % mm::PAGE as u64);
    let wx = segs.iter().all(|s| !(s.writable && s.executable));
    let user_half = segs.iter().all(|s| s.vaddr < elf::USER_VA_TOP);
    let no_overlap = segs.windows(2).all(|w| w[0].va_end() <= w[1].vaddr);
    crate::log_info!(
        "elf: fixture={}B entry={:#x} phnum={} load={} segs={}",
        h.len(),
        p.entry,
        p.phnum,
        p.n,
        segs.len()
    );
    for s in segs {
        crate::log_info!(
            "elf:   seg off={:#x} va={:#x} fsz={:#x} msz={:#x} {}{}{} pages={}",
            s.offset,
            s.vaddr,
            s.filesz,
            s.memsz,
            if s.readable { 'r' } else { '-' },
            if s.writable { 'w' } else { '-' },
            if s.executable { 'x' } else { '-' },
            s.pages().unwrap_or(0)
        );
    }
    if !(entry_in_text && congruent && wx && user_half && no_overlap && p.n >= 1) {
        crate::log_fatal!(
            "elf: 正样本不变量不成立 entry_in_text={} congruent={} wx={} user_half={} no_overlap={}",
            entry_in_text,
            congruent,
            wx,
            user_half,
            no_overlap
        );
        return false;
    }

    let mut ok = 0usize;
    let mut bad = 0usize;
    // ---- 头部字段：每改一处，必须命中对应那一格
    // "太短"这条不用副本：`parse` 不改输入，直接把夹具的前 63 个字节给它就行
    match elf::parse(&h[..63]) {
        Err(elf::ElfError::TooShort) => ok += 1,
        Err(other) => {
            bad += 1;
            crate::log_fatal!(
                "elf 负样本 太短: 期望 {} 实际 {}",
                elf::describe(elf::ElfError::TooShort),
                elf::describe(other)
            );
        }
        Ok(_) => {
            bad += 1;
            crate::log_fatal!("elf 负样本 太短: 期望被拒绝（截断成 63 字节）但它通过了");
        }
    }
    rejects("魔数", elf::ElfError::BadMagic, |v| v[1] = b'X', &mut ok, &mut bad);
    rejects("非 64 位", elf::ElfError::Not64Bit, |v| v[4] = 1, &mut ok, &mut bad);
    rejects("大端", elf::ElfError::NotLittleEndian, |v| v[5] = 2, &mut ok, &mut bad);
    rejects("ident 版本", elf::ElfError::BadVersion, |v| v[6] = 0, &mut ok, &mut bad);
    rejects("e_version", elf::ElfError::BadVersion, |v| put32(v, 20, 2), &mut ok, &mut bad);
    rejects(
        "不是 x86-64",
        elf::ElfError::WrongMachine,
        |v| put16(v, 18, 0x28),
        &mut ok,
        &mut bad,
    );
    rejects(
        "ET_DYN",
        elf::ElfError::RelocationUnsupported,
        |v| put16(v, 16, 3),
        &mut ok,
        &mut bad,
    );
    rejects(
        "ET_REL",
        elf::ElfError::NotExecutableImage,
        |v| put16(v, 16, 1),
        &mut ok,
        &mut bad,
    );
    rejects(
        "每项过小",
        elf::ElfError::BadPhEntSize,
        |v| put16(v, 54, 48),
        &mut ok,
        &mut bad,
    );
    rejects(
        "表越界",
        elf::ElfError::PhdrsOutOfBounds,
        |v| put16(v, 56, 0xffff),
        &mut ok,
        &mut bad,
    );

    // ---- 段级：拿夹具里真实存在的前两段来改
    let s0 = phoff;
    let s1 = phoff + phent;
    let va0 = get64(h, s0 + i_vaddr);
    let va1 = get64(h, s1 + i_vaddr);
    let fsz0 = get64(h, s0 + i_filesz);
    let off1 = get64(h, s1 + i_off);
    rejects(
        "align 不是 2 的幂",
        elf::ElfError::BadAlignment,
        |v| put64(v, s0 + i_align, 0x3000),
        &mut ok,
        &mut bad,
    );
    rejects(
        "W+X",
        elf::ElfError::WxViolation,
        |v| put32(v, s0 + i_flags, 4 | 2 | 1),
        &mut ok,
        &mut bad,
    );
    rejects(
        "装进内核地址",
        elf::ElfError::NotUserRange,
        |v| put64(v, s0 + i_vaddr, 0xffff_ffff_8000_0000),
        &mut ok,
        &mut bad,
    );
    rejects(
        "文件区间越界",
        elf::ElfError::SegmentOutOfBounds,
        |v| put64(v, s0 + i_filesz, fsz0 + 0x400_0000),
        &mut ok,
        &mut bad,
    );
    rejects(
        "memsz<filesz",
        elf::ElfError::SegmentOutOfBounds,
        |v| put64(v, s1 + i_memsz, 4),
        &mut ok,
        &mut bad,
    );
    rejects(
        "vaddr/offset 不同余",
        elf::ElfError::MisalignedSegment,
        |v| put64(v, s1 + i_off, off1 + 1),
        &mut ok,
        &mut bad,
    );
    rejects(
        "两段重叠",
        elf::ElfError::OverlappingSegments,
        |v| put64(v, s1 + i_vaddr, va0),
        &mut ok,
        &mut bad,
    );
    rejects(
        "没有可加载段",
        elf::ElfError::NoLoadSegment,
        |v| {
            for i in 0..phnum {
                put32(v, phoff + i * phent + i_type, 2); // 全改成 PT_DYNAMIC
            }
        },
        &mut ok,
        &mut bad,
    );
    rejects(
        "入口不可执行",
        elf::ElfError::EntryNotExecutable,
        |v| put64(v, 24, va1),
        &mut ok,
        &mut bad,
    );
    // 0x401000 落在两个段之间的**空洞**里：段的范围是 [0x400000,+0x53) 与 [0x402000,+0x1000)。
    // （第一次写的是 0x400000，那正好是段首、也就是合法入口——负样本自己写错时
    //  报的是"解析器放过了坏容器"，那条红是它的证据，不是解析器的。）
    rejects(
        "入口不在任何段里",
        elf::ElfError::EntryNotLoaded,
        |v| put64(v, 24, 0x40_1000),
        &mut ok,
        &mut bad,
    );

    // ---- 段数上限：把 phnum 扩到 9，多出来的项写成"零长度、互不重叠、只读"，
    // 让它们都通过前面每一道门，最后必须撞在 TooManySegments 上。
    // 这是唯一能证明"上限真在起作用"而不是装饰的负样本。
    let base_off = get64(h, s0 + i_off);
    rejects(
        "段数超上限",
        elf::ElfError::TooManySegments,
        |v| {
            put16(v, 56, 9);
            for i in phnum..9 {
                let at = phoff + i * phent;
                put32(v, at + i_type, 1);
                put32(v, at + i_flags, 4);
                put64(v, at + i_off, base_off);
                put64(v, at + i_vaddr, 0x800_0000 + (i as u64) * mm::PAGE as u64 * 64);
                put64(v, at + i_filesz, 0);
                put64(v, at + i_memsz, 0);
                put64(v, at + i_align, mm::PAGE as u64);
            }
        },
        &mut ok,
        &mut bad,
    );

    crate::log_info!("elf: 负样本 命中={} 未命中={}（未命中的每条已单独报）", ok, bad);
    bad == 0 && ok >= 21
}
ktest!(KT_ELF, t_elf_container);

/// §215 **零串口步骤探针**：run-555/558 停在 `elfload:` magic 日志之后的逐字相同位置，
/// 那不是随机停点。这里只写静态量、**不往串口加行**（§200 实测串口诊断会把现象压掉），
/// 挂死时由宿主机 QMP 读回。槽位：0=最后步骤号 1=进入 t_elf_load_run 次数
/// 2=进入 t_two_containers 次数 3=离开 t_elf_load_run 次数。
/// 步骤号：1=elf_load 入口 4=magic 日志之后/read_at 之前 5=read_at 之后 9=elf_load 返回
///          20=two_containers 入口 29=two_containers 返回
static ELF_PROBE: [core::sync::atomic::AtomicU64; 4] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 4];

/// §216：`t_fat32_exec` 的步骤探针。**定义放在未门控的 elf.rs**，因为 `ktests::fs` 整个模块
/// 被 `fat32-probe` 门控 ⇒ 定义放那边会让默认构建里符号不存在，宿主机仪器会"符号找不到 ⇒ 整段不读"。
/// 槽0=最后步骤号 1=进入次数。步骤：30=授予容器日志后 31=身份查到 33=timer_start 后
/// 34=进 wait_for_boot_task 前 35=wait 返回后 36=timer_stop 后
#[used]
pub(crate) static FAT32_PROBE: [core::sync::atomic::AtomicU64; 2] =
    [const { core::sync::atomic::AtomicU64::new(0) }; 2];

pub(crate) fn fmark(step: u64) {
    FAT32_PROBE[0].store(step, core::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn fat32_probe_enter() {
    FAT32_PROBE[1].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
}

fn mark(step: u64) {
    ELF_PROBE[0].store(step, core::sync::atomic::Ordering::Relaxed);
}

fn t_elf_load_run() -> bool {
    mark(1);
    ELF_PROBE[1].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    let Some(s) = acpi::summary() else { return false };
    let Some(m) = s.madt else { return false };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("elfload: APIC 起不来，跑不了时间片");
        return false;
    }
    let h = HELLO_ELF;
    let loaded = match user::load(h) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("elfload: 加载失败 —— {}", user::describe_load(e));
            return false;
        }
    };
    crate::log_info!(
        "elfload: segs={} pages={} entry={:#x} data={:#x} stack_top={:#x}",
        loaded.segs,
        loaded.pages,
        loaded.entry,
        loaded.data_va,
        loaded.stack_top
    );
    // **生效位**（ADR-026 的判据落点）：入口那一页必须 user+可执行+不可写，
    // 可写段必须 user+可写+不可执行。这里读的是整条页表链相与/相或之后的结果，
    // 不是加载器"打算给什么"。
    let code_eff = mm::effective_flags(loaded.entry);
    let data_eff = mm::effective_flags(loaded.data_va);
    let eff_ok = code_eff.is_some_and(|f| f.user && f.executable && !f.writable)
        && data_eff.is_some_and(|f| f.user && f.writable && !f.executable);
    // 加载器给的三个权限分支里，`USER_R`（`r--` 那条）**不在上面两条里**。
    // 它由程序自己的第四个槽证明（见 user/hello 的 OFF_RODATA 注释）：
    // 分支没有证据 = 写好了却没人走过的代码。
    crate::log_info!(
        "elfload: eff code={:?} data={:?}",
        code_eff,
        data_eff
    );
    if !eff_ok {
        crate::log_fatal!("elfload: 生效位不对（见上一行）");
        return false;
    }

    sched::init_boot_task();
    sched::start_workers();
    user::clear_counters();
    // 装载产物（代码/数据/用户栈）连同 `spawn_user` 自己加的内核栈一起归这个任务
    let t = match sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("elfload: spawn_user 失败 {:?}", e);
            return false;
        }
    };
    // §199：收尾按原样放回（与 t_handle_reap 同一律）。本用例需要表走，所以照样开；
    // 旧写法无条件 stop，把表停给了后面所有用例（第二终端的前置条件，BACKLOG §198/§199）。
    // **§199：入口状态用硬件门问，不靠"开中断窗口探测"（2026-12-04 修）**
    //
    // 旧写法是 `wait_ticks(ticks(), 2, window_cycles(2)).ticks >= 2` ——
    // 那是**用开中断窗口去探测**，而 `apic.rs:442-443` 的注释早就写着为什么不能这样：
    // 「只看硬件门，不用开中断窗口探测，避免探测本身把别的任务切上来后，
    //   停掉的 PIT 再也没有周期 tick 把原上下文切回。」
    //
    // 实测（`run-21775` / `run-21772`）：HANG 率约 1/3~1/2，停点正是这里。
    // 机理：进来时计时器已停（上一用例 stop 的）⇒ PIT 不再产生 tick；
    // `with_interrupts` 把 IF 打开 ⇒ 已 Runnable 的用户任务或别的中断把 BSP 切走；
    // **没有 tick 能把它切回来** ⇒ 这个 ktest 永远不返回 ⇒ 判定级 HANG(120s)。
    // 这也解释了"同一份 ELF 一次红一次挂"：那是竞态，不是确定性错误。
    //
    // 修法与注释的意图一致：先问门，门开着才去等 tick。
    let timer_was_running = apic::timer_running();
    // **门关着就必须由本用例把它打开**（照 `common.rs:115-121` 的形状）。
    //
    // 为什么不能只"查到门关着就跳过等待"：下面那段 `with_interrupts` 窗口里
    // 要等 `served` 到量、要等 `wait_for_boot_task` 把启动上下文还回来 ——
    // **两者都要靠 tick 推调度器**。没有 tick，用户任务根本没有被换上的机会，
    // 启动上下文也永远回不来 ⇒ 窗口里空转到预算耗尽，而用户任务一直占着 CPU。
    // 实测 `vfix-6`（`run-21790`）就停在这里：容量行打完之后再无输出。
    //
    // 这与入口那个坑是**同一个前提**（计时器停着 + 开了中断窗口）的两个落点：
    // 入口那处是"用开中断窗口去探测门"，这处是"门关着却在窗口里等 tick"。
    if !timer_was_running {
        if crate::clock::current().is_none() {
            crate::calibrate_clock_once();
        }
        apic::timer_start().ok();
    }
    // **容量的证人**（M4 欠账第一条的落点）：一个任务名下的映射条数。
    // 按段切块之前它是"页数 + 2"（这份夹具 5 页 ⇒ 7 条）；现在每段按"剩余页数的二进制位数"
    // 切块 ⇒ 同一份夹具 6 条（串口上那行 `收尾回收 released=6` 是第二台仪器）。
    // 判的是**余量**而不是"等于 6"：等于 6 只是这一版夹具的快照，改夹具就会红，
    // 而那种红不代表容量坏了。真正要挡的是"再加一段就撞 `MAX_OWNED`，
    // 而失败长得像 `MmError::Unsupported` 而不是像容量到了头"。
    let owned_now = sched::owned_of(t);
    let headroom = sched::MAX_OWNED.saturating_sub(owned_now);
    crate::log_info!(
        "elfload: 容量 owned={} 上限={} 镜像页数={} 余量={}",
        owned_now,
        sched::MAX_OWNED,
        loaded.pages,
        headroom
    );
    if headroom < 2 {
        crate::log_fatal!("elfload: 容量余量不足 2 条映射（要么改 `MAX_OWNED`，要么把夹具收小）");
    }
    // 程序第一件事就是把魔数写进它自己的数据页，所以"魔数到位"就是"跑到第 X 行"的证人。
    // 超时用周期数上限而不是"等多久"：这台机器上 TSC 非 invariant（§12.4.1 规则 2），
    // 只保证有界，不承诺毫秒。
    let mut rounds = 0u64;
    // `P7_CALLS` = 夹具这一版会打的调用总数（1 次 ping + 29 次归因 ping + add + unknown）。
    // 等的是"打完"而不是"开始打了"：窗口收得太早，第五个槽（loops）还没被写，
    // 读回来不是 29 就是判据红——那条红是真的，但原因在用例的等待条件，不在被测代码。

    // **读用户页必须发生在窗口之外**。SMAP 窗口的约束是"开着 AC 的那几行里不许有中断"
    // （`user.rs::read_slot` 的注释），而 `with_interrupts` 内 IF=1 —— 所以在窗口里轮询
    // 魔数是错的（第一版就是这么写的，那条 SAFETY 注释本身也不成立）。
    // 正确的形状：窗口内只做"让任务跑起来 + 看内核自己的计数器"，关掉之后才碰用户页。
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        // 共享 KVM 宿主可能把 vCPU 暂停数秒（run #187 实测 6.76e9 周期 ≈ 2.8 s）；
        // 10 秒按已标定频率折算，不再用固定 200M 周期（≈60 ms）。
        let deadline = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
        // `served` 是内核 .data 里的原子量，读它不需要 SMAP 窗口
        while user::served() < P7_CALLS && tsc::now().wrapping_sub(t0) < deadline {
            rounds += 1;
            tsc::spin(20_000);
        }
        // 程序在第三次调用之后还要读一次 .rodata 再写第四个槽，给一小段落地时间；
        // 它写完就停在 `hlt`，所以下面 `wait_for_boot_task` 一定会把 CPU 还回来。
        tsc::spin(2_000_000);
        if !sched::wait_for_boot_task(deadline) {
            crate::log_fatal!("elfload: 窗口收不了场（启动上下文没回到 CPU）");
        }
    });
    let magic = user::read_at(loaded.data_va);
    // 偏移 8/16/24/32 是夹具的约定（`user/hello` 的 `OFF_*`）。它们不是内核读出来的，
    // 但**魔数在偏移 0 到位**证明了这一页就是那个结构、且程序的写入落在这里；
    // 值本身对不对则由下面四条各判一格（往返、参数、错误码、只读段可读）。
    let ping = user::read_at(loaded.data_va + 8);
    let add = user::read_at(loaded.data_va + 16);
    let unk = user::read_at(loaded.data_va + 24);
    let rod = user::read_at(loaded.data_va + 32);
    let served = user::served();
    let state = sched::state_of(t);
    // 第二台仪器：这个任务被换上来过几次（`runs`）。如果冷样本数 == 换入次数，
    // 说明"冷"发生在**每次重新进入之后的第一次调用**，而不是发生在入口指令本身；
    // 如果冷样本只有 1 次而 runs 远大于 1，那才是"一次性预热"。
    // 这两个数是独立计数的（一个来自 P7 的门槛分类，一个来自 run queue 的换入计数）。
    let runs = sched::runs_of(t);
    // **P7 的样本数必须等于内核服务过的调用数**：一张表按"进了出口记账"计数，
    // 另一张按"分发器被调到"计数，两者不等就说明有一类向量绕过了记账（或记了两次）。
    // 这条同时是 P5 干净的反证：把系统调用错并进 P5 的那版实现里，
    // `timer 判据` 的两台仪器差 3（= 这 3 次调用），现在它们各自对得上。
    let sc = trap::stats_syscall_of(crate::arch::x86_64::cpu::BSP_SLOT);
    crate::log_info!(
        "elfload: magic={:?} ping={:?} add={:?} unk={:?} rodata={:?} served={} unknown_nr={} rounds={} runs={} state={:?} guard_unmapped={}",
        magic,
        ping,
        add,
        unk,
        rod,
        served,
        user::unknown_nr(),
        rounds,
        runs,
        state,
        !mm::is_mapped(loaded.stack_top - mm::PAGE as u64 - 8)
    );
    mark(4);
    // 2026-12-12：`loops` 这格是用户程序最后写的，而 `served` 是内核在派发入口记的——两个计数器不同步。
    // 实测（run-24528，同 ELF 091abd148165）：served=32（该跑的调用都跑完了）但 loops=Some(0)——
    // 即「内核读的那一瞬间，那个字还没落地」。它不是计数错，是读的时机太早。
    // 修法：给它一个有界的重读窗口（不是无限等——真死了还要能判红）。
    let mut loops = user::read_at(loaded.data_va + 40);
    let mut settle = 0u32;
    // 修复⑳（2026-12-18，run 50266528389）：`served` 在最后一次 syscall 入口就 +1，而用户态
    // 的 `SLOTS.loops.store(28)` 要等 iretq 回 ring3 才执行；负载宿主上恰在最后一次 syscall
    // 返回后被 tick 换走，旧写法只关中断空转 2M 周期（≈0.7ms，短于 tick 周期），等不到落笔。
    // 改为开中断等满调度窗口：timer 仍开着，tick 会把用户任务换上来写槽，再换回启动上下文。
    while loops == Some(0) && settle < 8 {
        apic::with_interrupts(|| {
            let t0 = tsc::now();
            while tsc::now().wrapping_sub(t0) < crate::clock::window_cycles(2) {
                tsc::spin(20_000);
            }
        });
        loops = user::read_at(loaded.data_va + 40);
        settle += 1;
    }
    if !timer_was_running {
        apic::timer_stop().ok();
    }
    mark(5);
    // **P7 归因**：`first` = 这个 CPU 第一次被记账的代价，`min` = 同一条路径
    // 连续 30 多次调用里最小的那一次。两者之比就是"冷启动"与"结构成本"的分界读数。
    // 这里刻意只报比值不报结论：判据要能分辨，但"为什么"要另做一次实验才能写。
    let ratio = if sc.min_cycles > 0 {
        sc.first_cycles / sc.min_cycles
    } else {
        0
    };
    crate::log_info!(
        "elfload: p7 samples={} lead={:?} min={} mean={} max={} first/min={} cold(>={}周期)={} runs={} loops={:?} (served={}) p5_last_vec={:#x}",
        sc.faults,
        trap::p7_lead(),
        sc.min_cycles,
        sc.mean_cycles,
        sc.max_cycles,
        ratio,
        trap::P7_COLD_CYCLES,
        sc.cold_samples,
        runs,
        loops,
        served,
        trap::p5_last_vec()
    );
    // 栈的 guard：栈页下面那一页必须没映射（这条与 `init()` 的形状同源）。
    // `stack_top` 在栈页内，`- PAGE` 落到 guard 页；`- 8` 是因为栈顶留了 16 字节。
    let guard_ok = !mm::is_mapped(loaded.stack_top - mm::PAGE as u64 - 8);
    // **尺子必须能分辨**（§12.4.1 规则 3）：`ImageInDynamicRegion` 没人走就是装饰。
    // 做法：把夹具第一条可执行 PT_LOAD 连同 `e_entry` 一起向上平移 1 MiB，让它跨过
    // `USER_MMAP_BASE` 那条线。两个坑都踩过才写在这儿：①只动段不动 `e_entry` 会先在
    // `EntryNotLoaded` 上失败，那条证人不是这一格；②程序头偏移要照 `elf.rs` 那张表
    // （`p_vaddr` 在 +16，不是 +0x20——那是 `p_filesz`，凭记忆写会命中 `SegmentOutOfBounds`）。
    // 教训本身是 ADR-026"按架构偏移声明字段"在防的事。详见 BACKLOG ⑪。
    let mut partition_reject = false;
    if let Some(r) = with_elf_copy(|v| {
        let phoff = get64(v, 0x20) as usize;
        let phentsize = get16(v, 0x36) as usize;
        let phnum = get16(v, 0x38) as usize;
        let mut vaddr_at = 0usize;
        for i in 0..phnum {
            let base = phoff + i * phentsize;
            let ty = u32::from_le_bytes([v[base], v[base + 1], v[base + 2], v[base + 3]]);
            let flags = u32::from_le_bytes([
                v[base + 4],
                v[base + 5],
                v[base + 6],
                v[base + 7],
            ]);
            if ty == 1 && flags & 4 != 0 {
                vaddr_at = base + 16;
                break;
            }
        }
        if vaddr_at == 0 {
            crate::log_fatal!("elfload: 分区负样本找不到可执行的 PT_LOAD（本条没跑成，不算通过）");
            return false;
        }
        let shift = 0x0010_0000u64;
        put64(v, 0x18, get64(v, 0x18) + shift);
        put64(v, vaddr_at, get64(v, vaddr_at) + shift);
        match user::load(v) {
            Err(user::LoadError::ImageInDynamicRegion { va, end }) => {
                crate::log_info!(
                    "elfload: 分区负样本按预期被拒 va={va:#x} end={end:#x}（分界={:#x}）",
                    mm::USER_MMAP_BASE
                );
                true
            }
            Err(e) => {
                crate::log_fatal!("elfload: 分区负样本命中了别的拒绝码 —— {}", user::describe_load(e));
                false
            }
            Ok(_) => {
                crate::log_fatal!("elfload: 分区负样本**装上了**（分区规则没生效）");
                false
            }
        }
    }) {
        partition_reject = r;
    }
    let roundtrip_ok = loops == Some(28)
        && magic == Some(0xa5a5_5a5a_1234_5678)
        && ping.is_some_and(|v| v >= 1)
        && add == Some(0x2a + 0x12)
        && unk == Some(user::E_INVALID)
        && rod == Some(0xa7)
        && served >= P7_CALLS
        && user::unknown_nr() >= 1
        && guard_ok
        && headroom >= 2
        && partition_reject
        && sc.faults >= served;
    if !roundtrip_ok {
        crate::log_fatal!("elfload: 判据不成立（上面一行是全部读数）");
    }
    // 收尾：本用例只验"装得上、跑得通"，资源要还回去——夹具的 VA 是容器定死的
    // （`ET_EXEC` 搬不动），留着就会让后面任何一次 `user::load` 撞 `VaTaken`。
    // 这一句同时也是 `terminate_task` 的第二个使用点：它必须能在"任务不在 CPU 上"时
    // 就地回收，而不需要等一次 tick。
    if sched::terminate_task(t) {
        crate::log_info!("elfload: 收尾回收 slots={} released={}", mm::reservation_count(), sched::reap_released());
    }
    roundtrip_ok
}
ktest!(KT_ELF_LOAD, t_elf_load_run);
// ---- ADR-075（W3 P5a）第二个用户产物：真在 ring3 打 12/13/14 ----
//
// 与 `t_elf_load_run` 的分工：那条证"容器 → 页表 → ring3"这段路（用 hello），
// 这条证**用户态自己调 VMO 三个号并读回映射**（用 probe）。两份容器基址错开
// （hello 0x100000000 / probe 0x100080000，都在加载器窗口里），所以可以共存。
// 八格：①魔数到位 ②ABI 的 F_VMO 位 ③12 的句柄形状 ④13 的字节数 ⑤14 的 VA 落在动态区
// ⑥探针自己读回一致 ⑦生效位是第二台仪器 ⑧收场之后句柄/VMO/帧/VA 全回基线。
// 变异：M10 探针不打 14 ⇒ ⑤⑥⑦红；M11 内核不回填/不映射 ⇒ ⑥红；
// M12 新包的 unsafe 不登记 ⇒ check-unsafe 红（这条同时补 P5-0 留下的那一半证人）。

/// 与 `user/probe/src/main.rs` 独立声明的同一组常量（两侧各写一遍，靠读回对账）。
#[cfg(feature = "handles")]
const PROBE_MAGIC: u64 = 0xa5a5_5a5a_8765_4321;
#[cfg(feature = "handles")]
const PROBE_OFF_ABI: u64 = 8;
#[cfg(feature = "handles")]
const PROBE_OFF_HANDLE: u64 = 16;
#[cfg(feature = "handles")]
const PROBE_OFF_WRITTEN: u64 = 24;
#[cfg(feature = "handles")]
const PROBE_OFF_MAP_VA: u64 = 32;
#[cfg(feature = "handles")]
const PROBE_OFF_READBACK: u64 = 40;
#[cfg(feature = "handles")]
const PROBE_OFF_DONE: u64 = 48;
#[cfg(feature = "handles")]
const PROBE_OFF_X_REQ: u64 = 56;
#[cfg(feature = "handles")]
const PROBE_OFF_X_RET: u64 = 64;
#[cfg(feature = "handles")]
const PROBE_OFF_X_READ: u64 = 72;
#[cfg(feature = "handles")]
const PROBE_OFF_WX_RET: u64 = 80;
#[cfg(feature = "handles")]
const PROBE_OFF_UN_RET: u64 = 88;
#[cfg(feature = "handles")]
const PROBE_OFF_PROC_H: u64 = 96;
#[cfg(feature = "handles")]
const PROBE_OFF_THREAD_H: u64 = 104;
#[cfg(feature = "handles")]
const PROBE_OFF_START_RET: u64 = 112;
#[cfg(feature = "handles")]
const PROBE_OFF_DATA_H: u64 = 120;
#[cfg(feature = "handles")]
const PROBE_OFF_SI_H: u64 = 128;
#[cfg(feature = "handles")]
const PROBE_PATTERN: [u8; 8] = [0x5A, 0xA5, 1, 2, 3, 4, 5, 6];
/// 两个实例合计**至少**打几个调用：A（实验格）7 个 + B（装载器）13 个
/// （abi_info、11、三次 create、三次 write、三次 map、15、16）+ 子进程那一次 dup = 21。
/// 等的是"打完"而不是"开始打了"（与 `P7_CALLS` 同一条纪律）。候选最多试四组 ⇒
/// 窗口尾部那段落地等待从 2M 提到 8M 周期。
#[cfg(feature = "handles")]
const PROBE_CALLS: u64 = 21;

#[cfg(feature = "handles")]
fn t_probe_ring3() -> bool {
    // §199：收尾按原样放回。**入口**记一次状态，只守卫**最后一个** stop；
    // 中间那些 stop 是被测语义本身（故意停表的窗口），一个都不动。
    // **同一条修法**（2026-12-04）：入口状态用硬件门问，不用开中断窗口探测。
    // 见 `t_elf_load_run` 里那段说明 —— 两处坑是同一个（`apic.rs:442-443`）。
    let timer_was_running = apic::timer_running();
    use crate::ktests::common::PROBE_ELF;
    let Some(s) = acpi::summary() else { return false };
    let Some(m) = s.madt else { return false };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("probe: APIC 起不来，跑不了时间片");
        return false;
    }
    let f0 = mm::free_frames();
    let va0 = mm::reservation_count();
    let mv0 = crate::resource::live_of(crate::user::MOD_USER);
    let lv0 = crate::handle::live();
    let v0 = crate::vmo::vmo_count();
    let loaded = match user::load(PROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("probe: 加载失败 —— {}", user::describe_load(e));
            return false;
        }
    };
    crate::log_info!(
        "probe: segs={} pages={} entry={:#x} data={:#x} stack_top={:#x} 夹具={}B",
        loaded.segs, loaded.pages, loaded.entry, loaded.data_va, loaded.stack_top, PROBE_ELF.len());
    sched::init_boot_task();
    sched::start_workers();
    user::clear_counters();
    // 邮箱页：根 Job 由内核持有、只在这条用例里出示（使用者裁决），所以句柄值得由内核
    // grant 给**探针任务自己**之后写进这一格 —— grant 需要它的 (gidx,id)，那要等 spawn 之后才知道，
    // 于是用"首参传邮箱 VA + 探针轮询"把这条先后顺序解开（不是全局变量、不是后门）。
    let mbox_va = match mm::alloc_user_va_range(1) {
        Some(v) => v,
        None => { crate::log_fatal!("probe: 邮箱 VA 发不出来"); return false; }
    };
    let mbox_frames = match mm::phys_alloc(0, mm::MOD_TEST) {
        Ok(f) => f,
        Err(_) => { crate::log_fatal!("probe: 邮箱帧拿不到"); return false; }
    };
    let mbox_map = match mm::PageFlags::new(true, false, true)
        .ok().and_then(|fl| mm::map(mbox_va, mbox_frames, fl).ok()) {
        Some(m) => m,
        None => { crate::log_fatal!("probe: 邮箱页映不上"); return false; }
    };
    user::write_at(mbox_va.0, 0);
    let job = match crate::proc::job_create(None, 2, 64) {
        Ok(j) => j,
        Err(e) => { crate::log_fatal!("probe: job_create {:?}", e); return false; }
    };
    let t = match sched::spawn_user(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => { crate::log_fatal!("probe: spawn_user 失败 {:?}", e); return false; }
    };
    if !timer_was_running {
        apic::timer_start().ok();
    }
    // 窗口内只让任务跑 + 读内核自己的计数器；**读用户页必须在窗口之外**（SMAP，
    // 与 t_elf_load_run 同一条纪律：开着 AC 的那几行里不许有中断）。
    let mut served = 0u64;
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while user::served() < PROBE_CALLS && tsc::now().wrapping_sub(t0) < 300_000_000 {
            tsc::spin(20_000);
        }
        served = user::served();
        // 写完最后一个槽之前还要打扩展形与两次被拒，给一段落地时间（8M 周期 ≈ 2.4 ms）
        tsc::spin(8_000_000);
        if !sched::wait_for_boot_task(300_000_000) {
            crate::log_fatal!("probe: 窗口收不了场（启动上下文没回到 CPU）");
        }
    });
    if !timer_was_running {
        apic::timer_stop().ok();
    }
    let slot = |off: u64| user::read_at(loaded.data_va + off).unwrap_or(u64::MAX);
    let magic = slot(0);
    let abi = slot(PROBE_OFF_ABI);
    let h = slot(PROBE_OFF_HANDLE);
    let n = slot(PROBE_OFF_WRITTEN);
    let mva = slot(PROBE_OFF_MAP_VA);
    let readback = slot(PROBE_OFF_READBACK);
    let done = slot(PROBE_OFF_DONE);
    let magic_ok = magic == PROBE_MAGIC;
    let abi_ok = abi & crate::user::F_VMO != 0;
    // 句柄形状由宿主机/内核各自拆：slot < 16、gen != 0（负数是错误码， unpack 会拒）
    let handle_ok = crate::handle::Handle(h).unpack().is_some();
    let write_ok = n == 8;
    let va_ok = (mva as i64) > 0
        && mva >= mm::USER_MMAP_BASE && mva < mm::USER_VA_TOP
        && (mva & (mm::PAGE as u64 - 1)) == 0;
    // 第二台仪器：生效位（整条链相与之后的结果），不是加载器/映射入口"打算给什么"
    let eff = mm::effective_flags(mva);
    let eff_ok = eff.is_some_and(|f| f.user && f.writable && !f.executable);
    // 内核侧再独立读一遍映射内容：与探针自己读回的那一格互为两台仪器
    let mut back = [0u8; 8];
    let kernel_read = user::copy_from_user(mva, &mut back) == Ok(8) && back == PROBE_PATTERN;
    // ---- 14 号扩展形（ADR-075 决策 6）三格
    let x_req = slot(PROBE_OFF_X_REQ);
    let x_ret = slot(PROBE_OFF_X_RET);
    let x_read = slot(PROBE_OFF_X_READ);
    let wx_ret = slot(PROBE_OFF_WX_RET);
    let un_ret = slot(PROBE_OFF_UN_RET);
    // 这一格**不许空转**：`x_ret == x_req` 本身就要求"有一次按请求值拿到了地址"
    // （一次都没成功时探针留下的是一对不相等的值），再加生效位与读回三件。
    let xform_ok = x_ret == x_req
        && x_req >= mm::USER_MMAP_BASE && x_req < mm::USER_VA_TOP
        && mm::effective_flags(x_req).is_some_and(|f| f.user && f.executable && !f.writable)
        && x_read == 1;
    let wx_ok = wx_ret == user::E_INVALID;
    let un_ok = un_ret == user::E_INVALID;
    // ---- P5c-3b：**第二个探针实例**当装载器（真打 11/14(rdx=Proc)/15/16）----
    //
    // 为什么必须另起一个实例而不是让同一个任务接着干：资源袋 `MAX_OWNED = 8`，
    // 装载器自己已占 5 格（3 段 + 用户栈 + `spawn_user` 的内核栈），本子进程要 3 格
    // （代码 RX / 数据兼栈 RW / StartupInfo 只读）⇒ 5+3=8 **刚好顶满**。
    // 第一个实例已经用掉 2 格做 P5a/P5c-2 的实验映射（7 格），再铺就撞 `-6`（本刀实测过）。
    // 那条容量账写着"实测 6/8、余量 ≥ 2"，**不该为了用例去改它**；
    // 顶满这件事本身是 P7"映射归属改成进程级"的实测依据，记在 BACKLOG 里。
    // **先把 A 收干净再装 B**：探针是 `ET_EXEC` 固定基址（0x100080000），
    // 两个实例不能同时占那段 VA（实测第二份 load 直接"目标 VA 已被登记或已映射"）。
    // A 的实验格上面已经读走，所以这里收掉它不影响判据。
    let _rel_a = sched::reap_released();
    let _ = sched::terminate_task(t);
    let drained_a = crate::ktests::common::drain_reap_for(t);
    let loaded2 = match user::load(PROBE_ELF) {
        Ok(l) => l,
        Err(e) => { crate::log_fatal!("probe2: 加载失败 —— {}", user::describe_load(e)); return false; }
    };
    let t2 = match sched::spawn_user(loaded2.entry, loaded2.stack_top, mbox_va.0, loaded2.owned) {
        Ok(t) => t,
        Err(e) => { crate::log_fatal!("probe2: spawn_user 失败 {:?}", e); return false; }
    };
    // 根 Job 由内核持有、只在这条用例里出示：grant 给**装载器任务自己**那两格，再写进邮箱
    let jgen = crate::proc::job_gen(job).unwrap_or(0);
    let hj = match sched::identity_of(t2)
        .and_then(|ow| crate::handle::grant_job(ow, job, jgen,
            crate::handle::RIGHT_READ | crate::handle::RIGHT_DUP
            | crate::handle::RIGHT_CREATE | crate::handle::RIGHT_TRANSFER).ok()) {
        Some(h) => h,
        None => { crate::log_fatal!("probe2: grant Job 失败"); return false; }
    };
    user::write_at(mbox_va.0, hj.0);
    let mut served2 = 0u64;
    apic::timer_start().ok();
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while user::served() < PROBE_CALLS && tsc::now().wrapping_sub(t0) < 600_000_000 {
            tsc::spin(20_000);
        }
        served2 = user::served();
        tsc::spin(16_000_000);
        if !sched::wait_for_boot_task(300_000_000) {
            crate::log_fatal!("probe2: 窗口收不了场");
        }
    });
    apic::timer_stop().ok();
    let slot2 = |off: u64| user::read_at(loaded2.data_va + off).unwrap_or(u64::MAX);
    let proc_h = slot2(PROBE_OFF_PROC_H);
    let thread_h = slot2(PROBE_OFF_THREAD_H);
    let start_ret = slot2(PROBE_OFF_START_RET);
    let data_h = slot2(PROBE_OFF_DATA_H);
    let si_h = slot2(PROBE_OFF_SI_H);
    crate::log_info!("probe2: 三次铺子 AS 的返回 = {:#x} {:#x} {:#x}（请求 0x300000000/1000/2000）",
        slot2(136), slot2(144), slot2(152));
    let loader_ok = crate::handle::Handle(proc_h).unpack().is_some()
        && crate::handle::Handle(thread_h).unpack().is_some()
        && start_ret == 0;
    let probe_owner = sched::identity_of(t2).unwrap_or((usize::MAX, 0));
    // 进程身份要在**收场之前**取走：terminate + reap 之后它的句柄就被撤销了
    let (pid, pgen) = match crate::handle::resolve(crate::handle::Handle(proc_h), probe_owner, 0) {
        Ok((crate::handle::ObjRef::Proc { slot, gen }, _)) => (slot, gen),
        _ => (u16::MAX, 0),
    };
    let (cg, _cid) = match crate::handle::resolve(crate::handle::Handle(thread_h), probe_owner, 0) {
        Ok((crate::handle::ObjRef::Thread { gidx, id }, _)) => (gidx, id),
        _ => (usize::MAX, 0),
    };
    // 子进程写出来的四个数（经 VMO 帧读，不碰用户页 ⇒ 与 SMAP 无关）
    let mut child = [0u8; 24];
    let mut child_read = crate::handle::vmo_of(crate::handle::Handle(data_h), probe_owner, crate::handle::RIGHT_READ)
        .ok()
        .and_then(|vid| crate::vmo::vmo_read(vid, 0, &mut child).ok())
        .map(|n| n == 24)
        .unwrap_or(false);
    let rd32 = |bytes: &[u8], b: usize| -> u32 {
        let mut x = [0u8; 4];
        x.copy_from_slice(&bytes[b..b + 4]);
        u32::from_le_bytes(x)
    };
    let rd64 = |bytes: &[u8], b: usize| -> u64 {
        let mut x = [0u8; 8];
        x.copy_from_slice(&bytes[b..b + 8]);
        u64::from_le_bytes(x)
    };
    // 交叉核对：子进程读到的 nhandles 与句柄值，必须等于内核回填进那一页的东西
    let mut si_area = [0u8; 40];
    let si_read = crate::handle::vmo_of(crate::handle::Handle(si_h), probe_owner, crate::handle::RIGHT_READ)
        .ok()
        .and_then(|vid| crate::vmo::vmo_read(vid, 0, &mut si_area).ok())
        .map(|n| n == 40)
        .unwrap_or(false);
    let si_n = u32::from_le_bytes([si_area[8], si_area[9], si_area[10], si_area[11]]);
    let mut hb = [0u8; 8];
    hb.copy_from_slice(&si_area[32..40]);
    let si_h0 = u64::from_le_bytes(hb);
    // D2 的硬证人：子进程拿转移来的句柄**真调了一次 dup**，返回值必须是形状合法的句柄。
    // dup 只有在主人已经是子线程时才成功 ⇒ 它证明转移生效，而不只是"表里有个像句柄的数"。
    let mut dup_ret = rd64(&child, 16);
    // served 只证明 dup 已进入；短于一个 tick 的窗口不会让子进程继续执行。
    if dup_ret == 0 && served2 >= PROBE_CALLS {
        for _ in 1..4 {
            apic::timer_start().ok();
            apic::with_interrupts(|| {
                let tick_in = apic::ticks();
                let waited = apic::wait_ticks(tick_in, 1, crate::clock::window_cycles(2));
                if waited.ticks < 1 {
                    crate::log_fatal!("probe2: dup 结果窗口没等到 tick");
                }
                if !sched::wait_for_boot_task(300_000_000) {
                    crate::log_fatal!("probe2: dup 结果窗口收不了场");
                }
            });
            apic::timer_stop().ok();
            child_read = crate::handle::vmo_of(crate::handle::Handle(data_h), probe_owner, crate::handle::RIGHT_READ)
                .ok()
                .and_then(|vid| crate::vmo::vmo_read(vid, 0, &mut child).ok())
                .map(|n| n == 24)
                .unwrap_or(false);
            dup_ret = rd64(&child, 16);
            if dup_ret != 0 {
                break;
            }
        }
    }
    let child_ok = child_read && si_read
        && rd32(&child, 0) == crate::user::SI_MAGIC
        && rd32(&child, 4) == 4 && si_n == 4
        && rd64(&child, 8) == si_h0 && si_h0 != 0
        && crate::handle::Handle(dup_ret).unpack().is_some();
    let child_ran = cg != usize::MAX && sched::runs_of(cg) > 0;
    let child_as = crate::proc::proc_aspace(pid, pgen).map(|(a, _)| a);
    let run_ok = magic_ok && abi_ok && handle_ok && write_ok && va_ok && readback == 1
        && done == 1 && xform_ok && wx_ok && un_ok && loader_ok && child_ok && child_ran;
    // ---- **"父先退"那格翻过来了（P6b 归属改造）** ----
    // P5c-3b 时这一格证的是**限制**：装载器袋里挂着子进程的三页，父先退 ⇒ 子进程当场 #PF 被杀
    // （当时的读数 `代码页没了true kills0->1`）。P6b 把"目标 AS = 子 AS"的映射在 16 号里
    // 搬进子线程自己的袋（`sched::adopt_asmaps`），所以**现在父先退子进程必须还活着**。
    // 判据不是把旧读数删掉，而是反过来断言：代码页仍在、还能跑、kills 不涨。
    // 负样本就是把 `adopt_asmaps` 那一句去掉 ⇒ 本格回到旧行为 ⇒ 红。
    let kills0 = user::kills();
    let runs_before = sched::runs_of(cg);
    let _rel_p = sched::reap_released();
    let _ = sched::terminate_task(t2);
    let drained_p = crate::ktests::common::drain_reap_for(t2);
    // 给子进程一个真会跑起来的机会：它停在 `jmp .`，只要代码页还在就该继续被调度
    apic::timer_start().ok();
    apic::with_interrupts(|| {
        let t0 = tsc::now();
        while tsc::now().wrapping_sub(t0) < 200_000_000
            && sched::runs_of(cg) <= runs_before + 2
        {
            tsc::spin(20_000);
        }
    });
    if !timer_was_running {
        apic::timer_stop().ok();
    }
    let code_still = child_as
        .and_then(|a| mm::aspace_effective_flags(a, 0x3_0000_0000))
        .is_some_and(|f| f.user && f.executable);
    let child_alive = matches!(sched::state_of(cg), sched::TaskState::Runnable | sched::TaskState::Running)
        && sched::runs_of(cg) > runs_before;
    let parent_first_ok = drained_p && code_still && child_alive && user::kills() == kills0;
    // 收场：子进程还活着，这里显式收掉它，然后 reap → 销毁进程与 Job
    let _rel0 = sched::reap_released();
    if cg != usize::MAX {
        let _ = sched::terminate_task(cg);
    }
    let drained = drained_a && drained_p && crate::ktests::common::drain_reap_for(cg);
    // 子线程被杀 ⇒ terminate_task 给进程记了收工（退出码 1）⇒ 走 reap 而不是 discard
    let preaped = pid != u16::MAX && crate::proc::proc_reap(pid).is_ok();
    let jdel = crate::proc::job_destroy(job).is_ok();
    drop(mbox_map);
    mm::release_va(mbox_va.0);
    let f1 = mm::free_frames();
    let va1 = mm::reservation_count();
    let mv1 = crate::resource::live_of(crate::user::MOD_USER);
    // **ADR-395**：用 MOD_USER 活帧而不是全局 free_frames。
    // 全局计数在 ktests 窗口里会被并发 worker/tick 污染（q2 先例）；
    // 而本用例真正要证的是「我们装的容器帧全部还了」。
    let base_ok = drained && preaped && jdel && mv1 == mv0 && va1 == va0
        && crate::handle::live() == lv0 && crate::vmo::vmo_count() == v0
        && crate::proc::proc_residual().0 == 0 && crate::proc::job_residual().0 == 0
        && mm::aspace_count() == 0;
    crate::log_info!(
        "probe(P5c-3b): 魔数={} ABI位={} 句柄={} 写={} VA={} 自读回={} 生效位={:?} 内核读回={} 扩展形=(请求{:#x} 返回{:#x} 判据{} 读回{}) W+X拒={} 非对齐拒={} 装载器=(proc{} thread{} ret16={}) 子进程=(读回{} magic={:#x} nhandles{}/{} 句柄{:#x}/{:#x} dup{:#x} 跑过{}) 父先退子仍活=(代码页仍在{} 还在跑{} kills{}->{}) 收场=(drained{} reap{} jdel{} free{}->{} va{}->{} live{}->{} vmo{}->{}) served={}/{}",
        magic_ok, abi_ok, handle_ok, write_ok, va_ok, readback == 1, eff, kernel_read,
        x_req, x_ret, xform_ok, x_read, wx_ok, un_ok,
        crate::handle::Handle(proc_h).unpack().is_some(), crate::handle::Handle(thread_h).unpack().is_some(),
        start_ret, child_read, rd32(&child, 0), rd32(&child, 4), si_n, rd64(&child, 8), si_h0, dup_ret, child_ran,
        code_still, child_alive, kills0, user::kills(),
        drained, preaped, jdel, f0, f1, va0, va1, lv0, crate::handle::live(), v0,
        crate::vmo::vmo_count(), served, served2);
    let ok = run_ok && eff_ok && kernel_read && parent_first_ok && base_ok;
    if !ok {
        crate::log_fatal!(
            "probe: 判据不成立 跑={} 生效位={} 内核读回={} 装载器={} 子进程={} 跑过={} 父先退={} 收场={} 原始=[magic={:#x} abi={:#x} h={:#x} n={} va={:#x} rb={} done={} proc={:#x} th={:#x} ret16={:#x}]",
            run_ok, eff_ok, kernel_read, loader_ok, child_ok, child_ran, parent_first_ok, base_ok,
            magic, abi, h, n, mva, readback, done, proc_h, thread_h, start_ret);
    }
    ok
}

#[cfg(feature = "handles")]
crate::ktest!(KT_PROBE_RING3, t_probe_ring3);

// ---- P7（已解锁部分）：两份**不同**容器同一次启动里同时活着 ----
//
// 这条关掉 BACKLOG 79g-3 那笔旧欠账（原文："同一次启动里两份容器共存要等 per-AS 页表；
// 那时 ⑦ 的'保留数相同'要换成'各自名下的映射条数相加等于总条数'，否则那条判据会退化"）。
// per-AS 页表已落地（P1/P4/P5），所以前提成立；判据按原文换成"各自名下条数相加"。
//
// 为什么此前没测过：P5a 只证过"基址错开 ⇒ **可**共存"，而 `t_elf_load_run` 与 `t_probe_ring3`
// 是**先后**跑的（各自收干净），`t_probe_ring3` 里那两个探针实例也是先 reap 掉 A 再装 B
// （同一份 `ET_EXEC` 固定基址不能同时占那段 VA）。**两份不同容器同时活着**这一格今天是空的。

#[cfg(feature = "handles")]
fn t_two_containers() -> bool {
    mark(20);
    ELF_PROBE[2].fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    use crate::ktests::common::{HELLO_ELF, PROBE_ELF};
    use crate::arch::x86_64::apic;
    let Some(s) = acpi::summary() else { return false };
    let Some(m) = s.madt else { return false };
    if apic::get_or_init(&m).is_err() {
        crate::log_fatal!("2box: APIC 起不来");
        return false;
    }
    sched::init_boot_task();
    sched::start_workers();
    if crate::clock::current().is_none() { crate::calibrate_clock_once(); }
    if crate::handle::live() != 0 || mm::aspace_count() != 0 {
        crate::log_fatal!("2box: 前提失效，进来就有残留");
        return false;
    }
    // 句柄基线（§463）：记在**装载第一份容器之前**。
    //
    // 收尾那格判的是「两份容器都收干净、我们授出的句柄回基线」，而旧写法
    // `crate::handle::live() == 0` 判的是「全系统归零」——句柄是多主人资源，
    // `.ktests` 的顺序由链接器决定 ⇒ 那条判据的绿取决于本用例排第几。
    // 上面那道入口闸今天仍要求干净房间，所以此处 `h0` 必为 0（判据等价）；
    // 但判据从此不依赖那道闸还在。
    let h0 = crate::handle::live();
    let f0 = mm::free_frames();
    let mv0 = crate::resource::live_of(crate::user::MOD_USER);
    let va0 = mm::reservation_count();
    let act0 = sched::stats().2;
    // 两份**同时**装着：第二次 load 不许因为第一份还活着就失败
    let lh = match user::load(HELLO_ELF) {
        Ok(l) => l,
        Err(e) => { crate::log_fatal!("2box: hello 加载失败 —— {}", user::describe_load(e)); return false; }
    };
    let nh = lh.owned.count();
    let lp = match user::load(PROBE_ELF) {
        Ok(l) => l,
        Err(e) => { crate::log_fatal!("2box: probe 在第一份还活着时加载失败 —— {}", user::describe_load(e)); return false; }
    };
    let np = lp.owned.count();
    let apart = lh.data_va != lp.data_va && lh.entry != lp.entry && lh.stack_top != lp.stack_top;
    let th = match sched::spawn_user(lh.entry, lh.stack_top, 0, lh.owned) {
        Ok(t) => t,
        Err(e) => { crate::log_fatal!("2box: hello spawn {:?}", e); return false; }
    };
    let tp = match sched::spawn_user(lp.entry, lp.stack_top, 0, lp.owned) {
        Ok(t) => t,
        Err(e) => { crate::log_fatal!("2box: probe spawn {:?}", e); return false; }
    };
    let was_running = apic::timer_running();
    if !was_running { apic::timer_start().ok(); }
    let hello_magic: u64 = 0xa5a5_5a5a_1234_5678;
    // 窗口内只给时间，不读用户页：`read_at` 要开 AC，而开着 AC 的那几行里不许有中断
    // （SMAP，与 t_elf_load_run/t_probe_ring3 同一条纪律）。每次开窗一小段让时钟
    // 抢占把两个用户任务换上去；窗口外轮询用户页上的完成证据，而不是靠固定 60 ms
    // 盲等或 `runs` 计数（共享 KVM 的 vCPU 停顿可达数秒，固定窗口会误判没跑）。
    let budget = crate::time::clock::hz().unwrap_or(2_000_000_000).saturating_mul(10);
    let t0 = tsc::now();
    let mut saw_hello = false;
    let mut saw_probe = false;
    while tsc::now().wrapping_sub(t0) < budget && !(saw_hello && saw_probe) {
        // 试跑#3 s3：hello 的 `_start` 先写 magic（+0）再打 SYS_PING 写 ping 槽（+8）。
        // 只看 magic 会在被抢占/宿主停顿的间隙早退 ⇒ 退出循环后 `hello_done=false` 假红。
        // 完成证据必须是 ping 槽非 0（与窗口外最终读数同一格）。
        if user::read_at(lh.data_va) == Some(hello_magic)
            && user::read_at(lh.data_va + 8).unwrap_or(0) != 0
        {
            saw_hello = true;
        }
        if user::read_at(lp.data_va + 48).unwrap_or(0) != 0 {
            saw_probe = true;
        }
        apic::with_interrupts(|| tsc::spin(20_000));
    }
    if !was_running { apic::timer_stop().ok(); }
    // 窗口外才读槽。**hello 的 OFF_FLAG=48 是"内核写、程序读"的命令位，不是完成标记**
    // （第一版把它当完成标记，恒 false）；hello 跑过并写下的证据是它的 payload 槽
    // （OFF_PING=8，与 t_elf_load_run 同一组约定）。probe 的 OFF_DONE=48 才是程序自己写的。
    let hello_done = user::read_at(lh.data_va + 8).unwrap_or(0) != 0;
    let probe_done = user::read_at(lp.data_va + 48).unwrap_or(0) != 0;
    // 各读各的：两个魔数不同，且都等于自己那份容器写下的值 ⇒ 谁也没盖掉谁
    let mh = user::read_at(lh.data_va).unwrap_or(0);
    let mp = user::read_at(lp.data_va).unwrap_or(0);
    let own_ok = mh == hello_magic && mp == PROBE_MAGIC && mh != mp;
    // ⑦ 的替换判据（旧欠账 79g-3 原文要求"各自名下的映射条数相加等于总条数"）。
    // **落地时的口径要说清**：每项映射恰好归属一个任务，所以"相加等于总数"由构造即成立，
    // 真正承重的是**每份至少认到自己那份装载 + 一格内核栈**（`spawn_user` 加的），
    // 加上收场之后全部回基线（证没漏、也没记到别人名下）。
    // 不能写成"恰好等于装载数+1"：程序自己还会铺映射（probe 在实验格里铺了 2 张），
    // 那些也合法地记在它自己名下——第一版写死等号就是这么红的（probe 7 而期望 5）。
    let oh = sched::owned_of(th);
    let op = sched::owned_of(tp);
    let sum_ok = oh >= nh + 1 && op >= np + 1;
    // 两份的生效位各自成立（入口可执行、数据可写），而且是在**对方还活着**的时候读的
    let eff_ok = mm::effective_flags(lh.entry).is_some_and(|f| f.user && f.executable && !f.writable)
        && mm::effective_flags(lp.entry).is_some_and(|f| f.user && f.executable && !f.writable)
        && mm::effective_flags(lh.data_va).is_some_and(|f| f.user && f.writable)
        && mm::effective_flags(lp.data_va).is_some_and(|f| f.user && f.writable);
    let ran_ok = sched::runs_of(th) >= 1 && sched::runs_of(tp) >= 1;
    // 收场：两条都收掉，资源回基线
    // 收场：两条都收掉，资源回基线
    //
    // **必须用 `drain_reap_for` 而不是 `drained_or_free`**（ADR-394）。
    //
    // `drained_or_free` 的第一个分支是 `reap_released() > rel0` —— 只要**任何**
    // 任务被回收就为真。而 `f1` 紧接着就读了：此刻我们这两个任务的袋子可能还挂在
    // 槽里没 drop，于是帧差 2 被记成「泄漏」。
    //
    // 这正是 `common.rs` 里 `drain_reap_for` 那段注释警告过的形状（“别的 CPU 上任何一个
    // 任务被回收都会让它涨，于是窗口里涨了可以与本任务的释放完全无关”）——
    // 我当时读了那段注释却在这个用例里用了弱判据。
    //
    // 实测（ADR-394 那轮）：连跑 6 次都是 `free 差 2` / `oh=6 op=7` —— 数值恒定不变，
    // 那是「没等到」的形状。换成 `drain_reap_for` 后帧差归零。
    let _ = sched::terminate_task(th);
    let dh = crate::ktests::common::drain_reap_for(th);
    let _ = sched::terminate_task(tp);
    let dp = crate::ktests::common::drain_reap_for(tp);
    let f1 = mm::free_frames();
    let va1 = mm::reservation_count();
    // **ADR-395 诊断**：直接读 MOD_USER 名下活着的帧数。
    // 回零 ⇒ 帧已归还（那是 free_frames 口径问题）；不回零 ⇒ 真泄漏。
    let mv1 = crate::resource::live_of(crate::user::MOD_USER);
    if mv1 != mv0 {
        crate::log_fatal!(
            "2box: MOD_USER 活帧 {} -> {} (差 {})",
            mv0, mv1, mv1 as i64 - mv0 as i64
        );
    }
    // **比基线，不比 0**（§463）。两份容器各自名下的句柄都要收掉：多一格是漏关，
    // 少一格是误清别人的表项，两种都红。
    let base_ok = dh && dp && mv1 == mv0 && va1 == va0 && sched::stats().2 == act0
        && crate::handle::live() == h0;
    crate::log_info!(
        "2box(P7): 同时装=(hello段{} probe段{} 地址互不相同{}) 各读各的=(hello魔数{:#x} probe魔数{:#x} 判据{}) 各自条数=(hello{}>=装载{}+1 probe{}>=装载{}+1) 生效位={} 都跑过=(h{} p{}) 完成标记=(h{} p{}) 收场=(dh{} dp{} free{}->{} va{}->{} active{}->{})",
        nh, np, apart, mh, mp, own_ok, oh, nh, op, np, eff_ok,
        sched::runs_of(th) >= 1, sched::runs_of(tp) >= 1, hello_done, probe_done,
        dh, dp, f0, f1, va0, va1, act0, sched::stats().2);
    let ok = apart && own_ok && sum_ok && eff_ok && ran_ok && hello_done && probe_done && base_ok;
    if !ok {
        crate::log_fatal!(
            "2box: 判据不成立 互不相同={} 各读各={} 条数相加={} 生效位={} 跑过={} 完成=(h{} p{}) 收场={}",
            apart, own_ok, sum_ok, eff_ok, ran_ok, hello_done, probe_done, base_ok);
    }
    ok
}
#[cfg(feature = "handles")]
ktest!(KT_TWO_CONTAINERS, t_two_containers);