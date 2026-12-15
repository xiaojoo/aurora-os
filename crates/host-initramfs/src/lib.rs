//! cpio newc 只读解析（S1-3：从 kernel/src/filesystem/initramfs.rs 原样搬出）。
//!
//! **拆分纪律**：行为逐字不变；只是把文件放进可在宿主机 `cargo test` / Miri / proptest 的 crate。
//! 内核侧改为 `pub use host_initramfs::*;`（见 kernel/src/filesystem/initramfs.rs.diff），
//! 并必须做 **ELF 字节对账**：拆分前后 `aurora-kernel` 的 sha256 应一致（AGENTS.md：user-ELF/内核镜像跨树字节稳定性）。
//! 若字节发生变化：停下，先与所有者核对差异，写进 BACKLOG，不得“差不多就行”。
#![cfg_attr(not(test), no_std)]

// ↓↓↓ 以下为 kernel/src/filesystem/initramfs.rs 的内容（原样，仅去掉文件头那一行 ADR 注释）↓↓↓
//! ADR-260：cpio newc initramfs 只读挂载对象。无分配、无锁、无 unsafe。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// initramfs 解析/读取失败的原因。
pub enum InitramfsError {
    /// 头魔数不是 `070701`。
    BadMagic,
    /// 头字段非法（校验字段或 trailer size 非 0）。
    BadHeader,
    /// 名字长度或 NUL 终止不合法。
    BadName,
    /// 镜像被截断或偏移溢出。
    Truncated,
    /// 不支持的条目类型（非文件/目录/符号链接）。
    Unsupported,
    /// trailer 之后仍有非零字节。
    TrailingData,
    /// 路径不是以 `/` 开头。
    NotAbsolute,
    /// 路径含空段、`.` 或 `..`。
    BadPath,
    /// 路径不存在。
    NotFound,
    /// 条目不是目录。
    NotDir,
    /// 对目录调用 open。
    IsDir,
    /// seek 超出文件长度。
    BadOffset,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// cpio 条目类型（只支持文件、目录、符号链接）。
pub enum EntryKind {
    /// 普通文件。
    File,
    /// 目录。
    Dir,
    /// 符号链接。
    Symlink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// lookup 返回的条目元数据。
pub struct Entry {
    /// 条目类型。
    pub kind: EntryKind,
    /// 原始 st_mode。
    pub mode: u32,
    /// 文件字节长度。
    pub size: u32,
}

#[derive(Clone, Copy, Debug)]
struct Record {
    name: usize,
    name_len: usize,
    data: usize,
    size: usize,
    kind: EntryKind,
    mode: u32,
}

/// 已挂载的只读 cpio newc 镜像视图。
pub struct Initramfs<'a> {
    image: &'a [u8],
    entries: usize,
}

/// 从镜像中打开的文件游标。
pub struct File<'a> {
    data: &'a [u8],
    position: u32,
}

fn hex8(bytes: &[u8]) -> Result<u32, InitramfsError> {
    if bytes.len() != 8 {
        return Err(InitramfsError::BadHeader);
    }
    let mut value = 0u32;
    for &b in bytes {
        let digit = match b {
            b'0'..=b'9' => (b - b'0') as u32,
            b'a'..=b'f' => (b - b'a' + 10) as u32,
            b'A'..=b'F' => (b - b'A' + 10) as u32,
            _ => return Err(InitramfsError::BadHeader),
        };
        value = (value << 4) | digit;
    }
    Ok(value)
}

fn align4(value: usize) -> Result<usize, InitramfsError> {
    value.checked_add(3).map(|v| v & !3).ok_or(InitramfsError::Truncated)
}

fn record_at(image: &[u8], offset: usize) -> Result<(Record, usize), InitramfsError> {
    let header = image.get(offset..offset + 110).ok_or(InitramfsError::Truncated)?;
    if &header[..6] != b"070701" {
        return Err(InitramfsError::BadMagic);
    }
    let mut fields = [0u32; 13];
    for (i, field) in fields.iter_mut().enumerate() {
        *field = hex8(&header[6 + i * 8..14 + i * 8])?;
    }
    if fields[12] != 0 {
        return Err(InitramfsError::BadHeader);
    }
    let mode = fields[1];
    let size = fields[6] as usize;
    let namesize = fields[11] as usize;
    if namesize == 0 {
        return Err(InitramfsError::BadName);
    }
    let name_start = offset + 110;
    let name_end = name_start.checked_add(namesize).ok_or(InitramfsError::Truncated)?;
    let name = image.get(name_start..name_end).ok_or(InitramfsError::Truncated)?;
    if name.last() != Some(&0) || name[..name.len() - 1].contains(&0) {
        return Err(InitramfsError::BadName);
    }
    #[cfg(not(feature = "fault-initramfs-no-align"))]
    let data = align4(name_end)?;
    #[cfg(feature = "fault-initramfs-no-align")]
    let data = name_end;
    let data_end = data.checked_add(size).ok_or(InitramfsError::Truncated)?;
    if data_end > image.len() {
        return Err(InitramfsError::Truncated);
    }
    let kind = if &name[..name.len() - 1] == b"TRAILER!!!" {
        EntryKind::Dir
    } else {
        match mode & 0o170000 {
            0o100000 => EntryKind::File,
            0o040000 => EntryKind::Dir,
            0o120000 => EntryKind::Symlink,
            _ => return Err(InitramfsError::Unsupported),
        }
    };
    Ok((Record { name: name_start, name_len: namesize - 1, data, size, kind, mode }, align4(data_end)?))
}

fn valid_path(path: &str) -> Result<&[u8], InitramfsError> {
    if !path.starts_with('/') {
        return Err(InitramfsError::NotAbsolute);
    }
    if path.len() > 1 {
        for component in path[1..].split('/') {
            if component.is_empty() || component == "." || component == ".." {
                return Err(InitramfsError::BadPath);
            }
        }
    }
    Ok(path.as_bytes())
}

impl<'a> Initramfs<'a> {
    /// 解析并校验整份 cpio 镜像。
    pub fn mount(image: &'a [u8]) -> Result<Self, InitramfsError> {
        let mut offset = 0usize;
        let mut entries = 0usize;
        loop {
            let (record, next) = record_at(image, offset)?;
            let name = &image[record.name..record.name + record.name_len];
            offset = next;
            if name == b"TRAILER!!!" {
                if record.size != 0 {
                    return Err(InitramfsError::BadHeader);
                }
                if offset > image.len() || image[offset..].iter().any(|&b| b != 0) {
                    return Err(InitramfsError::TrailingData);
                }
                return Ok(Self { image, entries });
            }
            entries += 1;
        }
    }

    /// 镜像里的条目数量（不含 trailer）。
    pub fn entry_count(&self) -> usize {
        self.entries
    }

    /// 按绝对路径查找条目。
    pub fn lookup(&self, path: &str) -> Result<Entry, InitramfsError> {
        let path = valid_path(path)?;
        if path == b"/" {
            return Ok(Entry { kind: EntryKind::Dir, mode: 0o040755, size: 0 });
        }
        let wanted = &path[1..];
        let mut offset = 0usize;
        loop {
            let (record, next) = record_at(self.image, offset)?;
            offset = next;
            let name = &self.image[record.name..record.name + record.name_len];
            if name == b"TRAILER!!!" {
                return Err(InitramfsError::NotFound);
            }
            let candidate = name.strip_prefix(b"/").unwrap_or(name);
            if candidate == wanted {
                return Ok(Entry { kind: record.kind, mode: record.mode, size: record.size as u32 });
            }
        }
    }

    /// 按绝对路径打开普通文件。
    pub fn open(&self, path: &str) -> Result<File<'a>, InitramfsError> {
        match self.lookup(path)? {
            Entry { kind: EntryKind::File, .. } => {
                let path = valid_path(path)?;
                let wanted = &path[1..];
                let mut offset = 0usize;
                loop {
                    let (record, next) = record_at(self.image, offset)?;
                    offset = next;
                    let name = &self.image[record.name..record.name + record.name_len];
                    if name == b"TRAILER!!!" {
                        return Err(InitramfsError::NotFound);
                    }
                    if name.strip_prefix(b"/").unwrap_or(name) == wanted {
                        return Ok(File {
                            data: &self.image[record.data..record.data + record.size],
                            position: 0,
                        });
                    }
                }
            }
            Entry { kind: EntryKind::Dir, .. } => Err(InitramfsError::IsDir),
            Entry { kind: EntryKind::Symlink, .. } => Err(InitramfsError::Unsupported),
        }
    }
}

impl<'a> File<'a> {
    /// 返回文件在镜像中的完整只读切片。
    pub fn as_slice(&self) -> &'a [u8] {
        self.data
    }

    /// 文件总字节长度。
    pub fn size(&self) -> u32 {
        self.data.len() as u32
    }

    /// 当前读游标位置。
    pub fn position(&self) -> u32 {
        self.position
    }

    /// 从当前游标读入 `dst`，返回实际读取字节数。
    pub fn read(&mut self, dst: &mut [u8]) -> usize {
        let left = self.data.len().saturating_sub(self.position as usize);
        let count = dst.len().min(left);
        let start = self.position as usize;
        dst[..count].copy_from_slice(&self.data[start..start + count]);
        self.position += count as u32;
        count
    }

    /// 把游标移到 `newpos`（相对文件开头）。
    pub fn seek(&mut self, newpos: u32) -> Result<u32, InitramfsError> {
        if newpos > self.data.len() as u32 {
            return Err(InitramfsError::BadOffset);
        }
        self.position = newpos;
        Ok(newpos)
    }
}
// ↑↑↑ 原文结束 ↑↑↑

#[cfg(test)]
mod tests;
#[cfg(test)]
mod s1_boundary;
