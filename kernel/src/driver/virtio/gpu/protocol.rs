//! Wire-format definitions for the VirtIO-GPU control and cursor queues.

use core::mem::size_of;

pub const HEADER_BYTES: usize = 24;
pub const MAX_SCANOUTS: usize = 16;
pub const DISPLAY_INFO_BYTES: usize = 24;
pub const DISPLAY_RESPONSE_BYTES: usize = HEADER_BYTES + MAX_SCANOUTS * DISPLAY_INFO_BYTES;
pub const EDID_RESPONSE_BYTES: usize = HEADER_BYTES + 8 + 1024;
pub const FORMAT_B8G8R8A8_UNORM: u32 = 1;
pub const FORMAT_B8G8R8X8_UNORM: u32 = 2;
pub const CURSOR_SIDE: u32 = 64;
pub const FLAG_FENCE: u32 = 1;

pub const CMD_GET_DISPLAY_INFO: u32 = 0x0100;
pub const CMD_RESOURCE_CREATE_2D: u32 = 0x0101;
pub const CMD_RESOURCE_UNREF: u32 = 0x0102;
pub const CMD_SET_SCANOUT: u32 = 0x0103;
pub const CMD_RESOURCE_FLUSH: u32 = 0x0104;
pub const CMD_TRANSFER_TO_HOST_2D: u32 = 0x0105;
pub const CMD_RESOURCE_ATTACH_BACKING: u32 = 0x0106;
pub const CMD_RESOURCE_DETACH_BACKING: u32 = 0x0107;
pub const CMD_GET_CAPSET_INFO: u32 = 0x0108;
pub const CMD_GET_CAPSET: u32 = 0x0109;
pub const CMD_GET_EDID: u32 = 0x010a;
pub const CMD_CTX_CREATE: u32 = 0x0200;
pub const CMD_CTX_DESTROY: u32 = 0x0201;
pub const CMD_CTX_ATTACH_RESOURCE: u32 = 0x0202;
pub const CMD_CTX_DETACH_RESOURCE: u32 = 0x0203;
pub const CMD_RESOURCE_CREATE_3D: u32 = 0x0204;
pub const CMD_TRANSFER_TO_HOST_3D: u32 = 0x0205;
pub const CMD_TRANSFER_FROM_HOST_3D: u32 = 0x0206;
pub const CMD_SUBMIT_3D: u32 = 0x0207;
pub const CMD_UPDATE_CURSOR: u32 = 0x0300;
pub const CMD_MOVE_CURSOR: u32 = 0x0301;

pub const RESP_OK_NODATA: u32 = 0x1100;
pub const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
pub const RESP_OK_CAPSET_INFO: u32 = 0x1102;
pub const RESP_OK_CAPSET: u32 = 0x1103;
pub const RESP_OK_EDID: u32 = 0x1104;
pub const RESP_ERR_UNSPEC: u32 = 0x1200;
pub const RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
pub const RESP_ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
pub const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
pub const RESP_ERR_INVALID_CONTEXT_ID: u32 = 0x1204;
pub const RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolError {
    BufferTooSmall { needed: usize, actual: usize },
    InvalidLength { expected: usize, actual: usize },
    InvalidResponseType(u32),
    InvalidResourceId,
    InvalidScanoutId(u32),
    InvalidRect,
    InvalidBacking,
    InvalidCapset,
    InvalidEdidSize(u32),
    InvalidCursor,
    FenceMismatch { expected: u64, actual: u64 },
    ResponseFlags(u32),
    ResponseError(GpuError),
    MalformedDisplayInfo,
    InvalidBackingCount(usize),
    InvalidContextId,
    ContextMismatch { expected: u32, actual: u32 },
    RingMismatch { expected: u8, actual: u8 },
    Invalid3dResource,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuError {
    Unspecified,
    OutOfMemory,
    InvalidScanoutId,
    InvalidResourceId,
    InvalidContextId,
    InvalidParameter,
    Unknown(u32),
}

impl GpuError {
    pub const fn from_response(code: u32) -> Option<Self> {
        match code {
            RESP_ERR_UNSPEC => Some(Self::Unspecified),
            RESP_ERR_OUT_OF_MEMORY => Some(Self::OutOfMemory),
            RESP_ERR_INVALID_SCANOUT_ID => Some(Self::InvalidScanoutId),
            RESP_ERR_INVALID_RESOURCE_ID => Some(Self::InvalidResourceId),
            RESP_ERR_INVALID_CONTEXT_ID => Some(Self::InvalidContextId),
            RESP_ERR_INVALID_PARAMETER => Some(Self::InvalidParameter),
            0x1200..=0x12ff => Some(Self::Unknown(code)),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    GetDisplayInfo,
    ResourceCreate2d,
    ResourceUnref,
    SetScanout,
    ResourceFlush,
    TransferToHost2d,
    ResourceAttachBacking,
    ResourceDetachBacking,
    GetCapsetInfo,
    GetCapset,
    GetEdid,
    UpdateCursor,
    MoveCursor,
    CtxCreate,
    CtxDestroy,
    CtxAttachResource,
    CtxDetachResource,
    ResourceCreate3d,
    TransferToHost3d,
    TransferFromHost3d,
    Submit3d,
}

impl Command {
    pub const fn opcode(self) -> u32 {
        match self {
            Self::GetDisplayInfo => CMD_GET_DISPLAY_INFO,
            Self::ResourceCreate2d => CMD_RESOURCE_CREATE_2D,
            Self::ResourceUnref => CMD_RESOURCE_UNREF,
            Self::SetScanout => CMD_SET_SCANOUT,
            Self::ResourceFlush => CMD_RESOURCE_FLUSH,
            Self::TransferToHost2d => CMD_TRANSFER_TO_HOST_2D,
            Self::ResourceAttachBacking => CMD_RESOURCE_ATTACH_BACKING,
            Self::ResourceDetachBacking => CMD_RESOURCE_DETACH_BACKING,
            Self::GetCapsetInfo => CMD_GET_CAPSET_INFO,
            Self::GetCapset => CMD_GET_CAPSET,
            Self::GetEdid => CMD_GET_EDID,
            Self::UpdateCursor => CMD_UPDATE_CURSOR,
            Self::MoveCursor => CMD_MOVE_CURSOR,
            Self::CtxCreate => CMD_CTX_CREATE,
            Self::CtxDestroy => CMD_CTX_DESTROY,
            Self::CtxAttachResource => CMD_CTX_ATTACH_RESOURCE,
            Self::CtxDetachResource => CMD_CTX_DETACH_RESOURCE,
            Self::ResourceCreate3d => CMD_RESOURCE_CREATE_3D,
            Self::TransferToHost3d => CMD_TRANSFER_TO_HOST_3D,
            Self::TransferFromHost3d => CMD_TRANSFER_FROM_HOST_3D,
            Self::Submit3d => CMD_SUBMIT_3D,
        }
    }

    pub const fn is_cursor(self) -> bool {
        matches!(self, Self::UpdateCursor | Self::MoveCursor)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuCtrlHeader {
    pub command_type: u32,
    pub flags: u32,
    pub fence_id: u64,
    pub ctx_id: u32,
    pub ring_idx: u8,
    pub padding: [u8; 3],
}

const _: () = assert!(size_of::<GpuCtrlHeader>() == HEADER_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResponseHeader {
    pub response_type: u32,
    pub flags: u32,
    pub fence_id: u64,
    pub ctx_id: u32,
    pub ring_idx: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn validate(self) -> Result<(), ProtocolError> {
        if self.width == 0
            || self.height == 0
            || self.x.checked_add(self.width).is_none()
            || self.y.checked_add(self.height).is_none()
        {
            return Err(ProtocolError::InvalidRect);
        }
        Ok(())
    }

    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayInfo {
    pub rect: Rect,
    pub enabled: bool,
    pub flags: u32,
}

impl DisplayInfo {
    const EMPTY: Self = Self {
        rect: Rect::new(0, 0, 0, 0),
        enabled: false,
        flags: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayInfoSet {
    pub entries: [DisplayInfo; MAX_SCANOUTS],
    pub count: usize,
}

impl DisplayInfoSet {
    const EMPTY: Self = Self {
        entries: [DisplayInfo::EMPTY; MAX_SCANOUTS],
        count: 0,
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backing {
    pub address: u64,
    pub length: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapsetInfo {
    pub id: u32,
    pub max_version: u32,
    pub max_size: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource3dDesc {
    pub target: u32,
    pub format: u32,
    pub bind: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub array_size: u32,
    pub last_level: u32,
    pub nr_samples: u32,
    pub flags: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorPosition {
    pub scanout_id: u32,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CursorImage {
    pub resource_id: u32,
    pub hot_x: u32,
    pub hot_y: u32,
}

fn check_resource(id: u32) -> Result<(), ProtocolError> {
    if id == 0 {
        Err(ProtocolError::InvalidResourceId)
    } else {
        Ok(())
    }
}

fn check_scanout(id: u32) -> Result<(), ProtocolError> {
    if id >= MAX_SCANOUTS as u32 {
        Err(ProtocolError::InvalidScanoutId(id))
    } else {
        Ok(())
    }
}

fn require(out: &[u8], needed: usize) -> Result<(), ProtocolError> {
    if out.len() < needed {
        Err(ProtocolError::BufferTooSmall {
            needed,
            actual: out.len(),
        })
    } else {
        Ok(())
    }
}

fn put_u32(out: &mut [u8], at: usize, value: u32) {
    out[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_u64(out: &mut [u8], at: usize, value: u64) {
    out[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn get_u32(input: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([input[at], input[at + 1], input[at + 2], input[at + 3]])
}
fn get_u64(input: &[u8], at: usize) -> u64 {
    u64::from_le_bytes([
        input[at],
        input[at + 1],
        input[at + 2],
        input[at + 3],
        input[at + 4],
        input[at + 5],
        input[at + 6],
        input[at + 7],
    ])
}

/// Write the common header and initialize all padding, including the tail
/// of UNREF/DETACH. 2D requests use context zero. 3D callers use the
/// context-aware helper below and keep ring zero because CONTEXT_INIT is not
/// negotiated by this driver.
fn request(command: Command, fence: u64, len: usize, out: &mut [u8]) -> Result<(), ProtocolError> {
    request_context(command, fence, 0, 0, len, out)
}

fn request_context(
    command: Command,
    fence: u64,
    ctx_id: u32,
    ring_idx: u8,
    len: usize,
    out: &mut [u8],
) -> Result<(), ProtocolError> {
    require(out, len)?;
    out[..len].fill(0);
    put_u32(out, 0, command.opcode());
    if !command.is_cursor() {
        put_u32(out, 4, FLAG_FENCE);
        put_u64(out, 8, fence);
    }
    put_u32(out, 16, ctx_id);
    out[20] = ring_idx;
    Ok(())
}

fn put_rect(out: &mut [u8], rect: Rect) {
    put_u32(out, 24, rect.x);
    put_u32(out, 28, rect.y);
    put_u32(out, 32, rect.width);
    put_u32(out, 36, rect.height);
}

pub fn encode_get_display_info(fence: u64, out: &mut [u8]) -> Result<usize, ProtocolError> {
    request(Command::GetDisplayInfo, fence, HEADER_BYTES, out)?;
    Ok(HEADER_BYTES)
}

pub fn encode_resource_create_2d(
    fence: u64,
    id: u32,
    format: u32,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    Rect::new(0, 0, width, height).validate()?;
    request(Command::ResourceCreate2d, fence, 40, out)?;
    put_u32(out, 24, id);
    put_u32(out, 28, format);
    put_u32(out, 32, width);
    put_u32(out, 36, height);
    Ok(40)
}

pub fn encode_resource_unref(fence: u64, id: u32, out: &mut [u8]) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    request(Command::ResourceUnref, fence, 32, out)?;
    put_u32(out, 24, id);
    Ok(32)
}

pub fn encode_set_scanout(
    fence: u64,
    scanout: u32,
    id: u32,
    rect: Rect,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_scanout(scanout)?;
    // id 0 explicitly disables an output.
    if id != 0 {
        rect.validate()?;
    }
    request(Command::SetScanout, fence, 48, out)?;
    put_rect(out, rect);
    put_u32(out, 40, scanout);
    put_u32(out, 44, id);
    Ok(48)
}

pub fn encode_resource_flush(
    fence: u64,
    id: u32,
    rect: Rect,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    rect.validate()?;
    request(Command::ResourceFlush, fence, 48, out)?;
    put_rect(out, rect);
    put_u32(out, 40, id);
    Ok(48)
}

pub fn encode_transfer_to_host_2d(
    fence: u64,
    id: u32,
    offset: u64,
    rect: Rect,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    rect.validate()?;
    request(Command::TransferToHost2d, fence, 56, out)?;
    put_rect(out, rect);
    put_u64(out, 40, offset);
    put_u32(out, 48, id);
    Ok(56)
}

pub fn encode_resource_attach_backing(
    fence: u64,
    id: u32,
    backing: &[Backing],
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    if backing.is_empty() || backing.len() > u32::MAX as usize {
        return Err(ProtocolError::InvalidBackingCount(backing.len()));
    }
    let len = backing
        .len()
        .checked_mul(16)
        .and_then(|n| n.checked_add(32))
        .ok_or(ProtocolError::InvalidBackingCount(backing.len()))?;
    request(Command::ResourceAttachBacking, fence, len, out)?;
    put_u32(out, 24, id);
    put_u32(out, 28, backing.len() as u32);
    for (entry, b) in out[32..len].chunks_exact_mut(16).zip(backing) {
        if b.length == 0 || b.address.checked_add(u64::from(b.length)).is_none() {
            return Err(ProtocolError::InvalidBacking);
        }
        put_u64(entry, 0, b.address);
        put_u32(entry, 8, b.length);
    }
    Ok(len)
}

pub fn encode_resource_detach_backing(
    fence: u64,
    id: u32,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_resource(id)?;
    request(Command::ResourceDetachBacking, fence, 32, out)?;
    put_u32(out, 24, id);
    Ok(32)
}

pub fn encode_get_capset_info(
    fence: u64,
    index: u32,
    num_capsets: u32,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    if index >= num_capsets {
        return Err(ProtocolError::InvalidCapset);
    }
    request(Command::GetCapsetInfo, fence, 32, out)?;
    put_u32(out, 24, index);
    Ok(32)
}

pub fn encode_get_capset(
    fence: u64,
    info: CapsetInfo,
    version: u32,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    if info.id == 0 || info.max_size == 0 || version > info.max_version {
        return Err(ProtocolError::InvalidCapset);
    }
    request(Command::GetCapset, fence, 32, out)?;
    put_u32(out, 24, info.id);
    put_u32(out, 28, version);
    Ok(32)
}

pub fn encode_get_edid(fence: u64, scanout: u32, out: &mut [u8]) -> Result<usize, ProtocolError> {
    check_scanout(scanout)?;
    request(Command::GetEdid, fence, 32, out)?;
    put_u32(out, 24, scanout);
    Ok(32)
}

fn check_context(id: u32) -> Result<(), ProtocolError> {
    if id == 0 { Err(ProtocolError::InvalidContextId) } else { Ok(()) }
}

pub fn encode_ctx_create(
    fence: u64,
    ctx_id: u32,
    debug_name: &[u8],
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_context(ctx_id)?;
    if debug_name.len() > 64 {
        return Err(ProtocolError::InvalidLength { expected: 64, actual: debug_name.len() });
    }
    request_context(Command::CtxCreate, fence, ctx_id, 0, 96, out)?;
    put_u32(out, 24, debug_name.len() as u32);
    // context_init remains zero because VIRTIO_GPU_F_CONTEXT_INIT is not
    // selected. The request() zero-fill also clears the fixed name tail.
    out[32..32 + debug_name.len()].copy_from_slice(debug_name);
    Ok(96)
}

pub fn encode_ctx_destroy(fence: u64, ctx_id: u32, out: &mut [u8]) -> Result<usize, ProtocolError> {
    check_context(ctx_id)?;
    request_context(Command::CtxDestroy, fence, ctx_id, 0, HEADER_BYTES, out)?;
    Ok(HEADER_BYTES)
}

pub fn encode_ctx_resource(
    command: Command,
    fence: u64,
    ctx_id: u32,
    resource_id: u32,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    if !matches!(command, Command::CtxAttachResource | Command::CtxDetachResource) {
        return Err(ProtocolError::Invalid3dResource);
    }
    check_context(ctx_id)?;
    check_resource(resource_id)?;
    request_context(command, fence, ctx_id, 0, 32, out)?;
    put_u32(out, 24, resource_id);
    Ok(32)
}

pub fn encode_resource_create_3d(
    fence: u64,
    ctx_id: u32,
    resource_id: u32,
    desc: Resource3dDesc,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_context(ctx_id)?;
    check_resource(resource_id)?;
    if desc.target == 0 || desc.format == 0 || desc.bind == 0
        || desc.width == 0 || desc.height == 0 || desc.depth == 0
        || desc.array_size == 0 || desc.nr_samples == 0
    {
        return Err(ProtocolError::Invalid3dResource);
    }
    request_context(Command::ResourceCreate3d, fence, ctx_id, 0, 72, out)?;
    for (at, value) in [
        (24, resource_id), (28, desc.target), (32, desc.format), (36, desc.bind),
        (40, desc.width), (44, desc.height), (48, desc.depth), (52, desc.array_size),
        (56, desc.last_level), (60, desc.nr_samples), (64, desc.flags),
    ] {
        put_u32(out, at, value);
    }
    Ok(72)
}

pub(crate) enum CursorAction {
    Update(CursorImage),
    Move(u32),
}

pub(crate) fn encode_cursor(
    pos: CursorPosition,
    action: CursorAction,
    out: &mut [u8],
) -> Result<usize, ProtocolError> {
    check_scanout(pos.scanout_id)?;
    let (command, id, hot_x, hot_y) = match action {
        CursorAction::Update(image) => {
            if image.hot_x >= CURSOR_SIDE || image.hot_y >= CURSOR_SIDE
                || (image.resource_id == 0 && (image.hot_x != 0 || image.hot_y != 0))
            {
                return Err(ProtocolError::InvalidCursor);
            }
            (Command::UpdateCursor, image.resource_id, image.hot_x, image.hot_y)
        }
        CursorAction::Move(id) => {
            // The spec ignores this field for MOVE. QEMU still uses it as
            // the visibility flag, so preserve the last successful UPDATE.
            check_resource(id)?;
            (Command::MoveCursor, id, 0, 0)
        }
    };
    request(command, 0, 56, out)?;
    put_u32(out, 24, pos.scanout_id);
    put_u32(out, 28, pos.x);
    put_u32(out, 32, pos.y);
    put_u32(out, 40, id);
    put_u32(out, 44, hot_x);
    put_u32(out, 48, hot_y);
    Ok(56)
}

fn exact(input: &[u8], expected: usize) -> Result<(), ProtocolError> {
    if input.len() == expected {
        Ok(())
    } else {
        Err(ProtocolError::InvalidLength {
            expected,
            actual: input.len(),
        })
    }
}

/// Match the fence even on errors. An unrelated error response is not
/// evidence that this command completed.
pub fn validate_response(
    input: &[u8],
    expected_fence: u64,
    expected_type: u32,
) -> Result<ResponseHeader, ProtocolError> {
    require(input, HEADER_BYTES)?;
    let flags = get_u32(input, 4);
    if flags != FLAG_FENCE {
        return Err(ProtocolError::ResponseFlags(flags));
    }
    let fence_id = get_u64(input, 8);
    if fence_id != expected_fence {
        return Err(ProtocolError::FenceMismatch {
            expected: expected_fence,
            actual: fence_id,
        });
    }
    let response_type = get_u32(input, 0);
    if let Some(error) = GpuError::from_response(response_type) {
        exact(input, HEADER_BYTES)?;
        return Err(ProtocolError::ResponseError(error));
    }
    if response_type != expected_type {
        return Err(ProtocolError::InvalidResponseType(response_type));
    }
    match response_type {
        RESP_OK_NODATA => exact(input, HEADER_BYTES)?,
        RESP_OK_DISPLAY_INFO => exact(input, DISPLAY_RESPONSE_BYTES)?,
        RESP_OK_CAPSET_INFO => exact(input, 40)?,
        RESP_OK_CAPSET => require(input, HEADER_BYTES + 1)?,
        RESP_OK_EDID => exact(input, EDID_RESPONSE_BYTES)?,
        _ => return Err(ProtocolError::InvalidResponseType(response_type)),
    }
    Ok(ResponseHeader {
        response_type,
        flags,
        fence_id,
        ctx_id: get_u32(input, 16),
        ring_idx: input[20],
    })
}

pub fn validate_context_response(
    input: &[u8],
    expected_fence: u64,
    expected_type: u32,
    expected_ctx: u32,
) -> Result<ResponseHeader, ProtocolError> {
    let header = validate_response(input, expected_fence, expected_type)?;
    if header.ctx_id != expected_ctx {
        return Err(ProtocolError::ContextMismatch { expected: expected_ctx, actual: header.ctx_id });
    }
    if header.ring_idx != 0 {
        return Err(ProtocolError::RingMismatch { expected: 0, actual: header.ring_idx });
    }
    Ok(header)
}

pub fn parse_display_info(
    input: &[u8],
    expected_fence: u64,
) -> Result<DisplayInfoSet, ProtocolError> {
    validate_response(input, expected_fence, RESP_OK_DISPLAY_INFO)?;
    let mut set = DisplayInfoSet::EMPTY;
    // pmodes always has 16 slots, even on a device with a single display.
    set.count = MAX_SCANOUTS;
    for (entry, mode) in set
        .entries
        .iter_mut()
        .zip(input[HEADER_BYTES..].chunks_exact(DISPLAY_INFO_BYTES))
    {
        let rect = Rect::new(
            get_u32(mode, 0),
            get_u32(mode, 4),
            get_u32(mode, 8),
            get_u32(mode, 12),
        );
        let enabled = get_u32(mode, 16);
        if enabled > 1 || (enabled == 1 && rect.validate().is_err()) {
            return Err(ProtocolError::MalformedDisplayInfo);
        }
        *entry = DisplayInfo {
            rect,
            enabled: enabled == 1,
            flags: get_u32(mode, 20),
        };
    }
    Ok(set)
}

pub fn parse_capset_info(input: &[u8], fence: u64) -> Result<CapsetInfo, ProtocolError> {
    validate_response(input, fence, RESP_OK_CAPSET_INFO)?;
    let info = CapsetInfo {
        id: get_u32(input, 24),
        max_version: get_u32(input, 28),
        max_size: get_u32(input, 32),
    };
    if info.id == 0 || info.max_size == 0 {
        return Err(ProtocolError::InvalidCapset);
    }
    Ok(info)
}

pub fn parse_edid(input: &[u8], fence: u64) -> Result<&[u8], ProtocolError> {
    validate_response(input, fence, RESP_OK_EDID)?;
    let size = get_u32(input, 24);
    if size > 1024 {
        return Err(ProtocolError::InvalidEdidSize(size));
    }
    Ok(&input[32..32 + size as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response<const N: usize>(code: u32) -> [u8; N] {
        let mut bytes = [0u8; N];
        put_u32(&mut bytes, 0, code);
        put_u32(&mut bytes, 4, 1);
        put_u64(&mut bytes, 8, 7);
        bytes
    }

    #[test]
    fn header_is_fenced_little_endian_with_zero_context() {
        let mut out = [0xff; 24];
        assert_eq!(
            encode_get_display_info(0x1122_3344_5566_7788, &mut out),
            Ok(24)
        );
        assert_eq!(&out[..8], &[0, 1, 0, 0, 1, 0, 0, 0]);
        assert_eq!(
            &out[8..16],
            &[0x88, 0x77, 0x66, 0x55, 0x44, 0x33, 0x22, 0x11]
        );
        assert_eq!(&out[16..], &[0; 8]);
    }

    #[test]
    fn fence_and_flags_required_even_on_errors() {
        let mut bytes = response::<24>(0x1203);
        let validate = |b: &[u8]| validate_response(b, 7, RESP_OK_NODATA);
        assert_eq!(
            validate(&bytes),
            Err(ProtocolError::ResponseError(GpuError::InvalidResourceId))
        );
        put_u64(&mut bytes, 8, 99);
        assert_eq!(
            validate(&bytes),
            Err(ProtocolError::FenceMismatch {
                expected: 7,
                actual: 99
            })
        );
        put_u64(&mut bytes, 8, 7);
        for flags in [0, 2, 3, u32::MAX] {
            put_u32(&mut bytes, 4, flags);
            assert_eq!(validate(&bytes), Err(ProtocolError::ResponseFlags(flags)));
        }
        assert!(validate(&bytes[..23]).is_err());
        assert!(validate(&response::<25>(RESP_OK_NODATA)).is_err());
        assert!(validate(&response::<24>(RESP_OK_DISPLAY_INFO)).is_err());
    }

    #[test]
    fn rejects_incomplete_or_malformed_display_slots() {
        let mut bytes = response::<409>(0x1101);
        assert!(parse_display_info(&bytes[..24], 7).is_err());
        assert!(parse_display_info(&bytes[..48], 7).is_err());
        assert!(parse_display_info(&bytes[..407], 7).is_err());
        assert!(parse_display_info(&bytes, 7).is_err());
        let last = &mut bytes[24 + 15 * 24..408];
        put_u32(last, 8, 800);
        put_u32(last, 12, 600);
        put_u32(last, 16, 2);
        assert_eq!(
            parse_display_info(&bytes[..408], 7),
            Err(ProtocolError::MalformedDisplayInfo)
        );
        put_u32(&mut bytes, 400, 1);
        assert!(parse_display_info(&bytes[..408], 7).is_ok());
        for width in [0, u32::MAX] {
            put_u32(&mut bytes, 384, 1);
            put_u32(&mut bytes, 392, width);
            assert_eq!(
                parse_display_info(&bytes[..408], 7),
                Err(ProtocolError::MalformedDisplayInfo)
            );
        }
    }

    #[test]
    fn backing_lengths_padding_and_overflow() {
        let mut out = [0xff; 64];
        let page = Backing {
            address: 0x1_0000_1000,
            length: 4096,
        };
        assert_eq!(
            encode_resource_attach_backing(1, 9, &[page; 2], &mut out),
            Ok(64)
        );
        assert_eq!(get_u32(&out, 28), 2);
        for entry in out[32..].chunks_exact(16) {
            assert_eq!(get_u64(entry, 0), page.address);
            assert_eq!(get_u32(entry, 8), page.length);
            assert_eq!(get_u32(entry, 12), 0);
        }
        assert!(encode_resource_attach_backing(1, 9, &[], &mut out).is_err());
        assert!(encode_resource_attach_backing(1, 9, &[page; 3], &mut out).is_err());
        for invalid in [
            Backing { length: 0, ..page },
            Backing {
                address: u64::MAX,
                ..page
            },
        ] {
            assert_eq!(
                encode_resource_attach_backing(1, 9, &[invalid], &mut out),
                Err(ProtocolError::InvalidBacking)
            );
        }
    }

    #[test]
    fn resource_and_scanout_bounds() {
        let mut out = [0xff; 56];
        let rect = Rect::new(41, 7, 256, 32);
        assert_eq!(
            encode_transfer_to_host_2d(7, 9, 1 << 34, rect, &mut out),
            Ok(56)
        );
        assert_eq!(
            [
                get_u32(&out, 24),
                get_u32(&out, 28),
                get_u32(&out, 32),
                get_u32(&out, 36)
            ],
            [41, 7, 256, 32]
        );
        assert_eq!(get_u64(&out, 40), 1 << 34);
        assert_eq!(get_u32(&out, 48), 9);
        assert_eq!(&out[52..], &[0; 4]);
        assert!(encode_set_scanout(7, 16, 9, rect, &mut out).is_err());
        assert!(encode_set_scanout(7, 0, 0, Rect::new(0, 0, 0, 0), &mut out).is_ok());
        assert!(encode_resource_create_2d(7, 0, 2, 1, 1, &mut out).is_err());
        assert!(encode_resource_flush(7, 0, rect, &mut out).is_err());
        assert!(encode_transfer_to_host_2d(7, 9, 0, rect, &mut out[..55]).is_err());
    }

    #[test]
    fn capset_and_edid_are_bounded() {
        let mut req = [0xff; 32];
        assert!(encode_get_capset_info(7, 1, 1, &mut req).is_err());
        assert_eq!(encode_get_capset_info(7, 0, 1, &mut req), Ok(32));
        assert_eq!(&req[24..], &[0; 8]);
        let mut resp = response::<40>(0x1102);
        put_u32(&mut resp, 24, 2);
        put_u32(&mut resp, 28, 1);
        put_u32(&mut resp, 32, 256);
        let info = CapsetInfo {
            id: 2,
            max_version: 1,
            max_size: 256,
        };
        assert_eq!(parse_capset_info(&resp, 7), Ok(info));
        assert!(encode_get_capset(7, info, 2, &mut req).is_err());
        assert_eq!(encode_get_capset(7, info, 1, &mut req), Ok(32));
        assert_eq!(&req[24..], &[2, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(encode_get_edid(7, 0, &mut req), Ok(32));
        let mut resp = response::<1056>(0x1104);
        put_u32(&mut resp, 24, 128);
        assert_eq!(parse_edid(&resp, 7).map(|b| b.len()), Ok(128));
        put_u32(&mut resp, 24, 1025);
        assert_eq!(
            parse_edid(&resp, 7),
            Err(ProtocolError::InvalidEdidSize(1025))
        );
    }
}
