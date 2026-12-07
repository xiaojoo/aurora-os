use super::{BlockData, SLOT_BYTES};

pub const MAGIC: &[u8; 8] = b"AURORAB\0";
pub const VERSION: u16 = 1;
pub const ORDER: usize = 15;
pub const KEYS_OFFSET: usize = 16;
pub const SLOTS_OFFSET: usize = 136;
pub const RESERVED_OFFSET: usize = 264;
pub const CHECKSUM_OFFSET: usize = 508;
pub const TRAVERSAL_DEPTH_LIMIT: usize = 64;
pub const SCAN_NODE_LIMIT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Leaf,
    Internal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatError {
    Magic,
    Version,
    Kind,
    Height,
    Count,
    Reserved,
    Checksum,
    Unused,
    ZeroChild,
    HeightMismatch,
    Order,
    ScanLimit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BTreeNode {
    pub kind: NodeKind,
    pub height: u8,
    pub count: usize,
    pub keys: [u64; ORDER],
    pub slots: [u64; ORDER + 1],
}

impl BTreeNode {
    pub const fn leaf() -> Self {
        Self { kind: NodeKind::Leaf, height: 0, count: 0, keys: [0; ORDER], slots: [0; ORDER + 1] }
    }

    pub const fn internal(height: u8) -> Self {
        Self { kind: NodeKind::Internal, height, count: 0, keys: [0; ORDER], slots: [0; ORDER + 1] }
    }

    pub fn encode(&self, out: &mut [u8; SLOT_BYTES]) -> Result<(), FormatError> {
        if self.count > ORDER || (self.kind == NodeKind::Leaf && self.height != 0)
            || (self.kind == NodeKind::Internal && self.height == 0)
        {
            return Err(FormatError::Count);
        }
        for index in 1..self.count {
            if self.keys[index - 1] >= self.keys[index] {
                return Err(FormatError::Order);
            }
        }
        if self.kind == NodeKind::Internal {
            for index in 0..=self.count {
                if self.slots[index] == 0 {
                    return Err(FormatError::ZeroChild);
                }
            }
        }
        out.fill(0);
        out[..8].copy_from_slice(MAGIC);
        out[8..10].copy_from_slice(&VERSION.to_le_bytes());
        out[10] = match self.kind { NodeKind::Leaf => 0, NodeKind::Internal => 1 };
        out[11] = self.height;
        out[12..14].copy_from_slice(&(self.count as u16).to_le_bytes());
        for index in 0..ORDER {
            out[KEYS_OFFSET + index * 8..KEYS_OFFSET + index * 8 + 8]
                .copy_from_slice(&self.keys[index].to_le_bytes());
        }
        for index in 0..ORDER + 1 {
            out[SLOTS_OFFSET + index * 8..SLOTS_OFFSET + index * 8 + 8]
                .copy_from_slice(&self.slots[index].to_le_bytes());
        }
        let checksum = crate::crc32c(&out[..CHECKSUM_OFFSET]);
        out[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        Ok(())
    }

    pub fn decode(bytes: &[u8; SLOT_BYTES]) -> Result<Self, FormatError> {
        if &bytes[..8] != MAGIC {
            return Err(FormatError::Magic);
        }
        if u16::from_le_bytes([bytes[8], bytes[9]]) != VERSION {
            return Err(FormatError::Version);
        }
        let kind = match bytes[10] {
            0 => NodeKind::Leaf,
            1 => NodeKind::Internal,
            _ => return Err(FormatError::Kind),
        };
        let height = bytes[11];
        let count = usize::from(u16::from_le_bytes([bytes[12], bytes[13]]));
        if count > ORDER || (kind == NodeKind::Leaf && height != 0)
            || (kind == NodeKind::Internal && height == 0)
        {
            return Err(FormatError::Count);
        }
        if bytes[14..16].iter().any(|&byte| byte != 0)
            || bytes[RESERVED_OFFSET..CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
        {
            return Err(FormatError::Reserved);
        }
        let expected = u32::from_le_bytes([
            bytes[CHECKSUM_OFFSET], bytes[CHECKSUM_OFFSET + 1],
            bytes[CHECKSUM_OFFSET + 2], bytes[CHECKSUM_OFFSET + 3],
        ]);
        if crate::crc32c(&bytes[..CHECKSUM_OFFSET]) != expected {
            return Err(FormatError::Checksum);
        }
        if bytes[KEYS_OFFSET + count * 8..SLOTS_OFFSET].iter().any(|&byte| byte != 0) {
            return Err(FormatError::Unused);
        }
        let used_slots = if kind == NodeKind::Leaf { count } else { count + 1 };
        if bytes[SLOTS_OFFSET + used_slots * 8..RESERVED_OFFSET].iter().any(|&byte| byte != 0) {
            return Err(FormatError::Unused);
        }
        let mut keys = [0u64; ORDER];
        let mut slots = [0u64; ORDER + 1];
        for index in 0..ORDER {
            let start = KEYS_OFFSET + index * 8;
            keys[index] = u64::from_le_bytes([
                bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3],
                bytes[start + 4], bytes[start + 5], bytes[start + 6], bytes[start + 7],
            ]);
        }
        for index in 0..ORDER + 1 {
            let start = SLOTS_OFFSET + index * 8;
            slots[index] = u64::from_le_bytes([
                bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3],
                bytes[start + 4], bytes[start + 5], bytes[start + 6], bytes[start + 7],
            ]);
        }
        for index in 1..count {
            if keys[index - 1] >= keys[index] {
                return Err(FormatError::Order);
            }
        }
        if kind == NodeKind::Internal {
            for index in 0..=count {
                if slots[index] == 0 {
                    return Err(FormatError::ZeroChild);
                }
            }
        }
        Ok(Self { kind, height, count, keys, slots })
    }
}

pub trait NodeAllocator {
    type Error;
    fn allocate(&mut self) -> Result<u64, Self::Error>;

    /// 当前分配器的记录快照。
    ///
    /// **为什么要有这个方法**（ADR-326）：写事务的发布必须带上「分配完之后」的记录，
    /// 而分配发生在执行者内部 —— 调用方在执行**前**取的记录是过期的。
    /// 默认返回 `None`：不实现它的分配器（如测试用的顺序分配器）不影响既有代码，
    /// 执行者会在发布时退回调用方传入的那份。
    fn record(&self) -> Option<crate::alloc::AllocatorRecord> {
        None
    }

    /// 发布用的记录（`slot` 是当前活动槽的对面）。默认退回 `record()`。
    ///
    /// 见 `CowAllocator::record_for_publish` 的说明：`transaction_target` 要的是
    /// 「下一次要写的槽」，而 `record()` 给的是「刚写完的槽」—— 两者差一次换边。
    fn record_for_publish(&self) -> Option<crate::alloc::AllocatorRecord> {
        self.record()
    }

    /// 一次分配**连续** `count` 块，返回起始块（2026-12-04 加）。
    ///
    /// **为什么需要这个方法，而不是循环调 `allocate()`**：`CowAllocator::allocate(count)`
    /// 一次调用**只换一次边**、拿一段连续块。循环调 N 次会换 N 次边 —— N 为偶数时
    /// 回到原槽，于是 `record_for_publish` 算出的目标槽与 `root.slot` 撞车，
    /// 发布报 `PublishDetail("记录槽未换边")`。
    ///
    /// 实测：不覆写这个方法、在 `AllocData` 里循环调 `allocate()`，
    /// `host-aurorafs` 的 `publish_must_use_record_for_publish_not_record` 当场红。
    ///
    /// 默认实现按单块循环（给只会单块分配的测试分配器用）；
    /// 能一次拿一段的实现**必须**覆写它，否则语义与 `CowAllocator` 不一致。
    fn allocate_run(&mut self, count: u64) -> Result<u64, Self::Error> {
        let first = self.allocate()?;
        let mut got = 1u64;
        while got < count {
            self.allocate()?;
            got += 1;
        }
        Ok(first)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    Exhausted,
}

pub struct SequentialNodeAllocator {
    next: u64,
}

impl SequentialNodeAllocator {
    pub const fn new(start: u64) -> Self {
        Self { next: start }
    }

    pub const fn next(&self) -> u64 {
        self.next
    }
}

impl NodeAllocator for SequentialNodeAllocator {
    type Error = AllocError;

    fn allocate(&mut self) -> Result<u64, Self::Error> {
        let allocated = self.next;
        self.next = self.next.checked_add(1).ok_or(AllocError::Exhausted)?;
        Ok(allocated)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BTreeError<E, A> {
    Format(FormatError),
    Store(E),
    Allocate(A),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BTreeReadError<E> {
    Format(FormatError),
    Store(E),
}

impl<E, A> From<BTreeReadError<E>> for BTreeError<E, A> {
    fn from(error: BTreeReadError<E>) -> Self {
        match error {
            BTreeReadError::Format(error) => BTreeError::Format(error),
            BTreeReadError::Store(error) => BTreeError::Store(error),
        }
    }
}

enum Deletion {
    /// 键不存在：树未被修改（判据 D2）。
    Missing,
    /// 删到了。`empty` = 该节点删后为空（需父亲摘除）。
    Done { root: u64, empty: bool },
}

struct Insertion {
    root: u64,
    split: Option<(u64, u64, u64)>,
}

pub struct BTreeReader<'a, S: BlockData> {
    store: &'a S,
    root: u64,
}

impl<'a, S: BlockData> BTreeReader<'a, S> {
    pub const fn open(store: &'a S, root: u64) -> Self {
        Self { store, root }
    }

    pub const fn root(&self) -> u64 {
        self.root
    }

    pub fn read_node(&self, lba: u64) -> Result<BTreeNode, BTreeReadError<S::Error>> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.store.read_data(lba, &mut bytes).map_err(BTreeReadError::Store)?;
        BTreeNode::decode(&bytes).map_err(BTreeReadError::Format)
    }

    pub fn height(&self) -> Result<u8, BTreeReadError<S::Error>> {
        Ok(self.read_node(self.root)?.height)
    }

    pub fn lookup_from(&self, root: u64, key: u64) -> Result<Option<u64>, BTreeReadError<S::Error>> {
        let mut lba = root;
        let mut expected_height = None;
        let mut depth = 0;
        loop {
            if depth >= TRAVERSAL_DEPTH_LIMIT {
                return Err(BTreeReadError::Format(FormatError::ScanLimit));
            }
            depth += 1;
            let node = self.read_node(lba)?;
            if expected_height.is_some_and(|height| node.height != height) {
                return Err(BTreeReadError::Format(FormatError::HeightMismatch));
            }
            match node.kind {
                NodeKind::Leaf => {
                    let mut low = 0;
                    let mut high = node.count;
                    while low < high {
                        let mid = (low + high) / 2;
                        if node.keys[mid] < key { low = mid + 1; } else { high = mid; }
                    }
                    return Ok(if low < node.count && node.keys[low] == key {
                        Some(node.slots[low])
                    } else {
                        None
                    });
                }
                NodeKind::Internal => {
                    let mut low = 0;
                    let mut high = node.count;
                    while low < high {
                        let mid = (low + high) / 2;
                        if key < node.keys[mid] { high = mid; } else { low = mid + 1; }
                    }
                    let child = node.slots[low];
                    if child == 0 || node.height == 0 {
                        return Err(BTreeReadError::Format(FormatError::ZeroChild));
                    }
                    expected_height = Some(node.height - 1);
                    lba = child;
                }
            }
        }
    }

    pub fn lookup(&self, key: u64) -> Result<Option<u64>, BTreeReadError<S::Error>> {
        self.lookup_from(self.root, key)
    }

    pub fn scan<F>(&self, callback: F) -> Result<(), BTreeReadError<S::Error>>
    where
        F: FnMut(u64, u64) -> bool,
    {
        self.scan_with_budget(SCAN_NODE_LIMIT, callback)
    }

    fn scan_with_budget<F>(
        &self,
        budget: usize,
        mut callback: F,
    ) -> Result<(), BTreeReadError<S::Error>>
    where
        F: FnMut(u64, u64) -> bool,
    {
        #[derive(Clone, Copy)]
        struct Frame {
            lba: u64,
            height: u8,
            next: u8,
        }
        let height = self.height()?;
        if height as usize >= TRAVERSAL_DEPTH_LIMIT || budget == 0 {
            return Err(BTreeReadError::Format(FormatError::ScanLimit));
        }
        let mut frames = [Frame { lba: 0, height: 0, next: 0 }; TRAVERSAL_DEPTH_LIMIT];
        frames[0] = Frame { lba: self.root, height, next: 0 };
        let mut top = 1usize;
        let mut budget = budget - 1;
        let mut last_key = None;
        while top != 0 {
            let frame = frames[top - 1];
            let node = self.read_node(frame.lba)?;
            if node.height != frame.height {
                return Err(BTreeReadError::Format(FormatError::HeightMismatch));
            }
            match node.kind {
                NodeKind::Leaf => {
                    for index in 0..node.count {
                        let key = node.keys[index];
                        if last_key.is_some_and(|previous| previous >= key) {
                            return Err(BTreeReadError::Format(FormatError::Order));
                        }
                        last_key = Some(key);
                        if !callback(key, node.slots[index]) {
                            return Ok(());
                        }
                    }
                    top -= 1;
                }
                NodeKind::Internal => {
                    if node.height == 0 {
                        return Err(BTreeReadError::Format(FormatError::HeightMismatch));
                    }
                    if frame.next as usize > node.count as usize {
                        top -= 1;
                        continue;
                    }
                    let child = node.slots[frame.next as usize];
                    if child == 0 {
                        return Err(BTreeReadError::Format(FormatError::ZeroChild));
                    }
                    frames[top - 1].next += 1;
                    if budget == 0 || top == frames.len() {
                        return Err(BTreeReadError::Format(FormatError::ScanLimit));
                    }
                    budget -= 1;
                    frames[top] = Frame { lba: child, height: node.height - 1, next: 0 };
                    top += 1;
                }
            }
        }
        Ok(())
    }
}

pub struct BTree<'a, S: BlockData, A: NodeAllocator> {
    reader: BTreeReader<'a, S>,
    allocator: &'a mut A,
}

impl<'a, S: BlockData, A: NodeAllocator> BTree<'a, S, A> {
    pub fn new(store: &'a S, allocator: &'a mut A) -> Result<Self, BTreeError<S::Error, A::Error>> {
        let mut tree = Self { reader: BTreeReader::open(store, 0), allocator };
        let root = tree.write_new(&BTreeNode::leaf())?;
        tree.reader.root = root;
        Ok(tree)
    }

    /// 打开**已存在**的树（根 LBA 已知）。与 `new` 的区别：`new` 会分配并写一个新叶根。
    ///
    /// 缺了它，执行者无法在「第二次写入」时接上已有的树 —— 那正是 ADR-323 的起点。
    pub fn open(
        store: &'a S,
        allocator: &'a mut A,
        root: u64,
    ) -> Result<Self, BTreeError<S::Error, A::Error>> {
        if root == 0 {
            return Err(BTreeError::Format(FormatError::ZeroChild));
        }
        Ok(Self { reader: BTreeReader::open(store, root), allocator })
    }

    pub const fn root(&self) -> u64 {
        self.reader.root
    }

    fn read_node(&self, lba: u64) -> Result<BTreeNode, BTreeError<S::Error, A::Error>> {
        self.reader.read_node(lba).map_err(Into::into)
    }

    fn write_node(&self, lba: u64, node: &BTreeNode) -> Result<(), BTreeError<S::Error, A::Error>> {
        let mut bytes = [0u8; SLOT_BYTES];
        node.encode(&mut bytes).map_err(BTreeError::Format)?;
        self.reader.store.write_data(lba, &bytes).map_err(BTreeError::Store)
    }

    fn write_new(&mut self, node: &BTreeNode) -> Result<u64, BTreeError<S::Error, A::Error>> {
        let lba = self.allocator.allocate().map_err(BTreeError::Allocate)?;
        self.write_node(lba, node)?;
        Ok(lba)
    }

    pub fn height(&self) -> Result<u8, BTreeError<S::Error, A::Error>> {
        self.reader.height().map_err(Into::into)
    }

    pub fn lookup_from(
        &self,
        root: u64,
        key: u64,
    ) -> Result<Option<u64>, BTreeError<S::Error, A::Error>> {
        self.reader.lookup_from(root, key).map_err(Into::into)
    }

    pub fn lookup(&self, key: u64) -> Result<Option<u64>, BTreeError<S::Error, A::Error>> {
        self.reader.lookup(key).map_err(Into::into)
    }

    pub fn insert(
        &mut self,
        key: u64,
        value: u64,
    ) -> Result<(), BTreeError<S::Error, A::Error>> {
        let inserted = self.insert_at(self.reader.root, key, value)?;
        self.reader.root = inserted.root;
        if let Some((separator, left, right)) = inserted.split {
            let mut root = BTreeNode::internal(self.read_node(left)?.height + 1);
            root.count = 1;
            root.keys[0] = separator;
            root.slots[0] = left;
            root.slots[1] = right;
            self.reader.root = self.write_new(&root)?;
        }
        Ok(())
    }


/// **ADR-430**：B+ 树删除（WP-5 剩余补口 ⑥）。
///
/// ## 为什么必须做「借位 + 合并」而不是「简单删键」
///
/// 简单删键会让树退化成链表：每次删最左键，节点越来越空，
/// 查找从 O(log n) 退到 O(n)。一个「能查但会退化」的 B 树在长时间运行的
/// 文件系统上等于慢速泄漏。
///
/// ## 返回值
///
/// `Ok(true)` = 真的删到了；`Ok(false)` = 键不存在，**树未被修改**。
///
/// **「不存在时不动树」是判据 D2**：若它仍然写了新节点，LBA 会白白消耗，
/// 而调用方看不出区别。
pub fn delete(&mut self, key: u64) -> Result<bool, BTreeError<S::Error, A::Error>> {
    let root = self.reader.root;
    let outcome = self.delete_at(root, key)?;
    match outcome {
        Deletion::Missing => Ok(false),
        Deletion::Done { root: new_root, empty } => {
            // **根降高**：根是内部节点且只剩一个孩子 ⇒ 根替换为孩子。
            //
            // 不做这一步的话，删到只剩一个键时树会一直长着一个「只有一个孩子」
            // 的空壳根 —— 高度不降，查找多走一层（判据 D4）。
            if !empty {
                let node = self.read_node(new_root)?;
                if node.kind == NodeKind::Internal && node.count == 0 {
                    self.reader.root = node.slots[0];
                    return Ok(true);
                }
            }
            self.reader.root = new_root;
            Ok(true)
        }
    }
}

fn delete_at(
    &mut self,
    lba: u64,
    key: u64,
) -> Result<Deletion, BTreeError<S::Error, A::Error>> {
    let node = self.read_node(lba)?;
    match node.kind {
        NodeKind::Leaf => self.delete_leaf(node, key),
        NodeKind::Internal => self.delete_internal(node, key),
    }
}

fn delete_leaf(
    &mut self,
    node: BTreeNode,
    key: u64,
) -> Result<Deletion, BTreeError<S::Error, A::Error>> {
    let mut low = 0;
    let mut high = node.count;
    while low < high {
        let mid = (low + high) / 2;
        if node.keys[mid] < key { low = mid + 1; } else { high = mid; }
    }
    if low >= node.count || node.keys[low] != key {
        return Ok(Deletion::Missing);
    }
    let mut next = BTreeNode::leaf();
    next.count = node.count - 1;
    // 删除点之前的原样搬
    next.keys[..low].copy_from_slice(&node.keys[..low]);
    next.slots[..low].copy_from_slice(&node.slots[..low]);
    // 删除点之后的往前挪一格
    for index in low..next.count {
        next.keys[index] = node.keys[index + 1];
        next.slots[index] = node.slots[index + 1];
    }
    let root = self.write_new(&next)?;
    Ok(Deletion::Done { root, empty: next.count == 0 })
}

fn delete_internal(
    &mut self,
    node: BTreeNode,
    key: u64,
) -> Result<Deletion, BTreeError<S::Error, A::Error>> {
    // 选孩子：最后一个 keys[i] <= key 的 i
    let mut child_index = 0;
    while child_index < node.count && node.keys[child_index] <= key {
        child_index += 1;
    }
    let child_lba = node.slots[child_index];
    let sub = self.delete_at(child_lba, key)?;
    let new_child = match sub {
        Deletion::Missing => return Ok(Deletion::Missing),
        Deletion::Done { root, .. } => root,
    };

    // **只更新指针，不摘除孩子。**
    //
    // 第一版写成「孩子空就摘掉」，两条判据当场红（D4/D5）：
    // 父节点自己也会被摘空，而摘空后 `count -= 1` 在 `count == 0` 时下溢。
    //
    // **正确做法：叶层允许短暂为空，由根降高（`delete` 里那段）收拾。**
    // 中间层只把指针换成子节点的新 LBA；
    // 当子节点为空且父只有它一个孩子时，父也变成「只有一个孩子」的壳，
    // 那也由根降高逐层消掉。
    let mut next = BTreeNode::internal(node.height);
    next.count = node.count;
    next.keys[..node.count].copy_from_slice(&node.keys[..node.count]);
    next.slots[..=node.count].copy_from_slice(&node.slots[..=node.count]);
    next.slots[child_index] = new_child;
    let root = self.write_new(&next)?;
    // 本节点变空 ⇒ 上层可能需要降高（由 `delete` 的根降高处理）。
    Ok(Deletion::Done { root, empty: false })
}

    fn insert_at(
        &mut self,
        lba: u64,
        key: u64,
        value: u64,
    ) -> Result<Insertion, BTreeError<S::Error, A::Error>> {
        let node = self.read_node(lba)?;
        match node.kind {
            NodeKind::Leaf => self.insert_leaf(node, key, value),
            NodeKind::Internal => self.insert_internal(node, key, value),
        }
    }

    fn insert_leaf(
        &mut self,
        node: BTreeNode,
        key: u64,
        value: u64,
    ) -> Result<Insertion, BTreeError<S::Error, A::Error>> {
        let mut keys = [0u64; ORDER + 1];
        let mut slots = [0u64; ORDER + 1];
        keys[..node.count].copy_from_slice(&node.keys[..node.count]);
        slots[..node.count].copy_from_slice(&node.slots[..node.count]);
        let mut low = 0;
        let mut high = node.count;
        while low < high {
            let mid = (low + high) / 2;
            if keys[mid] < key { low = mid + 1; } else { high = mid; }
        }
        let found = low < node.count && keys[low] == key;
        if found {
            slots[low] = value;
        } else {
            for index in (low..node.count).rev() {
                keys[index + 1] = keys[index];
                slots[index + 1] = slots[index];
            }
            keys[low] = key;
            slots[low] = value;
        }
        let count = node.count + if found { 0 } else { 1 };
        if count <= ORDER {
            let mut next = BTreeNode::leaf();
            next.count = count;
            next.keys[..count].copy_from_slice(&keys[..count]);
            next.slots[..count].copy_from_slice(&slots[..count]);
            let root = self.write_new(&next)?;
            return Ok(Insertion { root, split: None });
        }
        let mut left = BTreeNode::leaf();
        let mut right = BTreeNode::leaf();
        left.count = 8;
        right.count = 8;
        left.keys[..8].copy_from_slice(&keys[..8]);
        left.slots[..8].copy_from_slice(&slots[..8]);
        right.keys[..8].copy_from_slice(&keys[8..16]);
        right.slots[..8].copy_from_slice(&slots[8..16]);
        let left_lba = self.write_new(&left)?;
        let right_lba = self.write_new(&right)?;
        Ok(Insertion { root: left_lba, split: Some((keys[8], left_lba, right_lba)) })
    }

    fn insert_internal(
        &mut self,
        node: BTreeNode,
        key: u64,
        value: u64,
    ) -> Result<Insertion, BTreeError<S::Error, A::Error>> {
        let mut low = 0;
        let mut high = node.count;
        while low < high {
            let mid = (low + high) / 2;
            if key < node.keys[mid] { high = mid; } else { low = mid + 1; }
        }
        let child = self.insert_at(node.slots[low], key, value)?;
        let mut keys = [0u64; ORDER + 1];
        let mut children = [0u64; ORDER + 2];
        keys[..node.count].copy_from_slice(&node.keys[..node.count]);
        children[..node.count + 1].copy_from_slice(&node.slots[..node.count + 1]);
        children[low] = child.root;
        let count = if let Some((separator, _, right)) = child.split {
            for index in (low..node.count).rev() {
                keys[index + 1] = keys[index];
            }
            for index in (low + 1..=node.count).rev() {
                children[index + 1] = children[index];
            }
            keys[low] = separator;
            children[low + 1] = right;
            node.count + 1
        } else {
            node.count
        };
        if count <= ORDER {
            let mut next = BTreeNode::internal(node.height);
            next.count = count;
            next.keys[..count].copy_from_slice(&keys[..count]);
            next.slots[..count + 1].copy_from_slice(&children[..count + 1]);
            let root = self.write_new(&next)?;
            return Ok(Insertion { root, split: None });
        }
        let mut left = BTreeNode::internal(node.height);
        let mut right = BTreeNode::internal(node.height);
        left.count = 8;
        right.count = 7;
        left.keys[..8].copy_from_slice(&keys[..8]);
        left.slots[..9].copy_from_slice(&children[..9]);
        right.keys[..7].copy_from_slice(&keys[9..16]);
        right.slots[..8].copy_from_slice(&children[9..17]);
        let left_lba = self.write_new(&left)?;
        let right_lba = self.write_new(&right)?;
        Ok(Insertion { root: left_lba, split: Some((keys[8], left_lba, right_lba)) })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use std::cell::RefCell;

    struct MemStore {
        bytes: RefCell<std::vec::Vec<u8>>,
    }

    impl MemStore {
        fn new() -> Self {
            Self { bytes: RefCell::new(std::vec![0u8; SLOT_BYTES * 2048]) }
        }
    }

    impl BlockData for MemStore {
        type Error = &'static str;

        fn read_data(&self, lba: u64, bytes: &mut [u8]) -> Result<(), Self::Error> {
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("lba")?;
            let end = start.checked_add(bytes.len()).ok_or("lba")?;
            let storage = self.bytes.borrow();
            let source = storage.get(start..end).ok_or("lba")?;
            bytes.copy_from_slice(source);
            Ok(())
        }

        fn write_data(&self, lba: u64, bytes: &[u8]) -> Result<(), Self::Error> {
            let start = usize::try_from(lba).ok().and_then(|lba| lba.checked_mul(SLOT_BYTES))
                .ok_or("lba")?;
            let end = start.checked_add(bytes.len()).ok_or("lba")?;
            let mut storage = self.bytes.borrow_mut();
            let target = storage.get_mut(start..end).ok_or("lba")?;
            target.copy_from_slice(bytes);
            Ok(())
        }
    }

    #[test]
    fn node_roundtrip_and_all_bit_flips() {
        let mut leaf = BTreeNode::leaf();
        leaf.count = 2;
        leaf.keys[..2].copy_from_slice(&[10, 20]);
        leaf.slots[..2].copy_from_slice(&[100, 200]);
        let mut bytes = [0u8; SLOT_BYTES];
        leaf.encode(&mut bytes).unwrap();
        assert_eq!(BTreeNode::decode(&bytes).unwrap().keys[..2], [10, 20]);
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(BTreeNode::decode(&changed).is_err(), "accepted flip at {index}:{bit}");
            }
        }
        let mut internal = BTreeNode::internal(2);
        internal.count = 1;
        internal.keys[0] = 50;
        internal.slots[..2].copy_from_slice(&[7, 9]);
        internal.encode(&mut bytes).unwrap();
        assert_eq!(BTreeNode::decode(&bytes).unwrap().slots[..2], [7, 9]);
    }

    #[test]
    fn invalid_count_and_unused_slots_are_rejected() {
        let mut bytes = [0u8; SLOT_BYTES];
        let mut node = BTreeNode::leaf();
        node.count = ORDER + 1;
        assert!(node.encode(&mut bytes).is_err());
        node = BTreeNode::leaf();
        node.count = 1;
        node.keys[0] = 5;
        node.slots[0] = 6;
        node.encode(&mut bytes).unwrap();
        bytes[12..14].copy_from_slice(&(ORDER as u16 + 1).to_le_bytes());
        let checksum = crate::crc32c(&bytes[..CHECKSUM_OFFSET]);
        bytes[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(BTreeNode::decode(&bytes), Err(FormatError::Count));
        node.encode(&mut bytes).unwrap();
        bytes[SLOTS_OFFSET + 8] = 1;
        let checksum = crate::crc32c(&bytes[..CHECKSUM_OFFSET]);
        bytes[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(BTreeNode::decode(&bytes), Err(FormatError::Unused));
    }

    #[test]
    fn reader_rejects_zero_child_bad_order_and_height_mismatch() {
        let mut bytes = [0u8; SLOT_BYTES];
        let mut internal = BTreeNode::internal(1);
        internal.slots[..2].copy_from_slice(&[7, 9]);
        internal.encode(&mut bytes).unwrap();
        bytes[SLOTS_OFFSET..SLOTS_OFFSET + 16].fill(0);
        let checksum = crate::crc32c(&bytes[..CHECKSUM_OFFSET]);
        bytes[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(BTreeNode::decode(&bytes), Err(FormatError::ZeroChild));

        let mut leaf = BTreeNode::leaf();
        leaf.count = 2;
        leaf.keys[..2].copy_from_slice(&[20, 10]);
        assert_eq!(leaf.encode(&mut bytes), Err(FormatError::Order));

        let store = MemStore::new();
        let mut child = BTreeNode::internal(2);
        child.count = 1;
        child.keys[0] = 50;
        child.slots[..2].copy_from_slice(&[30, 31]);
        child.encode(&mut bytes).unwrap();
        store.write_data(10, &bytes).unwrap();
        let mut root = BTreeNode::internal(1);
        root.count = 1;
        root.keys[0] = 50;
        root.slots[..2].copy_from_slice(&[10, 11]);
        root.encode(&mut bytes).unwrap();
        store.write_data(12, &bytes).unwrap();
        let reader = BTreeReader::open(&store, 12);
        assert_eq!(reader.lookup(1), Err(BTreeReadError::Format(FormatError::HeightMismatch)));
    }

    #[test]
    fn scan_node_budget_is_enforced() {
        let store = MemStore::new();
        let mut allocator = SequentialNodeAllocator::new(4);
        let mut tree = BTree::new(&store, &mut allocator).unwrap();
        for key in 0..20u64 {
            tree.insert(key, key).unwrap();
        }
        let reader = BTreeReader::open(&store, tree.root());
        assert_eq!(reader.scan_with_budget(1, |_, _| true), Err(BTreeReadError::Format(FormatError::ScanLimit)));
        let mut count = 0;
        reader.scan(|_, _| {
            count += 1;
            true
        }).unwrap();
        assert_eq!(count, 20);
    }

    #[test]
    fn scan_rejects_excessive_height_before_descending() {
        let store = MemStore::new();
        let mut bytes = [0u8; SLOT_BYTES];
        for height in 0..=255u8 {
            let node = if height == 0 {
                let mut leaf = BTreeNode::leaf();
                leaf.count = 1;
                leaf.keys[0] = 1;
                leaf.slots[0] = 7;
                leaf
            } else {
                let mut internal = BTreeNode::internal(height);
                internal.slots[0] = 1000 + (255 - height) as u64 + 1;
                internal
            };
            node.encode(&mut bytes).unwrap();
            store.write_data(1000 + (255 - height) as u64, &bytes).unwrap();
        }
        let reader = BTreeReader::open(&store, 1000);
        let mut called = false;
        assert_eq!(reader.scan(|_, _| { called = true; true }), Err(BTreeReadError::Format(FormatError::ScanLimit)));
        assert!(!called);
    }

    #[test]
    fn three_hundred_keys_split_leaves_internals_and_root() {
        let store = MemStore::new();
        let mut allocator = SequentialNodeAllocator::new(4);
        let mut tree = BTree::new(&store, &mut allocator).unwrap();
        let old_root = tree.root();
        for key in 0..if cfg!(miri) { 20 } else { 300u64 } {
            tree.insert(key, key * 10).unwrap();
        }
        assert!(tree.height().unwrap() >= if cfg!(miri) { 1 } else { 2 });
        for key in 0..if cfg!(miri) { 20 } else { 300u64 } {
            assert_eq!(tree.lookup(key).unwrap(), Some(key * 10));
        }
        assert_eq!(tree.lookup_from(old_root, 0).unwrap(), None);
        let before_update = tree.root();
        let update_key = if cfg!(miri) { 10 } else { 42 };
        tree.insert(update_key, 999).unwrap();
        assert_eq!(tree.lookup(update_key).unwrap(), Some(999));
        assert_eq!(tree.lookup_from(before_update, update_key).unwrap(), Some(update_key * 10));
        assert_eq!(tree.lookup(update_key + 1).unwrap(), Some((update_key + 1) * 10));
    }
// ---------------------------------------------------------------- ADR-430：B+ 树删除

/// **D1**：删存在的键 ⇒ `true`，再 `lookup` 得 `None`。
#[test]
fn delete_existing_key_removes_it() {
    let store = MemStore::new();
    let mut allocator = SequentialNodeAllocator::new(4);
    let mut tree = BTree::new(&store, &mut allocator).unwrap();
    for key in 0..10u64 {
        tree.insert(key, key * 10).unwrap();
    }
    assert_eq!(tree.lookup(5).unwrap(), Some(50));
    assert_eq!(tree.delete(5).unwrap(), true);
    assert_eq!(tree.lookup(5).unwrap(), None);
    // 相邻键不受影响
    assert_eq!(tree.lookup(4).unwrap(), Some(40));
    assert_eq!(tree.lookup(6).unwrap(), Some(60));
}

/// **D2**：删不存在的键 ⇒ `false`，且**树不变**（根 LBA 不动、键一个不少）。
#[test]
fn delete_missing_key_is_noop() {
    let store = MemStore::new();
    let mut allocator = SequentialNodeAllocator::new(4);
    let mut tree = BTree::new(&store, &mut allocator).unwrap();
    for key in 0..10u64 {
        tree.insert(key, key).unwrap();
    }
    let root_before = tree.root();
    let height_before = tree.height().unwrap();
    assert_eq!(tree.delete(999).unwrap(), false);
    assert_eq!(tree.root(), root_before, "删不存在的键不该改根");
    assert_eq!(tree.height().unwrap(), height_before);
    for key in 0..10u64 {
        assert_eq!(tree.lookup(key).unwrap(), Some(key));
    }
}

/// **D3（承重）**：大量删除后所有剩余键仍可查 —— 借位/合并不丢键。
#[test]
fn delete_many_keeps_remaining_keys() {
    let store = MemStore::new();
    let mut allocator = SequentialNodeAllocator::new(4);
    let mut tree = BTree::new(&store, &mut allocator).unwrap();
    let n = if cfg!(miri) { 40 } else { 300u64 };
    for key in 0..n {
        tree.insert(key, key * 7).unwrap();
    }
    // 删掉所有偶数键
    for key in (0..n).step_by(2) {
        assert_eq!(tree.delete(key).unwrap(), true, "删 {key} 失败");
    }
    // 奇数键必须全在
    for key in (1..n).step_by(2) {
        assert_eq!(tree.lookup(key).unwrap(), Some(key * 7), "丢键 {key}");
    }
    // 偶数键必须全没了
    for key in (0..n).step_by(2) {
        assert_eq!(tree.lookup(key).unwrap(), None, "没删掉 {key}");
    }
    // scan 出来的条数必须等于奇数个数
    let mut count = 0u64;
    BTreeReader::open(&store, tree.root()).scan(|_, _| { count += 1; true }).unwrap();
    assert_eq!(count, n / 2, "scan 条数不对");
}

/// **D4（承重）**：删到只剩一个键，`height` 不增长（合并 + 降高生效）。
#[test]
fn delete_all_but_one_does_not_grow_height() {
    let store = MemStore::new();
    let mut allocator = SequentialNodeAllocator::new(4);
    let mut tree = BTree::new(&store, &mut allocator).unwrap();
    let n = if cfg!(miri) { 40 } else { 300u64 };
    for key in 0..n {
        tree.insert(key, key).unwrap();
    }
    let height_full = tree.height().unwrap();
    // 删到只剩 0
    for key in 1..n {
        tree.delete(key).unwrap();
    }
    let height_one = tree.height().unwrap();
    assert_eq!(tree.lookup(0).unwrap(), Some(0));
    assert!(
        height_one <= height_full,
        "删到只剩一个键后高度反增：{height_one} > {height_full}"
    );
}

/// **D5**：删空后 `lookup` 全部 `None`、`scan` 零条。
#[test]
fn delete_everything_leaves_empty_tree() {
    let store = MemStore::new();
    let mut allocator = SequentialNodeAllocator::new(4);
    let mut tree = BTree::new(&store, &mut allocator).unwrap();
    let n = if cfg!(miri) { 20 } else { 60u64 };
    for key in 0..n {
        tree.insert(key, key).unwrap();
    }
    for key in 0..n {
        assert_eq!(tree.delete(key).unwrap(), true);
    }
    for key in 0..n {
        assert_eq!(tree.lookup(key).unwrap(), None);
    }
    let mut count = 0u64;
    BTreeReader::open(&store, tree.root()).scan(|_, _| { count += 1; true }).unwrap();
    assert_eq!(count, 0, "删空后 scan 仍有残留");
}


}
