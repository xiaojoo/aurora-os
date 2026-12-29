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

const S_VIRTIO_ID: usize = 37;
const S_NVME_ID: usize = 38;
const S_VIRTIO_READ: usize = 39;
const S_VIRTIO_WRITE: usize = 40;
const S_VIRTIO_FLUSH: usize = 41;
const S_NVME_READ: usize = 42;
const S_NVME_WRITE: usize = 43;
const S_NVME_FLUSH: usize = 44;
const S_VIRTIO_VERIFY: usize = 45;
const S_NVME_VERIFY: usize = 46;
/// mode5 输入：ktest 预先授予的挂载能力句柄。
const S_MOUNT_HANDLE: usize = 47;
// mode5 结果（复用 31..36，与 mode1..4 的槽位语义不重叠使用）。
const S_PRES_RC: usize = 31;
const S_PRES_SKELETON: usize = 32;
const S_PRES_ESP: usize = 33;
const S_PRES_GPT_KEPT: usize = 34;
const S_PRES_RESTORE_RC: usize = 35;
const S_PRES_RESTORED: usize = 36;
// mode6 结果（整盘 v3 备份 + --restore --auto；同样复用 31..36）。
const S_FULL_RC: usize = 31;
const S_FULL_CORRUPTED: usize = 32;
const S_FULL_RESTORE_RC: usize = 33;
const S_FULL_RESTORED: usize = 34;
const S_FULL_BAK_BYTES: usize = 35;
const S_FULL_BAK_OK: usize = 36;
// mode7/8 真实断电注入（ADR-898 §五）：断电前标记 + 断电后自动恢复。
const PC_LBAS: [u64; 6] = [1, 2, 100, 6144, 6145, 32767];
const PC_MARKER: &[u8] = b"/w/PWRKEY.TXT";
const PC_READY: &[u8] = b"POWER-CUT-READY";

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
    if rc == 3 && sector_head_u64(0) == Some(0) {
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

fn sector_head_u64(lba: u64) -> Option<u64> {
    let mut buf = [0u8; 512];
    rd(lba, &mut buf).ok()?;
    Some(u64::from_le_bytes(buf[..8].try_into().ok()?))
}

#[inline(never)]
fn mkfs_sequence(mkfs_wrong: &[u8; 16], mkfs_hex: &[u8; 16]) -> u64 {
    let mut flags = 0u64;
    // 用例自足：前序 ktest（t_store_install 等）可能已写过根分区；
    // dry/wrong 的判据是"字节没有变"，不是"本来就是零"。
    let root_before = sector_head_u64(ROOT_FIRST);
    let rc = call_mkfs(&[b"3", b"--lba", b"6144"]);
    write_slot(S_MKFS_DRY_RC, u64::from(rc));
    if rc == 0 && sector_head_u64(ROOT_FIRST) == root_before {
        flags |= F_MKFS_DRY_UNCHANGED;
    }
    let rc = call_mkfs(&[b"3", b"--lba", b"6144", b"--confirm", mkfs_wrong]);
    write_slot(S_MKFS_WRONG_RC, u64::from(rc));
    if rc == 3 && sector_head_u64(ROOT_FIRST) == root_before {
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
    let esp_before = sector_head_u64(ESP_FIRST);
    let dry_args: [&[u8]; 10] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--erase",
    ];
    let rc = call_install(&dry_args);
    write_slot(S_INSTALL_DRY_RC, u64::from(rc));
    if rc == 0 && sector_head_u64(ESP_FIRST) == esp_before {
        flags |= F_INSTALL_DRY_ESP_UNCHANGED;
    }
    let wrong_args: [&[u8]; 12] = [
        b"3", b"--esp-sectors", b"4096", b"--root-sectors", b"2048", b"--seed", b"0x51",
        b"--esp-image", b"/w/ESP.IMG", b"--erase", b"--confirm", install_wrong,
    ];
    let rc = call_install(&wrong_args);
    write_slot(S_INSTALL_WRONG_RC, u64::from(rc));
    if rc == 3 && sector_head_u64(ESP_FIRST) == esp_before {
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
    let gpt_dat = file_size(tools::block::PATH_GPTBAK_DAT);
    let root_dat = file_size(tools::block::PATH_ROOTBAK_DAT);
    let esp_dat = file_size(tools::block::PATH_ESPBAK_DAT);
    let mkfs_dat = file_size(tools::block::PATH_MKFSBAK_DAT);
    let baks_ok = file_has_size(tools::block::PATH_GPTBAK, BAK_HEADER)
        && gpt_dat == GPTBAK_DATA_EXPECT
        && file_has_size(tools::block::PATH_ROOTBAK, BAK_HEADER)
        && root_dat == ROOTBAK_DATA_EXPECT
        && file_has_size(tools::block::PATH_ESPBAK, BAK_HEADER)
        && esp_dat <= ROOTBAK_DATA_EXPECT
        && file_has_size(tools::block::PATH_MKFSBAK, BAK_HEADER)
        && mkfs_dat <= ROOTBAK_DATA_EXPECT;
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
        && read_slot(S_GPTBAK_SIZE) == BAK_HEADER + gpt_dat
        && read_slot(S_ROOTBAK_SIZE) == BAK_HEADER + root_dat
        && read_slot(S_ESPBAK_SIZE) == BAK_HEADER + esp_dat
        && read_slot(S_MKFSBAK_SIZE) == BAK_HEADER + mkfs_dat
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

#[inline(never)]
fn rw_probe_backend(dev: tools::block::Device, slots: (usize, usize, usize, usize)) -> bool {
    let (read_i, write_i, flush_i, verify_i) = slots;
    let mut zero = [0u8; 512];
    let read_rc = match rt::blk_read(dev.port, 0, &mut zero) {
        Ok(512) => 0i64,
        Ok(_) => -7,
        Err(e) => e.0,
    };
    write_slot(read_i, read_rc as u64);
    if dev.sectors == 0 {
        write_slot(verify_i, 0);
        return false;
    }
    let lba = dev.sectors - 1;
    let mut want = [0u8; 512];
    let mut k = 0usize;
    while k < 512 {
        want[k] = ((k as u32).wrapping_mul(13).wrapping_add(0x5A) & 0xFF) as u8;
        k += 1;
    }
    let write_rc = match rt::blk_write(dev.port, lba, &want) {
        Ok(512) => 0i64,
        Ok(_) => -7,
        Err(e) => e.0,
    };
    write_slot(write_i, write_rc as u64);
    let flush_rc = match rt::blk_flush(dev.port) {
        Ok(()) => 0i64,
        Err(e) => e.0,
    };
    write_slot(flush_i, flush_rc as u64);
    let mut got = [0u8; 512];
    let verify_ok = match rt::blk_read(dev.port, lba, &mut got) {
        Ok(512) => got == want,
        _ => false,
    };
    write_slot(verify_i, u64::from(verify_ok));
    read_rc == 0 && write_rc == 0 && flush_rc == 0 && verify_ok
}

#[inline(never)]
fn mode_backends() -> u64 {
    let mut devs = [tools::block::Device::EMPTY; 16];
    let count = match tools::block::enumerate(&mut devs) {
        Ok(n) => n,
        Err(_) => return 1,
    };
    let mut virtio: Option<tools::block::Device> = None;
    let mut nvme: Option<tools::block::Device> = None;
    let mut i = 0usize;
    while i < count {
        let port = devs[i].port;
        if (0x40..0x80).contains(&port) && virtio.is_none() {
            virtio = Some(devs[i]);
        } else if port == 0x80 && nvme.is_none() {
            nvme = Some(devs[i]);
        }
        i += 1;
    }
    write_slot(S_VIRTIO_ID, virtio.map_or(0, |d| u64::from(d.port)));
    write_slot(S_NVME_ID, nvme.map_or(0, |d| u64::from(d.port)));
    let v_ok = virtio.map_or(false, |d| {
        rw_probe_backend(d, (S_VIRTIO_READ, S_VIRTIO_WRITE, S_VIRTIO_FLUSH, S_VIRTIO_VERIFY))
    });
    let n_ok = nvme.map_or(false, |d| {
        rw_probe_backend(d, (S_NVME_READ, S_NVME_WRITE, S_NVME_FLUSH, S_NVME_VERIFY))
    });
    if v_ok && n_ok { 0 } else { 1 }
}

#[inline(never)]
#[inline(never)]
fn write_fixture(path: &[u8], prefix: &[u8], len: usize) -> Result<(), (u64, u64)> {
    let mut buf = [0u8; 2048];
    if len == 0 || len > buf.len() {
        return Err((0, 0));
    }
    let mut i = 0usize;
    while i < len {
        buf[i] = if i < prefix.len() {
            prefix[i]
        } else {
            ((i as u32).wrapping_mul(29).wrapping_add(0xA7) & 0xFF) as u8
        };
        i += 1;
    }
    let ow = rt::overwrite_file(path, &buf[..len]);
    if ow.err.is_none() && ow.written == len {
        Ok(())
    } else {
        Err((ow.written as u64, ow.err.map(|e| e.0 as u64).unwrap_or(0)))
    }
}

fn dec_u64(mut v: u64, out: &mut [u8; 24]) -> &[u8] {
    let mut tmp = [0u8; 24];
    let mut n = 0usize;
    if v == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while v > 0 && n < tmp.len() {
            tmp[n] = b'0' + (v % 10) as u8;
            v /= 10;
            n += 1;
        }
    }
    let mut i = 0usize;
    while i < n {
        out[i] = tmp[n - 1 - i];
        i += 1;
    }
    &out[..n]
}

fn read_prefix(path: &[u8], want: &[u8]) -> bool {
    match rt::file_open(path, 0) {
        Ok(h) => {
            let mut buf = [0u8; 64];
            let n = match rt::file_read(h, &mut buf) {
                Ok(n) => n,
                Err(_) => 0,
            };
            let _ = rt::handle_close(h);
            n >= want.len() && &buf[..want.len()] == want
        }
        Err(_) => false,
    }
}

fn mount_root_partition(port: u8, mh: u64) -> bool {
    let empty = tools::parttool::PartRec {
        index: 0,
        first: 0,
        last: 0,
        type_guid: [0u8; 16],
    };
    let mut parts = [empty; 8];
    let n = match tools::parttool::read_partitions(port, &mut parts) {
        Ok(n) => n,
        Err(_) => return false,
    };
    let mut guid: Option<[u8; 16]> = None;
    let mut i = 0usize;
    while i < n {
        if parts[i].type_guid == aurorafs_mkfs::gpt::LINUX_DATA_GUID {
            guid = Some(parts[i].type_guid);
            // unique_guid 需直接从 GPT 条目读；这里另取
            match tools::parttool::partition_unique_guid(port, parts[i].index) {
                Ok(g) => {
                    guid = Some(g);
                    break;
                }
                Err(_) => {}
            }
        }
        i += 1;
    }
    let Some(g) = guid else { return false };
    let text = tools::parttool::format_guid(&g);
    let mut src = [0u8; 91];
    src[..9].copy_from_slice(b"PARTUUID=");
    src[9..45].copy_from_slice(&text);
    rt::mount(&src[..45], b"/PROJECT", 2, 0, mh).is_ok()
}

#[inline(never)]
fn fnv512(buf: &[u8; 512]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    let mut i = 0usize;
    while i < 512 {
        h ^= u64::from(buf[i]);
        h = h.wrapping_mul(0x100000001b3);
        i += 1;
    }
    h
}

#[inline(never)]
fn sector_hash(lba: u64) -> Option<u64> {
    let mut buf = [0u8; 512];
    rd(lba, &mut buf).ok()?;
    Some(fnv512(&buf))
}

#[inline(never)]
fn fat32_boot_ok(lba: u64) -> bool {
    let mut buf = [0u8; 512];
    rd(lba, &mut buf).is_ok()
        && &buf[82..90] == b"FAT32   "
        && &buf[510..512] == &[0x55, 0xAA]
}

#[inline(never)]
fn sector_starts_with(lba: u64, prefix: &[u8]) -> bool {
    let mut buf = [0u8; 512];
    rd(lba, &mut buf).is_ok() && &buf[..prefix.len()] == prefix
}

/// mode5 的入参数组与所有校验都走独立小函数，避免在 4 KiB 用户栈上叠加
/// 512B 扇区缓冲与 install_main 调用帧（此前实测栈溢出 #PF）。
#[inline(never)]
fn mode_preserve_install() -> u64 {
    let dev = match tools::block::find_device(PORT) {
        Ok(Some(d)) => d,
        _ => return 1,
    };
    let mut mh = read_slot(S_MOUNT_HANDLE);
    let mut spin = 0u64;
    while mh == 0 && spin < 50_000_000 {
        core::hint::spin_loop();
        mh = read_slot(S_MOUNT_HANDLE);
        spin += 1;
    }
    if mh == 0 {
        return 1;
    }
    // `/w` 根只有一簇 16 个目录项：模式1 已留下 8 个备份文件 + ESP.IMG，
    // 再加 6 个装配/骨架源文件会满。`/w` 是测试用可写卷，这里先删掉本模式用不到
    // 的 ESP.IMG 与 MKFS 备份（保留 GPT/ROOT/ESP 备份，安装器会原位重写它们）。
    let _ = rt::fs_unlink(b"/w/ESP.IMG");
    let _ = rt::fs_unlink(b"/w/MKFSBAK.BIN");
    let _ = rt::fs_unlink(b"/w/MKFSBAK.DAT");
    // ESP 四组件与 rootfs 骨架源都放在可写根 /w 下（目录本身存在，文件名 8.3/LFN 合法）。
    let files_ok = {
        let fixtures: [(&[u8], &[u8], usize); 6] = [
            (b"/w/BOOTX64.EFI", b"MBOOT-X64!", 1536),
            (b"/w/LIMINE.CNF", b"timeout: 0\n", 64),
            (b"/w/LIMINE.SYS", b"MLIMINE-SYS!", 1024),
            (b"/w/KERNEL.ELF", b"MKERNEL-ELF!", 700),
            (b"/w/INIT.ELF", b"INIT_SKELETON!", 1300),
            (b"/w/MOTD.TXT", b"AURORA-S3.2-MOTD\n", 17),
        ];
        let mut ok = true;
        let mut i = 0usize;
        while i < fixtures.len() {
            let (p, pre, n) = fixtures[i];
            if let Err((w, e)) = write_fixture(p, pre, n) {
                write_slot(41, (i as u64) + 1);
                write_slot(42, w);
                write_slot(43, e);
                ok = false;
                break;
            }
            i += 1;
        }
        ok
    };
    if !files_ok {
        return 2;
    }
    // 安装前 ESP 首扇区与 GPT 头用 FNV-1a 记录（每次读扇区在独立小帧内完成，
    // mode5 主帧不压 512B 缓冲）。
    let Some(esp_before_hash) = sector_hash(ESP_FIRST) else { return 3 };
    let Some(gpt1_before) = sector_hash(1) else { return 3 };
    let Some(gpt2_before) = sector_hash(2) else { return 3 };
    let token = install_token(dev.serial_bytes(), ESP_SECTORS, ROOT_SECTORS);
    let mut tok = [0u8; 16];
    format_token(token, &mut tok);
    let mut mh_dec = [0u8; 24];
    let mh_s = dec_u64(mh, &mut mh_dec);
    let rc = call_install(&[
        b"3", b"--preserve", b"--esp-src", b"/w",
        b"--rootfs-src", b"/w", b"--mount-handle", mh_s,
        b"--mount-point", b"/PROJECT", b"--confirm", &tok,
    ]);
    write_slot(S_PRES_RC, u64::from(rc));
    if rc != 0 {
        return 4;
    }
    // ESP 装配结果：FAT32 引导扇区 + 第一个文件内容落在计划簇。
    let esp_boot_ok = fat32_boot_ok(ESP_FIRST);
    let plan = aurorafs_mkfs::fat32::Fat32Plan::plan(
        ESP_SECTORS,
        aurorafs_mkfs::fat32::EspSizes {
            bootx64: 1536,
            limine_conf: 64,
            limine_sys: 1024,
            kernel: 700,
        },
    );
    let esp_data_ok = match plan {
        Ok(pl) => {
            let rel = pl.file_data_sector(0, 0).unwrap_or(u64::MAX);
            sector_starts_with(ESP_FIRST + rel, b"MBOOT-X64!")
        }
        Err(_) => false,
    };
    let esp_ok = esp_boot_ok && esp_data_ok;
    write_slot(S_PRES_ESP, u64::from(esp_ok));

    // rootfs 骨架：重新临时挂载该分区，读回 /etc/motd 与 /sbin/init。
    let mounted = mount_root_partition(PORT, mh);
    let skel_ok = mounted
        && read_prefix(b"/PROJECT/etc/motd", b"AURORA-S3.2-MOTD\n")
        && read_prefix(b"/PROJECT/sbin/init", b"INIT_SKELETON!");
    if mounted {
        let _ = rt::umount(b"/PROJECT", mh);
    }
    write_slot(S_PRES_SKELETON, u64::from(skel_ok));

    // GPT 头与分区条目须逐字节未变（保留分区模式的承诺）。
    let gpt_kept = match (sector_hash(1), sector_hash(2)) {
        (Some(g1), Some(g2)) => g1 == gpt1_before && g2 == gpt2_before,
        _ => false,
    };
    write_slot(S_PRES_GPT_KEPT, u64::from(gpt_kept));

    // 破坏 ESP 引导扇区后跑显式恢复：v3 稀疏全量备份应还原安装前内容。
    const ZERO: [u8; 512] = [0u8; 512];
    let corrupt_ok = matches!(rt::blk_write(PORT, ESP_FIRST, &ZERO), Ok(512));
    let restore_rc = call_install(&[
        b"--restore", b"3", b"--header", b"/w/ESPBAK.BIN", b"--data", b"/w/ESPBAK.DAT",
    ]);
    write_slot(S_PRES_RESTORE_RC, u64::from(restore_rc));
    let restored_ok = corrupt_ok
        && restore_rc == 0
        && sector_hash(ESP_FIRST) == Some(esp_before_hash);
    write_slot(S_PRES_RESTORED, u64::from(restored_ok));

    if esp_ok && skel_ok && gpt_kept && restored_ok {
        0
    } else {
        5
    }
}

#[inline(never)]
fn dirty_sector(lba: u64) -> bool {
    let buf = [0xAAu8; 512];
    matches!(rt::blk_write(PORT, lba, &buf), Ok(512))
}

/// mode6（ADR-898）：整盘 v3 稀疏备份 `--backup --full` + 破坏多个分区/元数据扇区 +
/// `--restore --auto` 自动恢复。所有关键扇区在备份前取 FNV-1a，恢复后必须逐个相等；
/// `/w/FULLBAK.BIN` 头魔数必须是 `AURBAK03` 且非空。
#[inline(never)]
fn mode_full_backup_auto() -> u64 {
    let Some(_dev) = (match tools::block::find_device(PORT) {
        Ok(Some(d)) => Some(d),
        _ => None,
    }) else { return 1 };
    let _ = rt::fs_unlink(tools::block::PATH_FULLBAK);
    let _ = rt::fs_unlink(tools::block::PATH_FULLBAK_DAT);
    // `/w` 根目录只有一簇 16 个目录项；mode5 留下的 GPT/ROOT/ESP 备份占 6 项，
    // 全盘备份还需要 HEADER+DAT 两项。整盘恢复优先级最高，先腾出目录项。
    let _ = rt::fs_unlink(tools::block::PATH_GPTBAK);
    let _ = rt::fs_unlink(tools::block::PATH_GPTBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_ROOTBAK);
    let _ = rt::fs_unlink(tools::block::PATH_ROOTBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_ESPBAK);
    let _ = rt::fs_unlink(tools::block::PATH_ESPBAK_DAT);
    let Some(h1) = sector_hash(1) else { return 2 };
    let Some(h2) = sector_hash(2) else { return 2 };
    let Some(h_esp) = sector_hash(ESP_FIRST) else { return 2 };
    let Some(h_root) = sector_hash(ROOT_FIRST) else { return 2 };
    let Some(h_vol) = sector_hash(ROOT_FIRST + 12) else { return 2 };

    let backup_rc = call_install(&[b"--backup", b"3", b"--full"]);
    write_slot(S_FULL_RC, u64::from(backup_rc));
    if backup_rc != 0 {
        return 3;
    }
    let hdr_size = file_size(tools::block::PATH_FULLBAK);
    let dat_size = file_size(tools::block::PATH_FULLBAK_DAT);
    let bak_ok = read_prefix(tools::block::PATH_FULLBAK, b"AURBAK03")
        && hdr_size == BAK_HEADER
        && dat_size > 0;
    write_slot(S_FULL_BAK_BYTES, dat_size);
    write_slot(S_FULL_BAK_OK, u64::from(bak_ok));
    if !bak_ok {
        return 4;
    }

    let dirty_ok = dirty_sector(1)
        && dirty_sector(2)
        && dirty_sector(ESP_FIRST)
        && dirty_sector(ROOT_FIRST)
        && dirty_sector(ROOT_FIRST + 12);
    let corrupted_ok = dirty_ok
        && sector_hash(1) != Some(h1)
        && sector_hash(2) != Some(h2)
        && sector_hash(ESP_FIRST) != Some(h_esp)
        && sector_hash(ROOT_FIRST) != Some(h_root)
        && sector_hash(ROOT_FIRST + 12) != Some(h_vol);
    write_slot(S_FULL_CORRUPTED, u64::from(corrupted_ok));
    if !corrupted_ok {
        return 5;
    }

    let restore_rc = call_install(&[b"--restore", b"3", b"--auto"]);
    write_slot(S_FULL_RESTORE_RC, u64::from(restore_rc));
    let restored_ok = restore_rc == 0
        && sector_hash(1) == Some(h1)
        && sector_hash(2) == Some(h2)
        && sector_hash(ESP_FIRST) == Some(h_esp)
        && sector_hash(ROOT_FIRST) == Some(h_root)
        && sector_hash(ROOT_FIRST + 12) == Some(h_vol);
    write_slot(S_FULL_RESTORED, u64::from(restored_ok));
    if restored_ok { 0 } else { 6 }
}

#[inline]
fn pc_byte(lba: u64, i: usize) -> u8 {
    (lba.wrapping_mul(37).wrapping_add((i as u64).wrapping_mul(11)).wrapping_add(0x5A) & 0xff) as u8
}

#[inline(never)]
fn pc_write_sector(lba: u64, corrupt: bool) -> bool {
    let mut buf = [0u8; 512];
    let mut i = 0usize;
    while i < 512 {
        buf[i] = if corrupt { 0xAA } else { pc_byte(lba, i) };
        i += 1;
    }
    matches!(rt::blk_write(PORT, lba, &buf), Ok(512))
}

#[inline(never)]
fn pc_matches(lba: u64) -> bool {
    let mut buf = [0u8; 512];
    if !matches!(rt::blk_read(PORT, lba, &mut buf), Ok(512)) {
        return false;
    }
    let mut i = 0usize;
    while i < 512 {
        if buf[i] != pc_byte(lba, i) {
            return false;
        }
        i += 1;
    }
    true
}

fn pc_free_w_slots() {
    let _ = rt::fs_unlink(PC_MARKER);
    let _ = rt::fs_unlink(tools::block::PATH_FULLBAK);
    let _ = rt::fs_unlink(tools::block::PATH_FULLBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_GPTBAK);
    let _ = rt::fs_unlink(tools::block::PATH_GPTBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_ROOTBAK);
    let _ = rt::fs_unlink(tools::block::PATH_ROOTBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_ESPBAK);
    let _ = rt::fs_unlink(tools::block::PATH_ESPBAK_DAT);
    let _ = rt::fs_unlink(tools::block::PATH_MKFSBAK);
    let _ = rt::fs_unlink(tools::block::PATH_MKFSBAK_DAT);
}

/// mode7（真实断电注入·断电前）：写好已知扇区图案 → 整盘 v3 备份 → 破坏这些扇区
/// （模拟恢复到一半时断电的盘面）→ 写 `/w/PWRKEY.TXT` 标记 → 原地自旋。
/// 宿主机看到标记后**硬杀 QEMU 进程**（不给 guest 任何 flush/关机机会）。
#[inline(never)]
fn mode_powercut_cut() -> u64 {
    let Some(_dev) = (match tools::block::find_device(PORT) {
        Ok(Some(d)) => Some(d),
        _ => None,
    }) else { return 1 };
    pc_free_w_slots();
    let mut i = 0usize;
    while i < PC_LBAS.len() {
        if !pc_write_sector(PC_LBAS[i], false) {
            return 2;
        }
        i += 1;
    }
    if rt::blk_flush(PORT).is_err() {
        return 2;
    }
    let backup_rc = call_install(&[b"--backup", b"3", b"--full"]);
    if backup_rc != 0 {
        return 3;
    }
    let bak_ok = read_prefix(tools::block::PATH_FULLBAK, b"AURBAK03")
        && file_size(tools::block::PATH_FULLBAK) == BAK_HEADER
        && file_size(tools::block::PATH_FULLBAK_DAT) > 0;
    if !bak_ok {
        return 4;
    }
    i = 0;
    while i < PC_LBAS.len() {
        if !pc_write_sector(PC_LBAS[i], true) {
            return 5;
        }
        i += 1;
    }
    if rt::blk_flush(PORT).is_err() {
        return 5;
    }
    i = 0;
    while i < PC_LBAS.len() {
        if pc_matches(PC_LBAS[i]) {
            return 6;
        }
        i += 1;
    }
    if rt::fs_create(PC_MARKER).is_err() {
        return 7;
    }
    match rt::file_append(PC_MARKER, PC_READY) {
        Ok(n) if n == PC_READY.len() => {}
        _ => return 8,
    }
    // 宿主机轮询 /w 看到 PWRKEY.TXT 后立刻 SIGKILL QEMU；正常路径永不返回。
    loop {
        core::hint::spin_loop();
    }
}

/// mode8（真实断电注入·重启后）：确认盘面仍是断电时的半恢复态，调用
/// `aurora-install --restore 3 --auto`，核对全部图案扇区被 `/w/FULLBAK` 还原。
#[inline(never)]
fn mode_powercut_recover() -> u64 {
    let Some(_dev) = (match tools::block::find_device(PORT) {
        Ok(Some(d)) => Some(d),
        _ => None,
    }) else { return 1 };
    let mut corrupt_ok = true;
    let mut i = 0usize;
    while i < PC_LBAS.len() {
        if pc_matches(PC_LBAS[i]) {
            corrupt_ok = false;
        }
        i += 1;
    }
    let bak_ok = read_prefix(tools::block::PATH_FULLBAK, b"AURBAK03")
        && file_size(tools::block::PATH_FULLBAK) == BAK_HEADER
        && file_size(tools::block::PATH_FULLBAK_DAT) > 0;
    let marker_ok = file_size(PC_MARKER) == PC_READY.len() as u64;
    let restore_rc = call_install(&[b"--restore", b"3", b"--auto"]);
    let mut restored_ok = restore_rc == 0;
    i = 0;
    while i < PC_LBAS.len() {
        if !pc_matches(PC_LBAS[i]) {
            restored_ok = false;
        }
        i += 1;
    }
    write_slot(31, u64::from(restore_rc));
    write_slot(32, u64::from(corrupt_ok));
    write_slot(33, u64::from(restored_ok));
    write_slot(34, u64::from(bak_ok));
    write_slot(35, u64::from(marker_ok));
    write_slot(36, PC_LBAS.len() as u64);
    let ok = corrupt_ok && bak_ok && marker_ok && restored_ok;
    if ok { 0 } else { 6 }
}

#[no_mangle]
pub extern "C" fn _start(_si_va: u64) -> ! {
    let mode = read_slot(S_MODE);
    let status = match mode {
        1 => mode_root(),
        2 => mode_guest(),
        3 => mode_dev_only(),
        4 => mode_backends(),
        5 => mode_preserve_install(),
        6 => mode_full_backup_auto(),
        7 => mode_powercut_cut(),
        8 => mode_powercut_recover(),
        _ => 9,
    };
    write_slot(S_STATUS, status);
    write_slot(S_DONE, 0xD04E_0001);
    rt::exit(if status == 0 { 0 } else { 1 })
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    if let Some(loc) = info.location() {
        write_slot(44, u64::from(loc.line()));
        write_slot(45, u64::from(loc.column()));
    }
    write_slot(S_STATUS, 0xDEAD);
    write_slot(S_DONE, 0xD04E_0001);
    rt::exit(6)
}