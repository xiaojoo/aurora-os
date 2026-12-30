//! VirtIO-GPU 2D 驱动（G1～G4 底座）。
//!
//! M2：现代 PCI 传输、特性协商、两条 split 队列、GET_DISPLAY_INFO。
//! M3：2D 资源创建/backing 绑定/传输/flush，主扫描资源 4 MiB（1280×800）。
//! M4：主资源写像素并上屏，供 QMP `screendump` 在宿主机侧对账。
//! M5：统一显示输出、精确脏矩形与硬件光标（cursorq）。
//!
//! 全程经 `DriverCtx` 访问硬件，`#![forbid(unsafe_code)]` 继承自 `driver`。
//! 状态锁按 `RANK_GROW(4)`（OpenSpinLock，不在 ISR 取，等待时可开中断窗），
//! 内侧只允许 `RANK_DRIVER_TABLE(45)`；不新增 rank，登记见 `lock-order.md`。
#![forbid(unsafe_code)]

pub mod gpu_proto;
pub mod gpu_res;
mod transport;
pub mod cursor;

pub use gpu_proto::{PMode, Rect};
pub use gpu_res::{
    ensure_primary, flush_rect, present_rect_with, release_primary, set_scanout_full, write_rect_with, PrimaryInfo,
    create_resource, release_resource, resource_info, resource_flush, resource_count, ResourceHandle, ResourceInfo,
    ResourceState, ResourceStats, MAX_GPU_RESOURCES, quarantine_resource, release_quarantined,
};
pub use cursor::CursorStats;
use crate::driver::virtio::MOD_VIRTIO;

pub fn proto_selftest() -> bool {
    gpu_proto::selftest()
}

use crate::driver::virtio::VirtioError;
use crate::driver::{DriverCtx, DriverError, DmaHandle};
use crate::mm::{ModuleId, PAGE};
use crate::once::Once;
use crate::sync::OpenSpinLock;
use core::sync::atomic::{AtomicBool, Ordering};
use transport::{Link, Queue};

/// 显示模式上限：1280×800 是 QEMU 设备自报的固定模式；超出这个尺寸的
/// `GET_DISPLAY_INFO` 结果按坏模式拒绝，不假装支持。
pub const SCREEN_MAX_W: u32 = 1280;
pub const SCREEN_MAX_H: u32 = 800;
/// 主扫描资源 backing：4 MiB = 1024 页（页数必须 2 的幂，ADR-904）。
pub const BACKING_BYTES: usize = 1024 * PAGE;
pub const BACKING_PAGES: usize = 1024;
pub const RES_PRIMARY: u32 = 1;
pub const RES_CURSOR: u32 = 2;
pub const CURSOR_DIM: u32 = 64;
pub const CURSOR_BYTES: usize = (CURSOR_DIM * CURSOR_DIM * 4) as usize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuError {
    NoDevice,
    NoCommonCap,
    NoNotifyCap,
    BadBar(u8),
    StructBeyondBar { cap: u8, off: u32, len: u32, size: u64 },
    Ctx(DriverError),
    Virtio(VirtioError),
    StatusStuck(u8),
    NotEnoughQueues(u16),
    NoVersion1 { df0: u32, df1: u32 },
    DeviceRefused(u32),
    BadQueue { qindex: u16, size: u16 },
    QueueEnableRefused(u16),
    QueueAddrMismatch { off: usize, want: u64, got: u64 },
    NotifyTooLarge,
    UsedTimeout,
    BadUsedId(u32),
    BadRespLen(u32),
    BadFence { want: u64, got: u64 },
    BadRespType(u32),
    NoDeviceCap,
    InvalidResource,
    StaleGeneration,
    ResourceStateInvalid,
    ResourceTableFull,
    BadCommand,
    DeviceResp(u32),
    BadMode { w: u32, h: u32 },
    ModeTooLarge { w: u32, h: u32 },
    InitFailed,
    NotReady,
    Busy,
}

/// 初始化后不变的设备信息快照（日志与判据都从这里取）。
#[derive(Clone, Copy)]
pub struct GpuInfo {
    pub vendor: u16,
    pub device: u16,
    pub df0: u32,
    pub df1: u32,
    pub num_queues: u16,
    pub q0_max: u16,
    pub q1_max: u16,
    pub q0_size: u16,
    pub q1_size: u16,
    pub q0_notify_off: u16,
    pub q1_notify_off: u16,
    pub status: u8,
    pub screen_w: u32,
    pub screen_h: u32,
    pub mode_x: u32,
    pub mode_y: u32,
    pub mode_flags: u32,
    pub enabled_modes: u32,
    pub pmodes: [PMode; gpu_proto::MAX_PMODES],
    pub backing_pages: u32,
    pub backing_len: u32,
}

struct PrimaryRes {
    #[allow(dead_code)]
    dma: DmaHandle,
    bus: u64,
    w: u32,
    h: u32,
    stride: u32,
}

impl core::clone::Clone for PrimaryRes {
    fn clone(&self) -> Self { *self }
}
impl core::marker::Copy for PrimaryRes {}

struct State {
    ctrl_q: Queue,
    cursor_q: Queue,
    primary: Option<PrimaryRes>,
    cursor: Option<cursor::CursorRes>,
    cursor_visible: bool,
    resources: gpu_res::ResourceTable,
}

struct Core {
    ctx: DriverCtx,
    link: Link,
    cmd: DmaHandle,
    info: GpuInfo,
    state: OpenSpinLock<State>,
}

static CORE: Once<Core> = Once::new();
static TRIED: AtomicBool = AtomicBool::new(false);

impl From<DriverError> for GpuError {
    fn from(e: DriverError) -> Self {
        GpuError::Ctx(e)
    }
}

impl GpuError {
    pub fn name(&self) -> &'static str {
        match self {
            GpuError::NoDevice => "NoDevice",
            GpuError::NoCommonCap => "NoCommonCap",
            GpuError::NoNotifyCap => "NoNotifyCap",
            GpuError::BadBar(_) => "BadBar",
            GpuError::StructBeyondBar { .. } => "StructBeyondBar",
            GpuError::Ctx(_) => "Ctx",
            GpuError::Virtio(_) => "Virtio",
            GpuError::StatusStuck(_) => "StatusStuck",
            GpuError::NotEnoughQueues(_) => "NotEnoughQueues",
            GpuError::NoVersion1 { .. } => "NoVersion1",
            GpuError::DeviceRefused(_) => "DeviceRefused",
            GpuError::BadQueue { .. } => "BadQueue",
            GpuError::QueueEnableRefused(_) => "QueueEnableRefused",
            GpuError::QueueAddrMismatch { .. } => "QueueAddrMismatch",
            GpuError::NotifyTooLarge => "NotifyTooLarge",
            GpuError::UsedTimeout => "UsedTimeout",
            GpuError::BadUsedId(_) => "BadUsedId",
            GpuError::BadRespLen(_) => "BadRespLen",
            GpuError::BadFence { .. } => "BadFence",
            GpuError::BadRespType(_) => "BadRespType",
            GpuError::NoDeviceCap => "NoDeviceCap",
            GpuError::InvalidResource => "InvalidResource",
            GpuError::StaleGeneration => "StaleGeneration",
            GpuError::ResourceStateInvalid => "ResourceStateInvalid",
            GpuError::ResourceTableFull => "ResourceTableFull",
            GpuError::BadCommand => "BadCommand",
            GpuError::DeviceResp(_) => "DeviceResp",
            GpuError::BadMode { .. } => "BadMode",
            GpuError::ModeTooLarge { .. } => "ModeTooLarge",
            GpuError::InitFailed => "InitFailed",
            GpuError::NotReady => "NotReady",
            GpuError::Busy => "Busy",
        }
    }
}

/// 初始化（幂等）。第一次失败后不再重试，返回 `InitFailed`，避免反复探测坏设备。
pub fn init() -> Result<GpuInfo, GpuError> {
    if let Some(c) = CORE.get() {
        return Ok(c.info);
    }
    if TRIED.swap(true, Ordering::SeqCst) {
        return Err(GpuError::InitFailed);
    }
    match probe_and_init() {
        Ok(info) => Ok(info),
        Err(e) => {
            crate::log_info!("virtio-gpu(init): fail {} {:?}", e.name(), e);
            Err(e)
        }
    }
}

pub fn is_ready() -> bool {
    CORE.is_ready()
}

pub fn info() -> Option<GpuInfo> {
    CORE.get().map(|c| c.info)
}

pub fn read_status() -> Option<u8> {
    let c = CORE.get()?;
    c.ctx.read8(c.link.common, c.link.common_off as usize + crate::driver::virtio::CC_STATUS).ok()
}

fn probe_and_init() -> Result<GpuInfo, GpuError> {
    let dev = transport::find_gpu()?;
    let ctx = DriverCtx::for_device(MOD_VIRTIO, dev);
    let (link, ctrl_q, cursor_q, cmd) = transport::start(&ctx, &dev)?;
    // GET_DISPLAY_INFO：响应 408 字节放栈上，明确小于 2 KiB 的 LARGE_MAX 量级。
    let mut req = [0u8; gpu_proto::SMALL_REQ];
    let req_len = gpu_proto::get_display_info(&mut req).ok_or(GpuError::BadCommand)?;
    let mut resp = [0u8; gpu_proto::DISPLAY_INFO_BYTES];
    let mut q = ctrl_q;
    let ty = transport::control_cmd(&ctx, &link, cmd, &mut q, &req[..req_len], &mut resp)?;
    if ty != gpu_proto::RESP_OK_DISPLAY_INFO {
        return Err(GpuError::DeviceResp(ty));
    }
    let (pmodes, _) = gpu_proto::parse_display_info(&resp).ok_or(GpuError::BadRespLen(ty))?;
    let mut enabled = 0u32;
    let mut mode: Option<PMode> = None;
    for m in pmodes.iter() {
        if !m.enabled || m.w == 0 || m.h == 0 {
            continue;
        }
        enabled += 1;
        if m.w > SCREEN_MAX_W || m.h > SCREEN_MAX_H {
            return Err(GpuError::ModeTooLarge { w: m.w, h: m.h });
        }
        if mode.is_none() {
            mode = Some(*m);
        }
    }
    let m = mode.ok_or(GpuError::BadMode { w: 0, h: 0 })?;
    if u64::from(m.w) * u64::from(m.h) * 4 > BACKING_BYTES as u64 {
        return Err(GpuError::ModeTooLarge { w: m.w, h: m.h });
    }
    // G2：主动查询 capset 与 EDID。设备不支持时只记录不拦启动。
    {
        let mut opt_req = [0u8; gpu_proto::SMALL_REQ];
        let mut opt_resp = [0u8; gpu_proto::RESP_LIMIT];
        let n = gpu_proto::get_capset_info(&mut opt_req, 0).ok_or(GpuError::BadCommand)?;
        match transport::control_cmd(&ctx, &link, cmd, &mut q, &opt_req[..n], &mut opt_resp) {
            Ok(gpu_proto::RESP_OK_CAPSET_INFO) => {
                let id = gpu_proto::get_u32(&opt_resp, 24).unwrap_or(0);
                let max_ver = gpu_proto::get_u32(&opt_resp, 28).unwrap_or(0);
                let max_size = gpu_proto::get_u32(&opt_resp, 32).unwrap_or(0);
                let n = gpu_proto::get_capset(&mut opt_req, id, max_ver).ok_or(GpuError::BadCommand)?;
                let rty = transport::control_cmd(&ctx, &link, cmd, &mut q, &opt_req[..n], &mut opt_resp);
                crate::log_info!(
                    "virtio-gpu(capset): index=0 id={} max_ver={} max_size={} get={} ⇒ true",
                    id, max_ver, max_size,
                    match rty { Ok(t) => gpu_proto::resp_name(t), Err(e) => e.name() }
                );
            }
            Ok(other) => crate::log_info!("virtio-gpu(capset): index=0 resp={} ⇒ absent", gpu_proto::resp_name(other)),
            Err(e) => crate::log_info!("virtio-gpu(capset): index=0 err={} ⇒ absent", e.name()),
        }
        let n = gpu_proto::get_edid(&mut opt_req, 0).ok_or(GpuError::BadCommand)?;
        match transport::control_cmd(&ctx, &link, cmd, &mut q, &opt_req[..n], &mut opt_resp) {
            Ok(gpu_proto::RESP_OK_EDID) => {
                let size = gpu_proto::get_u32(&opt_resp, 24).unwrap_or(0);
                let head = gpu_proto::get_u32(&opt_resp, 32).unwrap_or(0);
                crate::log_info!("virtio-gpu(edid): scanout=0 size={} head={:#x} ⇒ true", size, head);
            }
            Ok(other) => crate::log_info!("virtio-gpu(edid): scanout=0 resp={} ⇒ absent", gpu_proto::resp_name(other)),
            Err(e) => crate::log_info!("virtio-gpu(edid): scanout=0 err={} ⇒ absent", e.name()),
        }
    }
    let info = GpuInfo {
        vendor: link.vendor,
        device: link.device,
        df0: link.df0,
        df1: link.df1,
        num_queues: link.num_queues,
        q0_max: link.q0_max,
        q1_max: link.q1_max,
        q0_size: q.qsize,
        q1_size: cursor_q.qsize,
        q0_notify_off: q.notify_off,
        q1_notify_off: cursor_q.notify_off,
        status: link.status,
        screen_w: m.w,
        screen_h: m.h,
        mode_x: m.x,
        mode_y: m.y,
        mode_flags: m.flags,
        enabled_modes: enabled,
        pmodes,
        backing_pages: BACKING_PAGES as u32,
        backing_len: BACKING_BYTES as u32,
    };
    let core = Core {
        ctx,
        link,
        cmd,
        info,
        state: OpenSpinLock::new(crate::sync::RANK_GROW, State {
            ctrl_q: q, cursor_q, primary: None, cursor: None, cursor_visible: false,
            resources: gpu_res::ResourceTable::new(),
        }),
    };
    CORE.init(core).map_err(|_| GpuError::Busy)?;
    Ok(info)
}

impl Core {
    fn nodata(&self, st: &mut State, req: &[u8]) -> Result<(), GpuError> {
        let mut resp = [0u8; gpu_proto::HDR_BYTES];
        let ty = transport::control_cmd(&self.ctx, &self.link, self.cmd, &mut st.ctrl_q, req, &mut resp)?;
        if ty == gpu_proto::RESP_OK_NODATA {
            Ok(())
        } else {
            Err(GpuError::DeviceResp(ty))
        }
    }
}

/// 发送一条 `RESP_OK_NODATA` 命令（测试/调试用底层入口，调用方自己拼合法请求）。
pub fn send_nodata(req: &[u8]) -> Result<(), GpuError> {
    let c = CORE.get().ok_or(GpuError::NotReady)?;
    let mut st = c.state.lock();
    c.nodata(st.get(), req)
}

/// 直接发任意控制队列请求，返回响应类型（负样本用）。
pub fn send_raw(req: &[u8], resp: &mut [u8]) -> Result<u32, GpuError> {
    let c = CORE.get().ok_or(GpuError::NotReady)?;
    let mut st = c.state.lock();
    transport::control_cmd(&c.ctx, &c.link, c.cmd, &mut st.get().ctrl_q, req, resp)
}

/// 读设备配置空间事件位（events_read）。
pub fn events_read() -> Result<u32, GpuError> {
    let c = CORE.get().ok_or(GpuError::NotReady)?;
    transport::events_read(&c.ctx, &c.link)
}

/// 确认并清除设备事件位（events_clear）。
pub fn events_clear(mask: u32) -> Result<(), GpuError> {
    let c = CORE.get().ok_or(GpuError::NotReady)?;
    transport::events_clear(&c.ctx, &c.link, mask)
}

pub fn module_owner() -> ModuleId {
    MOD_VIRTIO
}