//! TUF 链的**内置 root 锚点集合**（ADR-343：多锚点，支持换根过渡期）。
//!
//! ## 从单锚点到多锚点（2026-12-05，ADR-343 决策 1）
//!
//! 原来只有 `ROOT_ANCHOR` 一个锚点，root 换钥必须重编内核。
//! 现在保留**两个**锚点（旧 + 新），盘的 root 层只要由其中任一把签过就算合法：
//! 新镜像的 root 由 v2 钥签，而持有 v1 锚点的老设备也验得过 ———
//! 这就是「换根过渡期不断」。
//!
//! **仍然必须重编内核**：把新锚点加进来本身要重编（ADR-343 决策 3）。
//! root 轮换链解决的是「过渡期不能断」，不是「不用动设备」。
//!
//! ## 来源（**必须写清楚**）
//!
//! 两个都来自**测试种子**：
//! `ROOT_V1` = seed `[1;32]`、`ROOT_V2` = seed `[9;32]`。
//! 与 `tools/esp_image.py` 的 `TUF_ROOT_SEEDS` 同值。
//! **这不是生产信任根** —— 生产 root 钥匙保管与轮换流程一条都没有。
//! 这两个常量只能证明机制对：换到其中一把签的 root 能验，陌生钥签的不能。

/// 锚点的字节数。
pub const ANCHOR_BYTES: usize = 32;

/// 内核保留的 root 锚点数（旧 + 新，ADR-343 决策 1）。
pub const MAX_ROOT_ANCHORS: usize = 2;

/// root v1 公钥的 SHA-256（测试种子 `[1; 32]`）。
pub const ROOT_V1: [u8; ANCHOR_BYTES] = [
    0x80, 0x80, 0x37, 0x43, 0x12, 0x2d, 0xb1, 0xbb, 0x29, 0x84, 0xe4, 0x81, 0x7d, 0x09, 0x8d, 0x1b,
    0xf5, 0xd8, 0xba, 0xb7, 0xee, 0xeb, 0x64, 0x7e, 0x97, 0xb0, 0x5d, 0x0a, 0x51, 0xf9, 0x96, 0xd6,
];

/// root v2 公钥的 SHA-256（测试种子 `[9; 32]`），代表「新一代 root」。
pub const ROOT_V2: [u8; ANCHOR_BYTES] = [
    0x87, 0xb5, 0x0c, 0x0b, 0x30, 0x95, 0xc9, 0xf3, 0xe1, 0xac, 0x92, 0xe4, 0x0c, 0x16, 0xb2, 0x83,
    0xe7, 0x26, 0x85, 0x1d, 0xa5, 0x46, 0x96, 0x5a, 0xa7, 0xb8, 0x17, 0x5c, 0xa7, 0x69, 0x37, 0x79,
];

/// 全部内置锚点，按版本从旧到新。
pub const ROOT_ANCHORS: [&[u8; ANCHOR_BYTES]; MAX_ROOT_ANCHORS] = [&ROOT_V1, &ROOT_V2];

/// 兼容旧名字：仍指向 v1（**不是**「唯一锚点」，见上面的说明）。
pub const ROOT_ANCHOR: [u8; ANCHOR_BYTES] = ROOT_V1;