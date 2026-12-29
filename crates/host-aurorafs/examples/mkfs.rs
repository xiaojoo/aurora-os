use host_aurorafs::alloc::{self, AllocatorRecord};
use host_aurorafs::btree::{BTree, SequentialNodeAllocator};
use host_aurorafs::data;
use host_aurorafs::namespace::{self, EntryKind, InodeRecord, Namespace, RootManifest};
use host_aurorafs::write::{execute, execute_mkdir, WriteRequest};
use host_aurorafs::{
    encode_slot, BlockData, DataStore, RecordStore, Selection, SelectionReason, Slot, Store,
    Superblock, TransactionSelection, SLOT_BYTES,
};
use std::cell::RefCell;
use std::env;
use std::fs;
use std::io;

fn io_err<T, E: core::fmt::Debug>(result: Result<T, E>) -> io::Result<T> {
    result.map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))
}

struct ImageStore {
    bytes: RefCell<Vec<u8>>,
}

impl ImageStore {
    fn new(sectors: usize) -> Self {
        Self { bytes: RefCell::new(vec![0u8; sectors * SLOT_BYTES]) }
    }

    fn range(&self, lba: u64, len: usize) -> Result<std::ops::Range<usize>, &'static str> {
        let start = usize::try_from(lba).map_err(|_| "lba")?.checked_mul(SLOT_BYTES).ok_or("lba")?;
        let end = start.checked_add(len).ok_or("lba")?;
        if end > self.bytes.borrow().len() {
            return Err("lba");
        }
        Ok(start..end)
    }

    fn write(&self, lba: u64, bytes: &[u8]) -> Result<(), &'static str> {
        let range = self.range(lba, bytes.len())?;
        self.bytes.borrow_mut()[range].copy_from_slice(bytes);
        Ok(())
    }
}

impl BlockData for ImageStore {
    type Error = &'static str;

    fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
        let range = self.range(lba, bytes.len())?;
        bytes.copy_from_slice(&self.bytes.borrow()[range]);
        Ok(())
    }

    fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
        self.write(lba, bytes)
    }
}

impl Store for ImageStore {
    fn read_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.read_data(match slot { Slot::A => 0, Slot::B => 1 }, &mut bytes)?;
        Ok(bytes)
    }

    fn write_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
        self.write_data(match slot { Slot::A => 0, Slot::B => 1 }, bytes)
    }

    fn flush(&self) -> Result<(), Self::Error> {
        Ok(())
    }
}

impl RecordStore for ImageStore {
    fn read_record_slot(&self, slot: Slot) -> Result<[u8; SLOT_BYTES], Self::Error> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.read_data(match slot { Slot::A => 2, Slot::B => 3 }, &mut bytes)?;
        Ok(bytes)
    }

    fn write_record_slot(&self, slot: Slot, bytes: &[u8; SLOT_BYTES]) -> Result<(), Self::Error> {
        self.write_data(match slot { Slot::A => 2, Slot::B => 3 }, bytes)
    }
}

impl DataStore for ImageStore {}

fn inode(path: &[u8], kind: EntryKind, data_lba: u64, size: u64) -> io::Result<InodeRecord> {
    let mut record = InodeRecord {
        kind,
        path: [0u8; namespace::PATH_FIELD_BYTES],
        path_len: u16::try_from(path.len()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path"))?,
        data_lba,
        size_bytes: size,
        mode: 0,
    };
    record.path[..path.len()].copy_from_slice(path);
    Ok(record)
}

fn allocator_record(slot: Slot, generation: u64, ranges: &[(u64, u64)]) -> AllocatorRecord {
    let mut bitmap = [0u64; alloc::BITMAP_WORDS];
    let mut used = 0u32;
    for &(start, end) in ranges {
        assert!(start <= end && end < alloc::BITMAP_BLOCKS as u64);
        for block in start..=end {
            bitmap[block as usize / 64] |= 1u64 << (block % 64);
            used += 1;
        }
    }
    AllocatorRecord { slot, generation, used, bitmap }
}

struct CowNode(alloc::CowAllocator<{ alloc::BITMAP_BLOCKS }>);

impl host_aurorafs::btree::NodeAllocator for CowNode {
    type Error = alloc::AllocError;
    fn allocate(&mut self) -> Result<u64, Self::Error> {
        self.0.allocate(1).map(|a| u64::from(a.start))
    }
    fn allocate_run(&mut self, count: u64) -> Result<u64, Self::Error> {
        let n = u32::try_from(count).map_err(|_| alloc::AllocError::InvalidCount)?;
        self.0.allocate(n).map(|a| u64::from(a.start))
    }
    fn record(&self) -> Option<AllocatorRecord> { Some(self.0.record()) }
    fn record_for_publish(&self) -> Option<AllocatorRecord> { Some(self.0.record_for_publish()) }
}

fn cur_manifest(store: &ImageStore, root_lba: u64) -> io::Result<RootManifest> {
    let mut bytes = [0u8; SLOT_BYTES];
    store.read_data(root_lba + 1, &mut bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    io_err(namespace::decode_manifest(&bytes))
}

fn preseed_adds(store: &ImageStore, adds: &[(String, String)]) -> Result<(), Box<dyn std::error::Error>> {
    if adds.is_empty() { return Ok(()); }
    let mut txn = host_aurorafs::read_transaction(store).map_err(|e| format!("read_transaction: {e:?}"))?;
    let mut allocator = CowNode(alloc::CowAllocator::new());
    allocator.0.restore_record(txn.allocator).map_err(|e| format!("restore_record: {e:?}"))?;
    let mut root = cur_manifest(store, txn.root.superblock.root_lba)?.btree_root_lba;

    for (_, dest) in adds {
        if !dest.starts_with('/') || dest.ends_with('/') {
            return Err(format!("invalid dest path {dest}").into());
        }
        // 逐级确保父目录存在（经 execute_mkdir 真实 COW 事务）。
        let parts: Vec<&str> = dest.split('/').filter(|s| !s.is_empty()).collect();
        let mut prefix = String::new();
        for part in &parts[..parts.len().saturating_sub(1)] {
            prefix.push('/');
            prefix.push_str(part);
            if lookup_on(store, prefix.as_bytes()).is_some() {
                continue;
            }
            let ec = cur_manifest(store, txn.root.superblock.root_lba)?.entry_count;
            let rec = allocator.0.record_for_publish();
            let gen = txn.root.superblock.generation;
            execute_mkdir(store, &mut allocator, &mut root, &mut txn, prefix.as_bytes(), gen, rec, ec, |p: &[u8]| lookup_on(store, p))
                .map_err(|e| format!("mkdir {prefix} failed: {e:?}"))?;
        }
    }

    for (local, dest) in adds {
        let data = fs::read(local)?;
        let ec = cur_manifest(store, txn.root.superblock.root_lba)?.entry_count;
        let rec = allocator.0.record_for_publish();
        let gen = txn.root.superblock.generation;
        let req = WriteRequest { path: dest.as_bytes(), data: &data, expect_inode: 0 };
        execute(store, &mut allocator, &mut root, &mut txn, &req, |p: &[u8]| lookup_on(store, p), gen, rec, ec)
            .map_err(|e| format!("write {dest} failed: {e:?}"))?;
        println!("mkfs --add: {local} -> {dest} bytes={}", data.len());
    }

    // 终检：从盘重挂载，scan 对账 entry_count，目标大小全部匹配。
    let sel = host_aurorafs::read_transaction(store).map_err(|e| format!("final read_transaction: {e:?}"))?;
    let ns = Namespace::mount(store, sel.root.superblock.root_lba, sel.root.superblock.root_generation)
        .map_err(|e| format!("final mount: {e:?}"))?;
    ns.scan(|_| true).map_err(|e| format!("final scan entry_count mismatch: {e:?}"))?;
    for (local, dest) in adds {
        let want = fs::metadata(local)?.len();
        let got = ns.lookup(dest.as_bytes()).map_err(|e| format!("lookup {dest}: {e:?}"))?
            .ok_or_else(|| format!("missing {dest} after mkfs"))?;
        if got.size_bytes != want {
            return Err(format!("size mismatch on {dest}: {} != {want}", got.size_bytes).into());
        }
    }
    Ok(())
}

fn lookup_on(store: &ImageStore, path: &[u8]) -> Option<InodeRecord> {
    let sel = host_aurorafs::read_transaction(store).ok()?;
    let ns = Namespace::mount(store, sel.root.superblock.root_lba, sel.root.superblock.root_generation).ok()?;
    ns.lookup(path).ok().flatten()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let output = args.next().ok_or("usage: mkfs <image> [--add <local> <dest>]...")?;
    let mut adds = Vec::new();
    while let Some(flag) = args.next() {
        if flag != "--add" {
            return Err(format!("unexpected mkfs argument {flag}").into());
        }
        let local = args.next().ok_or("missing local file after --add")?;
        let dest = args.next().ok_or("missing dest path after --add")?;
        adds.push((local, dest));
    }
    // ADR-887：2048 扇区（1 MiB），与 32×u64 位图可寻址 LBA 0..2047 完全重合。
    let store = ImageStore::new(alloc::BITMAP_BLOCKS);
    let old_root = Superblock {
        feature_flags: 1,
        generation: 7,
        root_lba: 6,
        root_generation: 7,
        snapshot_id: 7,
        snapshot_parent: 0,
    };
    let old_record = allocator_record(Slot::A, 7, &[(0, 18), (36, 38)]);
    let mut root_bytes = [0u8; SLOT_BYTES];
    io_err(encode_slot(&old_root, &mut root_bytes))?;
    store.write(0, &root_bytes)?;
    let mut record_bytes = [0u8; SLOT_BYTES];
    io_err(alloc::encode_record_sector(&old_record, &mut record_bytes))?;
    store.write(2, &record_bytes)?;

    let root_inode = inode(b"/", EntryKind::Dir, 0, 0)?;
    let old_file_inode = inode(b"/AURORA.TXT", EntryKind::File, 36, 600)?;
    let new_file_inode = inode(b"/AURORA.TXT", EntryKind::File, 32, 600)?;
    let mut root_inode_bytes = [0u8; SLOT_BYTES];
    let mut old_file_bytes = [0u8; SLOT_BYTES];
    let mut new_file_bytes = [0u8; SLOT_BYTES];
    io_err(namespace::encode_inode(&root_inode)).map(|bytes| root_inode_bytes = bytes)?;
    io_err(namespace::encode_inode(&old_file_inode)).map(|bytes| old_file_bytes = bytes)?;
    io_err(namespace::encode_inode(&new_file_inode)).map(|bytes| new_file_bytes = bytes)?;
    store.write(10, &root_inode_bytes)?;
    store.write(11, &new_file_bytes)?;
    store.write(12, &old_file_bytes)?;

    let mut old_nodes = SequentialNodeAllocator::new(16);
    let mut old_tree = io_err(BTree::new(&store, &mut old_nodes))?;
    io_err(old_tree.insert(io_err(namespace::path_hash(b"/"))?, 10))?;
    io_err(old_tree.insert(io_err(namespace::path_hash(b"/AURORA.TXT"))?, 12))?;
    let old_manifest = RootManifest { btree_root_lba: old_tree.root(), entry_count: 2 };
    let mut old_manifest_bytes = [0u8; SLOT_BYTES];
    io_err(namespace::encode_manifest(&old_manifest)).map(|bytes| old_manifest_bytes = bytes)?;
    let mut old_manifest_header = [0u8; SLOT_BYTES];
    io_err(data::encode_header(7, SLOT_BYTES as u32, &old_manifest_bytes))
        .map(|bytes| old_manifest_header = bytes)?;
    store.write(6, &old_manifest_header)?;
    store.write(7, &old_manifest_bytes)?;

    let mut new_nodes = SequentialNodeAllocator::new(64);
    let mut new_tree = io_err(BTree::new(&store, &mut new_nodes))?;
    io_err(new_tree.insert(io_err(namespace::path_hash(b"/"))?, 10))?;
    io_err(new_tree.insert(io_err(namespace::path_hash(b"/AURORA.TXT"))?, 11))?;
    let new_manifest = RootManifest { btree_root_lba: new_tree.root(), entry_count: 2 };
    let mut new_manifest_bytes = [0u8; SLOT_BYTES];
    io_err(namespace::encode_manifest(&new_manifest)).map(|bytes| new_manifest_bytes = bytes)?;
    let mut new_manifest_header = [0u8; SLOT_BYTES];
    io_err(data::encode_header(8, SLOT_BYTES as u32, &new_manifest_bytes))
        .map(|bytes| new_manifest_header = bytes)?;
    store.write(4, &new_manifest_header)?;
    store.write(5, &new_manifest_bytes)?;

    let mut payload = [0u8; 1024];
    for (index, byte) in payload[..600].iter_mut().enumerate() {
        *byte = b'A' + (index % 26) as u8;
    }
    let mut old_data_header = [0u8; SLOT_BYTES];
    let mut new_data_header = [0u8; SLOT_BYTES];
    io_err(data::encode_header(7, 600, &payload)).map(|bytes| old_data_header = bytes)?;
    io_err(data::encode_header(8, 600, &payload)).map(|bytes| new_data_header = bytes)?;
    store.write(36, &old_data_header)?;
    store.write(37, &payload[..SLOT_BYTES])?;
    store.write(38, &payload[SLOT_BYTES..])?;
    store.write(32, &new_data_header)?;
    store.write(33, &payload[..SLOT_BYTES])?;
    store.write(34, &payload[SLOT_BYTES..])?;

    let current = TransactionSelection {
        root: Selection { slot: Slot::A, superblock: old_root, reason: SelectionReason::Latest },
        allocator_slot: Slot::A,
        allocator: old_record,
    };
    let next = Superblock { generation: 8, root_lba: 4, root_generation: 8, ..old_root };
    let next_record = allocator_record(Slot::B, 8, &[(0, 18), (32, 38), (64, 66)]);
    io_err(host_aurorafs::publish_transaction(&store, &current, &next, &next_record))?;
    let selected = io_err(host_aurorafs::read_transaction(&store))?;
    if selected.root.slot != Slot::B || selected.root.superblock.root_lba != 4 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "transaction not selected").into());
    }
    preseed_adds(&store, &adds)?;
    fs::write(output, store.bytes.borrow().as_slice())?;
    println!("aurorafs image: {} bytes root={} generation={}", store.bytes.borrow().len(), selected.root.superblock.root_lba, selected.root.superblock.root_generation);
    Ok(())
}
