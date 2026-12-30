//! VirtIO-GPU 控制队列线上格式（virtio 1.x，2D 子集）。
//!
//! 本文件只做**编解码**：固定偏移、固定长度、无堆分配、无寄存器访问。
//! 所有请求头都是 24 字节（`type/flags/fence/ctx_id/ring_idx+padding`）；
//! 早期草案里的 20 字节头缺 `ring_idx`，会让设备把整条命令读歪。
#![forbid(unsafe_code)]

/// 控制请求头长度。
pub const HDR_BYTES: usize = 24;
/// 控制请求缓冲上界（放在控制命令页的 0 偏移）。
pub const REQ_LIMIT: usize = 2048;
/// 控制响应缓冲上界（放在控制命令页的 2048 偏移）。
pub const RESP_LIMIT: usize = 2048;
/// 命令页里响应区的起始偏移。
pub const RESP_OFF: usize = 2048;

// 请求类型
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
pub const CMD_GET_EDID: u32 = 0x010A;
pub const CMD_RESOURCE_CREATE_3D: u32 = 0x010B;
pub const CMD_TRANSFER_TO_HOST_3D: u32 = 0x010C;
pub const CMD_TRANSFER_FROM_HOST_3D: u32 = 0x010D;
pub const CMD_CTX_CREATE: u32 = 0x0200;
pub const CMD_CTX_DESTROY: u32 = 0x0201;
pub const CMD_RESOURCE_CREATE: u32 = 0x0202;
pub const CMD_RESOURCE_UNREF_3D: u32 = 0x0203;
pub const CMD_SUBMIT_3D: u32 = 0x0204;
pub const CMD_UPDATE_CURSOR: u32 = 0x0300;
pub const CMD_MOVE_CURSOR: u32 = 0x0301;

// 响应类型
pub const RESP_OK_NODATA: u32 = 0x1100;
pub const RESP_OK_DISPLAY_INFO: u32 = 0x1101;
pub const RESP_OK_CAPSET_INFO: u32 = 0x1102;
pub const RESP_OK_CAPSET: u32 = 0x1103;
pub const RESP_OK_EDID: u32 = 0x1104;
pub const RESP_OK_CTX: u32 = 0x1105;
pub const RESP_OK_RESOURCE_UUID: u32 = 0x1106;
pub const RESP_ERR_UNSPEC: u32 = 0x1200;
pub const RESP_ERR_OUT_OF_MEMORY: u32 = 0x1201;
pub const RESP_ERR_INVALID_SCANOUT_ID: u32 = 0x1202;
pub const RESP_ERR_INVALID_RESOURCE_ID: u32 = 0x1203;
pub const RESP_ERR_INVALID_CONTEXT_ID: u32 = 0x1204;
pub const RESP_ERR_INVALID_PARAMETER: u32 = 0x1205;

/// 2D 资源像素格式：32 位 BGRA（小端 `u32` 值即 `0xAARRGGBB`）。
pub const FORMAT_B8G8R8A8_UNORM: u32 = 1;

/// 显示模式表项数。
pub const MAX_PMODES: usize = 16;
/// `GET_DISPLAY_INFO` 响应最小长度：24 + 16 × 24。
pub const DISPLAY_INFO_BYTES: usize = HDR_BYTES + MAX_PMODES * 24;
/// 单个请求的静态缓冲大小（最大的是 ATTACH_BACKING 单条 56 字节，留足余量）。
pub const SMALL_REQ: usize = 64;

/// 一个矩形（设备坐标，右/下开区间）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }
}

/// 设备回报的一个显示模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PMode {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub enabled: bool,
    pub flags: u32,
}

#[inline]
fn put_u32(buf: &mut [u8], off: usize, v: u32) -> bool {
    let Some(dst) = buf.get_mut(off..off + 4) else { return false };
    dst.copy_from_slice(&v.to_le_bytes());
    true
}

#[inline]
fn put_u64(buf: &mut [u8], off: usize, v: u64) -> bool {
    let Some(dst) = buf.get_mut(off..off + 8) else { return false };
    dst.copy_from_slice(&v.to_le_bytes());
    true
}

#[inline]
pub fn get_u32(buf: &[u8], off: usize) -> Option<u32> {
    let src = buf.get(off..off + 4)?;
    Some(u32::from_le_bytes([src[0], src[1], src[2], src[3]]))
}

#[inline]
fn clear(buf: &mut [u8], len: usize) -> Option<&mut [u8]> {
    let dst = buf.get_mut(..len)?;
    for b in dst.iter_mut() {
        *b = 0;
    }
    Some(dst)
}

/// 写 24 字节请求头；后面的字段由调用方按偏移继续写。
fn header(buf: &mut [u8], ty: u32) -> Option<&mut [u8]> {
    let dst = clear(buf, SMALL_REQ)?;
    if !put_u32(dst, 0, ty) {
        return None;
    }
    // flags/fence/ctx_id/ring_idx/padding 全 0（旧式 2D 不用 fence/context）。
    Some(dst)
}

/// 给已编码请求设置 fence id（用户态/驱动可用于完成匹配）。
pub fn set_fence(buf: &mut [u8], fence: u64) -> bool {
    put_u64(buf, 8, fence)
}

/// 读请求或响应头里的 fence id。
pub fn fence_of(buf: &[u8]) -> Option<u64> {
    let s = buf.get(8..16)?;
    Some(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

fn put_rect(buf: &mut [u8], off: usize, r: Rect) -> bool {
    put_u32(buf, off, r.x)
        && put_u32(buf, off + 4, r.y)
        && put_u32(buf, off + 8, r.w)
        && put_u32(buf, off + 12, r.h)
}

/// `GET_DISPLAY_INFO`：只有 24 字节头。
pub fn get_display_info(buf: &mut [u8]) -> Option<usize> {
    header(buf, CMD_GET_DISPLAY_INFO)?;
    Some(HDR_BYTES)
}

/// `RESOURCE_CREATE_2D`：头 + resource_id/format/width/height = 40 字节。
pub fn resource_create_2d(buf: &mut [u8], id: u32, format: u32, w: u32, h: u32) -> Option<usize> {
    let dst = header(buf, CMD_RESOURCE_CREATE_2D)?;
    if !put_u32(dst, 24, id) || !put_u32(dst, 28, format)
        || !put_u32(dst, 32, w) || !put_u32(dst, 36, h) {
        return None;
    }
    Some(40)
}

/// `RESOURCE_ATTACH_BACKING` 单条 entry：头 24 + id 4 + nr 4 + (addr 8 + len 4 + pad 4) = 56。
pub fn resource_attach_backing(buf: &mut [u8], id: u32, addr: u64, len: u32) -> Option<usize> {
    let dst = header(buf, CMD_RESOURCE_ATTACH_BACKING)?;
    if !put_u32(dst, 24, id) || !put_u32(dst, 28, 1)
        || !put_u64(dst, 32, addr) || !put_u32(dst, 40, len) || !put_u32(dst, 44, 0) {
        return None;
    }
    Some(48)
}

/// `RESOURCE_DETACH_BACKING`：头 + resource_id = 28 字节。
pub fn resource_detach_backing(buf: &mut [u8], id: u32) -> Option<usize> {
    let dst = header(buf, CMD_RESOURCE_DETACH_BACKING)?;
    if !put_u32(dst, 24, id) { return None; }
    Some(28)
}

/// `RESOURCE_UNREF`：头 + resource_id + padding = 32 字节。
pub fn resource_unref(buf: &mut [u8], id: u32) -> Option<usize> {
    let dst = header(buf, CMD_RESOURCE_UNREF)?;
    if !put_u32(dst, 24, id) || !put_u32(dst, 28, 0) { return None; }
    Some(32)
}

/// `GET_CAPSET_INFO`：头 + capset_index = 28 字节（0x0108）。
pub fn get_capset_info(buf: &mut [u8], index: u32) -> Option<usize> {
    let dst = header(buf, CMD_GET_CAPSET_INFO)?;
    if !put_u32(dst, 24, index) { return None; }
    Some(28)
}

/// `GET_CAPSET`：头 + capset_id + version = 32 字节（0x0109）。
pub fn get_capset(buf: &mut [u8], capset_id: u32, version: u32) -> Option<usize> {
    let dst = header(buf, CMD_GET_CAPSET)?;
    if !put_u32(dst, 24, capset_id) || !put_u32(dst, 28, version) { return None; }
    Some(32)
}

/// `GET_EDID`：头 + scanout + padding = 32 字节（0x010A）。
pub fn get_edid(buf: &mut [u8], scanout: u32) -> Option<usize> {
    let dst = header(buf, CMD_GET_EDID)?;
    if !put_u32(dst, 24, scanout) || !put_u32(dst, 28, 0) { return None; }
    Some(32)
}

/// 请求类型对应的成功响应类型（未列入的命令不强制）。
pub fn expected_ok(req_ty: u32) -> Option<u32> {
    match req_ty {
        CMD_GET_DISPLAY_INFO => Some(RESP_OK_DISPLAY_INFO),
        CMD_GET_CAPSET_INFO => Some(RESP_OK_CAPSET_INFO),
        CMD_GET_CAPSET => Some(RESP_OK_CAPSET),
        CMD_GET_EDID => Some(RESP_OK_EDID),
        CMD_RESOURCE_CREATE_2D | CMD_RESOURCE_UNREF | CMD_SET_SCANOUT
        | CMD_RESOURCE_FLUSH | CMD_TRANSFER_TO_HOST_2D
        | CMD_RESOURCE_ATTACH_BACKING | CMD_RESOURCE_DETACH_BACKING
        | CMD_UPDATE_CURSOR | CMD_MOVE_CURSOR => Some(RESP_OK_NODATA),
        _ => None,
    }
}

/// 响应校验：长度、类型（成功必须是期望类型，或设备错误 0x1200..）、fence 必须与请求一致。
pub fn response_valid(req: &[u8], resp: &[u8]) -> bool {
    if req.len() < HDR_BYTES || resp.len() < HDR_BYTES {
        return false;
    }
    let (Some(req_ty), Some(resp_ty), Some(req_f), Some(resp_f)) =
        (get_u32(req, 0), get_u32(resp, 0), fence_of(req), fence_of(resp)) else { return false };
    if req_f != resp_f {
        return false;
    }
    if is_error_resp(resp_ty) {
        return true;
    }
    let Some(want) = expected_ok(req_ty) else { return resp_ty >= 0x1100 };
    if resp_ty != want {
        return false;
    }
    if resp_ty == RESP_OK_DISPLAY_INFO && resp.len() < DISPLAY_INFO_BYTES {
        return false;
    }
    true
}

/// `SET_SCANOUT`：头 24 + rect 16 + scanout_id 4 + resource_id 4 = 48。
pub fn set_scanout(buf: &mut [u8], scanout: u32, id: u32, r: Rect) -> Option<usize> {
    let dst = header(buf, CMD_SET_SCANOUT)?;
    if !put_rect(dst, 24, r)
        || !put_u32(dst, 40, scanout) || !put_u32(dst, 44, id) {
        return None;
    }
    Some(48)
}

/// `RESOURCE_FLUSH`：头 24 + rect 16 + resource_id 4 + padding 4 = 48。
pub fn resource_flush(buf: &mut [u8], id: u32, r: Rect) -> Option<usize> {
    let dst = header(buf, CMD_RESOURCE_FLUSH)?;
    if !put_rect(dst, 24, r)
        || !put_u32(dst, 40, id) || !put_u32(dst, 44, 0) {
        return None;
    }
    Some(48)
}

/// `TRANSFER_TO_HOST_2D`：头 24 + rect 16 + offset 8 + resource_id 4 + pad 4 = 56。
pub fn transfer_to_host_2d(buf: &mut [u8], id: u32, r: Rect, offset: u64) -> Option<usize> {
    let dst = header(buf, CMD_TRANSFER_TO_HOST_2D)?;
    if !put_rect(dst, 24, r)
        || !put_u64(dst, 40, offset)
        || !put_u32(dst, 48, id) || !put_u32(dst, 52, 0) {
        return None;
    }
    Some(56)
}

/// `UPDATE_CURSOR`：头 24 + pos(8) + hot_x 4 + hot_y 4 + resource_id 4 + pad 4 = 48。
pub fn update_cursor(buf: &mut [u8], x: u32, y: u32, hot_x: u32, hot_y: u32, id: u32) -> Option<usize> {
    let dst = header(buf, CMD_UPDATE_CURSOR)?;
    if !put_u32(dst, 24, x) || !put_u32(dst, 28, y)
        || !put_u32(dst, 32, hot_x) || !put_u32(dst, 36, hot_y)
        || !put_u32(dst, 40, id) || !put_u32(dst, 44, 0) {
        return None;
    }
    Some(48)
}

/// `MOVE_CURSOR`：头 24 + pos(8) + padding 4 = 32。
pub fn move_cursor(buf: &mut [u8], x: u32, y: u32) -> Option<usize> {
    let dst = header(buf, CMD_MOVE_CURSOR)?;
    if !put_u32(dst, 24, x) || !put_u32(dst, 28, y) { return None; }
    Some(32)
}

/// 解 `GET_DISPLAY_INFO` 的响应；返回 `(模式表, 表长)`。
/// 响应头 24 字节之后每个模式 24 字节（rect 16 + enabled 4 + flags 4）。
pub fn parse_display_info(resp: &[u8]) -> Option<([PMode; MAX_PMODES], usize)> {
    let hdr_ty = get_u32(resp, 0)?;
    if hdr_ty != RESP_OK_DISPLAY_INFO || resp.len() < DISPLAY_INFO_BYTES {
        return None;
    }
    let empty = PMode { x: 0, y: 0, w: 0, h: 0, enabled: false, flags: 0 };
    let mut out = [empty; MAX_PMODES];
    let mut i = 0usize;
    while i < MAX_PMODES {
        let o = HDR_BYTES + i * 24;
        out[i] = PMode {
            x: get_u32(resp, o)?,
            y: get_u32(resp, o + 4)?,
            w: get_u32(resp, o + 8)?,
            h: get_u32(resp, o + 12)?,
            enabled: get_u32(resp, o + 16)? != 0,
            flags: get_u32(resp, o + 20)?,
        };
        i += 1;
    }
    Some((out, MAX_PMODES))
}

/// 把任意矩形裁到 `screen_w × screen_h`；完全在外或零面积返回 `None`。
/// 用 u64 做右/下边界，故意不让 `x+w` 溢出后绕回屏幕内。
pub fn clip_rect(screen_w: u32, screen_h: u32, r: Rect) -> Option<Rect> {
    if screen_w == 0 || screen_h == 0 || r.w == 0 || r.h == 0 {
        return None;
    }
    let x0 = u64::from(r.x);
    let y0 = u64::from(r.y);
    let x1 = x0.checked_add(u64::from(r.w))?;
    let y1 = y0.checked_add(u64::from(r.h))?;
    if x0 >= u64::from(screen_w) || y0 >= u64::from(screen_h) {
        return None;
    }
    let cx1 = x1.min(u64::from(screen_w));
    let cy1 = y1.min(u64::from(screen_h));
    let cw = cx1 - x0;
    let ch = cy1 - y0;
    if cw == 0 || ch == 0 {
        return None;
    }
    Some(Rect { x: r.x, y: r.y, w: cw as u32, h: ch as u32 })
}

/// 解析响应类型；`expect` 是成功时应有的类型（`OK_NODATA` 或 `OK_DISPLAY_INFO`）。
pub fn resp_type(resp: &[u8]) -> Option<u32> {
    get_u32(resp, 0)
}

/// 响应类型是否是设备错误（`0x1200..=0x12ff`）。
pub fn is_error_resp(ty: u32) -> bool {
    (RESP_ERR_UNSPEC..=0x12FF).contains(&ty)
}

/// 编解码纯自检（M2 判据；不碰设备，默认档也可编译，但当前只由特性档引用）。
/// G7：`CTX_CREATE` 请求体（24 字节头 + 8 字节 ctx_id + 4 字节 nlen + 填充 + 名字）。
/// 名字按 UTF-8 字节写入 64 字节请求槽；返回总长或 None。
pub fn ctx_create(buf: &mut [u8], header: &[u8], ctx_id: u32, name: &[u8]) -> Option<usize> {
    let total = HDR_BYTES + 12 + name.len();
    if buf.len() < total || name.len() > 64 || header.len() < HDR_BYTES { return None; }
    buf[..total].fill(0);
    buf[..HDR_BYTES].copy_from_slice(&header[..HDR_BYTES]);
    put_u32(buf, 0, CMD_CTX_CREATE);
    put_u32(buf, 4, 0);
    put_u32(buf, 12, ctx_id);
    put_u32(buf, HDR_BYTES, name.len() as u32);
    put_u32(buf, HDR_BYTES + 4, 0);
    put_u32(buf, HDR_BYTES + 8, 0);
    buf[HDR_BYTES + 12..total].copy_from_slice(name);
    Some(total)
}

/// G7：SUBMIT_3D = 24 字节头 + size/padding 8 字节 + 命令缓冲，ctx_id 在头偏移 12。
pub fn submit_3d(buf: &mut [u8], ctx_id: u32, size: u32, cmd: &[u8]) -> Option<usize> {
    let total = HDR_BYTES + 8 + cmd.len();
    if buf.len() < total { return None; }
    buf[..total].fill(0);
    put_u32(buf, 0, CMD_SUBMIT_3D);
    put_u32(buf, 4, 0);
    put_u32(buf, 12, ctx_id);
    put_u32(buf, HDR_BYTES, size);
    buf[HDR_BYTES + 8..total].copy_from_slice(cmd);
    Some(total)
}

fn selftest_3d() -> bool {
    let mut b = [0u8; 128];
    let h = [0u8; HDR_BYTES];
    let n = match ctx_create(&mut b, &h, 3, b"virgl") { Some(n) => n, None => return false };
    if !(n == HDR_BYTES + 12 + 5 && get_u32(&b, 0) == Some(CMD_CTX_CREATE)
        && get_u32(&b, 12) == Some(3) && get_u32(&b, HDR_BYTES) == Some(5)
        && &b[HDR_BYTES + 12..n] == b"virgl"
        && ctx_create(&mut b, &h, 3, &[0u8; 65]).is_none()) { return false; }
    let m = match submit_3d(&mut b, 3, 8, &[1u8; 8]) { Some(m) => m, None => return false };
    m == HDR_BYTES + 8 + 8 && get_u32(&b, 0) == Some(CMD_SUBMIT_3D)
        && get_u32(&b, 12) == Some(3) && get_u32(&b, HDR_BYTES) == Some(8)
        && &b[HDR_BYTES + 8..m] == &[1u8; 8]
}

pub fn selftest() -> bool {
    if !selftest_3d() { return false; }
    let mut b = [0u8; SMALL_REQ];
    if get_display_info(&mut b) != Some(24) || get_u32(&b, 0) != Some(CMD_GET_DISPLAY_INFO) || get_u32(&b, 20) != Some(0) {
        return false;
    }
    if resource_create_2d(&mut b, 7, FORMAT_B8G8R8A8_UNORM, 1280, 800) != Some(40)
        || get_u32(&b, 24) != Some(7) || get_u32(&b, 28) != Some(1)
        || get_u32(&b, 32) != Some(1280) || get_u32(&b, 36) != Some(800)
    {
        return false;
    }
    if resource_attach_backing(&mut b, 7, 0x1234_5000, 4096000) != Some(48)
        || get_u32(&b, 24) != Some(7) || get_u32(&b, 28) != Some(1)
        || get_u32(&b, 32) != Some(0x1234_5000) || get_u32(&b, 40) != Some(4096000)
    {
        return false;
    }
    if transfer_to_host_2d(&mut b, 7, Rect::new(1, 2, 3, 4), 0) != Some(56)
        || get_u32(&b, 24) != Some(1) || get_u32(&b, 36) != Some(4)
        || get_u32(&b, 48) != Some(7)
    {
        return false;
    }
    if set_scanout(&mut b, 0, 7, Rect::new(0, 0, 1280, 800)) != Some(48)
        || get_u32(&b, 40) != Some(0) || get_u32(&b, 44) != Some(7)
    {
        return false;
    }
    if resource_flush(&mut b, 7, Rect::new(0, 0, 32, 32)) != Some(48) || get_u32(&b, 40) != Some(7) {
        return false;
    }
    if update_cursor(&mut b, 10, 20, 0, 0, 2) != Some(48) || get_u32(&b, 28) != Some(20) || get_u32(&b, 40) != Some(2) {
        return false;
    }
    if move_cursor(&mut b, 0x1234_5678, 0x9abc_def0) != Some(32)
        || get_u32(&b, 24) != Some(0x1234_5678) || get_u32(&b, 28) != Some(0x9abc_def0)
    {
        return false;
    }
    // 伪造一条 GET_DISPLAY_INFO 响应：第 0 个模式 enabled，其余空。
    let mut resp = [0u8; DISPLAY_INFO_BYTES];
    if !put_u32(&mut resp, 0, RESP_OK_DISPLAY_INFO) {
        return false;
    }
    let _ = put_u32(&mut resp, HDR_BYTES + 8, 1280);
    let _ = put_u32(&mut resp, HDR_BYTES + 12, 800);
    let _ = put_u32(&mut resp, HDR_BYTES + 16, 1);
    let Some((modes, n)) = parse_display_info(&resp) else { return false };
    if n != MAX_PMODES || !modes[0].enabled || modes[0].w != 1280 || modes[0].h != 800 || modes[1].enabled {
        return false;
    }
    // 裁剪：右下越界 8 像素只剩 8×8；u32 加法溢出不能绕回屏幕内。
    if clip_rect(1280, 800, Rect::new(1272, 792, 16, 16)) != Some(Rect::new(1272, 792, 8, 8)) {
        return false;
    }
    if clip_rect(1280, 800, Rect::new(u32::MAX - 1, 0, 100, 100)).is_some() {
        return false;
    }
    if clip_rect(1280, 800, Rect::new(1280, 0, 10, 10)).is_some() {
        return false;
    }
    if resource_unref(&mut b, 7) != Some(32) || get_u32(&b, 24) != Some(7) {
        return false;
    }
    if get_capset_info(&mut b, 3) != Some(28) || get_u32(&b, 24) != Some(3) {
        return false;
    }
    if get_capset(&mut b, 9, 4) != Some(32) || get_u32(&b, 24) != Some(9) || get_u32(&b, 28) != Some(4) {
        return false;
    }
    if get_edid(&mut b, 0) != Some(32) || get_u32(&b, 24) != Some(0) {
        return false;
    }
    // fence 不匹配必须拒绝；响应类型错、长度不足也必须拒绝。
    let mut reqf = [0u8; SMALL_REQ];
    let _ = resource_unref(&mut reqf, 7);
    let _ = set_fence(&mut reqf, 0x1122_3344_5566_7788);
    let mut respf = [0u8; HDR_BYTES];
    let _ = put_u32(&mut respf, 0, RESP_OK_NODATA);
    let _ = put_u64(&mut respf, 8, 0x1122_3344_5566_7788);
    if !response_valid(&reqf[..32], &respf) {
        return false;
    }
    let _ = put_u64(&mut respf, 8, 0x1122_3344_5566_7789);
    if response_valid(&reqf[..28], &respf) {
        return false;
    }
    let _ = put_u64(&mut respf, 8, 0x1122_3344_5566_7788);
    let _ = put_u32(&mut respf, 0, RESP_OK_DISPLAY_INFO);
    if response_valid(&reqf[..28], &respf) {
        return false;
    }
    let _ = put_u32(&mut respf, 0, RESP_OK_NODATA);
    if response_valid(&reqf[..32], &respf[..20]) {
        return false;
    }
    is_error_resp(RESP_ERR_INVALID_RESOURCE_ID) && !is_error_resp(RESP_OK_NODATA)
}

/// 错误响应的人类可读名字（日志用）。
pub fn resp_name(ty: u32) -> &'static str {
    match ty {
        RESP_OK_NODATA => "OK_NODATA",
        RESP_OK_DISPLAY_INFO => "OK_DISPLAY_INFO",
        RESP_OK_CAPSET_INFO => "OK_CAPSET_INFO",
        RESP_OK_CAPSET => "OK_CAPSET",
        RESP_OK_EDID => "OK_EDID",
        RESP_ERR_UNSPEC => "ERR_UNSPEC",
        RESP_ERR_OUT_OF_MEMORY => "ERR_OUT_OF_MEMORY",
        RESP_ERR_INVALID_SCANOUT_ID => "ERR_INVALID_SCANOUT_ID",
        RESP_ERR_INVALID_RESOURCE_ID => "ERR_INVALID_RESOURCE_ID",
        RESP_ERR_INVALID_CONTEXT_ID => "ERR_INVALID_CONTEXT_ID",
        RESP_ERR_INVALID_PARAMETER => "ERR_INVALID_PARAMETER",
        _ => "UNKNOWN",
    }
}