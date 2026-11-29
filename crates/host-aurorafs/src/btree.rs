use super::{BlockData, SLOT_BYTES};

pub const MAGIC: &[u8; 8] = b"AURORAB\0";
pub const VERSION: u16 = 1;
pub const ORDER: usize = 15;
pub const KEYS_OFFSET: usize = 16;
pub const SLOTS_OFFSET: usize = 136;
pub const RESERVED_OFFSET: usize = 264;
pub const CHECKSUM_OFFSET: usize = 508;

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
        Ok(Self { kind, height, count, keys, slots })
    }
}

pub trait NodeAllocator {
    type Error;
    fn allocate(&mut self) -> Result<u64, Self::Error>;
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

struct Insertion {
    root: u64,
    split: Option<(u64, u64, u64)>,
}

pub struct BTree<'a, S: BlockData, A: NodeAllocator> {
    store: &'a S,
    allocator: &'a mut A,
    root: u64,
}

impl<'a, S: BlockData, A: NodeAllocator> BTree<'a, S, A> {
    pub fn new(store: &'a S, allocator: &'a mut A) -> Result<Self, BTreeError<S::Error, A::Error>> {
        let mut tree = Self { store, allocator, root: 0 };
        let root = tree.write_new(&BTreeNode::leaf())?;
        tree.root = root;
        Ok(tree)
    }

    pub const fn root(&self) -> u64 {
        self.root
    }

    fn read_node(&self, lba: u64) -> Result<BTreeNode, BTreeError<S::Error, A::Error>> {
        let mut bytes = [0u8; SLOT_BYTES];
        self.store.read_data(lba, &mut bytes).map_err(BTreeError::Store)?;
        BTreeNode::decode(&bytes).map_err(BTreeError::Format)
    }

    fn write_node(&self, lba: u64, node: &BTreeNode) -> Result<(), BTreeError<S::Error, A::Error>> {
        let mut bytes = [0u8; SLOT_BYTES];
        node.encode(&mut bytes).map_err(BTreeError::Format)?;
        self.store.write_data(lba, &bytes).map_err(BTreeError::Store)
    }

    fn write_new(&mut self, node: &BTreeNode) -> Result<u64, BTreeError<S::Error, A::Error>> {
        let lba = self.allocator.allocate().map_err(BTreeError::Allocate)?;
        self.write_node(lba, node)?;
        Ok(lba)
    }

    pub fn height(&self) -> Result<u8, BTreeError<S::Error, A::Error>> {
        Ok(self.read_node(self.root)?.height)
    }

    pub fn lookup_from(
        &self,
        root: u64,
        key: u64,
    ) -> Result<Option<u64>, BTreeError<S::Error, A::Error>> {
        let mut lba = root;
        loop {
            let node = self.read_node(lba)?;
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
                    lba = node.slots[low];
                }
            }
        }
    }

    pub fn lookup(&self, key: u64) -> Result<Option<u64>, BTreeError<S::Error, A::Error>> {
        self.lookup_from(self.root, key)
    }

    pub fn insert(
        &mut self,
        key: u64,
        value: u64,
    ) -> Result<(), BTreeError<S::Error, A::Error>> {
        let inserted = self.insert_at(self.root, key, value)?;
        self.root = inserted.root;
        if let Some((separator, left, right)) = inserted.split {
            let mut root = BTreeNode::internal(self.read_node(left)?.height + 1);
            root.count = 1;
            root.keys[0] = separator;
            root.slots[0] = left;
            root.slots[1] = right;
            self.root = self.write_new(&root)?;
        }
        Ok(())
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
    fn three_hundred_keys_split_leaves_internals_and_root() {
        let store = MemStore::new();
        let mut allocator = SequentialNodeAllocator::new(4);
        let mut tree = BTree::new(&store, &mut allocator).unwrap();
        let old_root = tree.root();
        for key in 0..300u64 {
            tree.insert(key, key * 10).unwrap();
        }
        assert!(tree.height().unwrap() >= 2);
        for key in 0..300u64 {
            assert_eq!(tree.lookup(key).unwrap(), Some(key * 10));
        }
        assert_eq!(tree.lookup_from(old_root, 0).unwrap(), None);
        let before_update = tree.root();
        tree.insert(42, 999).unwrap();
        assert_eq!(tree.lookup(42).unwrap(), Some(999));
        assert_eq!(tree.lookup_from(before_update, 42).unwrap(), Some(420));
        assert_eq!(tree.lookup(43).unwrap(), Some(430));
    }
}
