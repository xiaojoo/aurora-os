//! ADR-900（S3.3）Ring3 `aurora-store` CLI 端到端探针。
//!
//! 在真盘上先把 `store-demo.aurpkg` 写到 `/w/STORE.PKG`，然后调用产品 CLI 逻辑
//! `aurora_tools::store_main`（与 `kernel/fixtures/aurora-store.elf` 同一份代码）做：
//! ① 首次安装成功；② 同包重装失败（COW 校验阶段拒绝重复路径，不新发布根）；
//! ③ 不存在的包路径失败。结果写回 `.slots` 由内核 ktest 读回并统一 clean-up。

#![no_std]
#![no_main]

use aurora_tools as tools;
use aurora_tools::out::Out;
use aurora_user_runtime as rt;

const MAGIC: u64 = 0x5354_4F52_4550_524F; // "STOREPRO"
const PKG: &[u8] = include_bytes!("../../../kernel/fixtures/store-demo.aurpkg");
const PKG_PATH: &[u8] = b"/w/STORE.PKG";

#[repr(C)]
struct Slots {
    v: [u64; 16],
}

#[link_section = ".slots"]
static SLOTS: Slots = Slots { v: [MAGIC, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0] };

fn write_slot(i: usize, value: u64) {
    if i >= 16 {
        return;
    }
    let base = core::ptr::addr_of!(SLOTS) as *mut u64;
    // SAFETY: SLOTS 是 'static 定长 [u64;16]；i < 16 已判界，单线程运行期写。
    unsafe { core::ptr::write_volatile(base.add(i), value) }
}

struct Sink;
impl Out for Sink {
    fn write(&mut self, _bytes: &[u8]) {}
}

#[no_mangle]
pub extern "C" fn _start(_si_va: u64) -> ! {
    write_slot(0, MAGIC);
    let ow = rt::overwrite_file(PKG_PATH, PKG);
    write_slot(1, ow.written as u64);
    write_slot(2, ow.err.map(|e| (-e.0) as u64).unwrap_or(0));
    if ow.err.is_some() || ow.written as usize != PKG.len() {
        write_slot(3, 1);
        write_slot(15, 1);
        rt::exit(1);
    }
    let mut sink = Sink;
    let args_ok: [&[u8]; 8] = [
        b"aurora-store", b"install", b"--disk", b"3", b"--root-lba", b"6144", b"--pkg", PKG_PATH,
    ];
    let rc1 = tools::store_main(&args_ok, &mut sink as &mut dyn Out);
    write_slot(4, u64::from(rc1));
    // 同包重装：所有路径已存在 ⇒ Validate 阶段拒绝，不应发布新根。
    let rc2 = tools::store_main(&args_ok, &mut sink as &mut dyn Out);
    write_slot(5, u64::from(rc2));
    // 缺包路径。
    let args_missing: [&[u8]; 8] = [
        b"aurora-store", b"install", b"--disk", b"3", b"--root-lba", b"6144", b"--pkg", b"/w/NOPE.PKG",
    ];
    let rc3 = tools::store_main(&args_missing, &mut sink as &mut dyn Out);
    write_slot(6, u64::from(rc3));
    // 无权限：guest 凭据下 CLI 应走内核 -EACCES，但探针只跑 root；
    // 由 ktest 另起 guest 模式验证（见 t_store_cli 的第二次启动）。
    let status = if rc1 == 0 && rc2 != 0 && rc3 != 0 { 0 } else { 2 };
    write_slot(3, status);
    write_slot(15, 1);
    rt::exit(status)
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    rt::exit(6)
}