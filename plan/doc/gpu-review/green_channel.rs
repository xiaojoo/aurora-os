//! G0 绿色通道独立复现器。直接 rustc -O 编译，不链接 Aurora、不用桌面或帧缓存。
//! 每次混合四个像素，三组输入来自实际首差。期望值由 Python 整数运算独立复算。
//! 一次通过只表示本轮未复现；比较不同处理器时必须使用同一个二进制。
use std::hint::black_box;

// (底色, 非预乘 ARGB 源色, 期望输出)
const CASES: [(u32, u32, u32); 3] = [
    (0xff4668cc, 0x142dd4bf, 0xff4470cb),
    (0xff7c7a19, 0x87f88cb4, 0xffbe846b),
    (0xffc6a565, 0x87fdf8f0, 0xffe3d1af),
];

#[inline(never)]
fn mix(out: &mut [u32], start: usize, end: usize, color: u32) {
    let weight = color >> 24;
    for idx in start..end {
        let Some(word) = out.get_mut(idx) else { return };
        let channel = |shift: u32| -> u32 {
            let dst = (*word >> shift) & 255;
            let src = (color >> shift) & 255;
            (dst * (255 - weight) + src * weight + 127) / 255
        };
        *word = 0xff000000 | (channel(16) << 16) | (channel(8) << 8) | channel(0);
    }
}

fn main() {
    const ROUNDS: usize = 24_000;
    let mut buffer = vec![0u32; 65536];
    for i in 0..ROUNDS {
        let (dst, src, expected) = black_box(CASES)[i % CASES.len()];
        buffer.fill(dst);
        for off in (0..buffer.len()).step_by(4) {
            mix(&mut buffer, off, off + 4, src);
        }
        if let Some(k) = buffer.iter().position(|&word| word != expected) {
            eprintln!(
                "round={i} index={k} dst={dst:08x} src={src:08x} actual={:08x} expected={expected:08x}",
                buffer[k]
            );
            std::process::exit(1);
        }
    }
    println!(
        "{ROUNDS} rounds, {} pixels/round: no mismatch",
        buffer.len()
    );
}
