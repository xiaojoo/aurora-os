//! 宿主保存协议。编辑器只保留请求标识，文件写入和回读校验由宿主完成。

use crate::Editor;
use core::sync::atomic::{AtomicUsize, Ordering};

// 每份文档首次发起保存时才取号，跨编辑器实例也不能重用。只需唯一性。
static NEXT_DOCUMENT: AtomicUsize = AtomicUsize::new(1);

pub(crate) struct SaveState {
    document: usize,
    request: usize,
    pub(crate) pending: bool,
}

impl SaveState {
    pub(crate) const EMPTY: Self = Self {
        document: 0,
        request: 0,
        pending: false,
    };

    fn matches(&self, ticket: SaveTicket) -> bool {
        self.pending && self.document == ticket.document && self.request == ticket.request
    }
}

/// 一次保存对应的文档和修订。宿主应将该凭据与写出的文本一同保留。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SaveTicket {
    document: usize,
    request: usize,
    revision: u32,
    bytes: usize,
}

impl SaveTicket {
    /// 完整快照的 UTF-8 字节数，空文档为 0。
    pub fn bytes(self) -> usize {
        self.bytes
    }
}

/// 保存回执对当前文档的处理结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SaveStatus {
    /// 当前修订已经完整写入并通过宿主校验。
    Saved,
    /// 当前请求写入失败或回读不完整，原保存点不变。
    Failed,
    /// 回执已过期、重复送达或不属于当前文档。
    Stale,
}

impl Editor {
    /// 发起保存并取代之前的未决请求。只读分页或编号耗尽时返回 `None`。
    pub fn begin_save(&mut self) -> Option<SaveTicket> {
        if self.is_paged() {
            return None;
        }
        if self.save.document == 0 {
            self.save.document = NEXT_DOCUMENT
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .ok()?;
        }
        self.save.request = self.save.request.checked_add(1)?;
        self.save.pending = true;
        Some(SaveTicket {
            document: self.save.document,
            request: self.save.request,
            revision: self.hist.rev,
            bytes: self.doc.len(),
        })
    }

    /// 借用仍与请求一致的正文。异步宿主须在放开借用前自行复制快照。
    pub fn save_text(&self, ticket: SaveTicket) -> Option<&str> {
        if self.save.matches(ticket)
            && !self.is_paged()
            && ticket.revision == self.hist.rev
            && ticket.bytes == self.doc.len()
        {
            Some(self.text())
        } else {
            None
        }
    }

    /// 消费一次回执。宿主仅在写入成功且回读内容逐字节一致时传入已核实的
    /// 字节数，其他错误均传 `None`。旧请求的回执不能取消更新的请求。
    pub fn finish_save(&mut self, ticket: SaveTicket, verified_bytes: Option<usize>) -> SaveStatus {
        if !self.save.matches(ticket) {
            return SaveStatus::Stale;
        }
        let current = self.save_text(ticket).is_some();
        self.save.pending = false;
        if !current {
            return SaveStatus::Stale;
        }
        if verified_bytes != Some(ticket.bytes) {
            return SaveStatus::Failed;
        }
        self.mark_saved();
        SaveStatus::Saved
    }
}
