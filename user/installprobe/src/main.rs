//! ADR-896（S3.2）Ring3 安装工具探针：同一份 CLI 逻辑在真实 ring3 上跑
//! mkfs.aurora / parttool / aurora-install 的 dry-run、错确认、正确确认与最终盘面校验，
//! 并验证块设备 syscall 的 capability 边界（guest 全拒、dev-only 可读不可写）。

#![no_std]
#![no_main]

use aurora_tools as tools;
use aurora_tools::out::Out;
use aurora_user_runtime as rt;
use aurorafs_mkfs::{format_token, install_token, mkfs_token, part_token};

const MAGIC: u64 = 0x4933_3250_524F_4245; // "I32PROBE"
const PORT: u8 = 3;
const ESP_SECTORS: u32 = 4096;
const ROOT_SECTORS: u32 = 2048;
const ESP_FIRST: u64 = 2048;
const ROOT_FIRST: u64 = 6144;
const BAK_HEADER: u64 = 512;
const GPTBAK_DATA_EXPECT: u64 = 5 * 512;
const ROOTBAK_DATA_EXPECT: u64 = 12 * 512;
const GPTBAK_EXPECT: u64 = BAK_HEADER + GPTBAK_DATA_EXPECT;
const ROOTBAK_EXPECT: u64 = BAK_HEADER + ROOTBAK_DATA_EXPECT;
const ZEROBAK_EXPECT: u64 = BAK_HEADER;
const ESP_IMG_PATH: &[u8] = b"/w/ESP.IMG";

// 信箱槽位（u64 数组；[0] 魔数、[1] 模式、[2] 完成哨兵、[3] 总状态 0=通过）。
const S_MAGIC: usize = 0;
const S_MODE: usize = 1;
const S_DONE: usize = 2;
const S_STATUS: usize = 3;
const S_DEV_PORT: usize = 4;
const S_DEV_SECTORS: usize = 5;
const S_SERIAL0: usize = 6;
const S_SERIAL1: usize = 7;
const S_MKFS_TOKEN: usize = 8;
const S_PART_TOKEN: usize = 9;
const S_INSTALL_TOKEN: usize = 10;
const S_LIST_RC: usize = 11;
const S_PART_DRY_RC: usize = 12;
const S_PART_WRONG_RC: usize = 13;
const S_PART_WRITE_RC: usize = 14;
const S_MKFS_DRY_RC: usize = 15;
const S_MKFS_WRONG_RC: usize = 16;
const S_MKFS_WRITE_RC: usize = 17;
const S_INSTALL_DRY_RC: usize = 18;
const S_INSTALL_WRONG_RC: usize = 19;
const S_INSTALL_NOERASE_RC: usize = 20;
const S_INSTALL_WRITE_RC: usize = 21;
const S_FLAGS: usize = 22;
const S_GPT_HEAD_OK: usize = 23;
const S_GPT_TAIL_OK: usize = 24;
const S_ROOT_MAGIC_OK: usize = 25;
const S_ESP_PAYLOAD_OK: usize = 26;
const S_GPTBAK_SIZE: usize = 27;
const S_ROOTBAK_SIZE: usize = 28;
const S_ESPBAK_SIZE: usize = 29;
const S_MKFSBAK_SIZE: usize = 30;
// mode2/mode3 结果
const S_ENUM_CODE: usize = 32;
const S_READ_CODE: usize = 33;
const S_WRITE_CODE: usize = 34;
const S_FLUSH_CODE: usize = 35;
const S_ENUM_N: usize = 36;

const F_PART_DRY_UNCHANGED: u64 = 1 << 0;
const F_PART_WRONG_UNCHANGED: u64 = 1 << 1;
const F_MKFS_DRY_UNCHANGED: u64 = 1 << 2;
const F_MKFS_WRONG_UNCHANGED: u64 = 1 << 3;
const F_INSTALL_DRY_ESP_UNCHANGED: u64 = 1 << 4;
const F_INSTALL_WRONG_ESP_UNCHANGED: u64 = 1 << 5;
const F_INSTALL_NOERASE_UNCHANGED: u64 = 1 << 6;

#[repr(C)]
struct Slots {
    v: [u64; 48],
}

#[link_section = ".slots"]
static SLOTS: Slots = Slots {
    v: [
        MAGIC, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ],
};

fn read_slot(index: usize) -> u64 {
    if index >= 48 {
        return 0;
    }
    let base = core::ptr::addr_of!(SLOTS) as *const u64;
    // SAFETY: SLOTS 是 'static 定长 [u64;48]；index < 48 已判界，单线程运行期读。
    unsafe { core::ptr::read_volatile(base.add(index)) }
}

fn write_slot(index: usize, value: u64) {
    if index >= 48 {
        return;
    }
    let base = core::ptr::addr_of!(SLOTS) as *mut u64;
    // SAFETY: SLOTS 是 'static 定长 [u64;48]；index < 48 已判界，内核只在探针 exit 后读。
    unsafe { core::ptr::write_volatile(base.add(index), value) }
}

struct Sink;
impl Out for Sink {
    fn write(&mut self, _bytes: &[u8]) {}
}

fn rd(lba: u64, buf: &mut [u8; 512]) -> Result<(), i64> {
    match rt::blk_read(PORT, lba, buf) {
        Ok(512) => Ok(()),
        Ok(_) => Err(rt::RTError::IO.0),
        Err(e) => Err(e.0),
    }
}

#[inline(never)]
fn sector_is_zero(lba: u64) -> bool {
    let mut buf = [0u8; 512];
    if rd(lba, &mut buf).is_err() {
        return false;
    }
    let mut i = 0usize;
    while i < 512 {
        if buf[i] != 0 {
            return false;
        }
        i += 1;
    }
    true
}

#[inline(never)]
fn sector_head_is(lba: u64, magic: &[u8]) -> bool {
    let mut buf = [0u8; 512];
    if rd(lba, &mut buf).is_err() {
        return false;
    }
    let mut i = 0usize;
    while i < magic.len() && i < 512 {
        if buf[i] != magic[i] {
            return false;
        }
        i += 1;
    }
    true
}

fn file_size(path: &[u8]) -> u64 {
    match rt::file_open(path, 0) {
        Ok(h) => {
            let size = match rt::file_stat(h) {
                Ok(st) => u64::from(st.size()),
                Err(_) => 0,
            };
            let _ = rt::handle_close(h);
            size
        }
        Err(_) => 0,
    }
}

fn file_has_size(path: &[u8], want: u64) -> bool {
    match rt::file_open(path, 0) {
        Ok(h) => {
            let ok = matches!(rt::file_stat(h), Ok(st) if u64::from(st.size()) == want);
            let _ = rt::handle_close(h);
            ok
        }
        Err(_) => false,
    }
}

fn make_wrong(mut tok: [u8; 16]) -> [u8; 16] {
    tok[0] = if tok[0] == b'0' { b'1' } else { b'0' };
    tok
}

fn build_payload(buf: &mut [u8; 1024]) {
    let magic = b"AURESP32";
    let mut i = 0usize;
    while i < 1024 {
        buf[i] = if i < 8 { magic[i] } else { ((i as u32).wrapping_mul(7).wrapping_add(0x3A) & 0xFF) as u8 };
        i += 1;
    }
}

fn call_install(args: &[&[u8]]) -> u8 {
    let mut sink = Sink;
    tools::install_main(args, &mut sink as &mut dyn Out)
}

fn call_part(args: &[&[u8]]) -> u8 {
    let mut sink = Sink;
    tools::parttool_main(args, &mut sink as &mut dyn Out)
}

fn call_mkfs(args: &[&[u8]]) -> u8 {
    let mut sink = Sink;
    tools::mkfs_main(args, &mut sink as &mut dyn Out)
}

#[inline(never)]
fn lba0_is_protective_mbr() -> bool {
    let mut buf = [0u8; 512];
    rd(0, &mut buf).is_ok() && buf[510] == 0x55 && buf[511] == 0xAA && buf[446 + 4] == 0xEE
}

#[inline(never)]
fn prepare_esp_file() -> bool {
    let mut payload = [0u8; 1024];
    build_payload(&mut payload);
    let ow = rt::overwrite_file(ESP_IMG_PATH, &payload);
    ow.err.is_none() && ow.written == 1024
}

#[inline(never)]
fn final_esp_payload_ok(esp_file_ok: bool) -> bool {
    if !esp_file_ok {
        return false;
    }
    let mut s0 = [0u8; 512];
    let mut s1 = [0u8; 512];
    if rd(ESP_FIRST, &mut s0).is_err() || rd(ESP_FIRST + 1, &mut s1).is_err() {
        return false;
    }
    let mut expect = [0u8; 1024];
    build_payload(&mut expect);
    let mut k = 0usize;
    while k < 512 {
        if s0[k] != expect[k] || s1[k] != expect[512 + k] {
            return false;
        }
        k += 1;
    }
    true
}

#[inline(never)]
fn part_sequence(part_wrong: &[u8; 16], part_hex: &[u8; 16], disk_sectors: u64) -> u64 {
    let mut flags = 0u64;
    let rc = call_part(&[b"write", b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x32"]);
    write_slot(S_PART_DRY_RC, u64::from(rc));
    if rc == 0 && sector_is_zero(0) {
        flags |= F_PART_DRY_UNCHANGED;
    }
    let rc = call_part(&[
        b"write", b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x32",
        b"--confirm", part_wrong,
    ]);
    write_slot(S_PART_WRONG_RC, u64::from(rc));
    if rc == 3 && sector_is_zero(0) {
        flags |= F_PART_WRONG_UNCHANGED;
    }
    let rc = call_part(&[
        b"write", b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x32",
        b"--confirm", part_hex,
    ]);
    write_slot(S_PART_WRITE_RC, u64::from(rc));
    let ok_gpt = lba0_is_protective_mbr();
    write_slot(S_GPT_HEAD_OK, u64::from(ok_gpt));
    let tail_lba = disk_sectors.saturating_sub(1);
    let ok_tail = sector_head_is(1, b"EFI PART") && sector_head_is(tail_lba, b"EFI PART");
    write_slot(S_GPT_TAIL_OK, u64::from(ok_tail));
    flags
}

#[inline(never)]
fn mkfs_sequence(mkfs_wrong: &[u8; 16], mkfs_hex: &[u8; 16]) -> u64 {
    let mut flags = 0u64;
    let rc = call_mkfs(&[b"3", b"--lba", b"6144"]);
    write_slot(S_MKFS_DRY_RC, u64::from(rc));
    if rc == 0 && sector_is_zero(ROOT_FIRST) {
        flags |= F_MKFS_DRY_UNCHANGED;
    }
    let rc = call_mkfs(&[b"3", b"--lba", b"6144", b"--confirm", mkfs_wrong]);
    write_slot(S_MKFS_WRONG_RC, u64::from(rc));
    if rc == 3 && sector_is_zero(ROOT_FIRST) {
        flags |= F_MKFS_WRONG_UNCHANGED;
    }
    let rc = call_mkfs(&[b"3", b"--part", b"2", b"--confirm", mkfs_hex]);
    write_slot(S_MKFS_WRITE_RC, u64::from(rc));
    let root_ok = rc == 0 && sector_head_is(ROOT_FIRST, b"AURORAFS");
    write_slot(S_ROOT_MAGIC_OK, u64::from(root_ok));
    flags
}

#[inline(never)]
fn install_sequence(install_wrong: &[u8; 16], install_hex: &[u8; 16]) -> u64 {
    let mut flags = 0u64;
    let dry_args: [&[u8]; 10] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--erase",
    ];
    let rc = call_install(&dry_args);
    write_slot(S_INSTALL_DRY_RC, u64::from(rc));
    if rc == 0 && sector_is_zero(ESP_FIRST) {
        flags |= F_INSTALL_DRY_ESP_UNCHANGED;
    }
    let wrong_args: [&[u8]; 12] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--erase", b"--confirm", install_wrong,
    ];
    let rc = call_install(&wrong_args);
    write_slot(S_INSTALL_WRONG_RC, u64::from(rc));
    if rc == 3 && sector_is_zero(ESP_FIRST) {
        flags |= F_INSTALL_WRONG_ESP_UNCHANGED;
    }
    let noerase: [&[u8]; 11] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--confirm", install_hex,
    ];
    let rc = call_install(&noerase);
    write_slot(S_INSTALL_NOERASE_RC, u64::from(rc));
    if rc == 3 && sector_is_zero(ESP_FIRST) {
        flags |= F_INSTALL_NOERASE_UNCHANGED;
    }
    let full_args: [&[u8]; 12] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--erase", b"--confirm", install_hex,
    ];
    let rc = call_install(&full_args);
    write_slot(S_INSTALL_WRITE_RC, u64::from(rc));
    flags
}

#[inline(never)]
fn final_disk_ok(install_rc: u8, esp_file_ok: bool, flags: u64, ok_gpt: bool, ok_tail: bool, root_ok: bool) -> bool {
    let final_payload_ok = install_rc == 0
        && sector_head_is(ROOT_FIRST, b"AURORAFS")
        && final_esp_payload_ok(esp_file_ok);
    write_slot(S_ESP_PAYLOAD_OK, u64::from(final_payload_ok));
    write_slot(
        S_GPTBAK_SIZE,
        file_size(tools::block::PATH_GPTBAK) + file_size(tools::block::PATH_GPTBAK_DAT),
    );
    write_slot(
        S_ROOTBAK_SIZE,
        file_size(tools::block::PATH_ROOTBAK) + file_size(tools::block::PATH_ROOTBAK_DAT),
    );
    write_slot(
        S_ESPBAK_SIZE,
        file_size(tools::block::PATH_ESPBAK) + file_size(tools::block::PATH_ESPBAK_DAT),
    );
    write_slot(
        S_MKFSBAK_SIZE,
        file_size(tools::block::PATH_MKFSBAK) + file_size(tools::block::PATH_MKFSBAK_DAT),
    );
    let baks_ok = file_has_size(tools::block::PATH_GPTBAK, BAK_HEADER)
        && file_has_size(tools::block::PATH_GPTBAK_DAT, GPTBAK_DATA_EXPECT)
        && file_has_size(tools::block::PATH_ROOTBAK, BAK_HEADER)
        && file_has_size(tools::block::PATH_ROOTBAK_DAT, ROOTBAK_DATA_EXPECT)
        && file_has_size(tools::block::PATH_ESPBAK, BAK_HEADER)
        && file_has_size(tools::block::PATH_ESPBAK_DAT, 0)
        && file_has_size(tools::block::PATH_MKFSBAK, BAK_HEADER)
        && file_has_size(tools::block::PATH_MKFSBAK_DAT, 0);
    write_slot(S_FLAGS, flags);
    read_slot(S_LIST_RC) == 0
        && read_slot(S_PART_DRY_RC) == 0
        && read_slot(S_PART_WRONG_RC) == 3
        && read_slot(S_PART_WRITE_RC) == 0
        && read_slot(S_MKFS_DRY_RC) == 0
        && read_slot(S_MKFS_WRONG_RC) == 3
        && read_slot(S_MKFS_WRITE_RC) == 0
        && read_slot(S_INSTALL_DRY_RC) == 0
        && read_slot(S_INSTALL_WRONG_RC) == 3
        && read_slot(S_INSTALL_NOERASE_RC) == 3
        && read_slot(S_INSTALL_WRITE_RC) == 0
        && flags == (F_PART_DRY_UNCHANGED
            | F_PART_WRONG_UNCHANGED
            | F_MKFS_DRY_UNCHANGED
            | F_MKFS_WRONG_UNCHANGED
            | F_INSTALL_DRY_ESP_UNCHANGED
            | F_INSTALL_WRONG_ESP_UNCHANGED
            | F_INSTALL_NOERASE_UNCHANGED)
        && ok_gpt
        && ok_tail
        && root_ok
        && final_payload_ok
        && baks_ok
        && read_slot(S_GPTBAK_SIZE) == GPTBAK_EXPECT
        && read_slot(S_ROOTBAK_SIZE) == ROOTBAK_EXPECT
        && read_slot(S_ESPBAK_SIZE) == ZEROBAK_EXPECT
        && read_slot(S_MKFSBAK_SIZE) == ZEROBAK_EXPECT
}

#[inline(never)]
fn mode_root() -> u64 {
    write_slot(S_DEV_PORT, u64::from(PORT));
    let dev = match tools::block::find_device(PORT) {
        Ok(Some(d)) => d,
        _ => return 1,
    };
    write_slot(S_DEV_SECTORS, dev.sectors);
    let mut sbuf = [0u8; 16];
    let serial = dev.serial_bytes();
    let mut i = 0usize;
    while i < serial.len() && i < 16 {
        sbuf[i] = serial[i];
        i += 1;
    }
    let mut s0 = [0u8; 8];
    let mut s1 = [0u8; 8];
    s0.copy_from_slice(&sbuf[0..8]);
    s1.copy_from_slice(&sbuf[8..16]);
    write_slot(S_SERIAL0, u64::from_le_bytes(s0));
    write_slot(S_SERIAL1, u64::from_le_bytes(s1));

    let t_mkfs = mkfs_token(serial, ROOT_SECTORS);
    let t_part = part_token(serial, ESP_SECTORS, ROOT_SECTORS);
    let t_install = install_token(serial, ESP_SECTORS, ROOT_SECTORS);
    write_slot(S_MKFS_TOKEN, t_mkfs);
    write_slot(S_PART_TOKEN, t_part);
    write_slot(S_INSTALL_TOKEN, t_install);
    let mut mkfs_hex = [0u8; 16];
    let mut part_hex = [0u8; 16];
    let mut install_hex = [0u8; 16];
    format_token(t_mkfs, &mut mkfs_hex);
    format_token(t_part, &mut part_hex);
    format_token(t_install, &mut install_hex);
    let mkfs_wrong = make_wrong(mkfs_hex);
    let part_wrong = make_wrong(part_hex);
    let install_wrong = make_wrong(install_hex);

    // --list
    let rc = call_install(&[b"--list"]);
    write_slot(S_LIST_RC, u64::from(rc));

    let mut flags = part_sequence(&part_wrong, &part_hex, dev.sectors);
    flags |= mkfs_sequence(&mkfs_wrong, &mkfs_hex);
    let esp_file_ok = prepare_esp_file();
    flags |= install_sequence(&install_wrong, &install_hex);
    let ok_gpt = read_slot(S_GPT_HEAD_OK) != 0;
    let ok_tail = read_slot(S_GPT_TAIL_OK) != 0;
    let root_ok = read_slot(S_ROOT_MAGIC_OK) != 0;
    let install_rc = read_slot(S_INSTALL_WRITE_RC) as u8;
    if final_disk_ok(install_rc, esp_file_ok, flags, ok_gpt, ok_tail, root_ok) {
        0
    } else {
        1
    }
}

fn write_slot_rc(index: usize) -> u64 {
    read_slot(index)
}

#[inline(never)]
fn mode_guest() -> u64 {
    let mut raw = [0u8; 512];
    let enum_code = match rt::blk_enum(0, &mut raw) {
        Ok(_) => 0i64,
        Err(e) => e.0,
    };
    let sector = [0u8; 512];
    let read_code = match rt::blk_read(PORT, 0, &mut [0u8; 512]) {
        Ok(_) => 0i64,
        Err(e) => e.0,
    };
    let write_code = match rt::blk_write(PORT, 0, &sector) {
        Ok(_) => 0i64,
        Err(e) => e.0,
    };
    let flush_code = match rt::blk_flush(PORT) {
        Ok(()) => 0i64,
        Err(e) => e.0,
    };
    write_slot(S_ENUM_CODE, enum_code as u64);
    write_slot(S_READ_CODE, read_code as u64);
    write_slot(S_WRITE_CODE, write_code as u64);
    write_slot(S_FLUSH_CODE, flush_code as u64);
    if enum_code == -4 && read_code == -4 && write_code == -4 && flush_code == -4 {
        0
    } else {
        1
    }
}

#[inline(never)]
fn mode_dev_only() -> u64 {
    let mut raw = [0u8; 512];
    let (enum_n, enum_code) = match rt::blk_enum(0, &mut raw) {
        Ok((_next, n)) => (n as i64, 0i64),
        Err(e) => (0, e.0),
    };
    let sector = [0u8; 512];
    let read_code = match rt::blk_read(PORT, 0, &mut [0u8; 512]) {
        Ok(512) => 0i64,
        Ok(_) => -7,
        Err(e) => e.0,
    };
    let write_code = match rt::blk_write(PORT, 0, &sector) {
        Ok(_) => 0i64,
        Err(e) => e.0,
    };
    let flush_code = match rt::blk_flush(PORT) {
        Ok(()) => 0i64,
        Err(e) => e.0,
    };
    write_slot(S_ENUM_CODE, enum_code as u64);
    write_slot(S_ENUM_N, enum_n as u64);
    write_slot(S_READ_CODE, read_code as u64);
    write_slot(S_WRITE_CODE, write_code as u64);
    write_slot(S_FLUSH_CODE, flush_code as u64);
    if enum_code == 0 && enum_n > 0 && read_code == 0 && write_code == -4 && flush_code == -4 {
        0
    } else {
        1
    }
}

#[no_mangle]
pub extern "C" fn _start(_si_va: u64) -> ! {
    let mode = read_slot(S_MODE);
    let status = match mode {
        1 => mode_root(),
        2 => mode_guest(),
        3 => mode_dev_only(),
        _ => 9,
    };
    write_slot(S_STATUS, status);
    write_slot(S_DONE, 0xD04E_0001);
    rt::exit(if status == 0 { 0 } else { 1 })
}

#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    write_slot(S_STATUS, 0xDEAD);
    write_slot(S_DONE, 0xD04E_0001);
    rt::exit(6)
}