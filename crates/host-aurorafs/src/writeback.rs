use super::{DataStore, StoreError, Superblock, TransactionSelection};
use crate::alloc::AllocatorRecord;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedObject {
    pub(crate) data_lba: u64,
    pub(crate) payload_bytes: u32,
    pub(crate) staged_bytes: u64,
    pub(crate) next: Superblock,
    pub(crate) record: AllocatorRecord,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueError {
    InvalidWatermarks,
    Full,
    Backpressure,
}

pub fn commit_staged_object<S: DataStore>(
    store: &S,
    current: &TransactionSelection,
    staged: &StagedObject,
) -> Result<TransactionSelection, StoreError<S::Error>> {
    store.flush().map_err(StoreError::Io)?;
    super::publish_transaction(store, current, &staged.next, &staged.record)
}

pub struct WritebackQueue<const N: usize> {
    entries: [Option<StagedObject>; N],
    len: usize,
    dirty_bytes: u64,
    low_watermark: u64,
    high_watermark: u64,
}

impl<const N: usize> WritebackQueue<N> {
    pub const fn new(low_watermark: u64, high_watermark: u64) -> Result<Self, QueueError> {
        assert!(N > 0);
        if low_watermark == 0 || low_watermark > high_watermark {
            return Err(QueueError::InvalidWatermarks);
        }
        Ok(Self {
            entries: [None; N],
            len: 0,
            dirty_bytes: 0,
            low_watermark,
            high_watermark,
        })
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub const fn dirty_bytes(&self) -> u64 {
        self.dirty_bytes
    }

    pub const fn writeback_needed(&self) -> bool {
        self.dirty_bytes >= self.low_watermark
    }

    pub const fn backpressured(&self) -> bool {
        self.dirty_bytes >= self.high_watermark
    }

    pub fn enqueue(&mut self, staged: StagedObject) -> Result<(), QueueError> {
        if self.len == N {
            return Err(QueueError::Full);
        }
        let next = self.dirty_bytes.checked_add(staged.staged_bytes)
            .ok_or(QueueError::Backpressure)?;
        if next > self.high_watermark {
            return Err(QueueError::Backpressure);
        }
        self.entries[self.len] = Some(staged);
        self.len += 1;
        self.dirty_bytes = next;
        Ok(())
    }

    pub fn pump<S: DataStore>(
        &mut self,
        store: &S,
        current: &mut TransactionSelection,
    ) -> Result<Option<TransactionSelection>, StoreError<S::Error>> {
        if self.len == 0 {
            return Ok(None);
        }
        let staged = self.entries[0].ok_or(StoreError::Format(super::FormatError::WritebackInvariant))?;
        let committed = commit_staged_object(store, current, &staged)?;
        for index in 1..self.len {
            self.entries[index - 1] = self.entries[index].take();
        }
        self.len -= 1;
        self.entries[self.len] = None;
        self.dirty_bytes -= staged.staged_bytes;
        *current = committed;
        Ok(Some(committed))
    }
}
