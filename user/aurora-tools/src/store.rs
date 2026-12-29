//! ADR-900（S3.3）：Ring3 `aurora-store` CLI。
//!
//! 语法：`aurora-store install --disk <id> --root-lba <lba> --pkg <path>`
//! 读取 `.aurpkg` 文件（最多 64 KiB），经 127 号 `store_install` 在指定的
//! 已格式化 AuroraFS 卷上做一次整批 COW 安装；失败不发布新根。

use aurora_user_runtime as rt;

use crate::out::{self, Out};

const MAX_PKG: usize = 65536;

fn parse_u64(text: &[u8]) -> Option<u64> {
    if text.is_empty() || text.len() > 20 {
        return None;
    }
    let mut v = 0u64;
    for &b in text {
        if !(b'0'..=b'9').contains(&b) {
            return None;
        }
        v = v.checked_mul(10)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(v)
}

fn usage(out: &mut dyn Out) {
    out::s(out, "usage: aurora-store install --disk <id> --root-lba <lba> --pkg <path>\n");
}

fn install(args: &[&[u8]], out: &mut dyn Out) -> u8 {
    let mut disk: Option<u64> = None;
    let mut root_lba: Option<u64> = None;
    let mut pkg_path: Option<&[u8]> = None;
    let mut i = 0usize;
    while i < args.len() {
        match args[i] {
            b"--disk" if i + 1 < args.len() => {
                let Some(v) = parse_u64(args[i + 1]) else {
                    out::s(out, "aurora-store: --disk 参数无效\n");
                    return 2;
                };
                disk = Some(v);
                i += 2;
            }
            b"--root-lba" if i + 1 < args.len() => {
                let Some(v) = parse_u64(args[i + 1]) else {
                    out::s(out, "aurora-store: --root-lba 参数无效\n");
                    return 2;
                };
                root_lba = Some(v);
                i += 2;
            }
            b"--pkg" if i + 1 < args.len() => {
                pkg_path = Some(args[i + 1]);
                i += 2;
            }
            b"--help" | b"-h" => {
                usage(out);
                return 0;
            }
            _ => {
                usage(out);
                return 2;
            }
        }
    }
    let (Some(disk), Some(root_lba), Some(pkg_path)) = (disk, root_lba, pkg_path) else {
        usage(out);
        return 2;
    };
    if pkg_path.is_empty() || pkg_path.len() > 96 {
        out::s(out, "aurora-store: 包路径无效\n");
        return 2;
    }
    let Ok(path) = core::str::from_utf8(pkg_path) else {
        out::s(out, "aurora-store: 包路径不是 UTF-8\n");
        return 2;
    };
    let Ok(h) = rt::file_open(path.as_bytes(), 0) else {
        out::s(out, "aurora-store: 无法打开包文件\n");
        return 3;
    };
    let buf = match rt::mmap_bytes_zeroed(MAX_PKG) {
        Ok(b) => b,
        Err(_) => {
            let _ = rt::handle_close(h);
            out::s(out, "aurora-store: 包缓冲映射失败\n");
            return 4;
        }
    };
    let mut len = 0usize;
    let read_ok = loop {
        if len >= buf.len() {
            // 再看 1 字节判断是否超过 64 KiB 上限。
            let mut extra = [0u8; 1];
            match rt::file_read(h, &mut extra) {
                Ok(0) => break true,
                Ok(_) => break false,
                Err(_) => break false,
            }
        }
        // 单次 read 超过 COPY_MAX=4096 会被内核拒；按 4 KiB 分段读。
        let end = (len + 4096).min(buf.len());
        match rt::file_read(h, &mut buf[len..end]) {
            Ok(0) => break true,
            Ok(n) => len += n,
            Err(_) => break false,
        }
    };
    let _ = rt::handle_close(h);
    if !read_ok || len == 0 {
        out::s(out, "aurora-store: 读取包失败或超过 65536 字节\n");
        return 5;
    }
    match rt::store_install(disk, root_lba, &buf[..len]) {
        Ok(count) => {
            out::s(out, "aurora-store: installed entries=");
            out::u64d(out, count as u64);
            out::s(out, "\n");
            0
        }
        Err(e) => {
            out::s(out, "aurora-store: install failed err=");
            out::i64d(out, e.0);
            out::s(out, "\n");
            1
        }
    }
}

/// `aurora-store` CLI 入口。返回进程退出码。
pub fn store_main(args: &[&[u8]], out: &mut dyn Out) -> u8 {
    if args.len() < 2 {
        usage(out);
        return 2;
    }
    match args[1] {
        b"install" => install(&args[2..], out),
        b"--help" | b"-h" | b"help" => {
            usage(out);
            0
        }
        _ => {
            usage(out);
            2
        }
    }
}
