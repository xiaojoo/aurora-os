use super::alloc::{AllocatorRecord, CowAllocator};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnapshotEntry {
    pub id: u64,
    pub record: AllocatorRecord,
    pub references: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    InvalidId,
    Duplicate,
    Full,
    NotFound,
    Pinned,
    Unpinned,
    InvalidRecord,
}

pub struct SnapshotTable<const N: usize> {
    entries: [Option<SnapshotEntry>; N],
    len: usize,
}

impl<const N: usize> SnapshotTable<N> {
    pub const fn new() -> Self {
        Self { entries: [None; N], len: 0 }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn index(&self, id: u64) -> Option<usize> {
        let mut index = 0;
        while index < self.len {
            if let Some(entry) = self.entries[index] {
                if entry.id == id {
                    return Some(index);
                }
            }
            index += 1;
        }
        None
    }

    pub fn capture<const BLOCKS: usize>(
        &mut self,
        id: u64,
        allocator: &CowAllocator<BLOCKS>,
    ) -> Result<(), SnapshotError> {
        if id == 0 {
            return Err(SnapshotError::InvalidId);
        }
        if self.index(id).is_some() {
            return Err(SnapshotError::Duplicate);
        }
        if self.len == N {
            return Err(SnapshotError::Full);
        }
        self.entries[self.len] = Some(SnapshotEntry { id, record: allocator.record(), references: 1 });
        self.len += 1;
        Ok(())
    }

    pub fn get(&self, id: u64) -> Result<SnapshotEntry, SnapshotError> {
        let index = self.index(id).ok_or(SnapshotError::NotFound)?;
        self.entries[index].ok_or(SnapshotError::NotFound)
    }

    pub fn pin(&mut self, id: u64) -> Result<(), SnapshotError> {
        let index = self.index(id).ok_or(SnapshotError::NotFound)?;
        let entry = self.entries[index].as_mut().ok_or(SnapshotError::NotFound)?;
        entry.references = entry.references.checked_add(1).ok_or(SnapshotError::Full)?;
        Ok(())
    }

    pub fn unpin(&mut self, id: u64) -> Result<(), SnapshotError> {
        let index = self.index(id).ok_or(SnapshotError::NotFound)?;
        let entry = self.entries[index].as_mut().ok_or(SnapshotError::NotFound)?;
        if entry.references == 0 {
            return Err(SnapshotError::Unpinned);
        }
        entry.references -= 1;
        Ok(())
    }

    pub fn release(&mut self, id: u64) -> Result<(), SnapshotError> {
        let index = self.index(id).ok_or(SnapshotError::NotFound)?;
        if self.entries[index].ok_or(SnapshotError::NotFound)?.references != 0 {
            return Err(SnapshotError::Pinned);
        }
        let mut position = index;
        while position + 1 < self.len {
            self.entries[position] = self.entries[position + 1].take();
            position += 1;
        }
        self.len -= 1;
        self.entries[self.len] = None;
        Ok(())
    }

    pub fn restore<const BLOCKS: usize>(
        &self,
        id: u64,
        allocator: &mut CowAllocator<BLOCKS>,
    ) -> Result<(), SnapshotError> {
        let entry = self.get(id)?;
        if entry.references == 0 {
            return Err(SnapshotError::Unpinned);
        }
        allocator.restore_record(entry.record).map_err(|_| SnapshotError::InvalidRecord)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_generations_survive_physical_slot_reuse() {
        let mut allocator = CowAllocator::<128>::new();
        let mut table = SnapshotTable::<4>::new();
        for id in 1..=4 {
            must(allocator.allocate(1));
            must(table.capture(id, &allocator));
        }
        for id in 1..=4 {
            let mut restored = CowAllocator::<128>::new();
            must(table.restore(id, &mut restored));
            assert_eq!(restored.record(), table.get(id).unwrap().record);
            assert_eq!(restored.generation(), id);
            assert_eq!(restored.used(), id as u32);
        }
    }

    #[test]
    fn references_gate_restore_and_release() {
        let mut allocator = CowAllocator::<8>::new();
        must(allocator.allocate(1));
        let mut table = SnapshotTable::<2>::new();
        must(table.capture(7, &allocator));
        must(table.pin(7));
        assert_eq!(table.release(7), Err(SnapshotError::Pinned));
        must(table.unpin(7));
        must(table.restore(7, &mut allocator));
        must(table.unpin(7));
        assert_eq!(table.restore(7, &mut allocator), Err(SnapshotError::Unpinned));
        must(table.release(7));
        assert!(table.is_empty());
    }

    #[test]
    fn duplicate_full_and_unknown_ids_are_rejected() {
        let mut allocator = CowAllocator::<8>::new();
        let mut table = SnapshotTable::<1>::new();
        must(table.capture(1, &allocator));
        assert_eq!(table.capture(1, &allocator), Err(SnapshotError::Duplicate));
        assert_eq!(table.capture(2, &allocator), Err(SnapshotError::Full));
        assert_eq!(table.pin(99), Err(SnapshotError::NotFound));
        assert_eq!(table.release(99), Err(SnapshotError::NotFound));
        assert_eq!(table.capture(0, &allocator), Err(SnapshotError::InvalidId));
    }

    fn must<T, E: core::fmt::Debug>(result: Result<T, E>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("unexpected error: {error:?}"),
        }
    }
}
