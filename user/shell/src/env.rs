//! S-B：环境变量表（定长、无堆、**无 unsafe**）与 `$VAR` 展开的唯一扫描器。
//!
//! ## 三条实测约束（不是风格，是撞出来的）
//!
//! ### 1. 表不能放栈上
//!
//! shell 的用户栈只有**一页**（内核 `user::load_into` 给 2 页窗口、低那页永不映射当 guard，
//! `stack_top = stack_va + PAGE - 16` ⇒ 可用 4080 B）。宿主侧量具（`--emit=asm` + 逐调用点
//! 的 rsp 位移，见本片报告）实测当前最深路径
//! `_start(344) → run_segments(0) → run_one_redirected(1032) → dispatch(2200) → cmd_part(424) → put_u64(40)`
//! 已经吃到 **4000 / 4080**，余量 80 字节。表是 16×(16+32) = 768 B —— 放进 `ShellState`
//! 会当场把栈打穿（BACKLOG `403 记过同形状：`top` 的行数组 320 B 就把 1 页栈打穿了）。
//! 所以表在 `.bss` 里。
//!
//! ### 2. 不能写 `unsafe`，也不能用 `static mut`
//!
//! 本 crate 的 unsafe 配额登记在 `docs/security/unsafe-whitelist.toml`
//! （`[modules."user/shell"]`），本片不许动那份文件 ⇒ 这里**一处 unsafe 都没有**。
//! 可变共享状态只用 `AtomicU8`/`AtomicU64`：`static` 要求 `Sync`，`Cell` 不是 `Sync`。
//!
//! ### 3. **只能按常量偏移访问 static**（32S 链接期事故，本轮实测十次以上）
//!
//! 镜像基址在 4 GiB 之上，`relocation-model=static` + 小代码模型下，凡是"把 static 的
//! 地址当运行期值"的形状都会降成 `R_X86_64_32S` 绝对重定位 ⇒ 链接期
//! `out of range: 4295…`。本轮逐形状实测（`--emit=asm` + 真链接）：
//!
//! | 形状 | 结果 |
//! |---|---|
//! | `&ENV` / `black_box(&ENV)` / `fn f() -> &'static T` | 炸：`movq $ENV, %rdi` |
//! | 方法 `self.names.get(i)`（`self` 从 `&ENV` 常量传播进来） | 炸：`movq $ENV+2048` |
//! | 静态数组 + **运行期下标**：`ARR.get(i)` | 炸：`movq $ARR` 或 `ARR(%reg)` |
//! | 静态数组 + **常量下标**：`ARR[7].load(..)` | 稳：`movzbl ARR+7(%rip)` |
//! | 二维展平 `[T; N*K]` 的 `get` | 炸（同"运行期下标"） |
//!
//! 所以本文件**只用常量下标**：槽号是 const 泛型参数（`<const K: usize>`），字节位置
//! 在展开里是字面常量；运行期值只允许出现在**移位与掩码**里（ALU 操作不需要寻址）。
//!
//! 代价：槽号不能是运行期值，所以 `set/get/unset` 的槽扫描是展开的 16 条 `if`
//! （每个 `if` 的槽号是常量）。这也是 `ENV_MAX` 只有 16 的原因——每多一个槽就多一份
//! 展开的代码，而 `.text` 窗口只剩约 22 KB（`link.ld` 给到 0x100020000）。
//!
//! ## 容量依据（可调，但调之前先读这段）
//!
//! * `ENV_MAX` = 16：**由 `.text` 预算定**（见上）。一条 128 B 的命令行最多写得出
//!   ~11 条 `export A=1;`，16 条足够装下跨多行累积的常用变量（PATH/HOME/PS1/USER…）。
//! * `ENV_NAME_LEN` = 16：`PATH`/`HOME`/`PS1`/`AURORA_*` 全装得下；是 8 的整数倍，
//!   正好 2 个 `u64` 字。
//! * `ENV_VALUE_LEN` = 32：是 8 的整数倍（4 个 `u64` 字）。**从 export 走到的值今天
//!   最多 22 B**（`export` 6 + 空格 1 + 名 ≥1 + `=` 1，词上限 `parser::ARG_LEN=32`），
//!   32 覆盖它并留 10 B 余量。
//!
//! 表占用 16×2×8 + 16×4×8 + 16 + 16 + 1 = **801 B**，落 `.bss`（不占镜像、不占栈）。
//!
//! ## 已知边界（写清楚，不假装没有）
//!
//! * **值长度上限今天从 export 走不到**：`parser::ARG_LEN = 32` 先把整个 `NAME=VALUE`
//!   词卡在 32 B，超了是 `ParseError::ArgTooLong`（命令失败、不截断，但报的是 usage
//!   而不是 "value too long"）。`ENV_VALUE_LEN` 那条检查是给程序内调用方与将来的
//!   参数展开用的，**宿主单测直接打这个边界**。
//! * **只认裸 `$NAME`**：不做大括号形式、不做 `$'...'`、不做引号内转义
//!   （`parser.rs` 只认空格与双引号，本片不改它）。
//! * `$` 后面不是名字起始字符（含行尾、数字、`$` 本身）时**原样输出 `$`**；
//!   `$?` 是**特例**（不在表里），由同一条扫描器展开成十进制退出码。
//! * 变量值里的 `$` **不再展开**（单趟，不做递归）——与 bash 的"展开结果不再重扫"同口径。

use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

/// 环境变量条数上限。依据见模块头。
pub const ENV_MAX: usize = 16;
/// 变量名长度上限（字节）。依据见模块头。
pub const ENV_NAME_LEN: usize = 16;
/// 变量值长度上限（字节）。依据见模块头。
pub const ENV_VALUE_LEN: usize = 32;

/// 一个名字占的 `u64` 字数。
const NAME_WORDS: usize = ENV_NAME_LEN / 8;
/// 一个值占的 `u64` 字数。
const VALUE_WORDS: usize = ENV_VALUE_LEN / 8;

// ---------------------------------------------------------------- 产品表
//
// 全部按**常量下标**访问（模块头约束 3）。运行期值只出现在移位/掩码里。

static NAMES: [AtomicU64; ENV_MAX * NAME_WORDS] =
    [const { AtomicU64::new(0) }; ENV_MAX * NAME_WORDS];
static VALUES: [AtomicU64; ENV_MAX * VALUE_WORDS] =
    [const { AtomicU64::new(0) }; ENV_MAX * VALUE_WORDS];
static NAME_LENS: [AtomicU8; ENV_MAX] = [const { AtomicU8::new(0) }; ENV_MAX];
static VALUE_LENS: [AtomicU8; ENV_MAX] = [const { AtomicU8::new(0) }; ENV_MAX];
static USED: AtomicU8 = AtomicU8::new(0);

/// 名字起始字符：ASCII 字母或下划线。`$?` 的 `?` 因此不是名字起始字符，
/// 特例判定与名字判定不会互相抢字节。
pub fn is_name_start(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphabetic()
}

/// 名字后续字符：ASCII 字母、数字或下划线。
pub fn is_name_byte(b: u8) -> bool {
    b == b'_' || b.is_ascii_alphanumeric()
}

/// 名字是否合法（非空、首字节非数字、其余字节都在名字字符集里）。
pub fn is_name(name: &[u8]) -> bool {
    match name.split_first() {
        Some((&first, rest)) => is_name_start(first) && rest.iter().all(|&b| is_name_byte(b)),
        None => false,
    }
}

/// `set` 的失败原因。**每一种都对应一条不同的错误输出**，不合并成 bool：
/// 合并之后"名字太长"与"表满"在串口上就分不出来，而判据要按原因对账。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EnvError {
    /// 名字为空，或含 `[A-Za-z0-9_]` 之外的字节，或首字节是数字。
    BadName,
    /// 名字长度超过 `ENV_NAME_LEN`。
    NameTooLong,
    /// 值长度超过 `ENV_VALUE_LEN`。
    ValueTooLong,
    /// 表已满且这不是一次覆盖。
    TableFull,
}

/// `expand_into` 的失败原因。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExpandError {
    /// 展开结果装不进调用方给的缓冲。**报错而不是截断**。
    TooLong,
}

/// 表的后端：**常量下标**的读写接口。槽号是 const 泛型参数，字下标也是。
///
/// 产品实现是零大小 `Prod`（直接点 static，常量下标 ⇒ RIP 相对）；
/// 宿主单测用 `Mem`（`RefCell` 数组，只在 `#[cfg(test)]` 下存在），
/// 这样同一份 set/get/unset/expand 逻辑在宿主机上能真跑一遍。
pub trait Words {
    /// 槽 `K` 的第 `W` 个名字字。
    fn name_word<const K: usize, const W: usize>(&self) -> u64;
    /// 写槽 `K` 的第 `W` 个名字字。
    fn set_name_word<const K: usize, const W: usize>(&self, v: u64);
    /// 槽 `K` 的第 `W` 个值字。
    fn value_word<const K: usize, const W: usize>(&self) -> u64;
    /// 写槽 `K` 的第 `W` 个值字。
    fn set_value_word<const K: usize, const W: usize>(&self, v: u64);
    /// 槽 `K` 的名字长度（0 = 空槽）。
    fn name_len<const K: usize>(&self) -> u8;
    /// 写槽 `K` 的名字长度。
    fn set_name_len<const K: usize>(&self, v: u8);
    /// 槽 `K` 的值长度。
    fn value_len<const K: usize>(&self) -> u8;
    /// 写槽 `K` 的值长度。
    fn set_value_len<const K: usize>(&self, v: u8);
    /// 已占用槽数。
    fn used(&self) -> u8;
    /// 写已占用槽数。
    fn set_used(&self, v: u8);
}

/// 产品后端：零大小，每个方法都是"给 static 加常量下标"（模块头约束 3 的安全形状）。
pub struct Prod;

impl Words for Prod {
    #[inline(always)]
    fn name_word<const K: usize, const W: usize>(&self) -> u64 {
        NAMES[K * NAME_WORDS + W].load(Ordering::Relaxed)
    }
    #[inline(always)]
    fn set_name_word<const K: usize, const W: usize>(&self, v: u64) {
        NAMES[K * NAME_WORDS + W].store(v, Ordering::Relaxed);
    }
    #[inline(always)]
    fn value_word<const K: usize, const W: usize>(&self) -> u64 {
        VALUES[K * VALUE_WORDS + W].load(Ordering::Relaxed)
    }
    #[inline(always)]
    fn set_value_word<const K: usize, const W: usize>(&self, v: u64) {
        VALUES[K * VALUE_WORDS + W].store(v, Ordering::Relaxed);
    }
    #[inline(always)]
    fn name_len<const K: usize>(&self) -> u8 {
        NAME_LENS[K].load(Ordering::Relaxed)
    }
    #[inline(always)]
    fn set_name_len<const K: usize>(&self, v: u8) {
        NAME_LENS[K].store(v, Ordering::Relaxed);
    }
    #[inline(always)]
    fn value_len<const K: usize>(&self) -> u8 {
        VALUE_LENS[K].load(Ordering::Relaxed)
    }
    #[inline(always)]
    fn set_value_len<const K: usize>(&self, v: u8) {
        VALUE_LENS[K].store(v, Ordering::Relaxed);
    }
    #[inline(always)]
    fn used(&self) -> u8 {
        USED.load(Ordering::Relaxed)
    }
    #[inline(always)]
    fn set_used(&self, v: u8) {
        USED.store(v, Ordering::Relaxed);
    }
}

/// 从字 `w` 里取第 `i` 个字节（`i` 是运行期值，只做移位，不做寻址）。
fn byte_of(w: u64, i: usize) -> u8 {
    ((w >> ((i % 8) * 8)) & 0xff) as u8
}

/// 把 `b` 塞进字 `w` 的第 `i` 位（运行期 `i` 只做移位）。
fn put_byte(w: u64, i: usize, b: u8) -> u64 {
    let shift = (i % 8) * 8;
    let mask = 0xffu64 << shift;
    (w & !mask) | ((u64::from(b) << shift) & mask)
}

/// 槽 `K` 的名字是否逐字节等于 `name`（长度先比）。
fn slot_matches<B: Words, const K: usize>(b: &B, name: &[u8]) -> bool {
    let len = usize::from(b.name_len::<K>());
    if len == 0 || len != name.len() {
        return false;
    }
    let w0 = b.name_word::<K, 0>();
    let w1 = b.name_word::<K, 1>();
    let mut i = 0usize;
    while i < len {
        let got = if i < 8 { byte_of(w0, i) } else { byte_of(w1, i) };
        match name.get(i) {
            Some(&want) if want == got => {}
            _ => return false,
        }
        i += 1;
    }
    true
}

/// 把 `name`/`value` 写进槽 `K`（先内容、后长度）。
///
/// **`#[inline(never)]` 是 32S 要求**：内联进 `store_unset` 之后，16 条"空写入"的尾巴
/// 完全相同，LLVM 会把它们**尾合并**成一个块、用运行期槽号去索引 `NAME_LENS` ——
/// 那一刻就必须把数组基址算出来，于是 `movq $NAME_LENS, %rax`（32 位立即数地址）。
/// 留一道函数边界，每次调用的 `K` 都是常量，基址就只出现在 `NAME_LENS+常量(%rip)` 里。
#[inline(never)]
fn write_slot<B: Words, const K: usize>(b: &B, name: &[u8], value: &[u8]) {
    let mut n0 = 0u64;
    let mut n1 = 0u64;
    let mut i = 0usize;
    while i < name.len() {
        let byte = match name.get(i) {
            Some(&v) => v,
            None => break,
        };
        if i < 8 {
            n0 = put_byte(n0, i, byte);
        } else {
            n1 = put_byte(n1, i, byte);
        }
        i += 1;
    }
    b.set_name_word::<K, 0>(n0);
    b.set_name_word::<K, 1>(n1);
    let mut v0 = 0u64;
    let mut v1 = 0u64;
    let mut v2 = 0u64;
    let mut v3 = 0u64;
    let mut k = 0usize;
    while k < value.len() {
        let byte = match value.get(k) {
            Some(&v) => v,
            None => break,
        };
        if k < 8 {
            v0 = put_byte(v0, k, byte);
        } else if k < 16 {
            v1 = put_byte(v1, k, byte);
        } else if k < 24 {
            v2 = put_byte(v2, k, byte);
        } else {
            v3 = put_byte(v3, k, byte);
        }
        k += 1;
    }
    b.set_value_word::<K, 0>(v0);
    b.set_value_word::<K, 1>(v1);
    b.set_value_word::<K, 2>(v2);
    b.set_value_word::<K, 3>(v3);
    b.set_value_len::<K>(value.len() as u8);
    b.set_name_len::<K>(name.len() as u8);
}

/// 把槽 `K` 的值拷进 `out`，返回长度；`out` 装不下回 `None`。
fn copy_slot<B: Words, const K: usize>(b: &B, out: &mut [u8]) -> Option<usize> {
    let len = usize::from(b.value_len::<K>());
    if out.len() < len {
        return None;
    }
    let w0 = b.value_word::<K, 0>();
    let w1 = b.value_word::<K, 1>();
    let w2 = b.value_word::<K, 2>();
    let w3 = b.value_word::<K, 3>();
    let mut i = 0usize;
    while i < len {
        let got = if i < 8 {
            byte_of(w0, i)
        } else if i < 16 {
            byte_of(w1, i)
        } else if i < 24 {
            byte_of(w2, i)
        } else {
            byte_of(w3, i)
        };
        if let Some(dst) = out.get_mut(i) {
            *dst = got;
        }
        i += 1;
    }
    Some(len)
}

/// 写一条变量：**已存在则覆盖**（不占新槽）；否则占第一个空槽；表满报 `TableFull`。
///
/// 空值（`value.is_empty()`）合法：那是"已定义但为空"，与"未定义"在表里不同
/// （占槽、`unset` 能删掉）。展开时两者都输出空串，所以这个区别只能通过
/// `unset` 的退出码观察——这是 `cmd_unset` 把"没这条变量"判成失败的理由。
#[inline(never)]
pub fn store_set<B: Words>(b: &B, name: &[u8], value: &[u8]) -> Result<(), EnvError> {
    if !is_name(name) {
        return Err(EnvError::BadName);
    }
    if name.len() > ENV_NAME_LEN {
        return Err(EnvError::NameTooLong);
    }
    if value.len() > ENV_VALUE_LEN {
        return Err(EnvError::ValueTooLong);
    }
    // 先找已有（覆盖不占新槽）——16 条展开的 if，槽号全是常量。
    if slot_matches::<B, 0>(b, name) {
        write_slot::<B, 0>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 1>(b, name) {
        write_slot::<B, 1>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 2>(b, name) {
        write_slot::<B, 2>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 3>(b, name) {
        write_slot::<B, 3>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 4>(b, name) {
        write_slot::<B, 4>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 5>(b, name) {
        write_slot::<B, 5>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 6>(b, name) {
        write_slot::<B, 6>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 7>(b, name) {
        write_slot::<B, 7>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 8>(b, name) {
        write_slot::<B, 8>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 9>(b, name) {
        write_slot::<B, 9>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 10>(b, name) {
        write_slot::<B, 10>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 11>(b, name) {
        write_slot::<B, 11>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 12>(b, name) {
        write_slot::<B, 12>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 13>(b, name) {
        write_slot::<B, 13>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 14>(b, name) {
        write_slot::<B, 14>(b, name, value);
        return Ok(());
    }
    if slot_matches::<B, 15>(b, name) {
        write_slot::<B, 15>(b, name, value);
        return Ok(());
    }
    // 没有同名：占第一个空槽。
    if b.name_len::<0>() == 0 {
        write_slot::<B, 0>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<1>() == 0 {
        write_slot::<B, 1>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<2>() == 0 {
        write_slot::<B, 2>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<3>() == 0 {
        write_slot::<B, 3>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<4>() == 0 {
        write_slot::<B, 4>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<5>() == 0 {
        write_slot::<B, 5>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<6>() == 0 {
        write_slot::<B, 6>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<7>() == 0 {
        write_slot::<B, 7>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<8>() == 0 {
        write_slot::<B, 8>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<9>() == 0 {
        write_slot::<B, 9>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<10>() == 0 {
        write_slot::<B, 10>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<11>() == 0 {
        write_slot::<B, 11>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<12>() == 0 {
        write_slot::<B, 12>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<13>() == 0 {
        write_slot::<B, 13>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<14>() == 0 {
        write_slot::<B, 14>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    if b.name_len::<15>() == 0 {
        write_slot::<B, 15>(b, name, value);
        b.set_used(b.used().saturating_add(1));
        return Ok(());
    }
    Err(EnvError::TableFull)
}

/// 读一条变量的值，**拷进调用方缓冲**。返回字节数；未定义回 `None`；
/// `out` 装不下也回 `None`（调用方给 `ENV_VALUE_LEN` 大小的缓冲时不会发生）。
#[inline(never)]
pub fn store_get<B: Words>(b: &B, name: &[u8], out: &mut [u8]) -> Option<usize> {
    if slot_matches::<B, 0>(b, name) {
        return copy_slot::<B, 0>(b, out);
    }
    if slot_matches::<B, 1>(b, name) {
        return copy_slot::<B, 1>(b, out);
    }
    if slot_matches::<B, 2>(b, name) {
        return copy_slot::<B, 2>(b, out);
    }
    if slot_matches::<B, 3>(b, name) {
        return copy_slot::<B, 3>(b, out);
    }
    if slot_matches::<B, 4>(b, name) {
        return copy_slot::<B, 4>(b, out);
    }
    if slot_matches::<B, 5>(b, name) {
        return copy_slot::<B, 5>(b, out);
    }
    if slot_matches::<B, 6>(b, name) {
        return copy_slot::<B, 6>(b, out);
    }
    if slot_matches::<B, 7>(b, name) {
        return copy_slot::<B, 7>(b, out);
    }
    if slot_matches::<B, 8>(b, name) {
        return copy_slot::<B, 8>(b, out);
    }
    if slot_matches::<B, 9>(b, name) {
        return copy_slot::<B, 9>(b, out);
    }
    if slot_matches::<B, 10>(b, name) {
        return copy_slot::<B, 10>(b, out);
    }
    if slot_matches::<B, 11>(b, name) {
        return copy_slot::<B, 11>(b, out);
    }
    if slot_matches::<B, 12>(b, name) {
        return copy_slot::<B, 12>(b, out);
    }
    if slot_matches::<B, 13>(b, name) {
        return copy_slot::<B, 13>(b, out);
    }
    if slot_matches::<B, 14>(b, name) {
        return copy_slot::<B, 14>(b, out);
    }
    if slot_matches::<B, 15>(b, name) {
        return copy_slot::<B, 15>(b, out);
    }
    None
}

/// 删一条变量。返回"真的删掉了"——**没这条变量时回 `false`**。
///
/// **形状与 `store_set` 逐条对齐**（16 条顺序 `if` + 命中即 `return`，不是 `else if` 链）：
/// `else if` 链会让 LLVM 把 `NAME_LENS`/`VALUE_LENS` 的基址提升成 `movq $NAME_LENS, %rax`
/// 这样的 32 位立即数（本轮实测：`cmd_unset` 里 32 处，改成顺序 `if` 后消失）。
/// 清空走 `write_slot` 的空写入，而不是 `set_name_len::<K>(0)`——这样长度写的形状
/// 与 `store_set` 完全一致，本函数没有第二套形状可漂移。
#[inline(never)]
pub fn store_unset<B: Words>(b: &B, name: &[u8]) -> bool {
    if slot_matches::<B, 0>(b, name) {
        write_slot::<B, 0>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 1>(b, name) {
        write_slot::<B, 1>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 2>(b, name) {
        write_slot::<B, 2>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 3>(b, name) {
        write_slot::<B, 3>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 4>(b, name) {
        write_slot::<B, 4>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 5>(b, name) {
        write_slot::<B, 5>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 6>(b, name) {
        write_slot::<B, 6>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 7>(b, name) {
        write_slot::<B, 7>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 8>(b, name) {
        write_slot::<B, 8>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 9>(b, name) {
        write_slot::<B, 9>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 10>(b, name) {
        write_slot::<B, 10>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 11>(b, name) {
        write_slot::<B, 11>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 12>(b, name) {
        write_slot::<B, 12>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 13>(b, name) {
        write_slot::<B, 13>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 14>(b, name) {
        write_slot::<B, 14>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    if slot_matches::<B, 15>(b, name) {
        write_slot::<B, 15>(b, &[], &[]);
        b.set_used(b.used().saturating_sub(1));
        return true;
    }
    false
}

/// 产品路径的 `set`。
pub fn set(name: &[u8], value: &[u8]) -> Result<(), EnvError> {
    let b = Prod;
    store_set(&b, name, value)
}

/// 产品路径的 `get`。
pub fn get(name: &[u8], out: &mut [u8]) -> Option<usize> {
    let b = Prod;
    store_get(&b, name, out)
}

/// 产品路径的 `unset`。
pub fn unset(name: &[u8]) -> bool {
    let b = Prod;
    store_unset(&b, name)
}

/// 产品路径的"已定义几条"。
pub fn count() -> usize {
    let b = Prod;
    usize::from(b.used())
}

/// 把 `u8` 写成十进制，返回 `(缓冲, 长度)`。`$?` 用。
fn dec_u8(v: u8) -> ([u8; 3], usize) {
    let mut buf = [0u8; 3];
    if v >= 100 {
        if let Some(s) = buf.get_mut(0) { *s = b'0' + v / 100; }
        if let Some(s) = buf.get_mut(1) { *s = b'0' + (v / 10) % 10; }
        if let Some(s) = buf.get_mut(2) { *s = b'0' + v % 10; }
        (buf, 3)
    } else if v >= 10 {
        if let Some(s) = buf.get_mut(0) { *s = b'0' + v / 10; }
        if let Some(s) = buf.get_mut(1) { *s = b'0' + v % 10; }
        (buf, 2)
    } else {
        if let Some(s) = buf.get_mut(0) { *s = b'0' + v; }
        (buf, 1)
    }
}

/// **唯一**的 `$` 扫描器：流式展开，不写输出缓冲、不返回容量错误。
///
/// * `$?` 展开成 `status` 的十进制（`?` 不是名字起始字符，不会被名字分支吃掉）。
/// * `$NAME` 查 `lookup(NAME, scratch)`；**未定义（`None`）⇒ 什么都不输出**，
///   即展开成空串，与 bash 一致，不报错、不中断命令。
/// * 其余字节**原样**逐段交给 `emit` —— 不做引号处理、不做转义、不重排空格。
///   `echo a  b` 的双空格因此一个字节都不会变。
/// * 变量值里的 `$` **不再展开**（单趟，不做递归）。
///
/// `lookup` 用"拷进缓冲"的形状而不是返回 `&[u8]`：产品表是 `[AtomicU64]`，给不出切片。
pub fn expand_with<F, L>(input: &[u8], status: u8, lookup: L, emit: &mut F)
where
    F: FnMut(&[u8]),
    L: Fn(&[u8], &mut [u8]) -> Option<usize>,
{
    let mut scratch = [0u8; ENV_VALUE_LEN];
    let mut start = 0usize;
    let mut i = 0usize;
    while i < input.len() {
        let c = match input.get(i) {
            Some(&b) => b,
            None => break,
        };
        if c != b'$' {
            i += 1;
            continue;
        }
        // 命中 '$'：先把它之前的原样段冲出去。
        if let Some(lead) = input.get(start..i) {
            emit(lead);
        }
        match input.get(i + 1) {
            Some(&b'?') => {
                let (buf, n) = dec_u8(status);
                if let Some(s) = buf.get(..n) {
                    emit(s);
                }
                i += 2;
                start = i;
            }
            Some(&b) if is_name_start(b) => {
                let mut j = i + 1;
                while let Some(&d) = input.get(j) {
                    if !is_name_byte(d) {
                        break;
                    }
                    j += 1;
                }
                if let Some(name) = input.get(i + 1..j) {
                    // 名字超过 ENV_NAME_LEN 时查表必然不命中（表里不可能有更长的名字），
                    // 于是走"未定义 ⇒ 空串"这一条，不需要额外分支。
                    if let Some(n) = lookup(name, &mut scratch) {
                        if let Some(v) = scratch.get(..n) {
                            emit(v);
                        }
                    }
                }
                i = j;
                start = j;
            }
            // '$' 后面不是名字起始字符（行尾 / 数字 / '$' / 空格...）：'$' 本身原样输出。
            _ => {
                if let Some(one) = input.get(i..i + 1) {
                    emit(one);
                }
                i += 1;
                start = i;
            }
        }
    }
    if let Some(tail) = input.get(start..) {
        emit(tail);
    }
}

/// 把展开结果写进一段**连续**缓冲，返回长度。装不下 ⇒ `Err(TooLong)`（不截断）。
///
/// 产品路径今天不调用它（`cmd_echo` 走流式，见模块头约束 1）；它是给
/// "参数也要展开"那一刀准备的入口，并直接由宿主单测打边界。
pub fn expand_into<B: Words>(
    b: &B,
    input: &[u8],
    out: &mut [u8],
    status: u8,
) -> Result<usize, ExpandError> {
    let mut n = 0usize;
    let mut overflow = false;
    let mut sink = |chunk: &[u8]| {
        if overflow {
            return;
        }
        match n.checked_add(chunk.len()) {
            Some(end) if end <= out.len() => match out.get_mut(n..end) {
                Some(dst) => {
                    dst.copy_from_slice(chunk);
                    n = end;
                }
                None => overflow = true,
            },
            _ => overflow = true,
        }
    };
    expand_with(input, status, |name, dst| store_get(b, name, dst), &mut sink);
    if overflow {
        Err(ExpandError::TooLong)
    } else {
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// 宿主用的内存后端：与 `Prod` 同形（同样是**常量下标**接口），
    /// 但格子是可改的 `RefCell`，且每张表独立——用例之间互不影响。
    struct Mem {
        names: RefCell<[u64; ENV_MAX * NAME_WORDS]>,
        values: RefCell<[u64; ENV_MAX * VALUE_WORDS]>,
        name_lens: RefCell<[u8; ENV_MAX]>,
        value_lens: RefCell<[u8; ENV_MAX]>,
        used: RefCell<u8>,
    }

    impl Mem {
        fn new() -> Self {
            Mem {
                names: RefCell::new([0u64; ENV_MAX * NAME_WORDS]),
                values: RefCell::new([0u64; ENV_MAX * VALUE_WORDS]),
                name_lens: RefCell::new([0u8; ENV_MAX]),
                value_lens: RefCell::new([0u8; ENV_MAX]),
                used: RefCell::new(0),
            }
        }
    }

    impl Words for Mem {
        fn name_word<const K: usize, const W: usize>(&self) -> u64 {
            self.names.borrow().get(K * NAME_WORDS + W).copied().unwrap_or(0)
        }
        fn set_name_word<const K: usize, const W: usize>(&self, v: u64) {
            if let Some(c) = self.names.borrow_mut().get_mut(K * NAME_WORDS + W) {
                *c = v;
            }
        }
        fn value_word<const K: usize, const W: usize>(&self) -> u64 {
            self.values.borrow().get(K * VALUE_WORDS + W).copied().unwrap_or(0)
        }
        fn set_value_word<const K: usize, const W: usize>(&self, v: u64) {
            if let Some(c) = self.values.borrow_mut().get_mut(K * VALUE_WORDS + W) {
                *c = v;
            }
        }
        fn name_len<const K: usize>(&self) -> u8 {
            self.name_lens.borrow().get(K).copied().unwrap_or(0)
        }
        fn set_name_len<const K: usize>(&self, v: u8) {
            if let Some(c) = self.name_lens.borrow_mut().get_mut(K) {
                *c = v;
            }
        }
        fn value_len<const K: usize>(&self) -> u8 {
            self.value_lens.borrow().get(K).copied().unwrap_or(0)
        }
        fn set_value_len<const K: usize>(&self, v: u8) {
            if let Some(c) = self.value_lens.borrow_mut().get_mut(K) {
                *c = v;
            }
        }
        fn used(&self) -> u8 {
            *self.used.borrow()
        }
        fn set_used(&self, v: u8) {
            *self.used.borrow_mut() = v;
        }
    }

    fn t() -> Mem {
        Mem::new()
    }

    /// 展开成 `Vec` 便于断言。
    fn ex(m: &Mem, input: &[u8], status: u8) -> Vec<u8> {
        let mut out = [0u8; 256];
        match expand_into(m, input, &mut out, status) {
            Ok(n) => out[..n].to_vec(),
            Err(_) => b"<TOOLONG>".to_vec(),
        }
    }

    #[test]
    fn set_then_get() {
        let e = t();
        assert_eq!(store_set(&e, b"FOO", b"bar"), Ok(()));
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"FOO", &mut buf), Some(3));
        assert_eq!(buf.get(..3), Some(&b"bar"[..]));
        assert_eq!(e.used(), 1);
    }

    #[test]
    fn undefined_is_none() {
        let e = t();
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"NOPE", &mut buf), None);
    }

    #[test]
    fn overwrite_does_not_grow_table() {
        let e = t();
        assert_eq!(store_set(&e, b"FOO", b"1"), Ok(()));
        assert_eq!(store_set(&e, b"FOO", b"22"), Ok(()));
        assert_eq!(e.used(), 1);
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"FOO", &mut buf), Some(2));
        assert_eq!(buf.get(..2), Some(&b"22"[..]));
    }

    #[test]
    fn empty_value_is_defined() {
        let e = t();
        assert_eq!(store_set(&e, b"FOO", b""), Ok(()));
        assert_eq!(e.used(), 1);
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"FOO", &mut buf), Some(0));
        assert!(store_unset(&e, b"FOO"));
        assert!(!store_unset(&e, b"FOO"));
        assert_eq!(e.used(), 0);
    }

    #[test]
    fn name_too_long_is_error_not_truncation() {
        let e = t();
        let name = [b'A'; ENV_NAME_LEN + 1];
        assert_eq!(store_set(&e, &name, b"x"), Err(EnvError::NameTooLong));
        assert_eq!(e.used(), 0);
        // 边界恰好 ENV_NAME_LEN 字节：允许
        let ok = [b'A'; ENV_NAME_LEN];
        assert_eq!(store_set(&e, &ok, b"x"), Ok(()));
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, &ok, &mut buf), Some(1));
    }

    #[test]
    fn value_too_long_is_error_not_truncation() {
        let e = t();
        let v = [b'v'; ENV_VALUE_LEN + 1];
        assert_eq!(store_set(&e, b"FOO", &v), Err(EnvError::ValueTooLong));
        assert_eq!(e.used(), 0);
        let ok = [b'v'; ENV_VALUE_LEN];
        assert_eq!(store_set(&e, b"FOO", &ok), Ok(()));
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"FOO", &mut buf), Some(ENV_VALUE_LEN));
    }

    #[test]
    fn table_full_is_error_and_keeps_old_values() {
        let e = t();
        // ENV_MAX = 16：用 A0..A9 + B0..B5 这样的两位名字，保证互不撞名。
        let mut i = 0usize;
        while i < ENV_MAX {
            let mut name = [b'A', b'0'];
            name[0] = b'A' + (i / 10) as u8;
            name[1] = b'0' + (i % 10) as u8;
            assert_eq!(store_set(&e, &name, b"v"), Ok(()), "slot {}", i);
            i += 1;
        }
        assert_eq!(usize::from(e.used()), ENV_MAX);
        assert_eq!(store_set(&e, b"OVERFLOW", b"x"), Err(EnvError::TableFull));
        // 表满时**覆盖已有**仍然可行（不占新槽）
        assert_eq!(store_set(&e, b"A0", b"z"), Ok(()));
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"A0", &mut buf), Some(1));
        assert_eq!(buf.get(..1), Some(&b"z"[..]));
        assert_eq!(usize::from(e.used()), ENV_MAX);
    }

    #[test]
    fn bad_names_rejected() {
        let e = t();
        assert_eq!(store_set(&e, b"", b"x"), Err(EnvError::BadName));
        assert_eq!(store_set(&e, b"1FOO", b"x"), Err(EnvError::BadName));
        assert_eq!(store_set(&e, b"FO O", b"x"), Err(EnvError::BadName));
        assert_eq!(store_set(&e, b"FO$O", b"x"), Err(EnvError::BadName));
        assert_eq!(e.used(), 0);
    }

    #[test]
    fn expand_defined_undefined_and_status() {
        let e = t();
        assert_eq!(store_set(&e, b"FOO", b"bar"), Ok(()));
        assert_eq!(ex(&e, b"$FOO", 0), b"bar".to_vec());
        assert_eq!(ex(&e, b"[$FOO]", 0), b"[bar]".to_vec());
        assert_eq!(ex(&e, b"[$NOPE]", 0), b"[]".to_vec());
        assert_eq!(ex(&e, b"s=$?", 7), b"s=7".to_vec());
        assert_eq!(ex(&e, b"a$?b", 0), b"a0b".to_vec());
        assert_eq!(ex(&e, b"$?", 255), b"255".to_vec());
        assert_eq!(ex(&e, b"$?", 100), b"100".to_vec());
    }

    #[test]
    fn expand_leaves_non_variables_alone() {
        let e = t();
        assert_eq!(store_set(&e, b"FOO", b"x"), Ok(()));
        // 裸 $ / 行尾 $
        assert_eq!(ex(&e, b"a$", 0), b"a$".to_vec());
        // $ 后接数字：不是名字起始字符 ⇒ 原样
        assert_eq!(ex(&e, b"$1", 0), b"$1".to_vec());
        // $$：两个都原样
        assert_eq!(ex(&e, b"$$", 0), b"$$".to_vec());
        // 双空格原样
        assert_eq!(ex(&e, b"a  b", 0), b"a  b".to_vec());
        // 值里的 $ 不二次展开
        assert_eq!(store_set(&e, b"RAW", b"$FOO"), Ok(()));
        assert_eq!(ex(&e, b"$RAW", 0), b"$FOO".to_vec());
        // 未定义变量夹在词中间 ⇒ 两侧字节都留着
        assert_eq!(ex(&e, b"pre$NOPE post", 0), b"pre post".to_vec());
        // 超过 ENV_NAME_LEN 的名字：查表不命中 ⇒ 空串（不是字面量）
        assert_eq!(ex(&e, b"[$ABCDEFGHIJKLMNOPQ]", 0), b"[]".to_vec());
    }

    #[test]
    fn expand_into_reports_overflow() {
        let e = t();
        assert_eq!(store_set(&e, b"V", &[b'x'; ENV_VALUE_LEN]), Ok(()));
        let mut small = [0u8; 8];
        assert_eq!(expand_into(&e, b"$V", &mut small, 0), Err(ExpandError::TooLong));
        let mut exact = [0u8; ENV_VALUE_LEN];
        assert_eq!(expand_into(&e, b"$V", &mut exact, 0), Ok(ENV_VALUE_LEN));
    }

    #[test]
    fn words_roundtrip_all_bytes() {
        // 每个字节值都要能进能出（含 0x00 / 0xFF）：值区是按字打包的，
        // 这一格专门盯"移位/掩码写错一位"——那种错在 ASCII 上看不出来。
        let e = t();
        let mut v = [0u8; ENV_VALUE_LEN];
        let mut i = 0usize;
        while i < ENV_VALUE_LEN {
            v[i] = i as u8;
            i += 1;
        }
        assert_eq!(store_set(&e, b"BIN", &v), Ok(()));
        let mut buf = [0u8; ENV_VALUE_LEN];
        assert_eq!(store_get(&e, b"BIN", &mut buf), Some(ENV_VALUE_LEN));
        assert_eq!(buf, v);
    }

    #[test]
    fn never_panics_on_garbage() {
        let e = t();
        assert_eq!(store_set(&e, b"AB", b"1"), Ok(()));
        let charset: [u8; 11] = [b'$', b'?', b'A', b'B', b'_', b'1', b' ', 0, 0xff, b'{', b'}'];
        let mut x = 0x1234_5678u32;
        for _ in 0..20_000 {
            let len = (x % 40) as usize;
            let mut v = Vec::new();
            for _ in 0..len {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                if let Some(&c) = charset.get((x % 11) as usize) {
                    v.push(c);
                }
            }
            let _ = ex(&e, &v, 3);
        }
    }
}
