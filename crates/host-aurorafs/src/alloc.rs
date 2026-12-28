use super::Slot;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocError {
    InvalidCount,
    OutOfBlocks,
    InvalidRange,
    NotAllocated,
    Overlap,
    StaleAllocation,
    StaleSnapshot,
    InvalidRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allocation {
    pub start: u32,
    pub count: u32,
    pub generation: u64,
    pub slot: Slot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub slot: Slot,
    pub generation: u64,
}

pub const RECORD_MAGIC: &[u8; 8] = b"AURORAAL";
/// ADR-887：`AURORAAL` v2，位图扩为 32×u64（2048 块），记录占满一个 512B 扇区。
pub const RECORD_VERSION: u16 = 2;
pub const RECORD_BYTES: usize = 512;
pub const RECORD_CHECKSUM_OFFSET: usize = 508;
pub const BITMAP_WORDS: usize = 32;
pub const BITMAP_BLOCKS: usize = BITMAP_WORDS * 64;
const BITMAP_END_OFFSET: usize = 32 + BITMAP_WORDS * 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AllocatorRecord {
    pub slot: Slot,
    pub generation: u64,
    pub used: u32,
    pub bitmap: [u64; BITMAP_WORDS],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    Magic,
    Version,
    Length,
    Slot,
    Reserved,
    Checksum,
    Used,
}

fn record_slot(slot: Slot) -> u8 {
    match slot {
        Slot::A => 0,
        Slot::B => 1,
    }
}

fn record_read_slot(value: u8) -> Result<Slot, RecordError> {
    match value {
        0 => Ok(Slot::A),
        1 => Ok(Slot::B),
        _ => Err(RecordError::Slot),
    }
}

fn record_put_u16(bytes: &mut [u8; RECORD_BYTES], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn record_put_u64(bytes: &mut [u8; RECORD_BYTES], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn record_read_u16(bytes: &[u8; RECORD_BYTES], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn record_read_u64(bytes: &[u8; RECORD_BYTES], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3],
        bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7],
    ])
}

pub fn encode_record(record: &AllocatorRecord, out: &mut [u8; RECORD_BYTES]) -> Result<(), RecordError> {
    if record.used > BITMAP_BLOCKS as u32 {
        return Err(RecordError::Used);
    }
    out.fill(0);
    out[..8].copy_from_slice(RECORD_MAGIC);
    record_put_u16(out, 8, RECORD_VERSION);
    record_put_u16(out, 10, RECORD_BYTES as u16);
    out[12] = record_slot(record.slot);
    record_put_u64(out, 16, record.generation);
    out[24..28].copy_from_slice(&record.used.to_le_bytes());
    for (index, word) in record.bitmap.iter().enumerate() {
        let start = 32 + index * 8;
        out[start..start + 8].copy_from_slice(&word.to_le_bytes());
    }
    let checksum = super::crc32c(&out[..RECORD_CHECKSUM_OFFSET]);
    out[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(())
}

pub fn decode_record(bytes: &[u8; RECORD_BYTES]) -> Result<AllocatorRecord, RecordError> {
    if &bytes[..8] != RECORD_MAGIC {
        return Err(RecordError::Magic);
    }
    if record_read_u16(bytes, 8) != RECORD_VERSION {
        return Err(RecordError::Version);
    }
    if record_read_u16(bytes, 10) != RECORD_BYTES as u16 {
        return Err(RecordError::Length);
    }
    if bytes[13..16].iter().any(|&byte| byte != 0)
        || bytes[28..32].iter().any(|&byte| byte != 0)
        || bytes[BITMAP_END_OFFSET..RECORD_CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
    {
        return Err(RecordError::Reserved);
    }
    let expected = u32::from_le_bytes([
        bytes[RECORD_CHECKSUM_OFFSET], bytes[RECORD_CHECKSUM_OFFSET + 1],
        bytes[RECORD_CHECKSUM_OFFSET + 2], bytes[RECORD_CHECKSUM_OFFSET + 3],
    ]);
    if super::crc32c(&bytes[..RECORD_CHECKSUM_OFFSET]) != expected {
        return Err(RecordError::Checksum);
    }
    let slot = record_read_slot(bytes[12])?;
    let used = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    if used > BITMAP_BLOCKS as u32 {
        return Err(RecordError::Used);
    }
    let mut bitmap = [0u64; BITMAP_WORDS];
    for (index, word) in bitmap.iter_mut().enumerate() {
        let start = 32 + index * 8;
        *word = u64::from_le_bytes([
            bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3],
            bytes[start + 4], bytes[start + 5], bytes[start + 6], bytes[start + 7],
        ]);
    }
    Ok(AllocatorRecord { slot, generation: record_read_u64(bytes, 16), used, bitmap })
}

pub fn encode_record_sector(
    record: &AllocatorRecord,
    out: &mut [u8; crate::SLOT_BYTES],
) -> Result<(), RecordError> {
    encode_record(record, out)
}

pub fn decode_record_sector(bytes: &[u8; crate::SLOT_BYTES]) -> Result<AllocatorRecord, RecordError> {
    decode_record(bytes)
}

#[derive(Clone, Copy, Debug)]
struct State {
    bitmap: [u64; BITMAP_WORDS],
    used: u32,
    generation: u64,
}

impl State {
    const fn new() -> Self {
        Self { bitmap: [0u64; BITMAP_WORDS], used: 0, generation: 0 }
    }

    fn is_set(&self, block: u32) -> bool {
        let word = block as usize / 64;
        let bit = block as usize % 64;
        self.bitmap[word] & (1u64 << bit) != 0
    }

    fn set(&mut self, block: u32, value: bool) {
        let word = block as usize / 64;
        let bit = block as usize % 64;
        if value {
            self.bitmap[word] |= 1u64 << bit;
        } else {
            self.bitmap[word] &= !(1u64 << bit);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CowAllocator<const BLOCKS: usize> {
    slots: [State; 2],
    active: Slot,
}

impl<const BLOCKS: usize> CowAllocator<BLOCKS> {
    pub const fn new() -> Self {
        assert!(BLOCKS > 0 && BLOCKS <= BITMAP_BLOCKS);
        Self { slots: [State::new(), State::new()], active: Slot::A }
    }

    const fn state(&self, slot: Slot) -> &State {
        match slot {
            Slot::A => &self.slots[0],
            Slot::B => &self.slots[1],
        }
    }

    fn state_mut(&mut self, slot: Slot) -> &mut State {
        match slot {
            Slot::A => &mut self.slots[0],
            Slot::B => &mut self.slots[1],
        }
    }

    pub const fn active(&self) -> Slot {
        self.active
    }

    pub const fn generation(&self) -> u64 {
        self.state(self.active).generation
    }

    pub const fn used(&self) -> u32 {
        self.state(self.active).used
    }

    pub const fn free_blocks(&self) -> u32 {
        BLOCKS as u32 - self.used()
    }

    pub const fn snapshot(&self) -> Snapshot {
        Snapshot { slot: self.active, generation: self.generation() }
    }

    pub const fn record(&self) -> AllocatorRecord {
        let state = self.state(self.active);
        AllocatorRecord { slot: self.active, generation: state.generation, used: state.used, bitmap: state.bitmap }
    }

    /// 发布用的记录：`slot` 是**当前活动槽的对面**（也就是下一次分配要写的那个槽）。
    ///
    /// **为什么不能直接用 `record()`**（ADR-328 实测）：
    /// `transaction_target` 要求 `record.slot == current.root.slot 的对面`，
    /// 而 `record()` 给的是 `self.active` —— 那正是上一次分配写完的槽。
    /// 两者差一次换边：分配 N 次后 `active` 是「刚写完的」，而发布要的是「下一个」。
    ///
    /// 世代与位图沿用 `active` 的（那就是最新状态），只把 `slot` 换成对面。
    pub const fn record_for_publish(&self) -> AllocatorRecord {
        let state = self.state(self.active);
        let target = match self.active { Slot::A => Slot::B, Slot::B => Slot::A };
        AllocatorRecord { slot: target, generation: state.generation, used: state.used, bitmap: state.bitmap }
    }

    pub fn restore_record(&mut self, record: AllocatorRecord) -> Result<(), AllocError> {
        if record.used > BLOCKS as u32 {
            return Err(AllocError::InvalidRecord);
        }
        let mut counted = 0u32;
        for (index, &word) in record.bitmap.iter().enumerate() {
            let valid_bits = if index * 64 >= BLOCKS {
                0
            } else {
                (BLOCKS as u64 - index as u64 * 64).min(64)
            };
            if valid_bits < 64 && word >> valid_bits != 0 {
                return Err(AllocError::InvalidRecord);
            }
            counted += word.count_ones();
        }
        if counted != record.used {
            return Err(AllocError::InvalidRecord);
        }
        *self.state_mut(record.slot) = State { bitmap: record.bitmap, used: record.used, generation: record.generation };
        self.active = record.slot;
        Ok(())
    }

    pub fn allocate(&mut self, count: u32) -> Result<Allocation, AllocError> {
        if count == 0 || count > BLOCKS as u32 {
            return Err(AllocError::InvalidCount);
        }
        let active = self.active;
        let target = match active { Slot::A => Slot::B, Slot::B => Slot::A };
        let mut run = 0u32;
        let mut start = 0u32;
        let mut found = false;
        for block in 0..BLOCKS as u32 {
            let occupied = self.state(active).is_set(block);
            if occupied {
                run = 0;
            } else {
                run += 1;
                if run == count {
                    start = block + 1 - count;
                    found = true;
                    break;
                }
            }
        }
        if !found {
            return Err(AllocError::OutOfBlocks);
        }
        let mut next = *self.state(active);
        for block in start..start + count {
            next.set(block, true);
        }
        next.used += count;
        next.generation += 1;
        *self.state_mut(target) = next;
        self.active = target;
        Ok(Allocation { start, count, generation: next.generation, slot: target })
    }

    pub fn free(&mut self, allocations: &[Allocation]) -> Result<(), AllocError> {
        if allocations.is_empty() {
            return Ok(());
        }
        let active = self.active;
        for (index, allocation) in allocations.iter().enumerate() {
            if allocation.generation != self.generation() || allocation.slot != active {
                return Err(AllocError::StaleAllocation);
            }
            let end = allocation.start.checked_add(allocation.count).ok_or(AllocError::InvalidRange)?;
            if allocation.count == 0 || end > BLOCKS as u32 {
                return Err(AllocError::InvalidRange);
            }
            for block in allocation.start..end {
                if !self.state(active).is_set(block) {
                    return Err(AllocError::NotAllocated);
                }
            }
            for previous in &allocations[..index] {
                let previous_end = previous.start.checked_add(previous.count).ok_or(AllocError::InvalidRange)?;
                if allocation.start < previous_end && previous.start < end {
                    return Err(AllocError::Overlap);
                }
            }
        }
        let target = match active { Slot::A => Slot::B, Slot::B => Slot::A };
        let mut next = *self.state(active);
        for allocation in allocations {
            for block in allocation.start..allocation.start + allocation.count {
                next.set(block, false);
            }
            next.used -= allocation.count;
        }
        next.generation += 1;
        *self.state_mut(target) = next;
        self.active = target;
        Ok(())
    }

    pub fn restore(&mut self, snapshot: Snapshot) -> Result<(), AllocError> {
        if self.state(snapshot.slot).generation != snapshot.generation {
            return Err(AllocError::StaleSnapshot);
        }
        self.active = snapshot.slot;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn must<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }

    #[test]
    fn cow_allocation_preserves_previous_snapshot() {
        let mut allocator = CowAllocator::<128>::new();
        let snap0 = allocator.snapshot();
        let allocation = must(allocator.allocate(4));
        assert_eq!(allocation.start, 0);
        assert_eq!(allocator.used(), 4);
        must(allocator.restore(snap0));
        assert_eq!(allocator.used(), 0);
        must(allocator.restore(allocator_snapshot_after(&allocator, allocation)));
    }

    fn allocator_snapshot_after<const BLOCKS: usize>(_allocator: &CowAllocator<BLOCKS>, allocation: Allocation) -> Snapshot {
        Snapshot { slot: allocation.slot, generation: allocation.generation }
    }

    #[test]
    fn snapshot_expires_after_two_transactions() {
        let mut allocator = CowAllocator::<128>::new();
        let old = allocator.snapshot();
        must(allocator.allocate(1));
        must(allocator.allocate(1));
        assert_eq!(allocator.restore(old), Err(AllocError::StaleSnapshot));
    }

    #[test]
    fn allocation_batch_is_atomic_when_space_is_insufficient() {
        let mut allocator = CowAllocator::<8>::new();
        must(allocator.allocate(5));
        let before = allocator.snapshot();
        assert_eq!(allocator.allocate(4), Err(AllocError::OutOfBlocks));
        assert_eq!(allocator.snapshot(), before);
        assert_eq!(allocator.used(), 5);
    }

    #[test]
    fn double_allocation_and_invalid_free_are_rejected() {
        let mut allocator = CowAllocator::<8>::new();
        let first = must(allocator.allocate(3));
        assert_eq!(allocator.allocate(6), Err(AllocError::OutOfBlocks));
        assert_eq!(allocator.free(&[Allocation { start: 7, count: 1, ..first }]), Err(AllocError::NotAllocated));
    }

    #[test]
    fn free_rejects_overlap_and_stale_allocation() {
        let mut allocator = CowAllocator::<16>::new();
        let first = must(allocator.allocate(8));
        assert_eq!(allocator.free(&[first, Allocation { start: 4, count: 2, ..first }]), Err(AllocError::Overlap));
        must(allocator.allocate(1));
        assert_eq!(allocator.free(&[first]), Err(AllocError::StaleAllocation));
    }

    #[test]
    fn capacity_boundary_is_exact() {
        let mut allocator = CowAllocator::<8>::new();
        let all = must(allocator.allocate(8));
        assert_eq!(allocator.free_blocks(), 0);
        assert_eq!(allocator.allocate(1), Err(AllocError::OutOfBlocks));
        must(allocator.free(&[all]));
        assert_eq!(allocator.free_blocks(), 8);
    }

    #[test]
    fn generation_is_monotonic_and_slots_alternate() {
        let mut allocator = CowAllocator::<8>::new();
        assert_eq!(allocator.active(), Slot::A);
        let first = must(allocator.allocate(1));
        assert_eq!(allocator.active(), Slot::B);
        assert_eq!(allocator.generation(), first.generation);
        must(allocator.free(&[first]));
        assert_eq!(allocator.active(), Slot::A);
        assert_eq!(allocator.generation(), first.generation + 1);
    }

    #[test]
    fn allocator_record_roundtrip() {
        let mut allocator = CowAllocator::<128>::new();
        must(allocator.allocate(17));
        let record = allocator.record();
        let mut bytes = [0u8; RECORD_BYTES];
        must(encode_record(&record, &mut bytes));
        assert_eq!(decode_record(&bytes), Ok(record));
    }

    #[test]
    fn every_single_bit_flip_in_allocator_record_is_rejected() {
        let allocator = CowAllocator::<128>::new();
        let mut bytes = [0u8; RECORD_BYTES];
        must(encode_record(&allocator.record(), &mut bytes));
        for index in 0..RECORD_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_record(&changed).is_err(), "accepted allocator flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn restore_rejects_used_count_mismatch() {
        let allocator = CowAllocator::<128>::new();
        let record = AllocatorRecord { used: 1, ..allocator.record() };
        let mut restored = CowAllocator::<128>::new();
        assert_eq!(restored.restore_record(record), Err(AllocError::InvalidRecord));
    }

    #[test]
    fn restore_rejects_bits_beyond_capacity() {
        let allocator = CowAllocator::<128>::new();
        for word_index in [2usize, 3, 15, 31] {
            let mut bitmap = [0u64; BITMAP_WORDS];
            bitmap[word_index] = 1;
            let record = AllocatorRecord { used: 1, bitmap, ..allocator.record() };
            let mut restored = CowAllocator::<128>::new();
            assert_eq!(restored.restore_record(record), Err(AllocError::InvalidRecord));
        }
    }

    #[test]
    fn invalid_record_slot_is_rejected() {
        let allocator = CowAllocator::<8>::new();
        let mut bytes = [0u8; RECORD_BYTES];
        must(encode_record(&allocator.record(), &mut bytes));
        bytes[12] = 2;
        let checksum = crate::crc32c(&bytes[..RECORD_CHECKSUM_OFFSET]);
        bytes[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(decode_record(&bytes), Err(RecordError::Slot));
    }

    #[test]
    fn restored_record_supports_further_transactions() {
        let mut allocator = CowAllocator::<16>::new();
        let allocation = must(allocator.allocate(4));
        let record = allocator.record();
        let mut restored = CowAllocator::<16>::new();
        must(restored.restore_record(record));
        assert_eq!(restored.used(), 4);
        must(restored.free(&[Allocation { slot: record.slot, generation: record.generation, ..allocation }]));
        assert_eq!(restored.used(), 0);
    }

    #[test]
    fn allocator_record_sector_roundtrip() {
        let allocator = CowAllocator::<128>::new();
        let record = allocator.record();
        let mut bytes = [0u8; crate::SLOT_BYTES];
        must(encode_record_sector(&record, &mut bytes));
        assert_eq!(decode_record_sector(&bytes), Ok(record));
    }

    #[test]
    fn every_single_bit_flip_in_allocator_sector_is_rejected() {
        let allocator = CowAllocator::<128>::new();
        let mut bytes = [0u8; crate::SLOT_BYTES];
        must(encode_record_sector(&allocator.record(), &mut bytes));
        for index in 0..crate::SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_record_sector(&changed).is_err(), "accepted sector flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn allocator_record_rejects_nonzero_reserved_tail() {
        let allocator = CowAllocator::<2048>::new();
        let mut bytes = [0u8; crate::SLOT_BYTES];
        must(encode_record_sector(&allocator.record(), &mut bytes));
        bytes[300] = 1;
        assert_eq!(decode_record_sector(&bytes), Err(RecordError::Reserved));
    }

    #[test]
    fn v1_record_is_rejected_fail_closed() {
        let allocator = CowAllocator::<128>::new();
        let mut bytes = [0u8; crate::SLOT_BYTES];
        must(encode_record_sector(&allocator.record(), &mut bytes));
        record_put_u16(&mut bytes, 8, 1);
        record_put_u16(&mut bytes, 10, 128);
        let checksum = crate::crc32c(&bytes[..RECORD_CHECKSUM_OFFSET]);
        bytes[RECORD_CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(decode_record_sector(&bytes), Err(RecordError::Version));
    }

    #[test]
    fn used_above_bitmap_blocks_is_rejected() {
        let allocator = CowAllocator::<2048>::new();
        let mut record = allocator.record();
        record.used = (BITMAP_BLOCKS + 1) as u32;
        let mut bytes = [0u8; RECORD_BYTES];
        assert_eq!(encode_record(&record, &mut bytes), Err(RecordError::Used));
    }

    #[test]
    fn large_allocation_crosses_legacy_256_block_boundary_and_survives_restore() {
        let mut allocator = CowAllocator::<2048>::new();
        must(allocator.restore_record(AllocatorRecord {
            slot: Slot::A,
            generation: 1,
            used: 19,
            bitmap: {
                let mut b = [0u64; BITMAP_WORDS];
                for block in 0..19usize {
                    b[block / 64] |= 1u64 << (block % 64);
                }
                b
            },
        }));
        // BusyBox 309 KiB 需要约 605 个连续扇区，跨越旧 256 块上限。
        let big = must(allocator.allocate(605));
        assert!(big.start >= 19 && big.start + 605 > 256);
        assert_eq!(allocator.used(), 19 + 605);
        // 跨记录编码/解码 + restore_record「重启」恢复后位图与已分配段完全一致。
        let mut sector = [0u8; crate::SLOT_BYTES];
        must(encode_record_sector(&allocator.record(), &mut sector));
        let decoded = must(decode_record_sector(&sector));
        let mut restored = CowAllocator::<2048>::new();
        must(restored.restore_record(decoded));
        assert_eq!(restored.used(), 19 + 605);
        assert_eq!(restored.record(), decoded);
        // 已占用段内的自由块不能被重复分配；新分配不能落入 big 区间。
        let next = must(restored.allocate(300));
        assert!(next.start >= big.start + big.count || next.start + next.count <= big.start);
        assert_eq!(restored.used(), 19 + 605 + 300);
        assert_eq!(restored.free_blocks(), 2048 - (19 + 605 + 300));
        // 2048 满容量分配在 2048 块分配器上可用，再要 1 块则 OutOfBlocks。
        let mut full = CowAllocator::<2048>::new();
        let all = must(full.allocate(2048));
        assert_eq!(full.allocate(1), Err(AllocError::OutOfBlocks));
        must(full.free(&[all]));
        assert_eq!(full.free_blocks(), 2048);
    }
}
