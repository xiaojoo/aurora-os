use super::btree::{BTreeReadError, BTreeReader};
use super::data::{self, DataError};
use super::{BlockData, CHECKSUM_OFFSET, SLOT_BYTES};

pub const MANIFEST_MAGIC: &[u8; 8] = b"AURORAN\0";
pub const INODE_MAGIC: &[u8; 8] = b"AURORAI\0";
pub const VERSION: u16 = 1;
pub const PATH_CAPACITY: usize = 255;
pub const PATH_FIELD_BYTES: usize = 256;
pub const MANIFEST_TREE_OFFSET: usize = 16;
pub const MANIFEST_COUNT_OFFSET: usize = 24;
pub const INODE_PATH_OFFSET: usize = 32;
pub const INODE_RESERVED_OFFSET: usize = INODE_PATH_OFFSET + PATH_FIELD_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootManifest {
    pub btree_root_lba: u64,
    pub entry_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManifestError {
    Magic,
    Version,
    HeaderBytes,
    Reserved,
    Checksum,
    ZeroRoot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InodeRecord {
    pub kind: EntryKind,
    pub path: [u8; PATH_FIELD_BYTES],
    pub path_len: u16,
    pub data_lba: u64,
    pub size_bytes: u64,
    /// ADR-900：0 = 普通，1 = 可执行。存在 v1 inode 保留区前 4 字节，
    /// 旧卷（全零）天然解码为 0，旧读方对 mode=0 的记录仍逐字节兼容。
    pub mode: u32,
}

impl InodeRecord {
    pub fn path(&self) -> Result<&str, PathError> {
        let len = usize::from(self.path_len);
        if len > PATH_CAPACITY {
            return Err(PathError::TooLong);
        }
        core::str::from_utf8(&self.path[..len]).map_err(|_| PathError::Invalid)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InodeError {
    Magic,
    Version,
    Kind,
    Reserved,
    Checksum,
    Path,
    Shape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    Invalid,
    TooLong,
}

#[derive(Debug, PartialEq, Eq)]
pub enum NamespaceError<E> {
    Store(E),
    Data(DataError),
    Manifest(ManifestError),
    Inode(InodeError),
    Path(PathError),
    Tree(BTreeReadError<E>),
    HashMismatch,
    EntryCount,
}

fn put_u16(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn read_u16(bytes: &[u8; SLOT_BYTES], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u64(bytes: &[u8; SLOT_BYTES], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3],
        bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7],
    ])
}

fn checksum(bytes: &[u8; SLOT_BYTES]) -> u32 {
    super::crc32c(&bytes[..CHECKSUM_OFFSET])
}

pub fn encode_manifest(manifest: &RootManifest) -> Result<[u8; SLOT_BYTES], ManifestError> {
    if manifest.btree_root_lba == 0 {
        return Err(ManifestError::ZeroRoot);
    }
    let mut out = [0u8; SLOT_BYTES];
    out[..8].copy_from_slice(MANIFEST_MAGIC);
    put_u16(&mut out, 8, VERSION);
    put_u16(&mut out, 10, SLOT_BYTES as u16);
    put_u64(&mut out, MANIFEST_TREE_OFFSET, manifest.btree_root_lba);
    put_u64(&mut out, MANIFEST_COUNT_OFFSET, manifest.entry_count);
    let crc = checksum(&out);
    out[CHECKSUM_OFFSET..].copy_from_slice(&crc.to_le_bytes());
    Ok(out)
}

pub fn decode_manifest(bytes: &[u8; SLOT_BYTES]) -> Result<RootManifest, ManifestError> {
    if &bytes[..8] != MANIFEST_MAGIC {
        return Err(ManifestError::Magic);
    }
    if read_u16(bytes, 8) != VERSION {
        return Err(ManifestError::Version);
    }
    if read_u16(bytes, 10) != SLOT_BYTES as u16 {
        return Err(ManifestError::HeaderBytes);
    }
    if bytes[12..MANIFEST_TREE_OFFSET].iter().any(|&byte| byte != 0)
        || bytes[MANIFEST_COUNT_OFFSET + 8..CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
    {
        return Err(ManifestError::Reserved);
    }
    if checksum(bytes) != u32::from_le_bytes([
        bytes[CHECKSUM_OFFSET], bytes[CHECKSUM_OFFSET + 1],
        bytes[CHECKSUM_OFFSET + 2], bytes[CHECKSUM_OFFSET + 3],
    ]) {
        return Err(ManifestError::Checksum);
    }
    let manifest = RootManifest {
        btree_root_lba: read_u64(bytes, MANIFEST_TREE_OFFSET),
        entry_count: read_u64(bytes, MANIFEST_COUNT_OFFSET),
    };
    if manifest.btree_root_lba == 0 {
        return Err(ManifestError::ZeroRoot);
    }
    Ok(manifest)
}

pub fn validate_path(path: &[u8]) -> Result<(), PathError> {
    if path.is_empty() || path.len() > PATH_CAPACITY || path[0] != b'/' {
        return Err(PathError::Invalid);
    }
    if !path.iter().all(|byte| (0x21..=0x7e).contains(byte)) {
        return Err(PathError::Invalid);
    }
    if path.len() == 1 {
        return Ok(());
    }
    if path.last() == Some(&b'/') {
        return Err(PathError::Invalid);
    }
    let mut start = 1;
    while start < path.len() {
        let end = path[start..].iter().position(|byte| *byte == b'/').map_or(path.len(), |offset| start + offset);
        let component = &path[start..end];
        if component.is_empty() || component == b"." || component == b".." {
            return Err(PathError::Invalid);
        }
        start = end + 1;
    }
    Ok(())
}

pub fn path_hash(path: &[u8]) -> Result<u64, PathError> {
    validate_path(path)?;
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in path {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    Ok(hash)
}

pub fn encode_inode(inode: &InodeRecord) -> Result<[u8; SLOT_BYTES], InodeError> {
    let len = usize::from(inode.path_len);
    if len > PATH_CAPACITY || validate_path(&inode.path[..len]).is_err() {
        return Err(InodeError::Path);
    }
    if inode.kind == EntryKind::Dir && (inode.data_lba != 0 || inode.size_bytes != 0 || inode.mode != 0) {
        return Err(InodeError::Shape);
    }
    if inode.mode & !1 != 0 {
        return Err(InodeError::Shape);
    }
    let mut out = [0u8; SLOT_BYTES];
    out[..8].copy_from_slice(INODE_MAGIC);
    put_u16(&mut out, 8, VERSION);
    out[10] = match inode.kind { EntryKind::File => 0, EntryKind::Dir => 1 };
    put_u16(&mut out, 12, inode.path_len);
    put_u64(&mut out, 16, inode.data_lba);
    put_u64(&mut out, 24, inode.size_bytes);
    out[INODE_PATH_OFFSET..INODE_PATH_OFFSET + len].copy_from_slice(&inode.path[..len]);
    // ADR-900：保留区前 4 字节为 mode（0/1），其余保留区仍必须为 0。
    out[INODE_RESERVED_OFFSET..INODE_RESERVED_OFFSET + 4].copy_from_slice(&inode.mode.to_le_bytes());
    let crc = checksum(&out);
    out[CHECKSUM_OFFSET..].copy_from_slice(&crc.to_le_bytes());
    Ok(out)
}

pub fn decode_inode(bytes: &[u8; SLOT_BYTES]) -> Result<InodeRecord, InodeError> {
    if &bytes[..8] != INODE_MAGIC {
        return Err(InodeError::Magic);
    }
    if read_u16(bytes, 8) != VERSION {
        return Err(InodeError::Version);
    }
    let kind = match bytes[10] {
        0 => EntryKind::File,
        1 => EntryKind::Dir,
        _ => return Err(InodeError::Kind),
    };
    let path_len = read_u16(bytes, 12);
    if usize::from(path_len) > PATH_CAPACITY {
        return Err(InodeError::Path);
    }
    if bytes[11] != 0 || bytes[14..16].iter().any(|&byte| byte != 0)
        || bytes[INODE_PATH_OFFSET + usize::from(path_len)..INODE_RESERVED_OFFSET].iter().any(|&byte| byte != 0)
        || bytes[INODE_RESERVED_OFFSET + 4..CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
    {
        return Err(InodeError::Reserved);
    }
    if checksum(bytes) != u32::from_le_bytes([
        bytes[CHECKSUM_OFFSET], bytes[CHECKSUM_OFFSET + 1],
        bytes[CHECKSUM_OFFSET + 2], bytes[CHECKSUM_OFFSET + 3],
    ]) {
        return Err(InodeError::Checksum);
    }
    let mut path = [0u8; PATH_FIELD_BYTES];
    path[..usize::from(path_len)].copy_from_slice(&bytes[INODE_PATH_OFFSET..INODE_PATH_OFFSET + usize::from(path_len)]);
    let inode = InodeRecord {
        kind,
        path,
        path_len,
        data_lba: read_u64(bytes, 16),
        size_bytes: read_u64(bytes, 24),
        mode: u32::from_le_bytes([
            bytes[INODE_RESERVED_OFFSET],
            bytes[INODE_RESERVED_OFFSET + 1],
            bytes[INODE_RESERVED_OFFSET + 2],
            bytes[INODE_RESERVED_OFFSET + 3],
        ]),
    };
    if validate_path(&path[..usize::from(path_len)]).is_err()
        || inode.mode & !1 != 0
        || (inode.kind == EntryKind::Dir && (inode.data_lba != 0 || inode.size_bytes != 0 || inode.mode != 0))
    {
        return Err(InodeError::Shape);
    }
    Ok(inode)
}

pub struct Namespace<'a, S: BlockData> {
    store: &'a S,
    root_lba: u64,
    generation: u64,
    manifest: RootManifest,
    tree: BTreeReader<'a, S>,
}

impl<'a, S: BlockData> Namespace<'a, S> {
    pub fn mount(store: &'a S, root_lba: u64, generation: u64) -> Result<Self, NamespaceError<S::Error>> {
        let mut header_bytes = [0u8; SLOT_BYTES];
        store.read_data(root_lba, &mut header_bytes).map_err(NamespaceError::Store)?;
        let header = data::decode_header(&header_bytes).map_err(NamespaceError::Data)?;
        if header.generation != generation || header.payload_sectors != 1 || header.payload_bytes as usize != SLOT_BYTES {
            return Err(NamespaceError::Data(DataError::Shape));
        }
        let payload_lba = root_lba.checked_add(1)
            .ok_or(NamespaceError::Data(DataError::TooLarge))?;
        let mut payload = [0u8; SLOT_BYTES];
        store.read_data(payload_lba, &mut payload).map_err(NamespaceError::Store)?;
        data::verify_payload(header, &payload).map_err(NamespaceError::Data)?;
        let manifest = decode_manifest(&payload).map_err(NamespaceError::Manifest)?;
        let tree = BTreeReader::open(store, manifest.btree_root_lba);
        Ok(Self { store, root_lba, generation, manifest, tree })
    }

    pub const fn root_lba(&self) -> u64 {
        self.root_lba
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub const fn entry_count(&self) -> u64 {
        self.manifest.entry_count
    }

    fn read_inode(&self, lba: u64) -> Result<InodeRecord, NamespaceError<S::Error>> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.store.read_data(lba, &mut bytes).map_err(NamespaceError::Store)?;
        decode_inode(&bytes).map_err(NamespaceError::Inode)
    }

    fn checked_inode(
        &self,
        key: u64,
        lba: u64,
        expected_path: Option<&[u8]>,
    ) -> Result<InodeRecord, NamespaceError<S::Error>> {
        let inode = self.read_inode(lba)?;
        let path = inode.path().map_err(NamespaceError::Path)?;
        if path_hash(path.as_bytes()).map_err(NamespaceError::Path)? != key
            || expected_path.is_some_and(|expected| path.as_bytes() != expected)
        {
            return Err(NamespaceError::HashMismatch);
        }
        Ok(inode)
    }

    pub fn lookup(&self, path: &[u8]) -> Result<Option<InodeRecord>, NamespaceError<S::Error>> {
        self.lookup_at(path).map(|value| value.map(|(_, inode)| inode))
    }

    pub fn lookup_at(&self, path: &[u8]) -> Result<Option<(u64, InodeRecord)>, NamespaceError<S::Error>> {
        let key = path_hash(path).map_err(NamespaceError::Path)?;
        let Some(lba) = self.tree.lookup(key).map_err(NamespaceError::Tree)? else {
            return Ok(None);
        };
        // **ADR-387**：墓碑当作「不存在」。
        //
        // 这是墓碑方案必须改的**唯一一处读路径**；不改的话已删除的项会让
        // `checked_inode` 去读 LBA 0（超级块），报一个与删除无关的错。
        if lba == TOMBSTONE {
            return Ok(None);
        }
        self.checked_inode(key, lba, Some(path)).map(|inode| Some((lba, inode)))
    }

    pub fn scan<F>(&self, mut callback: F) -> Result<(), NamespaceError<S::Error>>
    where
        F: FnMut(&InodeRecord) -> bool,
    {
        self.scan_with_lba(|_, inode| callback(inode))
    }

    pub fn scan_with_lba<F>(&self, mut callback: F) -> Result<(), NamespaceError<S::Error>>
    where
        F: FnMut(u64, &InodeRecord) -> bool,
    {
        let mut count = 0u64;
        let mut stopped = false;
        let mut error = None;
        self.tree.scan(|key, lba| {
            // **ADR-387**：墓碑**计入 `entry_count` 但不交给回调**。
            //
            // 仍要计数：`entry_count` 是写事务时记的键总数，墓碑仍是键。
            // 跳过不计数会让 `count != entry_count` 报「命名空间损坏」—— 那是误报。
            // 不交回调：已删除的项不该出现在 scan 结果里（判据 U8）。
            if lba == TOMBSTONE {
                count = count.saturating_add(1);
                return true;
            }
            match self.checked_inode(key, lba, None) {
                Ok(inode) => {
                    count = count.saturating_add(1);
                    if count > self.manifest.entry_count {
                        false
                    } else if callback(lba, &inode) {
                        true
                    } else {
                        stopped = true;
                        false
                    }
                }
                Err(failure) => {
                    error = Some(failure);
                    false
                }
            }
        }).map_err(NamespaceError::Tree)?;
        if let Some(error) = error {
            return Err(error);
        }
        if stopped {
            return Ok(());
        }
        if count != self.manifest.entry_count {
            return Err(NamespaceError::EntryCount);
        }
        Ok(())
    }
}


// ---------------------------------------------------------------- ADR-387：删除/改名/截断

/// **ADR-387**：墓碑值。`tree[key] = TOMBSTONE` 表示这一项被删了。
///
/// ## 为什么用墓碑而不是真删除
///
/// 【实测】`btree.rs` **只有 `insert`，没有 `remove`**。真正的 B+ 树删除要做
/// 借位 / 合并 / 递归上溯 / 降高，而合并与借位都要改**兄弟节点** ——
/// 兄弟不一定在同一条 COW 路径上，那会破坏「失败时不用回滚」的性质（ADR-323）。
///
/// 墓碑让**语义先正确**（unlink 之后查不到），代价是**空间不回收**。
/// 这是明确的取舍，不许说成「完整删除」。
///
/// `0` 是安全的哨兵：`write_data` 拒绝 `lba < 4`，合法 inode 不可能指向 0。
pub const TOMBSTONE: u64 = 0;

/// **ADR-387**：`unlink` 的合法性检查。
///
/// 返回 `NotFound` 而不是静默成功：POSIX 的 `unlink` 对不存在的路径返回 `ENOENT`。
/// 静默成功会让上层以为「删掉了」，而实际上它本来就不在。
///
/// ## 为什么是自由函数
///
/// 它不用 `self`。挂成方法会逼测试去造真实盘，而造盘成本会让人写成
/// 「只断言枚举值存在」的伪判据（我第一版就是这么写的，被自己抓到）。
pub fn unlink_check(path: &[u8], lba: u64) -> Result<(), NamespaceEdit> {
    validate_path(path).map_err(|_| NamespaceEdit::BadPath)?;
    if lba == TOMBSTONE {
        return Err(NamespaceEdit::NotFound);
    }
    Ok(())
}

/// **ADR-387**：`rename` 的目标名是否可用。
///
/// **目标已存在返回 `AlreadyExists`**，不许静默覆盖 —— 静默覆盖会让用户丢掉一个文件。
pub fn rename_target_ok(src: &[u8], dst: &[u8], dst_exists: bool) -> Result<(), NamespaceEdit> {
    validate_path(src).map_err(|_| NamespaceEdit::BadPath)?;
    validate_path(dst).map_err(|_| NamespaceEdit::BadPath)?;
    // 改名到自己是 no-op（POSIX 允许，不许报错）。
    if src == dst {
        return Ok(());
    }
    if dst_exists {
        return Err(NamespaceEdit::AlreadyExists);
    }
    Ok(())
}

/// **ADR-387**：`truncate` 的合法性检查。只支持 `len == 0`。
///
/// **非 0 返回 `Unsupported`**，不许静默当成 0 —— 那会让用户以为「截断到 100 字节」，
/// 实际得到一个空文件。
pub fn truncate_check(len: u64) -> Result<(), NamespaceEdit> {
    if len != 0 {
        return Err(NamespaceEdit::Unsupported);
    }
    Ok(())
}

/// **ADR-387**：删除 / 改名 / 截断的失败原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NamespaceEdit {
    /// 目标不存在。
    NotFound,
    /// **目标已存在**（`rename` 的目标名被占用）。不许静默覆盖。
    AlreadyExists,
    /// **不支持的操作**（如 `truncate` 到非 0 长度）。
    Unsupported,
    /// 路径非法。
    BadPath,
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use crate::btree::{BTree, SequentialNodeAllocator};
    use std::cell::RefCell;

    struct MemStore {
        bytes: RefCell<std::vec::Vec<u8>>,
    }

    impl MemStore {
        fn new() -> Self {
            Self { bytes: RefCell::new(std::vec![0u8; SLOT_BYTES * 512]) }
        }

        fn write(&self, lba: u64, bytes: &[u8]) {
            let start = lba as usize * SLOT_BYTES;
            self.bytes.borrow_mut()[start..start + bytes.len()].copy_from_slice(bytes);
        }
    }

    impl BlockData for MemStore {
        type Error = &'static str;

        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
            let start = lba as usize * SLOT_BYTES;
            let storage = self.bytes.borrow();
            let source = storage.get(start..start + bytes.len()).ok_or("lba")?;
            bytes.copy_from_slice(source);
            Ok(())
        }

        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
            self.write(lba, bytes);
            Ok(())
        }
    }

    fn inode(path: &[u8], kind: EntryKind, data_lba: u64, size: u64) -> InodeRecord {
        let mut record = InodeRecord {
            kind,
            path: [0u8; PATH_FIELD_BYTES],
            path_len: path.len() as u16,
            data_lba,
            size_bytes: size,
            mode: 0,
        };
        record.path[..path.len()].copy_from_slice(path);
        record
    }

    fn fixture() -> (MemStore, u64, u64) {
        let store = MemStore::new();
        let mut allocator = SequentialNodeAllocator::new(100);
        let mut tree = BTree::new(&store, &mut allocator).unwrap();
        let root = inode(b"/", EntryKind::Dir, 0, 0);
        let file = inode(b"/A.TXT", EntryKind::File, 20, 600);
        store.write(10, &encode_inode(&root).unwrap());
        store.write(11, &encode_inode(&file).unwrap());
        tree.insert(path_hash(b"/").unwrap(), 10).unwrap();
        tree.insert(path_hash(b"/A.TXT").unwrap(), 11).unwrap();
        let manifest = RootManifest { btree_root_lba: tree.root(), entry_count: 2 };
        let payload = encode_manifest(&manifest).unwrap();
        let header = data::encode_header(7, SLOT_BYTES as u32, &payload).unwrap();
        store.write(4, &header);
        store.write(5, &payload);
        let root = tree.root();
        drop(tree);
        drop(allocator);
        (store, root, 4)
    }

    #[test]
    fn manifest_and_inode_roundtrip_and_bit_flips() {
        let manifest = RootManifest { btree_root_lba: 99, entry_count: 2 };
        let bytes = encode_manifest(&manifest).unwrap();
        assert_eq!(decode_manifest(&bytes), Ok(manifest));
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_manifest(&changed).is_err(), "accepted manifest flip at {index}:{bit}");
            }
        }
        let record = inode(b"/A.TXT", EntryKind::File, 20, 600);
        let bytes = encode_inode(&record).unwrap();
        assert_eq!(decode_inode(&bytes), Ok(record));
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_inode(&changed).is_err(), "accepted inode flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn namespace_lookup_and_scan_verify_exact_paths_and_count() {
        let (store, _, root_lba) = fixture();
        let namespace = Namespace::mount(&store, root_lba, 7).unwrap();
        assert_eq!(namespace.lookup(b"/").unwrap().unwrap().kind, EntryKind::Dir);
        assert_eq!(namespace.lookup(b"/A.TXT").unwrap().unwrap().data_lba, 20);
        assert_eq!(namespace.lookup(b"/MISSING"), Ok(None));
        let mut paths = std::vec::Vec::new();
        namespace.scan(|record| {
            paths.push(record.path().unwrap().as_bytes().to_vec());
            true
        }).unwrap();
        assert_eq!(paths.len(), 2);
        assert!(paths.contains(&b"/".to_vec()));
        assert!(paths.contains(&b"/A.TXT".to_vec()));
    }

    #[test]
    fn namespace_rejects_hash_mismatch_and_entry_count_mismatch() {
        let (store, tree_root, root_lba) = fixture();
        let wrong = inode(b"/B.TXT", EntryKind::File, 21, 1);
        store.write(11, &encode_inode(&wrong).unwrap());
        let namespace = Namespace::mount(&store, root_lba, 7).unwrap();
        assert_eq!(namespace.lookup(b"/A.TXT"), Err(NamespaceError::HashMismatch));
        let correct = inode(b"/A.TXT", EntryKind::File, 20, 600);
        store.write(11, &encode_inode(&correct).unwrap());

        let manifest = RootManifest { btree_root_lba: tree_root, entry_count: 3 };
        let payload = encode_manifest(&manifest).unwrap();
        let header = data::encode_header(7, SLOT_BYTES as u32, &payload).unwrap();
        store.write(4, &header);
        store.write(5, &payload);
        let namespace = Namespace::mount(&store, root_lba, 7).unwrap();
        assert_eq!(namespace.scan(|_| true), Err(NamespaceError::EntryCount));
    }

    #[test]
    fn lookup_rejects_inode_path_that_differs_from_request() {
        let (store, _, root_lba) = fixture();
        let namespace = Namespace::mount(&store, root_lba, 7).unwrap();
        let key = path_hash(b"/A.TXT").unwrap();
        assert_eq!(
            namespace.checked_inode(key, 11, Some(b"/OTHER.TXT")),
            Err(NamespaceError::HashMismatch)
        );
    }

    #[test]
    fn path_validation_rejects_ambiguous_forms() {
        for path in [&b""[..], &b"A"[..], &b"//A"[..], &b"/A/"[..], &b"/A//B"[..], &b"/./A"[..], &b"/../A"[..]] {
            assert!(validate_path(path).is_err(), "accepted {path:?}");
        }
        assert_eq!(validate_path(b"/"), Ok(()));
        assert_eq!(validate_path(b"/A/B"), Ok(()));
    }

    // ---------------------------------------------------------------- ADR-387

    /// **U1/U2：`unlink_check` 真值表** —— 墓碑必须返回 NotFound（不静默成功）。
    #[test]
    fn u1_unlink_check_truth_table() {
        assert_eq!(unlink_check(b"/a/x", 16), Ok(()));
        assert_eq!(unlink_check(b"/a/x", super::TOMBSTONE), Err(NamespaceEdit::NotFound));
        // **`/` 是合法路径（根）** —— 我第一版这里写成 BadPath，是判据错了。
        // 真正非法的是空路径与相对路径。
        assert_eq!(unlink_check(b"", 16), Err(NamespaceEdit::BadPath));
        assert_eq!(unlink_check(b"relative", 16), Err(NamespaceEdit::BadPath));
        assert_eq!(unlink_check(b"/", 16), Ok(()), "根路径合法");
    }

    /// **U5：`rename_target_ok` 真值表** —— 目标已存在必须拒绝。
    #[test]
    fn u5_rename_target_truth_table() {
        assert_eq!(rename_target_ok(b"/a/x", b"/a/y", false), Ok(()));
        assert_eq!(
            rename_target_ok(b"/a/x", b"/a/y", true),
            Err(NamespaceEdit::AlreadyExists)
        );
        // 改名到自己是 no-op（POSIX 允许）
        assert_eq!(rename_target_ok(b"/a/x", b"/a/x", true), Ok(()));
        // 空路径与相对路径非法；`/` 合法（同上）。
        assert_eq!(rename_target_ok(b"", b"/a/y", false), Err(NamespaceEdit::BadPath));
        assert_eq!(rename_target_ok(b"/a/x", b"rel", false), Err(NamespaceEdit::BadPath));
    }

    /// **U7：`truncate_check` 真值表** —— 只接受 0，非 0 明确拒绝。
    #[test]
    fn u7_truncate_check_truth_table() {
        assert_eq!(truncate_check(0), Ok(()));
        assert_eq!(truncate_check(1), Err(NamespaceEdit::Unsupported));
        assert_eq!(truncate_check(u64::MAX), Err(NamespaceEdit::Unsupported));
    }
}
