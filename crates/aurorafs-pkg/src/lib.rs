//! `.aurpkg` v1：Aurora OS 原生软件包的固定格式解析与验签（ADR-897 S3.3 首片）。
//!
//! 格式完全固定、无压缩、无零长度文件：
//! ```text
//! 128B 头（AURPKG01 / u16=1 / 名称 / 条目数 / payload 长度 / 总长 / CRC32C）
//! N×176B 清单（path、kind、mode、data_len、SHA-256、path[128]）
//! payload（按清单顺序连续拼接）
//! 24584B 签名段（AURASIG1 + Lamport 公钥 16384B + Lamport 签名 8192B）
//! ```
//! 签名消息是 `AURPKG01-SIG || SHA-256(头||清单||payload)`；信任锚由调用方持有，
//! 不随包携带。路径在校验签名之前先做保守安全校验：禁止绝对路径之外的形态、
//! `..`/`.`/空段/非 ASCII 字符/重复路径，并要求父目录先于子项出现。
//!
//! 本 crate 是 `no_std` 且只用安全 Rust；信任锚、生产钥匙与 TUF 轮换尚未接入，
//! [`TEST_ANCHOR`] 只用于仓库内夹具与自测，**不是生产锚点**。

#![no_std]
#![forbid(unsafe_code)]
#![allow(missing_docs)]

use core::fmt;

use host_aurorafs::lamport;
use host_aurorafs::sha256;

pub const MAGIC: &[u8; 8] = b"AURPKG01";
pub const VERSION: u16 = 1;
pub const HEADER_BYTES: usize = 128;
pub const ENTRY_BYTES: usize = 176;
pub const PATH_FIELD_BYTES: usize = 128;
pub const PATH_MAX: usize = PATH_FIELD_BYTES - 1;
pub const NAME_BYTES: usize = 32;
pub const MAX_ENTRIES: usize = 16;
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
pub const MAX_PACKAGE_BYTES: usize = 8 * 1024 * 1024;
pub const SIG_MAGIC: &[u8; 8] = b"AURASIG1";
pub const SIG_HEADER_BYTES: usize = 8;
pub const PK_BYTES: usize = lamport::PK_BYTES;
pub const SIG_BYTES: usize = lamport::SIG_BYTES;
pub const SIG_SECTION_BYTES: usize = SIG_HEADER_BYTES + PK_BYTES + SIG_BYTES;
pub const DOMAIN: &[u8; 12] = b"AURPKG01-SIG";
pub const KIND_FILE: u32 = 1;
pub const KIND_DIR: u32 = 2;
pub const MODE_EXEC: u32 = 1;

/// 仓库内 `.aurpkg` 夹具专用测试锚点（dev seed `[0x53; 32]`）。
/// **不是生产信任锚**；生产锚点/轮换必须走 ADR-011 与 TUF 方案。
pub const TEST_ANCHOR: [u8; 32] = [
    0xfb, 0x1b, 0x8b, 0xd1, 0xea, 0x94, 0xce, 0xc2,
    0xbe, 0x02, 0xe6, 0x51, 0x39, 0xaf, 0x3e, 0xb7,
    0xd0, 0x49, 0x54, 0xf5, 0xff, 0x84, 0x03, 0x75,
    0x1c, 0xd7, 0x00, 0xab, 0x62, 0xdd, 0x18, 0x27,
];

const OFF_MAGIC: usize = 0;
const OFF_VERSION: usize = 8;
const OFF_HEADER_BYTES: usize = 10;
const OFF_FLAGS: usize = 12;
const OFF_NAME_LEN: usize = 16;
const OFF_NAME: usize = 20;
const OFF_RELEASE: usize = 52;
const OFF_ENTRY_COUNT: usize = 56;
const OFF_MANIFEST_BYTES: usize = 60;
const OFF_PAYLOAD_BYTES: usize = 64;
const OFF_RESERVED0: usize = 68;
const OFF_TOTAL_BYTES: usize = 72;
const OFF_RESERVED1: usize = 80;
const OFF_HEADER_CRC: usize = 124;

const E_PATH_LEN: usize = 0;
const E_DATA_LEN: usize = 4;
const E_KIND: usize = 8;
const E_MODE: usize = 12;
const E_DIGEST: usize = 16;
const E_PATH: usize = 48;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    NotAbsolute,
    TooLong,
    BadChar,
    EmptySegment,
    DotSegment,
    DotDotSegment,
    TrailingSlash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PkgError {
    TooLarge,
    BadLength,
    BadMagic,
    BadVersion,
    BadHeader,
    BadFlags,
    BadReserved,
    BadHeaderCrc,
    BadName,
    BadRelease,
    TooManyEntries,
    BadManifestLength,
    BadPath(PathError),
    DuplicatePath,
    MissingParent,
    BadKind,
    BadMode,
    BadDirPayload,
    BadFilePayload,
    BadPayloadLength,
    BadDigest,
    BadSignature,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl fmt::Display for PkgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    File,
    Dir,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    pub path: &'a [u8],
    pub data: &'a [u8],
    pub kind: EntryKind,
    pub mode: u32,
    pub sha256: [u8; 32],
}

const EMPTY_ENTRY: Entry<'static> = Entry {
    path: b"",
    data: b"",
    kind: EntryKind::File,
    mode: 0,
    sha256: [0u8; 32],
};

#[derive(Clone, Copy)]
pub struct Package<'a> {
    bytes: &'a [u8],
    name: &'a [u8],
    release: u32,
    entries: [Entry<'a>; MAX_ENTRIES],
    count: usize,
    digest: [u8; 32],
}

impl fmt::Debug for Package<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Package")
            .field("name", &self.name)
            .field("release", &self.release)
            .field("count", &self.count)
            .field("digest", &self.digest)
            .finish()
    }
}

fn u16_le(bytes: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([bytes[off], bytes[off + 1]])
}

fn u32_le(bytes: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
}

fn u64_le(bytes: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3],
        bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7],
    ])
}

fn all_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|b| *b == 0)
}

/// 包内路径的保守安全校验（D2）：
/// 必须绝对、非根、长度 ≤ 127、每段只允许 ASCII `A-Za-z0-9._-`、
/// 不允许 `.` / `..` / 空段 / 结尾斜杠。
pub fn validate_package_path(path: &[u8]) -> Result<(), PathError> {
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    if path.len() > PATH_MAX {
        return Err(PathError::TooLong);
    }
    if path[0] != b'/' {
        return Err(PathError::NotAbsolute);
    }
    if path.len() == 1 {
        return Err(PathError::Empty);
    }
    if path[path.len() - 1] == b'/' {
        return Err(PathError::TrailingSlash);
    }
    let mut start = 1usize;
    while start < path.len() {
        let end = path[start..]
            .iter()
            .position(|b| *b == b'/')
            .map_or(path.len(), |off| start + off);
        let seg = &path[start..end];
        if seg.is_empty() {
            return Err(PathError::EmptySegment);
        }
        if seg == b"." {
            return Err(PathError::DotSegment);
        }
        if seg == b".." {
            return Err(PathError::DotDotSegment);
        }
        for &b in seg {
            let ok = b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-';
            if !ok {
                return Err(PathError::BadChar);
            }
        }
        start = end + 1;
    }
    Ok(())
}

fn validate_name(name: &[u8]) -> bool {
    if name.is_empty() || name.len() > NAME_BYTES {
        return false;
    }
    let first = name[0];
    let last = name[name.len() - 1];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return false;
    }
    if !(last.is_ascii_lowercase() || last.is_ascii_digit()) {
        return false;
    }
    name.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn parent_of(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|b| *b == b'/') {
        Some(0) | None => b"/",
        Some(pos) => &path[..pos],
    }
}

impl<'a> Package<'a> {
    /// 完整解析并验签。顺序：长度/头 CRC → 清单/路径/父目录 → 逐文件 SHA-256 →
    /// 数据区边界 → Lamport 验签。任何一步失败都返回具名错误。
    pub fn parse(bytes: &'a [u8], anchor: &[u8; 32]) -> Result<Self, PkgError> {
        if bytes.len() > MAX_PACKAGE_BYTES {
            return Err(PkgError::TooLarge);
        }
        if bytes.len() < HEADER_BYTES + SIG_SECTION_BYTES {
            return Err(PkgError::BadLength);
        }
        if &bytes[OFF_MAGIC..OFF_MAGIC + 8] != MAGIC {
            return Err(PkgError::BadMagic);
        }
        if u16_le(bytes, OFF_VERSION) != VERSION || u16_le(bytes, OFF_HEADER_BYTES) as usize != HEADER_BYTES {
            return Err(PkgError::BadVersion);
        }
        if u32_le(bytes, OFF_FLAGS) != 0 || !all_zero(&bytes[OFF_RESERVED0..OFF_TOTAL_BYTES]) {
            return Err(PkgError::BadFlags);
        }
        if !all_zero(&bytes[OFF_RESERVED1..OFF_HEADER_CRC]) {
            return Err(PkgError::BadReserved);
        }
        let header_crc = u32_le(bytes, OFF_HEADER_CRC);
        if aurorafs_mkfs::crc32c(&bytes[..OFF_HEADER_CRC]) != header_crc {
            return Err(PkgError::BadHeaderCrc);
        }
        let name_len = u32_le(bytes, OFF_NAME_LEN) as usize;
        if name_len == 0 || name_len > NAME_BYTES {
            return Err(PkgError::BadName);
        }
        let name = &bytes[OFF_NAME..OFF_NAME + name_len];
        if !validate_name(name) || !all_zero(&bytes[OFF_NAME + name_len..OFF_NAME + NAME_BYTES]) {
            return Err(PkgError::BadName);
        }
        let release = u32_le(bytes, OFF_RELEASE);
        if release == 0 {
            return Err(PkgError::BadRelease);
        }
        let count = u32_le(bytes, OFF_ENTRY_COUNT) as usize;
        if count == 0 || count > MAX_ENTRIES {
            return Err(PkgError::TooManyEntries);
        }
        let manifest_bytes = u32_le(bytes, OFF_MANIFEST_BYTES) as usize;
        if manifest_bytes != count * ENTRY_BYTES {
            return Err(PkgError::BadManifestLength);
        }
        let payload_bytes = u32_le(bytes, OFF_PAYLOAD_BYTES) as usize;
        let total = u64_le(bytes, OFF_TOTAL_BYTES);
        let expected_total = (HEADER_BYTES as u64)
            .checked_add(manifest_bytes as u64)
            .and_then(|v| v.checked_add(payload_bytes as u64))
            .and_then(|v| v.checked_add(SIG_SECTION_BYTES as u64))
            .ok_or(PkgError::BadLength)?;
        if total != expected_total || bytes.len() as u64 != expected_total {
            return Err(PkgError::BadLength);
        }
        if bytes.len() < HEADER_BYTES + manifest_bytes + payload_bytes + SIG_SECTION_BYTES {
            return Err(PkgError::BadLength);
        }
        let manifest_start = HEADER_BYTES;
        let data_start = manifest_start + manifest_bytes;
        let sig_off = data_start + payload_bytes;
        if &bytes[sig_off..sig_off + 8] != SIG_MAGIC {
            return Err(PkgError::BadSignature);
        }

        let mut entries = [EMPTY_ENTRY; MAX_ENTRIES];
        let mut cursor = data_start;
        let mut i = 0usize;
        while i < count {
            let base = manifest_start + i * ENTRY_BYTES;
            let path_len = u32_le(bytes, base + E_PATH_LEN) as usize;
            let data_len = u32_le(bytes, base + E_DATA_LEN) as usize;
            let kind = u32_le(bytes, base + E_KIND);
            let mode = u32_le(bytes, base + E_MODE);
            let mut digest = [0u8; 32];
            digest.copy_from_slice(&bytes[base + E_DIGEST..base + E_DIGEST + 32]);
            if path_len == 0 || path_len > PATH_MAX {
                return Err(PkgError::BadPath(if path_len > PATH_MAX {
                    PathError::TooLong
                } else {
                    PathError::Empty
                }));
            }
            let path = &bytes[base + E_PATH..base + E_PATH + path_len];
            if !all_zero(&bytes[base + E_PATH + path_len..base + ENTRY_BYTES]) {
                return Err(PkgError::BadPath(PathError::BadChar));
            }
            validate_package_path(path).map_err(PkgError::BadPath)?;
            if path == b"/" {
                return Err(PkgError::BadPath(PathError::Empty));
            }
            // 重复路径（含文件/目录冲突）与“父目录必须先在清单出现”。
            let mut j = 0usize;
            while j < i {
                if entries[j].path == path {
                    return Err(PkgError::DuplicatePath);
                }
                j += 1;
            }
            let parent = parent_of(path);
            if parent != b"/" {
                let mut found = false;
                let mut k = 0usize;
                while k < i {
                    if entries[k].path == parent && entries[k].kind == EntryKind::Dir {
                        found = true;
                        break;
                    }
                    k += 1;
                }
                if !found {
                    return Err(PkgError::MissingParent);
                }
            }
            let entry = match kind {
                KIND_FILE => {
                    if mode & !MODE_EXEC != 0 {
                        return Err(PkgError::BadMode);
                    }
                    if data_len == 0 || data_len > MAX_FILE_BYTES {
                        return Err(PkgError::BadFilePayload);
                    }
                    let end = cursor.checked_add(data_len).ok_or(PkgError::BadPayloadLength)?;
                    if end > sig_off {
                        return Err(PkgError::BadPayloadLength);
                    }
                    let data = &bytes[cursor..end];
                    let got = sha256::digest(data);
                    if got != digest {
                        return Err(PkgError::BadDigest);
                    }
                    cursor = end;
                    Entry { path, data, kind: EntryKind::File, mode, sha256: digest }
                }
                KIND_DIR => {
                    if mode != 0 || data_len != 0 || !all_zero(&digest) {
                        return Err(PkgError::BadDirPayload);
                    }
                    Entry { path, data: b"", kind: EntryKind::Dir, mode: 0, sha256: [0u8; 32] }
                }
                _ => return Err(PkgError::BadKind),
            };
            entries[i] = entry;
            i += 1;
        }
        if cursor != sig_off {
            return Err(PkgError::BadPayloadLength);
        }

        let package_digest = sha256::digest(&bytes[..sig_off]);
        let mut msg = [0u8; 12 + 32];
        msg[..12].copy_from_slice(DOMAIN);
        msg[12..].copy_from_slice(&package_digest);
        let pk_start = sig_off + SIG_HEADER_BYTES;
        let sig_start = pk_start + PK_BYTES;
        if sig_start + SIG_BYTES > bytes.len() {
            return Err(PkgError::BadSignature);
        }
        let pk = &bytes[pk_start..sig_start];
        let sig = &bytes[sig_start..sig_start + SIG_BYTES];
        lamport::verify(anchor, pk, sig, &msg).map_err(|_| PkgError::BadSignature)?;

        Ok(Self {
            bytes,
            name,
            release,
            entries,
            count,
            digest: package_digest,
        })
    }

    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries[..self.count]
    }

    pub fn name(&self) -> &'a [u8] {
        self.name
    }

    pub fn release(&self) -> u32 {
        self.release
    }

    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }
}

#[cfg(all(test, not(miri)))]
mod tests {
    extern crate alloc;
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;

    const SEED: [u8; 32] = [0x53; 32];

    fn anchor_for(pk: &[u8; PK_BYTES]) -> [u8; 32] {
        sha256::digest(pk)
    }

    fn put16(out: &mut [u8], off: usize, v: u16) {
        out[off..off + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn put32(out: &mut [u8], off: usize, v: u32) {
        out[off..off + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn put64(out: &mut [u8], off: usize, v: u64) {
        out[off..off + 8].copy_from_slice(&v.to_le_bytes());
    }

    fn build_raw(entries: &[(&[u8], EntryKind, u32, &[u8])], name: &[u8]) -> Vec<u8> {
        let count = entries.len();
        let manifest_bytes = count * ENTRY_BYTES;
        let payload_bytes: usize = entries
            .iter()
            .filter(|(_, k, _, _)| *k == EntryKind::File)
            .map(|(_, _, _, d)| d.len())
            .sum();
        let total = HEADER_BYTES + manifest_bytes + payload_bytes + SIG_SECTION_BYTES;
        let mut out = vec![0u8; total];
        out[0..8].copy_from_slice(MAGIC);
        put16(&mut out, OFF_VERSION, VERSION);
        put16(&mut out, OFF_HEADER_BYTES, HEADER_BYTES as u16);
        put32(&mut out, OFF_NAME_LEN, name.len() as u32);
        out[OFF_NAME..OFF_NAME + name.len()].copy_from_slice(name);
        put32(&mut out, OFF_RELEASE, 7);
        put32(&mut out, OFF_ENTRY_COUNT, count as u32);
        put32(&mut out, OFF_MANIFEST_BYTES, manifest_bytes as u32);
        put32(&mut out, OFF_PAYLOAD_BYTES, payload_bytes as u32);
        put64(&mut out, OFF_TOTAL_BYTES, total as u64);
        let crc = aurorafs_mkfs::crc32c(&out[..OFF_HEADER_CRC]);
        put32(&mut out, OFF_HEADER_CRC, crc);
        let mut data_cursor = HEADER_BYTES + manifest_bytes;
        for (i, (path, kind, mode, data)) in entries.iter().enumerate() {
            let base = HEADER_BYTES + i * ENTRY_BYTES;
            put32(&mut out, base + E_PATH_LEN, path.len() as u32);
            match kind {
                EntryKind::File => {
                    put32(&mut out, base + E_DATA_LEN, data.len() as u32);
                    put32(&mut out, base + E_KIND, KIND_FILE);
                    put32(&mut out, base + E_MODE, *mode);
                    let d = sha256::digest(data);
                    out[base + E_DIGEST..base + E_DIGEST + 32].copy_from_slice(&d);
                    out[data_cursor..data_cursor + data.len()].copy_from_slice(data);
                    data_cursor += data.len();
                }
                EntryKind::Dir => {
                    put32(&mut out, base + E_DATA_LEN, 0);
                    put32(&mut out, base + E_KIND, KIND_DIR);
                    put32(&mut out, base + E_MODE, 0);
                }
            }
            out[base + E_PATH..base + E_PATH + path.len()].copy_from_slice(path);
        }
        debug_assert_eq!(data_cursor, total - SIG_SECTION_BYTES);
        let sig_off = total - SIG_SECTION_BYTES;
        out[sig_off..sig_off + 8].copy_from_slice(SIG_MAGIC);
        let mut pk = [0u8; PK_BYTES];
        lamport::derive_pk(&SEED, &mut pk);
        let pk_start = sig_off + SIG_HEADER_BYTES;
        out[pk_start..pk_start + PK_BYTES].copy_from_slice(&pk);
        let digest = sha256::digest(&out[..sig_off]);
        let mut msg = [0u8; 12 + 32];
        msg[..12].copy_from_slice(DOMAIN);
        msg[12..].copy_from_slice(&digest);
        let mut sig = [0u8; SIG_BYTES];
        lamport::sign(&SEED, &msg, &mut sig);
        let sig_start = pk_start + PK_BYTES;
        out[sig_start..sig_start + SIG_BYTES].copy_from_slice(&sig);
        out
    }

    fn fixture() -> (Vec<u8>, [u8; 32]) {
        let mut pk = [0u8; PK_BYTES];
        lamport::derive_pk(&SEED, &mut pk);
        let anchor = anchor_for(&pk);
        let bytes = build_raw(
            &[
                (b"/pkgs", EntryKind::Dir, 0, b""),
                (b"/pkgs/demo", EntryKind::Dir, 0, b""),
                (b"/pkgs/demo/bin", EntryKind::Dir, 0, b""),
                (b"/pkgs/demo/bin/hello.elf", EntryKind::File, MODE_EXEC, b"hello-world"),
                (b"/pkgs/demo/share", EntryKind::Dir, 0, b""),
                (b"/pkgs/demo/share/readme.txt", EntryKind::File, 0, b"readme"),
            ],
            b"demo",
        );
        (bytes, anchor)
    }

    #[test]
    fn repository_fixture_parses_with_test_anchor() {
        let bytes = include_bytes!("../../../kernel/fixtures/store-demo.aurpkg");
        let pkg = Package::parse(bytes, &TEST_ANCHOR).expect("repo fixture");
        assert_eq!(pkg.name(), b"demo");
        assert_eq!(pkg.release(), 1);
        assert_eq!(pkg.len(), 6);
        assert_eq!(pkg.entries()[3].path, b"/pkgs/demo/bin/hello.elf");
        assert_eq!(pkg.entries()[3].mode, MODE_EXEC);
        assert_eq!(pkg.entries()[5].path, b"/pkgs/demo/share/readme.txt");
    }

    #[test]
    fn test_anchor_is_derived_from_seed() {
        let mut pk = [0u8; PK_BYTES];
        lamport::derive_pk(&SEED, &mut pk);
        let derived = anchor_for(&pk);
        assert_eq!(TEST_ANCHOR, derived);
    }

    #[test]
    fn valid_package_parses_and_verifies() {
        let (bytes, anchor) = fixture();
        let pkg = Package::parse(&bytes, &anchor).expect("valid package");
        assert_eq!(pkg.name(), b"demo");
        assert_eq!(pkg.release(), 7);
        assert_eq!(pkg.len(), 6);
        assert_eq!(pkg.entries()[0].kind, EntryKind::Dir);
        assert_eq!(pkg.entries()[3].kind, EntryKind::File);
        assert_eq!(pkg.entries()[3].data, b"hello-world");
        assert_eq!(pkg.entries()[3].mode, MODE_EXEC);
        assert_eq!(pkg.entries()[5].data, b"readme");
    }

    #[test]
    fn tampered_data_segment_is_rejected() {
        let (mut bytes, anchor) = fixture();
        let sig_off = bytes.len() - SIG_SECTION_BYTES;
        let pos = sig_off - 1;
        bytes[pos] ^= 0x01;
        assert_eq!(Package::parse(&bytes, &anchor).unwrap_err(), PkgError::BadDigest);
    }

    #[test]
    fn traversal_path_is_rejected_before_signature() {
        let (mut bytes, anchor) = fixture();
        let path = b"/pkgs/../evil";
        let base = HEADER_BYTES + ENTRY_BYTES; // 第二条目 `/pkgs/demo`
        bytes[base + E_PATH_LEN..base + E_PATH_LEN + 4].copy_from_slice(&(path.len() as u32).to_le_bytes());
        bytes[base + E_PATH..base + E_PATH + PATH_FIELD_BYTES].fill(0);
        bytes[base + E_PATH..base + E_PATH + path.len()].copy_from_slice(path);
        assert_eq!(
            Package::parse(&bytes, &anchor).unwrap_err(),
            PkgError::BadPath(PathError::DotDotSegment)
        );
    }

    #[test]
    fn bad_signature_is_rejected() {
        let (mut bytes, anchor) = fixture();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x01;
        assert_eq!(Package::parse(&bytes, &anchor).unwrap_err(), PkgError::BadSignature);
    }

    #[test]
    fn wrong_anchor_is_rejected() {
        let (bytes, _) = fixture();
        let wrong = [0xA5u8; 32];
        assert_eq!(Package::parse(&bytes, &wrong).unwrap_err(), PkgError::BadSignature);
    }

    #[test]
    fn duplicate_path_and_missing_parent_are_rejected() {
        let (mut pkbytes, _) = fixture();
        let mut pk = [0u8; PK_BYTES];
        lamport::derive_pk(&SEED, &mut pk);
        let anchor = anchor_for(&pk);
        // 第二条 `/pkgs/demo` 改成与第一条相同的 `/pkgs`
        let base = HEADER_BYTES + ENTRY_BYTES;
        let path = b"/pkgs";
        pkbytes[base + E_PATH_LEN..base + E_PATH_LEN + 4].copy_from_slice(&(path.len() as u32).to_le_bytes());
        pkbytes[base + E_PATH..base + E_PATH + PATH_FIELD_BYTES].fill(0);
        pkbytes[base + E_PATH..base + E_PATH + path.len()].copy_from_slice(path);
        assert_eq!(Package::parse(&pkbytes, &anchor).unwrap_err(), PkgError::DuplicatePath);

        let bytes = build_raw(
            &[
                (b"/pkgs/demo/bin/hello.elf", EntryKind::File, MODE_EXEC, b"x"),
            ],
            b"badpkg",
        );
        assert_eq!(Package::parse(&bytes, &anchor).unwrap_err(), PkgError::MissingParent);
    }

    #[test]
    fn header_crc_and_length_are_enforced() {
        let (mut bytes, anchor) = fixture();
        let crc_off = OFF_HEADER_CRC;
        bytes[crc_off] ^= 0x01;
        assert_eq!(Package::parse(&bytes, &anchor).unwrap_err(), PkgError::BadHeaderCrc);
        let (mut bytes, anchor) = fixture();
        bytes.push(0);
        assert_eq!(Package::parse(&bytes, &anchor).unwrap_err(), PkgError::BadLength);
    }

    #[test]
    fn path_validator_rejects_escape_shapes() {
        assert_eq!(validate_package_path(b""), Err(PathError::Empty));
        assert_eq!(validate_package_path(b"pkgs/x"), Err(PathError::NotAbsolute));
        assert_eq!(validate_package_path(b"/"), Err(PathError::Empty));
        assert_eq!(validate_package_path(b"/a/"), Err(PathError::TrailingSlash));
        assert_eq!(validate_package_path(b"/a//b"), Err(PathError::EmptySegment));
        assert_eq!(validate_package_path(b"/a/./b"), Err(PathError::DotSegment));
        assert_eq!(validate_package_path(b"/a/../b"), Err(PathError::DotDotSegment));
        assert_eq!(validate_package_path(b"/a\\b"), Err(PathError::BadChar));
        assert_eq!(validate_package_path(b"/a b"), Err(PathError::BadChar));
        assert_eq!(validate_package_path(&[b'/' ; PATH_MAX + 1]), Err(PathError::TooLong));
    }
}