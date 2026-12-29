//! ADR-900（S3.3）：Ring3 `aurora-store` CLI（127 号 store_install）端到端取证。
//!
//! 自足：先把 AHCI 口 3 的根分区（LBA 6144..8191）格式化成 AuroraFS，再启动
//! `storeprobe`（ring3）用产品 `store_main` 读 `/w/STORE.PKG` 做首次安装与同包重装拒绝；
//! 最后内核直接从盘上读事务与命名空间，核对：
//! - 首次 CLI 退出码 0，同包重装失败且没有新发布根（generation 只 +1）；
//! - 新根条目数 = 旧根 1 + 包内 6；mode=1 的 hello.elf 落盘为 `mode=1`，普通文件为 0；
//! - 旧 superblock 槽字节保持不变（COW 旧代保留）。

use aurorafs_mkfs::{write_format, SectorIo, VOLUME_BLOCKS};
use host_aurorafs::namespace::{EntryKind, Namespace};
use host_aurorafs::{BlockData, RecordStore, Store, Slot, SLOT_BYTES};

use crate::cred::{CredId, CAP_ALL};
use crate::filesystem::vfs::{AhciDisk, Block, BlockError, Partition, PartitionView, SECTOR_BYTES};
use crate::ktests::common::STOREPROBE_ELF;
use crate::user;

const MAGIC: u64 = 0x5354_4F52_4550_524F; // "STOREPRO"
const DONE: u64 = 1;
const PKG_LEN: u64 = 42602;
const PORT: u8 = 3;
const ROOT_FIRST: u64 = 6144;
const ROOT_SECTORS: u64 = 2048;

fn slot_lba(slot: Slot) -> u64 {
    match slot { Slot::A => 0, Slot::B => 1 }
}
fn record_lba(slot: Slot) -> u64 {
    match slot { Slot::A => 2, Slot::B => 3 }
}

struct PartIo<'a> {
    part: &'a PartitionView<'a>,
}
impl SectorIo for PartIo<'_> {
    type Error = BlockError;
    fn write_sector(&mut self, lba: u64, bytes: &[u8; SECTOR_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(lba, bytes)
    }
    fn flush(&mut self) -> Result<(), BlockError> {
        self.part.flush()
    }
}

struct PartStore<'a> {
    part: &'a PartitionView<'a>,
}
impl BlockData for PartStore<'_> {
    type Error = BlockError;
    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), BlockError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        self.part.read_sectors(lba, bytes)
    }
    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), BlockError> {
        if bytes.is_empty() || bytes.len() % SECTOR_BYTES != 0 {
            return Err(BlockError::Refused);
        }
        self.part.write_sectors(lba, bytes)
    }
}
impl Store for PartStore<'_> {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], BlockError> {
        let mut b = [0u8; SLOT_BYTES];
        self.part.read_sectors(slot_lba(slot), &mut b)?;
        Ok(b)
    }
    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(slot_lba(slot), bytes)
    }
    fn flush(&self) -> Result<(), BlockError> {
        self.part.flush()
    }
}
impl RecordStore for PartStore<'_> {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], BlockError> {
        let mut b = [0u8; SLOT_BYTES];
        self.part.read_sectors(record_lba(slot), &mut b)?;
        Ok(b)
    }
    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), BlockError> {
        self.part.write_sectors(record_lba(slot), bytes)
    }
}
impl host_aurorafs::DataStore for PartStore<'_> {}

fn run_probe(cred: Option<CredId>) -> Option<([u64; 16], bool)> {
    let loaded = match user::load(STOREPROBE_ELF) {
        Ok(l) => l,
        Err(e) => {
            crate::log_fatal!("store-cli: 装载失败 —— {}", user::describe_load(e));
            return None;
        }
    };
    let base = loaded.data_va;
    if user::read_at(base) != Some(MAGIC) {
        crate::log_fatal!("store-cli: 信箱魔数不对 data_va={:#x}", base);
        return None;
    }
    let t = match crate::sched::spawn_user_held(loaded.entry, loaded.stack_top, 0, loaded.owned) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("store-cli: spawn_user_held 失败 {:?}", e);
            return None;
        }
    };
    if !crate::sched::held_of(t) {
        let _ = crate::sched::release_task(t);
        let _ = crate::sched::terminate_task(t);
        return None;
    }
    let _ = crate::sched::set_cred(t, cred);
    let waited = crate::apic::with_interrupts(|| {
        crate::sched::wait_for_task(t, crate::clock::window_cycles(45_000))
    });
    crate::sched::yield_now();
    let mut slots = [0u64; 16];
    let mut readable = true;
    let mut i = 0usize;
    while i < 16 {
        match user::read_at(base + (i as u64) * 8) {
            Some(v) => slots[i] = v,
            None => readable = false,
        }
        i += 1;
    }
    let _ = crate::sched::release_task(t);
    let _ = crate::sched::terminate_task(t);
    crate::sched::yield_now();
    let _ = crate::ktests::common::drain_reap();
    let released = !crate::mm::is_reserved(loaded.image_lo)
        && !crate::mm::is_mapped(loaded.entry)
        && !crate::sched::held_of(t);
    crate::log_info!(
        "store-cli: probe 等完={} 读完={} done={} status={} written={} write_err={} cli_rc=({},{},{}) 回收={}",
        waited, readable, slots[15] == DONE, slots[3], slots[1], slots[2], slots[4], slots[5], slots[6], released
    );
    if readable && slots[15] == DONE {
        Some((slots, released))
    } else {
        None
    }
}

fn t_store_cli() -> bool {
    crate::sched::init_boot_task();
    crate::sched::start_workers();
    crate::arch::x86_64::apic::timer_start().ok();
    let Some(root) = crate::cred::cred_create(0, 0, CAP_ALL, b"storeroot") else {
        return false;
    };
    let disk = AhciDisk { port: PORT };
    let part = PartitionView {
        inner: &disk,
        part: Partition { base: ROOT_FIRST, last: ROOT_FIRST + ROOT_SECTORS - 1 },
    };
    let mut io = PartIo { part: &part };
    if write_format(VOLUME_BLOCKS, &mut io).is_err() {
        crate::log_fatal!("store-cli: 根分区格式化失败");
        return false;
    }
    let store = PartStore { part: &part };
    let old_txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(e) => {
            crate::log_fatal!("store-cli: 读取初始事务失败 {:?}", e);
            return false;
        }
    };
    let old_slot = old_txn.root.slot;
    let old_slot_bytes = match store.read_slot(old_slot) {
        Ok(b) => b,
        Err(_) => return false,
    };
    let old_gen = old_txn.root.superblock.generation;
    let Some((s, released)) = run_probe(Some(root)) else { return false };
    let probe_ok = s[1] == PKG_LEN
        && s[2] == 0
        && s[3] == 0
        && s[4] == 0
        && s[5] != 0
        && s[6] != 0;
    let new_txn = match host_aurorafs::read_transaction(&store) {
        Ok(t) => t,
        Err(_) => return false,
    };
    let final_sb = new_txn.root.superblock;
    let txn_ok = new_txn.root.slot != old_slot
        && final_sb.generation == old_gen + 1
        && final_sb.root_generation == new_txn.allocator.generation
        && store.read_slot(old_slot).map(|b| b == old_slot_bytes).unwrap_or(false);
    let ns_ok = match Namespace::mount(&store, final_sb.root_lba, final_sb.root_generation) {
        Ok(ns) => {
            let hello = ns.lookup_at(b"/pkgs/demo/bin/hello.elf").ok().flatten();
            let readme = ns.lookup_at(b"/pkgs/demo/share/readme.txt").ok().flatten();
            let dir = ns.lookup_at(b"/pkgs/demo").ok().flatten();
            let old_absent = ns.lookup_at(b"/upgrade").ok().flatten().is_none();
            let entries_ok = ns.entry_count() == 7;
            let hello_ok = hello
                .map(|(_, ino)| ino.kind == EntryKind::File && ino.mode == 1 && ino.size_bytes > 0)
                .unwrap_or(false);
            let readme_ok = readme
                .map(|(_, ino)| ino.kind == EntryKind::File && ino.mode == 0 && ino.size_bytes > 0)
                .unwrap_or(false);
            let dir_ok = dir
                .map(|(_, ino)| ino.kind == EntryKind::Dir && ino.mode == 0 && ino.data_lba == 0)
                .unwrap_or(false);
            entries_ok && hello_ok && readme_ok && dir_ok && old_absent
        }
        Err(_) => false,
    };
    let ok = probe_ok && released && txn_ok && ns_ok;
    crate::log_info!(
        "store-cli: 判据 探针={} 回收={} 事务={} 命名空间/mode={} 旧槽保留={} gen={}->{} ⇒ {}",
        probe_ok, released, txn_ok, ns_ok, store.read_slot(old_slot).map(|b| b == old_slot_bytes).unwrap_or(false),
        old_gen, final_sb.generation, ok
    );
    if ok {
        crate::log_info!("store-cli: PASS");
    } else {
        crate::log_fatal!("store-cli: FAIL");
    }
    ok
}

#[used]
#[link_section = ".ktests_late"]
static KT_STORE_CLI: crate::ktest::KTest = crate::ktest::KTest {
    name: stringify!(t_store_cli),
    run: t_store_cli,
};