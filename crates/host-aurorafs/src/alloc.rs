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

#[derive(Clone, Copy, Debug)]
struct State {
    bitmap: [u64; 4],
    used: u32,
    generation: u64,
}

impl State {
    const fn new() -> Self {
        Self { bitmap: [0u64; 4], used: 0, generation: 0 }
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
        assert!(BLOCKS > 0 && BLOCKS <= 256);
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
}
