//! P2 双客户软件试点。运行 `cargo run -p aui-host --example two_clients`。
//! 追加 `-- --budget` 仅打印独立双窗服务的静态容量估算，跳过回放。
//! 两路不可变测试图使用真实合成、路由和提交接口。映射计数是按内核上限
//! 计算的宿主模型，不创建进程、页表或真实设备映射。

#![forbid(unsafe_code)]

use aui_compositor::{Compositor, Surface, MAX_WINDOWS};
use aui_core::{Point, Px, Rect};
use aui_host::RecordingPresenter;
use aui_input::{Route, Router};
use aui_render::MemoryTarget;

const W: u16 = 240;
const H: u16 = 320;
const SCREEN: (u16, u16) = (520, 400);
const BG: u32 = 0x172330ff;
const RED: u32 = 0xce343aff;
const GOLD: u32 = 0xeebe42ff;
const BLUE: u32 = 0x113fd7ff;
const GREEN: u32 = 0x11954aff;
const LEN: usize = W as usize * H as usize;
// Compositor::commit 持有静态借用。用只读帧交替提交，不泄漏 Box，也不改写在用像素。
static FRAMES: [[[u32; LEN]; 2]; 2] = [[[RED; LEN], [GOLD; LEN]], [[BLUE; LEN], [GREEN; LEN]]];

fn window(x: u16, y: u16) -> Rect {
    Rect {
        origin: Point { x: Px(x), y: Px(y) },
        w: Px(W),
        h: Px(H),
    }
}

// kernel/src/memory/mm.rs 的 MAX_AS_MAP_PAGES 与 kernel/src/sched/mod.rs 的 MAX_OWNED。
// 每侧只统计模拟 AsMap 项，调用者可在初始值中扣除其他占用。
const MAP_PAGES: usize = 16;
const MAX_OWNED: usize = 48;

fn footprint(w: u16, h: u16) -> (usize, usize) {
    let pages = (usize::from(w) * usize::from(h) * 4).div_ceil(4096);
    (pages, pages.div_ceil(MAP_PAGES))
}

// 对应 surface_pair/clients.rs::launch 和 release/duo.rs 的三进程布局。
// 每个进程有代码、栈、启动信息各一页。两客户各两槽，服务映射四个只读槽
// 和一个可写目标。源页在 Job 中按两个映射计费，在物理表面中只分配一次。
fn report_budget() {
    const STARTUP: usize = 3;
    const CLIENTS: usize = 2;
    const SLOTS: usize = 2;
    const VIEWS: usize = CLIENTS * SLOTS + 1;

    println!("Static estimates only. Two clients, two slots each, one same-size output.");
    println!("Each process includes {STARTUP} startup pages. The service total includes output.");
    println!("Each task has {MAX_OWNED} owned slots including existing resources.");
    println!("Check spare slots on both parent and child. Job counts shared mappings twice.");
    println!("Current chunked mapping uses a fixed {W}x{H} program and address layout.");
    println!("Proposed aggregate mapping needs one owner per full view.");
    println!("Proposed windowed mapping unmaps before remapping at most {MAP_PAGES} pages per view.");

    for (w, h) in [(W, H), (640, 480), (1280, 800)] {
        let (pages, blocks) = footprint(w, h);
        // 旧内核合成路径每窗有快照和暂存两块 KBuf，容量分别向上取 2 的幂。
        // 独立服务没有这笔分配，单列供比较，不并入 Job 或表面物理页。
        let snapshots = CLIENTS * 2 * pages.next_power_of_two();
        println!(
            "\n{w}x{h}  pages/surface={pages}  blocks/surface={blocks}  physical surface pages={}",
            VIEWS * pages
        );
        println!("Optional kernel snapshot and staging pages outside Job={snapshots}");
        println!("scheme      each client      service        output      Job   owned limit");
        println!("            pages/items   pages/items   pages/items   pages");
        for (scheme, mapped, items) in [
            ("chunked", pages, blocks),
            ("aggregate", pages, 1),
            ("windowed", pages.min(MAP_PAGES), 1),
        ] {
            let client_pages = STARTUP + SLOTS * mapped;
            let client_items = STARTUP + SLOTS * items;
            let service_pages = STARTUP + VIEWS * mapped;
            let service_items = STARTUP + VIEWS * items;
            let job = CLIENTS * client_pages + service_pages;
            let limit = if items > MAX_OWNED {
                "one surface exceeds limit"
            } else if client_items > MAX_OWNED {
                "client and service exceed limit"
            } else if service_items > MAX_OWNED {
                "service exceeds limit"
            } else {
                "check existing usage"
            };
            println!(
                "{scheme:<10} {client_pages:>6}/{client_items:<6} {service_pages:>6}/{service_items:<6} {mapped:>6}/{items:<6} {job:>6}   {limit}"
            );
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Budget {
    clients: [usize; 2],
    service: usize,
}

impl Budget {
    // 先暂存两侧的增量。即使第二块缓冲中途超限，调用方的占用也保持原状。
    fn reserve(&mut self, owner: usize, count: usize) -> Result<(), &'static str> {
        let mut next = *self;
        let client = next.clients.get_mut(owner).ok_or("unknown client")?;
        for _ in 0..count {
            if *client >= MAX_OWNED {
                return Err("client exhausted");
            }
            *client += 1;
            if next.service >= MAX_OWNED {
                return Err("service exhausted");
            }
            next.service += 1;
        }
        *self = next;
        Ok(())
    }
}

// 窗口句柄区分重连，序号区分同一缓冲在同一会话内的多次提交。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    handle: u64,
    sequence: u64,
    slot: usize,
}

struct Client {
    owner: usize,
    handle: u64,
    sequence: u64,
    outstanding: [Option<Ticket>; 2],
    queued: Option<Ticket>,
    visible: Option<Ticket>,
}

impl Client {
    fn open(
        comp: &mut Compositor,
        budget: &mut Budget,
        owner: usize,
        at: Rect,
    ) -> Result<Self, &'static str> {
        let mut next = *budget;
        next.reserve(owner, 2 * footprint(W, H).1)?;
        let id = comp.add_window(at).ok_or("window limit")?;
        let handle = comp.handle(id).ok_or("missing handle")?;
        let mut client = Self {
            owner,
            handle,
            sequence: 0,
            outstanding: [None; 2],
            queued: None,
            visible: None,
        };
        if let Err(e) = client.submit(comp, id) {
            assert!(comp.close_window(id));
            return Err(e);
        }
        *budget = next;
        Ok(client)
    }

    fn id(&self, comp: &Compositor) -> Result<usize, &'static str> {
        comp.find(self.handle).ok_or("closed")
    }

    fn submit(&mut self, comp: &mut Compositor, id: usize) -> Result<(), &'static str> {
        if comp.handle(id) != Some(self.handle) {
            return Err("stale window");
        }
        let slot = self.visible.map_or(0, |t| 1 - t.slot);
        if self.queued.is_some() || self.outstanding[slot].is_some() {
            return Err("waiting for release");
        }
        // 耗尽时不能先覆盖合成器的帧，也不能回绕到已用序号。
        let sequence = self.sequence.checked_add(1).ok_or("sequence exhausted")?;
        let frame = Surface {
            pixels: &FRAMES[self.owner][slot],
            stride: usize::from(W),
            opaque: true,
        };
        if !comp.commit(id, frame) {
            return Err("invalid surface");
        }
        self.sequence = sequence;
        let t = Ticket {
            handle: self.handle,
            sequence,
            slot,
        };
        self.outstanding[slot] = Some(t);
        self.queued = Some(t);
        Ok(())
    }

    fn release(&mut self, t: Ticket) -> bool {
        if Some(t) == self.visible
            || Some(t) == self.queued
            || self.outstanding.get(t.slot) != Some(&Some(t))
        {
            return false;
        }
        self.outstanding[t.slot] = None;
        true
    }

    fn close(self, comp: &mut Compositor, budget: &mut Budget) -> Result<(), &'static str> {
        assert!(comp.close_window(self.id(comp)?));
        assert_eq!(comp.find(self.handle), None);
        let maps = 2 * footprint(W, H).1;
        budget.clients[self.owner] -= maps;
        budget.service -= maps;
        Ok(())
    }
}

// 失败后目标像素、提交矩形、参与本批次的票据一起冻结。重试期间仍允许
// 客户提交下一帧或关闭重连，旧批次的成功回执不能确认这些新帧。
#[derive(Default)]
struct Output {
    presenter: RecordingPresenter,
    pending: [Option<Ticket>; 2],
}

impl Output {
    fn present(
        &mut self,
        comp: &mut Compositor,
        target: &mut MemoryTarget<'_>,
        clients: &mut [&mut Client],
    ) -> Option<[Option<Ticket>; 2]> {
        if comp.pending_present().is_empty() {
            assert!(comp.composite(target).damage_consumed > 0);
            assert!(!comp.pending_present().is_empty());
            for client in clients.iter() {
                self.pending[client.owner] = client.queued;
            }
        }
        if !comp.present(&mut self.presenter).ok {
            return None;
        }
        assert!(comp.pending_present().is_empty());
        let mut retired = [None; 2];
        for client in clients {
            if let Some(t) = self.pending[client.owner] {
                if client.queued == Some(t) {
                    client.queued = None;
                    retired[client.owner] = client.visible.replace(t);
                }
            }
        }
        self.pending = [None; 2];
        Some(retired)
    }
}

// 独立地按测试脚本给出的层顺序计算全屏参考像素，不借用合成器的窗口表或裁剪算法。
fn check_frame(target: &MemoryTarget<'_>, layers: &[(Rect, u32)]) {
    for y in 0..SCREEN.1 {
        for x in 0..SCREEN.0 {
            let mut expected = BG;
            for &(r, color) in layers {
                if (r.origin.x.0..r.origin.x.0 + r.w.0).contains(&x)
                    && (r.origin.y.0..r.origin.y.0 + r.h.0).contains(&y)
                {
                    expected = color;
                }
            }
            assert_eq!(target.pixel(x, y), Some(expected), "pixel ({x},{y})");
        }
    }
}

fn capacity() {
    let (pages, maps) = footprint(W, H);
    assert_eq!((pages, maps), (75, 5));
    let large = footprint(1280, 800);
    assert_eq!(large, (1000, 63));
    let mut empty = Budget::default();
    assert_eq!(empty.reserve(2, maps), Err("unknown client"));
    assert_eq!(empty.reserve(0, large.1), Err("client exhausted"));
    assert_eq!(empty, Budget::default());
    let baseline = Budget {
        service: 32,
        ..Budget::default()
    };
    let mut limited = baseline;
    assert!(limited.reserve(0, 2 * maps).is_ok());
    let before = limited;
    assert_eq!(limited.reserve(1, 2 * maps), Err("service exhausted"));
    assert_eq!(limited, before);
    println!("model: 240x320 pages={pages} maps={maps}; 1280x800 pages={} maps={} rejected at slot {}; service rollback={limited:?}", large.0, large.1, MAX_OWNED + 1);
}

fn replay() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let mut router = Router::new();
    let mut output = Output::default();
    let mut pixels = vec![BG; usize::from(SCREEN.0) * usize::from(SCREEN.1)];
    let mut dst = MemoryTarget::new(&mut pixels, SCREEN.0, SCREEN.1, usize::from(SCREEN.0));
    let mut budget = Budget::default();
    let left = window(20, 20);
    let right = window(160, 50);
    let moved = window(260, 10);
    let mut a = Client::open(&mut comp, &mut budget, 0, left)?;
    let mut b = Client::open(&mut comp, &mut budget, 1, right)?;
    assert_eq!(
        budget,
        Budget {
            clients: [10, 10],
            service: 20
        }
    );
    println!(
        "model: two double-buffered clients {budget:?}; retained fixture bytes={}",
        size_of_val(&FRAMES)
    );
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None; 2])
    );
    check_frame(&dst, &[(left, RED), (right, BLUE)]);
    let old_a = a.visible.ok_or("A not visible")?;
    let old_b = b.visible.ok_or("B not visible")?;
    assert!(!a.release(old_b));
    assert!(!b.release(old_b));

    // A 停更，B 提交。注入一次后端失败，失败后不放行任何缓冲。
    let id = b.id(&comp)?;
    b.submit(&mut comp, id)?;
    output.presenter.fail_next = true;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        None
    );
    assert_eq!(b.submit(&mut comp, id), Err("waiting for release"));
    assert!(!b.release(old_b));
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None, Some(old_b)])
    );
    assert_eq!(b.submit(&mut comp, id), Err("waiting for release"));
    assert!(b.release(old_b));
    assert!(!b.release(old_b));
    check_frame(&dst, &[(left, RED), (right, GREEN)]);
    b.submit(&mut comp, id)?;
    assert!(!b.release(old_b));
    let retired = output
        .present(&mut comp, &mut dst, &mut [&mut a, &mut b])
        .ok_or("no ack")?;
    check_frame(&dst, &[(left, RED), (right, BLUE)]);
    assert_eq!(retired[0], None);
    assert_eq!(a.visible, Some(old_a));
    let retired_b = retired[1].ok_or("no retired B")?;
    assert!(b.release(retired_b));

    // Router 保存稳定句柄，raise 后重新查瞬时下标。抓取时移出 A 仍送回 A。
    let hit = |c: &Compositor, x, y| {
        c.hit_test(Point { x: Px(x), y: Px(y) })
            .and_then(|i| c.handle(i))
            .map(|h| h as usize)
    };
    let b_key = Some(b.handle as usize);
    router.set_focus(b_key);
    assert_eq!(router.on_key().id(), b_key);
    let down = router.on_button(hit(&comp, 30, 30), true);
    assert_eq!(down, Route::To(a.handle as usize));
    router.set_focus(down.id());
    assert!(comp.raise(a.id(&comp)?));
    assert_eq!(router.on_key(), down);
    // 原下标已对应到 A。旧请求必须被拒绝，不能把 B 的像素画到 A 上。
    assert_ne!(id, b.id(&comp)?);
    assert_eq!(b.submit(&mut comp, id), Err("stale window"));
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None; 2])
    );
    check_frame(&dst, &[(right, BLUE), (left, RED)]);
    let over_b = hit(&comp, 300, 90);
    assert_eq!(over_b, b_key);
    assert_eq!(router.on_pointer_move(over_b), down);
    assert!(comp.move_window(a.id(&comp)?, moved));
    assert_eq!(router.on_button(hit(&comp, 300, 90), false), down);
    assert_eq!(router.pointer_grab(), None);
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None; 2])
    );
    check_frame(&dst, &[(right, BLUE), (moved, RED)]);
    router.set_focus(b_key);
    a.close(&mut comp, &mut budget)?;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut b]),
        Some([None; 2])
    );
    check_frame(&dst, &[(right, BLUE)]);
    router.set_focus(None);
    b.close(&mut comp, &mut budget)?;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut []),
        Some([None; 2])
    );
    check_frame(&dst, &[]);
    assert_eq!(budget, Budget::default());

    // 重连时旧客户的首帧与新客户序号相同，只有句柄不同。重复次数超过窗口容量。
    for _ in 0..=MAX_WINDOWS {
        let mut fresh = Client::open(&mut comp, &mut budget, 1, right)?;
        assert_ne!(fresh.handle, old_b.handle);
        assert!(!fresh.release(old_b));
        assert_eq!(fresh.outstanding[0], fresh.queued);
        fresh.close(&mut comp, &mut budget)?;
        assert_eq!(budget, Budget::default());
    }
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut []),
        Some([None; 2])
    );
    check_frame(&dst, &[]);
    let presenter = output.presenter;
    println!(
        "host: attempts={} accepted_rects={} reconnects={} final={budget:?}",
        presenter.calls,
        presenter.rects.len(),
        MAX_WINDOWS + 1
    );
    Ok(())
}

fn main() -> Result<(), &'static str> {
    let mut args = std::env::args_os().skip(1);
    if let Some(arg) = args.next() {
        if arg != "--budget" || args.next().is_some() {
            return Err("usage: two_clients [--budget]");
        }
        report_budget();
        return Ok(());
    }
    capacity();
    replay()
}

#[test]
fn mapping_budget_rolls_back() {
    capacity();
}

#[test]
fn two_clients_replay() -> Result<(), &'static str> {
    replay()
}

#[test]
fn exhausted_sequence_does_not_replace_the_frame() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let mut budget = Budget::default();
    let mut client = Client::open(&mut comp, &mut budget, 0, window(0, 0))?;
    let id = client.id(&comp)?;
    let mut pixels = vec![BG; LEN];
    let mut dst = MemoryTarget::new(&mut pixels, W, H, usize::from(W));
    let mut output = Output::default();
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut client]),
        Some([None; 2])
    );
    client.sequence = u64::MAX;
    assert_eq!(client.submit(&mut comp, id), Err("sequence exhausted"));
    assert_eq!(comp.preview(id).map(|s| s.pixels[0]), Ok(RED));
    assert!(comp.damage().is_empty());
    assert_eq!(client.queued, None);
    assert_eq!(client.outstanding, [client.visible, None]);
    client.close(&mut comp, &mut budget)?;
    assert_eq!(budget, Budget::default());
    Ok(())
}

#[test]
fn retry_cannot_confirm_a_reconnected_client() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let mut budget = Budget::default();
    let mut output = Output::default();
    let mut pixels = vec![BG; LEN];
    let mut dst = MemoryTarget::new(&mut pixels, W, H, usize::from(W));
    let mut old = Client::open(&mut comp, &mut budget, 0, window(0, 0))?;
    let ticket = old.queued.ok_or("missing first frame")?;
    let old_id = old.id(&comp)?;
    let mut at = aui_compositor::AltTab::new();
    let mut live = [0; MAX_WINDOWS];
    let mut handles = [0; MAX_WINDOWS];
    let n = comp.live_windows(&mut live);
    let n = aui_host::snapshot_alttab(&comp, &live[..n], &mut handles);
    assert_eq!(&handles[..n], &[ticket.handle]);
    at.open(n);
    output.presenter.fail_next = true;
    assert_eq!(output.present(&mut comp, &mut dst, &mut [&mut old]), None);
    assert_eq!(output.pending[0], Some(ticket));
    old.close(&mut comp, &mut budget)?;
    let mut new = Client::open(&mut comp, &mut budget, 0, window(0, 0))?;
    let first = new.queued.ok_or("missing replacement")?;
    assert_ne!(first.handle, ticket.handle);
    assert_eq!(new.id(&comp)?, old_id);
    assert_eq!(comp.find(ticket.handle), None);
    assert_eq!((first.sequence, first.slot), (ticket.sequence, ticket.slot));
    assert_eq!(
        aui_host::finish_alttab_handles(&mut comp, &mut at, &handles[..n]),
        aui_host::AltTabOutcome::Gone
    );
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut new]),
        Some([None; 2])
    );
    assert_eq!(new.queued, Some(first));
    assert_eq!(new.visible, None);
    assert!(!new.release(ticket));
    assert!(!comp.damage().is_empty());
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut new]),
        Some([None; 2])
    );
    assert_eq!(new.visible, Some(first));
    assert_eq!(new.queued, None);
    new.close(&mut comp, &mut budget)?;
    assert_eq!(budget, Budget::default());
    Ok(())
}

#[test]
fn delayed_release_cannot_free_a_reused_slot() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let mut budget = Budget::default();
    let mut output = Output::default();
    let mut pixels = vec![BG; usize::from(SCREEN.0) * usize::from(SCREEN.1)];
    let mut dst = MemoryTarget::new(&mut pixels, SCREEN.0, SCREEN.1, usize::from(SCREEN.0));
    let left = window(20, 20);
    let right = window(160, 50);
    let mut show = |c: &mut Compositor, a: &mut Client, b: &mut Client, ca, cb| {
        let retired = output.present(c, &mut dst, &mut [a, b]).expect("present");
        check_frame(&dst, &[(right, cb), (left, ca)]);
        retired
    };
    let mut b = Client::open(&mut comp, &mut budget, 1, right)?;
    let b_only = budget;

    // 让旧 A 的首帧真正被替换，暂扣服务发出的释放回执，直到新 A 也在等待释放。
    let mut old = Client::open(&mut comp, &mut budget, 0, left)?;
    let both = budget;
    let id = old.id(&comp)?;
    assert_eq!(show(&mut comp, &mut old, &mut b, RED, BLUE), [None; 2]);
    old.submit(&mut comp, id)?;
    let [Some(late), None] = show(&mut comp, &mut old, &mut b, GOLD, BLUE) else {
        return Err("missing old A release");
    };
    old.close(&mut comp, &mut budget)?;
    assert_eq!(budget, b_only);
    let mut a = Client::open(&mut comp, &mut budget, 0, left)?;
    assert_eq!(budget, both);
    assert_eq!(a.id(&comp)?, id);
    assert_eq!(show(&mut comp, &mut a, &mut b, RED, BLUE), [None; 2]);
    a.submit(&mut comp, id)?;
    let [Some(first), None] = show(&mut comp, &mut a, &mut b, GOLD, BLUE) else {
        return Err("missing new A release");
    };
    assert_eq!((first.sequence, first.slot), (1, 0));
    assert_ne!(late.handle, first.handle);
    assert_eq!((late.sequence, late.slot), (first.sequence, first.slot));
    assert!(!a.release(late), "old handle freed new A's slot");
    assert_eq!(a.outstanding, [Some(first), a.visible]);
    assert_eq!(a.submit(&mut comp, id), Err("waiting for release"));

    // B 的回执先到，B 可以继续。A 只接受自己的回执一次。
    let bid = b.id(&comp)?;
    b.submit(&mut comp, bid)?;
    let [None, Some(other)] = show(&mut comp, &mut a, &mut b, GOLD, GREEN) else {
        return Err("missing B release");
    };
    assert!(!a.release(other));
    assert!(b.release(other));
    assert_eq!(a.submit(&mut comp, id), Err("waiting for release"));
    assert!(a.release(first));
    assert!(!a.release(first));
    a.submit(&mut comp, id)?;
    let [Some(second), None] = show(&mut comp, &mut a, &mut b, RED, GREEN) else {
        return Err("missing second release");
    };
    assert!(a.release(second));
    a.submit(&mut comp, id)?;
    let [Some(third), None] = show(&mut comp, &mut a, &mut b, GOLD, GREEN) else {
        return Err("missing third release");
    };
    assert_eq!(
        third,
        Ticket {
            sequence: 3,
            ..first
        }
    );
    assert!(!a.release(first), "old sequence freed a reused slot");
    assert_eq!(a.submit(&mut comp, id), Err("waiting for release"));
    assert!(a.release(third));
    a.submit(&mut comp, id)?;
    assert!(show(&mut comp, &mut a, &mut b, RED, GREEN)[0].is_some());
    a.close(&mut comp, &mut budget)?;
    assert_eq!(budget, b_only);
    b.close(&mut comp, &mut budget)?;
    assert_eq!(budget, Budget::default());
    Ok(())
}

#[test]
fn retry_leaves_later_submission_for_the_next_frame() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let mut budget = Budget::default();
    let mut output = Output::default();
    let mut pixels = vec![BG; LEN * 2];
    let mut dst = MemoryTarget::new(&mut pixels, W * 2, H, 2 * usize::from(W));
    let mut a = Client::open(&mut comp, &mut budget, 0, window(0, 0))?;
    let mut b = Client::open(&mut comp, &mut budget, 1, window(W, 0))?;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None; 2])
    );
    let old_a = a.visible.ok_or("no A")?;
    let old_b = b.visible.ok_or("no B")?;
    let id = a.id(&comp)?;
    a.submit(&mut comp, id)?;
    output.presenter.fail_next = true;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        None
    );
    let id = b.id(&comp)?;
    b.submit(&mut comp, id)?;
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([Some(old_a), None])
    );
    assert!(a.release(old_a));
    assert!(!b.release(old_b));
    assert_eq!(dst.pixel(0, 0), Some(GOLD));
    assert_eq!(dst.pixel(W, 0), Some(BLUE));
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a, &mut b]),
        Some([None, Some(old_b)])
    );
    assert_eq!(dst.pixel(W, 0), Some(GREEN));
    assert!(b.release(old_b));
    a.close(&mut comp, &mut budget)?;
    b.close(&mut comp, &mut budget)?;
    assert_eq!(budget, Budget::default());
    Ok(())
}

#[test]
fn failed_open_rolls_back_without_displacing_live_windows() -> Result<(), &'static str> {
    let mut comp = Compositor::new(BG);
    let baseline = Budget {
        clients: [1, 2],
        service: 3,
    };
    let mut budget = baseline;
    let mut a = Client::open(&mut comp, &mut budget, 0, window(0, 0))?;
    let id = a.id(&comp)?;
    let mut bad = window(W, 0);
    bad.w = Px(W + 1);
    let before = budget;
    for _ in 0..=MAX_WINDOWS {
        assert_eq!(
            Client::open(&mut comp, &mut budget, 1, bad).err(),
            Some("invalid surface")
        );
        assert_eq!(budget, before);
        assert_eq!(comp.len(), 1);
        assert_eq!(a.id(&comp)?, id);
    }
    let mut limited = Budget {
        service: MAX_OWNED - 1,
        ..before
    };
    let saved = limited;
    assert_eq!(
        Client::open(&mut comp, &mut limited, 1, window(W, 0)).err(),
        Some("service exhausted")
    );
    assert_eq!(limited, saved);
    assert_eq!(comp.len(), 1);
    let mut other = Vec::new();
    while let Some(i) = comp.add_window(window(W, 0)) {
        other.push(i);
    }
    assert_eq!(other.len(), MAX_WINDOWS - 1);
    assert_eq!(
        Client::open(&mut comp, &mut budget, 1, window(W, 0)).err(),
        Some("window limit")
    );
    assert_eq!(budget, before);
    for i in other {
        assert!(comp.close_window(i));
    }
    let mut output = Output::default();
    let mut pixels = vec![BG; LEN];
    let mut dst = MemoryTarget::new(&mut pixels, W, H, usize::from(W));
    assert_eq!(
        output.present(&mut comp, &mut dst, &mut [&mut a]),
        Some([None; 2])
    );
    assert_eq!(dst.pixel(0, 0), Some(RED));
    a.close(&mut comp, &mut budget)?;
    assert_eq!(budget, baseline);
    assert!(comp.is_empty());
    Ok(())
}
