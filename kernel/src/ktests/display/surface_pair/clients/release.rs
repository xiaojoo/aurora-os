//! 双缓冲回执试验。服务由 ktest 扮演，两个客户在自己的 Ring 3 地址空间判断
//! 回执并写像素。这里的“确认”只表示服务已读完新帧，不代表设备已经显示。

use super::super::{unmapped, Blocks, Check, Image, LEFT, PAGE, PAGES};
use super::{check_frame, with_job, with_process, Attempt, Client, Grant, CODE, PIXELS, STACK};
use crate::arch::x86_64::apic;
use crate::capability::handle::{self, RIGHT_CREATE};
use crate::{mm, proc, sched, user};

#[cfg(feature = "aui-pair")]
mod composite;
#[cfg(feature = "aui-pair")]
pub(super) mod duo;
#[cfg(feature = "aui-pair-input")]
mod input;
#[cfg(feature = "aui-pair-input")]
pub(crate) use input::interactive;

const SPAN: u64 = PAGES as u64 * PAGE;
const CHARGE: u64 = 3 + 2 * PAGES as u64;
// 上方的固定镜像区只够一张表面，另一张放在代码页下方。
pub(super) const BACK: u64 = PIXELS - 0x50000;
const _: () = assert!(BACK >= mm::USER_VA_BASE && BACK + SPAN <= CODE && SPAN == 76800 * 4);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    connection: u64,
    sequence: u64,
    slot: u32,
    epoch: u32,
}

#[repr(u8)]
enum Op {
    Exit = 0,
    Draw = 1,
    Confirm = 2,
    Release = 3,
    #[cfg(feature = "aui-pair")]
    Rebind = 4,
}

// 与单缓冲 PAINTER 一样，位置无关，直接放入代码 VMO。控制区在栈页底部：
// +0/+1 请求和应答标记，+2 结果，+3 操作，+4 槽，+8 客户，+16 序号。
// +24 颜色或新服务代次，+28 票据服务代次，+32 本客户，+40/+48 未释放序号。
// +56 当前服务代次（旧回放固定为 0）。r9 最后提交，r10 最后确认。
// 两槽轮换，至多一帧排队。排队时另一槽要么为空，要么仍是当前帧，均不可释放。
#[rustfmt::skip]
pub(super) const PAINTER: &[u8] = &[
    0x48, 0x8d, 0xb7, 0, 0xf0, 0xff, 0xff, // lea rsi,[rdi-4096]
    0x4c, 0x8b, 0x46, 32,                  // mov r8,[rsi+32]
    0x45, 0x31, 0xc9, 0x45, 0x31, 0xd2,    // xor r9d,r9d / xor r10d,r10d
    0xf3, 0x90, 0x8a, 0x1e,                // poll: pause / mov bl,[rsi]
    0x3a, 0x5e, 1, 0x74, 0xf7,             // cmp bl,[rsi+1] / je poll
    0xc6, 0x46, 2, 0, 0x8a, 0x46, 3,       // result=0 / mov al,[rsi+3]
    0x84, 0xc0, 0x0f, 0x84, 0xa9, 0, 0, 0, // test al,al / jz exit
    0x3c, 1, 0x74, 0x60,                   // cmp al,1 / je draw
    0x4c, 0x39, 0x46, 8,                   // cmp [rsi+8],r8
    0x0f, 0x85, 0x93, 0, 0, 0,             // jne done
    0x8b, 0x56, 28, 0x39, 0x56, 56,        // mov edx,[rsi+28] / cmp [rsi+56],edx
    0x0f, 0x85, 0x87, 0, 0, 0,             // jne done
    0x3c, 4, 0x0f, 0x84, 0xa7, 0, 0, 0,    // cmp al,4 / je rebind
    0x8b, 0x56, 4,                         // mov edx,[rsi+4]
    0x83, 0xfa, 1, 0x77, 0x77,             // cmp edx,1 / ja done
    0x48, 0x8b, 0x4e, 16,                  // mov rcx,[rsi+16]
    0x48, 0x85, 0xc9, 0x74, 0x6e,          // test rcx,rcx / jz done
    0x48, 0x39, 0x4c, 0xd6, 40, 0x75, 0x67, // cmp [rsi+rdx*8+40],rcx / jne done
    0x3c, 2, 0x74, 0x17,                   // cmp al,2 / je confirm
    0x3c, 3, 0x75, 0x5f,                   // cmp al,3 / jne done
    0x4d, 0x39, 0xca, 0x75, 0x5a,          // cmp r10,r9 / jne done
    0x4c, 0x39, 0xd1, 0x74, 0x55,          // cmp rcx,r10 / je done
    0x31, 0xc9, 0x48, 0x89, 0x4c, 0xd6, 40, // xor ecx,ecx / mov [rsi+rdx*8+40],rcx
    0xeb, 0x48,                            // jmp ok
    0x4c, 0x39, 0xc9, 0x75, 0x47,          // confirm: cmp rcx,r9 / jne done
    0x4c, 0x39, 0xd1, 0x74, 0x42,          // cmp rcx,r10 / je done
    0x49, 0x89, 0xca, 0xeb, 0x39,          // mov r10,rcx / jmp ok
    0x4d, 0x39, 0xd1, 0x75, 0x38,          // draw: cmp r9,r10 / jne done
    0x44, 0x89, 0xca, 0x83, 0xe2, 1,       // mov edx,r9d / and edx,1
    0x48, 0x83, 0x7c, 0xd6, 40, 0,         // cmp qword [rsi+rdx*8+40],0
    0x75, 0x2a, 0x49, 0xff, 0xc1, 0x74, 45, // jne done / inc r9 / jz exit
    0x48, 0x8d, 0xbe, 0, 0x20, 0, 0,       // lea rdi,[rsi+8192]
    0x85, 0xd2, 0x74, 7,                   // test edx,edx / jz paint
    0x48, 0x81, 0xef, 0, 0, 5, 0,          // sub rdi,0x50000
    0x8b, 0x46, 24, 0xb9, 0, 0x2c, 1, 0,   // paint: mov eax,[rsi+24] / mov ecx,76800
    0xeb, 0x1a,                            // jmp marker
    0x4c, 0x89, 0x4c, 0xd6, 40,           // painted: mov [rsi+rdx*8+40],r9
    0xc6, 0x46, 2, 1,                      // ok: result=1
    0x88, 0x5e, 1,                         // done: mov [rsi+1],bl
    0xe9, 0x3f, 0xff, 0xff, 0xff,          // jmp poll
    0x31, 0xff, 0xb8, user::SYS_EXIT as u8, 0, 0, 0, 0xcd, 0x80, // exit(0)
    // 在行内加白线，能检出步长或源坐标偏差，不影响每页首尾哨兵。
    0xf3, 0xab,                            // marker: rep stosd
    0x48, 0x81, 0xef, 0x2c, 0xd2, 2, 0,    // sub rdi,(76800-127*240-101)*4
    0xb8, 0xff, 0xff, 0xff, 0,             // mov eax,0xffffff
    0xb9, 32, 0, 0, 0, 0xf3, 0xab,         // mov ecx,32 / rep stosd
    0xeb, 0xcf,                            // jmp painted
    // 只有父任务确认旧服务回收后才允许换代。比较旧代次，拒绝重复或倒退。
    0x39, 0x56, 24, 0x76, 0xd3,            // rebind: cmp [rsi+24],edx / jbe done
    0x8b, 0x56, 24, 0x89, 0x56, 56,        // mov edx,[rsi+24] / mov [rsi+56],edx
    0x45, 0x31, 0xc9, 0x45, 0x31, 0xd2,    // xor r9d,r9d / xor r10d,r10d
    0x4c, 0x89, 0x4e, 40,                  // mov [rsi+40],r9
    0x4c, 0x89, 0x4e, 48,                  // mov [rsi+48],r9
    0xeb, 0xb9,                            // jmp ok
];

impl Client {
    // 每个进程只开一窗。把进程世代也放入试验标识，不能只认复用的 pid。
    pub(super) fn connection(&self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.pid)
    }
}

// 回放在闭包内借用进程。交互窗口各自持有进程，可以按任意顺序关窗、回收。
type Window<'a> = Channel<&'a Client>;

struct Channel<C> {
    client: C,
    service: u16,
    base: u64,
    request: u8,
    current: Option<Ticket>,
    epoch: u32,
}

impl<C: core::borrow::Borrow<Client>> Channel<C> {
    fn send(&mut self, op: Op, ticket: Option<Ticket>, value: u32) -> Result<bool, &'static str> {
        let mut data = [0; 29];
        let exit = matches!(op, Op::Exit);
        data[0] = op as u8;
        if let Some(t) = ticket {
            data[1..5].copy_from_slice(&t.slot.to_le_bytes());
            data[5..13].copy_from_slice(&t.connection.to_le_bytes());
            data[13..21].copy_from_slice(&t.sequence.to_le_bytes());
            data[25..29].copy_from_slice(&t.epoch.to_le_bytes());
        }
        data[21..25].copy_from_slice(&value.to_le_bytes());
        // copy_to_user_in 逐字节写。全部参数就位后仅翻转一个字节，收到应答才发下一条。
        let slot = self.client.borrow().slot;
        self.request ^= 1;
        if user::copy_to_user_in(slot, STACK + 3, &data) != Ok(data.len())
            || user::copy_to_user_in(slot, STACK, &[self.request]) != Ok(1)
        {
            return Err("发送双缓冲请求");
        }
        let start = crate::tsc::now();
        let budget = crate::clock::window_cycles(200);
        while crate::tsc::now().wrapping_sub(start) < budget {
            apic::with_interrupts(sched::yield_now);
            if proc::proc_is_terminated(self.client.borrow().pid) {
                return if exit {
                    Ok(true)
                } else {
                    Err("双缓冲客户提前退出")
                };
            }
            let mut reply = [0; 2];
            if user::copy_from_user_in(slot, STACK + 1, &mut reply) != Ok(2) {
                return Err("读双缓冲应答");
            }
            if reply[0] == self.request {
                return match reply[1] {
                    0 => Ok(false),
                    1 => Ok(true),
                    _ => Err("无效双缓冲应答"),
                };
            }
        }
        Err("等待双缓冲客户超时")
    }

    fn draw(&mut self, color: u32) -> Result<Ticket, &'static str> {
        if !self.send(Op::Draw, None, color)? {
            return Err("空闲槽被拒绝");
        }
        let sequence = self.current.map_or(1, |t| t.sequence + 1);
        let slot = ((sequence - 1) % 2) as u32;
        let mut receipt = [0; 8];
        if user::copy_from_user_in(
            self.client.borrow().slot,
            STACK + 40 + u64::from(slot) * 8,
            &mut receipt,
        ) != Ok(8)
            || u64::from_le_bytes(receipt) != sequence
        {
            return Err("绘图序号或槽位错误");
        }
        check_frame(self.service, self.base + u64::from(slot) * SPAN, color)?;
        Ok(Ticket {
            connection: self.client.borrow().connection(),
            sequence,
            slot,
            epoch: self.epoch,
        })
    }

    fn confirm(&mut self, t: Ticket) -> Result<Option<Ticket>, &'static str> {
        if !self.send(Op::Confirm, Some(t), 0)? {
            return Err("读回确认被拒");
        }
        Ok(self.current.replace(t))
    }

    fn replace(&mut self, color: u32) -> Result<Ticket, &'static str> {
        let t = self.draw(color)?;
        self.confirm(t)?.ok_or("应有旧帧")
    }

    fn release(&mut self, t: Ticket) -> Check {
        if !self.send(Op::Release, Some(t), 0)? {
            return Err("合法释放被拒");
        }
        Ok(())
    }

    fn reject(&mut self, t: Ticket, why: &'static str) -> Check {
        if self.send(Op::Release, Some(t), 0)? {
            return Err(why);
        }
        Ok(())
    }

    #[cfg(feature = "aui-pair")]
    fn check_slots(&self, first: Ticket, second: Ticket) -> Check {
        let mut slots = [0; 16];
        if first.slot != 0 || second.slot != 1
            || user::copy_from_user_in(self.client.borrow().slot, STACK + 40, &mut slots) != Ok(16)
            || slots[..8] != first.sequence.to_le_bytes()
            || slots[8..] != second.sequence.to_le_bytes()
        {
            return Err("丢失回执期间双槽序号变化");
        }
        Ok(())
    }

    fn blocked(&mut self, slot0: u32, slot1: u32) -> Check {
        let drawn = self.send(Op::Draw, None, 0xddeeff)?;
        check_frame(self.service, self.base, slot0)?;
        check_frame(self.service, self.base + SPAN, slot1)?;
        if drawn {
            return Err("提前复用缓冲");
        }
        Ok(())
    }
}

// 服务只读映射与表面同寿命。无论何处返回，都先回收进程，再撤映射，最后销毁表面。
fn connected<T>(
    hj: &Grant,
    service: &mm::AspaceHandle,
    base: u64,
    buffers: &mut [Blocks; 2],
    run: impl FnOnce(&mut Window<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    connected_expected(hj, service, base, buffers, 0, run)
}

fn connected_expected<T>(
    hj: &Grant,
    service: &mm::AspaceHandle,
    base: u64,
    buffers: &mut [Blocks; 2],
    expected_exit: u64,
    run: impl FnOnce(&mut Window<'_>) -> Result<T, &'static str>,
) -> Result<T, &'static str> {
    let images = [Image::new()?, Image::new()?];
    let before = mm::aspace_mapped_pages(service.slot()).ok_or("服务页账")?;
    let mut value = None;
    let result = (|| {
        for (i, image) in images.iter().enumerate() {
            image.map(service, base + i as u64 * SPAN, false, &mut buffers[i])?;
        }
        if mm::aspace_mapped_pages(service.slot()) != Some(before + 2 * PAGES as u32) {
            return Err("服务双缓冲映射");
        }
        with_process(hj, |client| {
            client.start_mapped(hj.1, &images[0], Attempt::Run, Some(&images[1]))?;
            let mut window = Window {
                client,
                service: service.slot(),
                base,
                request: 0,
                current: None,
                epoch: 0,
            };
            value = Some(run(&mut window)?);
            if expected_exit == 0 {
                if !window.send(Op::Exit, None, 0)? {
                    return Err("双缓冲关闭被拒");
                }
            } else if !proc::proc_is_terminated(client.pid) {
                // with_process 的兜底清理也会发 SIGKILL，不能把它算作复制期间的退出。
                return Err("双缓冲客户未在预期位置终止");
            }
            Ok(())
        })
    })();
    for maps in buffers {
        maps.clear();
    }
    if !unmapped(service, base, 2 * PAGES)
        || mm::aspace_mapped_pages(service.slot()) != Some(before)
    {
        return Err("服务撤双缓冲映射");
    }
    if result? != expected_exit {
        return Err("双缓冲客户退出码");
    }
    value.ok_or("客户未完成")
}

fn counts(job: u16, service: &mm::AspaceHandle, n: u32) -> Check {
    if proc::job_used_pages(job) != Some(u64::from(n) * CHARGE)
        || proc::job_used_procs(job) != Some(n)
        || mm::aspace_mapped_pages(service.slot()) != Some(n * 2 * PAGES as u32)
    {
        return Err("重连前后页账或进程数");
    }
    Ok(())
}

pub(in super::super) fn reconnect(service: &mm::AspaceHandle, maps: [Blocks; 4]) -> Check {
    let [a0, a1, b0, b1] = maps;
    let mut a_maps = [a0, a1];
    let mut b_maps = [b0, b1];
    let used = with_job(2 * CHARGE, |job| {
        let owner = sched::current_identity().ok_or("双缓冲父任务")?;
        let gen = proc::job_gen(job).ok_or("双缓冲 Job 世代")?;
        let hj = Grant(
            handle::grant_job(owner, job, gen, RIGHT_CREATE).map_err(|_| "双缓冲 Job 句柄")?,
            owner,
        );
        counts(job, service, 0)?;
        connected(&hj, service, LEFT + 2 * SPAN, &mut b_maps, |b| {
            counts(job, service, 1)?;
            let first_b = b.draw(0x113fd7)?;
            if b.confirm(first_b)?.is_some() {
                return Err("B 首帧误退");
            }
            let late = connected(&hj, service, LEFT, &mut a_maps, |old| {
                counts(job, service, 2)?;
                let first = old.draw(0x336699)?;
                if old.confirm(first)?.is_some() {
                    return Err("旧 A 首帧误退");
                }
                // 已换帧，服务确实生成了释放通知，但直到重连后才送达。
                old.replace(0x7799aa)
            })?;
            counts(job, service, 1)?;
            check_frame(b.service, b.base, 0x113fd7)?;
            connected(&hj, service, LEFT, &mut a_maps, |a| {
                counts(job, service, 2)?;
                let first = a.draw(0xce343a)?;
                if first.connection == late.connection
                    || first.connection as u32 != late.connection as u32
                    || first.slot != late.slot
                    || first.sequence != late.sequence
                {
                    return Err("未构造同槽同序号重连");
                }
                if a.send(Op::Confirm, Some(late), 0)? || a.send(Op::Draw, None, 0xddeeff)? {
                    return Err("旧确认推进重连首帧");
                }
                check_frame(a.service, a.base, 0xce343a)?;
                if a.confirm(first)?.is_some() {
                    return Err("重连首帧误退");
                }
                let second = a.draw(0xeebe42)?;
                a.reject(first, "未确认新帧即释放当前帧")?;
                a.reject(second, "提前释放排队帧")?;
                a.blocked(0xce343a, 0xeebe42)?;
                if a.confirm(second)? != Some(first) {
                    return Err("退役首帧不符");
                }
                a.reject(late, "旧连接释放新缓冲")?;
                a.blocked(0xce343a, 0xeebe42)?;
                a.reject(second, "释放当前帧")?;
                a.reject(Ticket { slot: 2, ..first }, "接受越界槽")?;
                a.reject(Ticket { slot: 1, ..first }, "接受错误槽")?;
                a.blocked(0xce343a, 0xeebe42)?;

                let other = b.replace(0x11954a)?;
                a.reject(other, "跨客户误释放")?;
                b.release(other)?;
                let next = b.replace(0x123456)?;
                b.release(next)?;
                a.blocked(0xce343a, 0xeebe42)?;
                a.release(first)?;
                a.reject(first, "重复释放")?;
                let retired = a.replace(0x102030)?;
                if retired != second {
                    return Err("第二帧退役不符");
                }
                a.release(retired)?;
                let third = a.replace(0x405060)?;
                if third
                    != (Ticket {
                        sequence: 3,
                        ..first
                    })
                {
                    return Err("同槽第三帧不符");
                }
                a.reject(first, "旧序号释放新缓冲")?;
                a.blocked(0x102030, 0x405060)?;
                a.release(third)?;
                let fourth = a.replace(0x7090ab)?;
                a.release(fourth)?;
                check_frame(a.service, a.base + SPAN, 0x405060)?;
                check_frame(b.service, b.base, 0x123456)?;
                crate::log_info!("surface-map: 双缓冲 连接={:#x}→{:#x} 槽={} 序号={}→{} A五帧 B三帧 Job={:?} 服务={:?}",
                    late.connection, first.connection, first.slot, first.sequence, third.sequence,
                    proc::job_used_pages(job), mm::aspace_mapped_pages(service.slot()));
                Ok(())
            })?;
            counts(job, service, 1)?;
            check_frame(b.service, b.base, 0x123456)
        })?;
        #[cfg(feature = "aui-pair")]
        {
            counts(job, service, 0)?;
            composite::exercise(job, &hj, service, &mut a_maps, &mut b_maps)?;
        }
        counts(job, service, 0)
    })?;
    crate::log_info!(
        "surface-map: 双缓冲清退 Job={} 服务={:?}",
        used,
        mm::aspace_mapped_pages(service.slot())
    );
    #[cfg(feature = "aui-pair")]
    crate::log_info!("aui-pair: done Job={} service=0", used);
    Ok(())
}
