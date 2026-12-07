use super::{SLOT_BYTES, CHECKSUM_OFFSET};

pub const MAGIC: &[u8; 8] = b"AURORAD\0";
pub const VERSION: u16 = 1;
pub const VERSION_REPLICATED: u16 = 2;
pub const REPLICA_LBA_OFFSET: usize = 36;
pub const PAYLOAD_BYTES_OFFSET: usize = 24;
pub const PAYLOAD_SECTORS_OFFSET: usize = 28;
pub const PAYLOAD_CRC_OFFSET: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataHeader {
    pub version: u16,
    pub generation: u64,
    pub payload_bytes: u32,
    pub payload_sectors: u32,
    pub payload_crc32c: u32,
    pub replica_lba: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataError {
    TooLarge,
    Empty,
    Magic,
    Version,
    HeaderBytes,
    Reserved,
    Checksum,
    Shape,
    Length,
    PayloadChecksum,
    Padding,
    Generation,
    ReplicaMismatch,
    PrimaryHeader,
    ReplicaHeader,
    PrimaryPayload,
    ReplicaPayload,
    BothPayload,
}

fn put_u16(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u16) {
    bytes[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
}

fn put_u32(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(bytes: &mut [u8; SLOT_BYTES], offset: usize, value: u64) {
    bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

fn read_u16(bytes: &[u8; SLOT_BYTES], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn read_u32(bytes: &[u8; SLOT_BYTES], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn read_u64(bytes: &[u8; SLOT_BYTES], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3],
        bytes[offset + 4], bytes[offset + 5], bytes[offset + 6], bytes[offset + 7],
    ])
}

pub fn encode_header(
    generation: u64,
    payload_bytes: u32,
    payload: &[u8],
) -> Result<[u8; SLOT_BYTES], DataError> {
    encode_header_version(VERSION, generation, payload_bytes, payload, 0)
}

pub fn encode_replicated_header(
    generation: u64,
    payload_bytes: u32,
    payload: &[u8],
    replica_lba: u64,
) -> Result<[u8; SLOT_BYTES], DataError> {
    if replica_lba == 0 {
        return Err(DataError::ReplicaMismatch);
    }
    encode_header_version(VERSION_REPLICATED, generation, payload_bytes, payload, replica_lba)
}

fn encode_header_version(
    version: u16,
    generation: u64,
    payload_bytes: u32,
    payload: &[u8],
    replica_lba: u64,
) -> Result<[u8; SLOT_BYTES], DataError> {
    if payload_bytes == 0 {
        return Err(DataError::Empty);
    }
    if payload.is_empty() || payload.len() % SLOT_BYTES != 0 {
        return Err(DataError::Length);
    }
    let used = usize::try_from(payload_bytes).map_err(|_| DataError::TooLarge)?;
    if used > payload.len() || payload[used..].iter().any(|&byte| byte != 0) {
        return Err(DataError::Padding);
    }
    let payload_sectors = u32::try_from(payload.len() / SLOT_BYTES)
        .map_err(|_| DataError::TooLarge)?;
    let mut out = [0u8; SLOT_BYTES];
    out[..8].copy_from_slice(MAGIC);
    put_u16(&mut out, 8, version);
    put_u16(&mut out, 10, SLOT_BYTES as u16);
    put_u64(&mut out, 16, generation);
    put_u32(&mut out, PAYLOAD_BYTES_OFFSET, payload_bytes);
    put_u32(&mut out, PAYLOAD_SECTORS_OFFSET, payload_sectors);
    put_u32(&mut out, PAYLOAD_CRC_OFFSET, crate::crc32c(&payload[..used]));
    if version == VERSION_REPLICATED {
        put_u64(&mut out, REPLICA_LBA_OFFSET, replica_lba);
    }
    let checksum = crate::crc32c(&out[..CHECKSUM_OFFSET]);
    out[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(out)
}


/// **ADR-404**：按「总长 + 已算好的 CRC」编码数据头。
///
/// ## 为什么需要这个变体
///
/// `encode_header` 的 `payload` 参数要求**完整且按扇区对齐**的载荷：
/// 它要从里面算 `payload_sectors`（`len / SLOT_BYTES`）和 CRC。
/// 但 1 MiB 的载荷不可能全放栈上（AGENTS 硬约束），
/// 而调用方是**逐扇区**写下去的（`write_payload_chunked`）。
///
/// 实测后果（ADR-403 那轮）：5000 字节写入 ⇒ `encode_header` 收到
/// `payload_bytes=5000` 而 `payload.len()=512` ⇒ `used(5000) > len(512)` ⇒ `Padding`
/// ⇒ `StepMismatch(1)`。**多扇区写入从来没真正工作过**。
///
/// 所以：CRC 由调用方流式算好传进来，`payload_sectors` 由总长算出。
pub fn encode_header_for_len(
    generation: u64,
    payload_bytes: u32,
    payload_crc32c: u32,
) -> Result<[u8; SLOT_BYTES], DataError> {
    if payload_bytes == 0 {
        return Err(DataError::Empty);
    }
    let payload_sectors = payload_bytes.div_ceil(SLOT_BYTES as u32);
    let mut out = [0u8; SLOT_BYTES];
    out[..8].copy_from_slice(MAGIC);
    put_u16(&mut out, 8, VERSION);
    put_u16(&mut out, 10, SLOT_BYTES as u16);
    put_u64(&mut out, 16, generation);
    put_u32(&mut out, PAYLOAD_BYTES_OFFSET, payload_bytes);
    put_u32(&mut out, PAYLOAD_SECTORS_OFFSET, payload_sectors);
    put_u32(&mut out, PAYLOAD_CRC_OFFSET, payload_crc32c);
    let checksum = crate::crc32c(&out[..CHECKSUM_OFFSET]);
    out[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
    Ok(out)
}

pub fn decode_header(bytes: &[u8; SLOT_BYTES]) -> Result<DataHeader, DataError> {
    if &bytes[..8] != MAGIC {
        return Err(DataError::Magic);
    }
    let version = read_u16(bytes, 8);
    if version != VERSION && version != VERSION_REPLICATED {
        return Err(DataError::Version);
    }
    if read_u16(bytes, 10) != SLOT_BYTES as u16 {
        return Err(DataError::HeaderBytes);
    }
    let reserved_start = if version == VERSION_REPLICATED {
        REPLICA_LBA_OFFSET + 8
    } else {
        REPLICA_LBA_OFFSET
    };
    if bytes[12..16].iter().any(|&byte| byte != 0)
        || bytes[reserved_start..CHECKSUM_OFFSET].iter().any(|&byte| byte != 0)
    {
        return Err(DataError::Reserved);
    }
    let expected = read_u32(bytes, CHECKSUM_OFFSET);
    if crate::crc32c(&bytes[..CHECKSUM_OFFSET]) != expected {
        return Err(DataError::Checksum);
    }
    let payload_bytes = read_u32(bytes, PAYLOAD_BYTES_OFFSET);
    let payload_sectors = read_u32(bytes, PAYLOAD_SECTORS_OFFSET);
    if payload_bytes == 0
        || u64::from(payload_sectors) != u64::from(payload_bytes).div_ceil(SLOT_BYTES as u64)
    {
        return Err(DataError::Shape);
    }
    Ok(DataHeader {
        version,
        generation: read_u64(bytes, 16),
        payload_bytes,
        payload_sectors,
        payload_crc32c: read_u32(bytes, PAYLOAD_CRC_OFFSET),
        replica_lba: if version == VERSION_REPLICATED {
            read_u64(bytes, REPLICA_LBA_OFFSET)
        } else {
            0
        },
    })
}

pub fn verify_payload(header: DataHeader, payload: &[u8]) -> Result<(), DataError> {
    let expected_len = usize::try_from(header.payload_sectors)
        .ok()
        .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
        .ok_or(DataError::Length)?;
    if payload.len() != expected_len {
        return Err(DataError::Length);
    }
    let used = usize::try_from(header.payload_bytes).map_err(|_| DataError::Length)?;
    if used > payload.len() || payload[used..].iter().any(|&byte| byte != 0) {
        return Err(DataError::Padding);
    }
    if crate::crc32c(&payload[..used]) != header.payload_crc32c {
        return Err(DataError::PayloadChecksum);
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PayloadVerifier {
    header: DataHeader,
    crc: u32,
    used: usize,
    total: usize,
}

impl PayloadVerifier {
    pub const fn new(header: DataHeader) -> Self {
        Self { header, crc: u32::MAX, used: 0, total: 0 }
    }

    pub const fn header(&self) -> DataHeader {
        self.header
    }

    pub fn update(&mut self, bytes: &[u8]) -> Result<(), DataError> {
        let expected = usize::try_from(self.header.payload_sectors)
            .ok()
            .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
            .ok_or(DataError::Length)?;
        let total = self.total.checked_add(bytes.len()).ok_or(DataError::Length)?;
        if total > expected {
            return Err(DataError::Length);
        }
        let used_bytes = usize::try_from(self.header.payload_bytes).map_err(|_| DataError::Length)?;
        let remaining = used_bytes.saturating_sub(self.used);
        let data_len = remaining.min(bytes.len());
        let mut crc = self.crc;
        for &byte in &bytes[..data_len] {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0x82f6_3b78
                } else {
                    crc >> 1
                };
            }
        }
        if bytes[data_len..].iter().any(|&byte| byte != 0) {
            return Err(DataError::Padding);
        }
        self.crc = crc;
        self.used += data_len;
        self.total = total;
        Ok(())
    }

    pub fn finish(self) -> Result<(), DataError> {
        let expected = usize::try_from(self.header.payload_sectors)
            .ok()
            .and_then(|sectors| sectors.checked_mul(SLOT_BYTES))
            .ok_or(DataError::Length)?;
        let used = usize::try_from(self.header.payload_bytes).map_err(|_| DataError::Length)?;
        if self.total != expected || self.used != used {
            return Err(DataError::Length);
        }
        if !self.crc != self.header.payload_crc32c {
            return Err(DataError::PayloadChecksum);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload600() -> [u8; 1024] {
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        payload
    }

    #[test]
    fn data_header_roundtrip() {
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        let bytes = encode_header(9, 600, &payload).unwrap();
        let header = decode_header(&bytes).unwrap();
        assert_eq!(header.generation, 9);
        assert_eq!(header.payload_bytes, 600);
        assert_eq!(header.payload_sectors, 2);
        assert_eq!(header.payload_crc32c, crate::crc32c(&payload[..600]));
    }

    #[test]
    fn every_header_bit_flip_is_rejected() {
        let bytes = encode_header(9, 600, &payload600()).unwrap();
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_header(&changed).is_err(), "accepted header flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn payload_crc_and_padding_are_checked() {
        let header = decode_header(&encode_header(9, 600, &payload600()).unwrap()).unwrap();
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        assert_eq!(verify_payload(header, &payload), Ok(()));
        let mut changed = payload;
        changed[300] ^= 1;
        assert_eq!(verify_payload(header, &changed), Err(DataError::PayloadChecksum));
        let mut padded = payload;
        padded[700] = 1;
        assert_eq!(verify_payload(header, &padded), Err(DataError::Padding));
        assert_eq!(verify_payload(header, &payload[..512]), Err(DataError::Length));
    }

    #[test]
    fn replicated_header_roundtrip_and_bit_flips() {
        let bytes = encode_replicated_header(9, 600, &payload600(), 77).unwrap();
        let header = decode_header(&bytes).unwrap();
        assert_eq!(header.version, VERSION_REPLICATED);
        assert_eq!(header.replica_lba, 77);
        assert_eq!(decode_header(&encode_header(9, 600, &payload600()).unwrap()).unwrap().replica_lba, 0);
        for index in 0..SLOT_BYTES {
            for bit in 0..8 {
                let mut changed = bytes;
                changed[index] ^= 1 << bit;
                assert!(decode_header(&changed).is_err(), "accepted v2 flip at {index}:{bit}");
            }
        }
    }

    #[test]
    fn streaming_verifier_accepts_chunks_and_rejects_damage() {
        let payload = payload600();
        let header = decode_header(&encode_header(9, 600, &payload).unwrap()).unwrap();
        let mut verifier = PayloadVerifier::new(header);
        for chunk in payload.chunks(137) {
            verifier.update(chunk).unwrap();
        }
        verifier.finish().unwrap();

        let mut truncated = PayloadVerifier::new(header);
        truncated.update(&payload[..512]).unwrap();
        assert_eq!(truncated.finish(), Err(DataError::Length));

        let mut corrupted = payload;
        corrupted[300] ^= 1;
        let mut verifier = PayloadVerifier::new(header);
        verifier.update(&corrupted).unwrap();
        assert_eq!(verifier.finish(), Err(DataError::PayloadChecksum));

        let mut padded = payload;
        padded[700] = 1;
        let mut verifier = PayloadVerifier::new(header);
        assert_eq!(verifier.update(&padded), Err(DataError::Padding));
        verifier.update(&payload).unwrap();
        verifier.finish().unwrap();
    }

    #[test]
    fn invalid_shapes_are_rejected() {
        assert_eq!(encode_header(1, 0, &[0]), Err(DataError::Empty));
        let mut input = [0u8; SLOT_BYTES];
        input[0] = 1;
        let mut bytes = encode_header(1, 1, &input).unwrap();
        bytes[PAYLOAD_BYTES_OFFSET..PAYLOAD_BYTES_OFFSET + 4].copy_from_slice(&0u32.to_le_bytes());
        let checksum = crate::crc32c(&bytes[..CHECKSUM_OFFSET]);
        bytes[CHECKSUM_OFFSET..].copy_from_slice(&checksum.to_le_bytes());
        assert_eq!(decode_header(&bytes), Err(DataError::Shape));
    }
}
