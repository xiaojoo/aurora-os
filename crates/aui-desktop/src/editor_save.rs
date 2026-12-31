//! 编辑器只能在 /w 新建副本。写入方独占创建，完成同步后重开文件交给 verify。

use super::{Desktop, Update};
use aui_editor::SaveStatus;

/// 只有已经存在的同名文件可换名重试，其余错误保留原保存点。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EditorSaveError {
    Exists,
    NoSpace,
    Unavailable,
    Io,
    Verify,
}

impl EditorSaveError {
    fn notice(self) -> &'static str {
        match self {
            Self::Exists => "可写卷新文件名已用尽",
            Self::NoSpace => "保存失败：空间不足",
            Self::Unavailable => "保存失败：可写卷不可用",
            Self::Io => "保存失败：写入错误",
            Self::Verify => "保存失败：回读不一致",
        }
    }
}

/// 同步写入期间始终借用同一版正文，不在桌面栈上再放一份文档。
pub struct EditorSave<'a> {
    path: [u8; 13],
    bytes: &'a [u8],
    verified: bool,
}

impl EditorSave<'_> {
    /// 相对 /w 卷根的绝对路径，固定 ASCII 8.3。
    pub fn path(&self) -> &str {
        core::str::from_utf8(&self.path).expect("ASCII 8.3")
    }

    pub fn name(&self) -> &str {
        &self.path()[1..]
    }

    pub fn bytes(&self) -> &[u8] {
        self.bytes
    }

    /// 校验写入数、重开后每个字节和 EOF。允许短读，不能把短写或额外尾部当成成功。
    pub fn verify(
        &mut self,
        written: usize,
        mut read: impl FnMut(&mut [u8]) -> Result<usize, EditorSaveError>,
    ) -> Result<(), EditorSaveError> {
        self.verified = false;
        if written != self.bytes.len() {
            return Err(EditorSaveError::Verify);
        }
        let mut buf = [0u8; 512];
        let mut left = self.bytes;
        loop {
            let n = read(&mut buf)?;
            if n == 0 {
                if !left.is_empty() {
                    return Err(EditorSaveError::Verify);
                }
                self.verified = true;
                return Ok(());
            }
            if n > buf.len() || !left.starts_with(&buf[..n]) {
                return Err(EditorSaveError::Verify);
            }
            left = &left[n..];
        }
    }

    fn write_copy(
        &mut self,
        mut save_new: impl FnMut(&mut Self) -> Result<(), EditorSaveError>,
    ) -> Result<(), EditorSaveError> {
        for mut index in 1..=9999 {
            for digit in self.path[5..9].iter_mut().rev() {
                *digit = b'0' + (index % 10) as u8;
                index /= 10;
            }
            self.verified = false;
            match save_new(self) {
                Err(EditorSaveError::Exists) => continue,
                Ok(()) if !self.verified => return Err(EditorSaveError::Verify),
                result => return result,
            }
        }
        Err(EditorSaveError::Exists)
    }
}

impl Desktop {
    /// 读取 /w 文件与翻页都按打开时的目录路由，避免从只读根卷错取同名文件。
    pub fn editor_on_data_volume(&self) -> bool {
        self.ed_on_w
    }

    pub(super) fn request_editor_save(&mut self) {
        self.editor.notice = Some(if self.ed_file.read_only || self.editor.is_paged() {
            "只读卷：不能写回根卷"
        } else if !self.editor_can_save {
            "草稿暂不能保存"
        } else if self.ed_on_w && !self.editor.is_dirty() {
            "未修改"
        } else if let Some(ticket) = self.editor.begin_save() {
            self.editor_save_req = Some(ticket);
            "正在保存副本…"
        } else {
            "保存失败"
        });
    }

    /// 每拍至多处理一次。输入事件排队期间若版本已变，不写入更新后的正文。
    pub fn service_editor_save(
        &mut self,
        save_new: impl FnMut(&mut EditorSave<'_>) -> Result<(), EditorSaveError>,
    ) -> Option<Update> {
        let ticket = self.editor_save_req.take()?;
        let Some(text) = self.editor.save_text(ticket) else {
            self.editor.finish_save(ticket, None);
            return None;
        };
        let mut copy = EditorSave {
            path: *b"/NOTE0000.TXT",
            bytes: text.as_bytes(),
            verified: false,
        };
        let result = if self.editor_can_save {
            copy.write_copy(save_new)
        } else {
            Err(EditorSaveError::Unavailable)
        };
        let name = copy.path;
        match self.editor.finish_save(ticket, result.ok().map(|_| ticket.bytes())) {
            SaveStatus::Saved => {
                let file = core::str::from_utf8(&name[1..]).expect("ASCII 8.3");
                self.ed_file.set(file, false, false);
                self.ed_on_w = true;
                self.ed_lang = aui_editor::Lang::from_filename(file);
                self.editor.notice = Some("已另存到 /w");
            }
            SaveStatus::Failed => {
                self.editor.notice = Some(result.err().unwrap_or(EditorSaveError::Verify).notice());
            }
            SaveStatus::Stale => return None,
        }
        Some(self.editor_dirty())
    }
}
