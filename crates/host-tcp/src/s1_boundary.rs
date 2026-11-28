//! S1 收口：序号回绕、乱序重组、SACK 与 NewReno 边界。
use super::*;
use super::sack::Block;

macro_rules! case {
    ($name:ident, $body:block) => {
        #[test]
        fn $name() $body
    };
}

case!(seq_order_00, {
        assert_eq!(super::seq_lt(0u32, 0u32), false);
        assert_eq!(super::seq_gt(0u32, 0u32), false);
        assert_eq!(super::seq_le(0u32, 0u32), 0u32 == 0u32 || false);
        assert_eq!(super::seq_ge(0u32, 0u32), 0u32 == 0u32 || false);
    });
case!(seq_order_01, {
        assert_eq!(super::seq_lt(0u32, 1u32), true);
        assert_eq!(super::seq_gt(0u32, 1u32), false);
        assert_eq!(super::seq_le(0u32, 1u32), 0u32 == 1u32 || true);
        assert_eq!(super::seq_ge(0u32, 1u32), 0u32 == 1u32 || false);
    });
case!(seq_order_02, {
        assert_eq!(super::seq_lt(1u32, 0u32), false);
        assert_eq!(super::seq_gt(1u32, 0u32), true);
        assert_eq!(super::seq_le(1u32, 0u32), 1u32 == 0u32 || false);
        assert_eq!(super::seq_ge(1u32, 0u32), 1u32 == 0u32 || true);
    });
case!(seq_order_03, {
        assert_eq!(super::seq_lt(2147483647u32, 2147483648u32), true);
        assert_eq!(super::seq_gt(2147483647u32, 2147483648u32), false);
        assert_eq!(super::seq_le(2147483647u32, 2147483648u32), 2147483647u32 == 2147483648u32 || true);
        assert_eq!(super::seq_ge(2147483647u32, 2147483648u32), 2147483647u32 == 2147483648u32 || false);
    });
case!(seq_order_04, {
        assert_eq!(super::seq_lt(2147483648u32, 2147483647u32), false);
        assert_eq!(super::seq_gt(2147483648u32, 2147483647u32), true);
        assert_eq!(super::seq_le(2147483648u32, 2147483647u32), 2147483648u32 == 2147483647u32 || false);
        assert_eq!(super::seq_ge(2147483648u32, 2147483647u32), 2147483648u32 == 2147483647u32 || true);
    });
case!(seq_order_05, {
        assert_eq!(super::seq_lt(4294967295u32, 0u32), true);
        assert_eq!(super::seq_gt(4294967295u32, 0u32), false);
        assert_eq!(super::seq_le(4294967295u32, 0u32), 4294967295u32 == 0u32 || true);
        assert_eq!(super::seq_ge(4294967295u32, 0u32), 4294967295u32 == 0u32 || false);
    });
case!(seq_order_06, {
        assert_eq!(super::seq_lt(0u32, 4294967295u32), false);
        assert_eq!(super::seq_gt(0u32, 4294967295u32), true);
        assert_eq!(super::seq_le(0u32, 4294967295u32), 0u32 == 4294967295u32 || false);
        assert_eq!(super::seq_ge(0u32, 4294967295u32), 0u32 == 4294967295u32 || true);
    });
case!(seq_order_07, {
        assert_eq!(super::seq_lt(5u32, 5u32), false);
        assert_eq!(super::seq_gt(5u32, 5u32), false);
        assert_eq!(super::seq_le(5u32, 5u32), 5u32 == 5u32 || false);
        assert_eq!(super::seq_ge(5u32, 5u32), 5u32 == 5u32 || false);
    });
case!(seq_order_08, {
        assert_eq!(super::seq_lt(5u32, 6u32), true);
        assert_eq!(super::seq_gt(5u32, 6u32), false);
        assert_eq!(super::seq_le(5u32, 6u32), 5u32 == 6u32 || true);
        assert_eq!(super::seq_ge(5u32, 6u32), 5u32 == 6u32 || false);
    });
case!(seq_order_09, {
        assert_eq!(super::seq_lt(6u32, 5u32), false);
        assert_eq!(super::seq_gt(6u32, 5u32), true);
        assert_eq!(super::seq_le(6u32, 5u32), 6u32 == 5u32 || false);
        assert_eq!(super::seq_ge(6u32, 5u32), 6u32 == 5u32 || true);
    });
case!(seq_order_10, {
        assert_eq!(super::seq_lt(4294967280u32, 4294967285u32), true);
        assert_eq!(super::seq_gt(4294967280u32, 4294967285u32), false);
        assert_eq!(super::seq_le(4294967280u32, 4294967285u32), 4294967280u32 == 4294967285u32 || true);
        assert_eq!(super::seq_ge(4294967280u32, 4294967285u32), 4294967280u32 == 4294967285u32 || false);
    });
case!(seq_order_11, {
        assert_eq!(super::seq_lt(4294967285u32, 4294967280u32), false);
        assert_eq!(super::seq_gt(4294967285u32, 4294967280u32), true);
        assert_eq!(super::seq_le(4294967285u32, 4294967280u32), 4294967285u32 == 4294967280u32 || false);
        assert_eq!(super::seq_ge(4294967285u32, 4294967280u32), 4294967285u32 == 4294967280u32 || true);
    });
case!(seq_wrap_00, {
        let lt = super::seq_lt(1u32, 4294967295u32);
        let gt = super::seq_gt(1u32, 4294967295u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(1u32, 4294967295u32), lt || 1u32 == 4294967295u32);
        assert_eq!(super::seq_ge(1u32, 4294967295u32), gt || 1u32 == 4294967295u32);
    });
case!(seq_wrap_01, {
        let lt = super::seq_lt(4294967295u32, 1u32);
        let gt = super::seq_gt(4294967295u32, 1u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(4294967295u32, 1u32), lt || 4294967295u32 == 1u32);
        assert_eq!(super::seq_ge(4294967295u32, 1u32), gt || 4294967295u32 == 1u32);
    });
case!(seq_wrap_02, {
        let lt = super::seq_lt(2147483649u32, 2147483648u32);
        let gt = super::seq_gt(2147483649u32, 2147483648u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(2147483649u32, 2147483648u32), lt || 2147483649u32 == 2147483648u32);
        assert_eq!(super::seq_ge(2147483649u32, 2147483648u32), gt || 2147483649u32 == 2147483648u32);
    });
case!(seq_wrap_03, {
        let lt = super::seq_lt(2147483648u32, 2147483649u32);
        let gt = super::seq_gt(2147483648u32, 2147483649u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(2147483648u32, 2147483649u32), lt || 2147483648u32 == 2147483649u32);
        assert_eq!(super::seq_ge(2147483648u32, 2147483649u32), gt || 2147483648u32 == 2147483649u32);
    });
case!(seq_wrap_04, {
        let lt = super::seq_lt(100u32, 50u32);
        let gt = super::seq_gt(100u32, 50u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(100u32, 50u32), lt || 100u32 == 50u32);
        assert_eq!(super::seq_ge(100u32, 50u32), gt || 100u32 == 50u32);
    });
case!(seq_wrap_05, {
        let lt = super::seq_lt(50u32, 100u32);
        let gt = super::seq_gt(50u32, 100u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(50u32, 100u32), lt || 50u32 == 100u32);
        assert_eq!(super::seq_ge(50u32, 100u32), gt || 50u32 == 100u32);
    });
case!(seq_wrap_06, {
        let lt = super::seq_lt(4294901760u32, 65535u32);
        let gt = super::seq_gt(4294901760u32, 65535u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(4294901760u32, 65535u32), lt || 4294901760u32 == 65535u32);
        assert_eq!(super::seq_ge(4294901760u32, 65535u32), gt || 4294901760u32 == 65535u32);
    });
case!(seq_wrap_07, {
        let lt = super::seq_lt(65535u32, 4294901760u32);
        let gt = super::seq_gt(65535u32, 4294901760u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(65535u32, 4294901760u32), lt || 65535u32 == 4294901760u32);
        assert_eq!(super::seq_ge(65535u32, 4294901760u32), gt || 65535u32 == 4294901760u32);
    });
case!(seq_wrap_08, {
        let lt = super::seq_lt(42u32, 43u32);
        let gt = super::seq_gt(42u32, 43u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(42u32, 43u32), lt || 42u32 == 43u32);
        assert_eq!(super::seq_ge(42u32, 43u32), gt || 42u32 == 43u32);
    });
case!(seq_wrap_09, {
        let lt = super::seq_lt(43u32, 42u32);
        let gt = super::seq_gt(43u32, 42u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(43u32, 42u32), lt || 43u32 == 42u32);
        assert_eq!(super::seq_ge(43u32, 42u32), gt || 43u32 == 42u32);
    });
case!(seq_wrap_10, {
        let lt = super::seq_lt(0u32, 2147483647u32);
        let gt = super::seq_gt(0u32, 2147483647u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(0u32, 2147483647u32), lt || 0u32 == 2147483647u32);
        assert_eq!(super::seq_ge(0u32, 2147483647u32), gt || 0u32 == 2147483647u32);
    });
case!(seq_wrap_11, {
        let lt = super::seq_lt(2147483647u32, 0u32);
        let gt = super::seq_gt(2147483647u32, 0u32);
        assert_ne!(lt, gt);
        assert_eq!(super::seq_le(2147483647u32, 0u32), lt || 2147483647u32 == 0u32);
        assert_eq!(super::seq_ge(2147483647u32, 0u32), gt || 2147483647u32 == 0u32);
    });
case!(reasm_zero_len, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 10, 0), super::reasm::Insert::Duplicate);
    });
case!(reasm_old, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 5, 5), super::reasm::Insert::Duplicate);
    });
case!(reasm_old_overlap, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 5, 10), super::reasm::Insert::Advanced(15));
    });
case!(reasm_in_order, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 10, 5), super::reasm::Insert::Advanced(15));
    });
case!(reasm_cap_exact, {
        let mut r = super::reasm::Reasm::<4>::new(10);
        assert_eq!(r.insert(10, 10, 10), super::reasm::Insert::Advanced(20));
    });
case!(reasm_cap_over, {
        let mut r = super::reasm::Reasm::<4>::new(10);
        assert_eq!(r.insert(10, 10, 11), super::reasm::Insert::Dropped);
    });
case!(reasm_ooo, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 20, 5), super::reasm::Insert::Buffered);
    });
case!(reasm_ooo_far, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 200, 5), super::reasm::Insert::Dropped);
    });
case!(reasm_wrap_old, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 4294967280, 20), super::reasm::Insert::Duplicate);
    });
case!(reasm_wrap_advance, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 4294967280, 32), super::reasm::Insert::Advanced(16));
    });
case!(reasm_wrap_ooo, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 4294967280, 16), super::reasm::Insert::Duplicate);
    });
case!(reasm_single_byte, {
        let mut r = super::reasm::Reasm::<4>::new(1);
        assert_eq!(r.insert(10, 10, 1), super::reasm::Insert::Advanced(11));
    });
case!(reasm_single_byte_over, {
        let mut r = super::reasm::Reasm::<4>::new(1);
        assert_eq!(r.insert(10, 10, 2), super::reasm::Insert::Dropped);
    });
case!(reasm_large_len, {
        let mut r = super::reasm::Reasm::<4>::new(1000);
        assert_eq!(r.insert(10, 10, 1000), super::reasm::Insert::Advanced(1010));
    });
case!(reasm_large_len_over, {
        let mut r = super::reasm::Reasm::<4>::new(1000);
        assert_eq!(r.insert(10, 10, 1001), super::reasm::Insert::Dropped);
    });
case!(reasm_at_una, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(0, 0, 1), super::reasm::Insert::Advanced(1));
    });
case!(reasm_before_una, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 4294967295, 1), super::reasm::Insert::Duplicate);
    });
case!(reasm_after_una, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(0, 1, 1), super::reasm::Insert::Buffered);
    });
case!(reasm_adjacent_later, {
        let mut r = super::reasm::Reasm::<4>::new(100);
        assert_eq!(r.insert(10, 11, 1), super::reasm::Insert::Buffered);
    });
case!(reasm_cap_boundary_ooo, {
        let mut r = super::reasm::Reasm::<4>::new(10);
        assert_eq!(r.insert(10, 15, 5), super::reasm::Insert::Buffered);
    });
case!(reasm_cap_boundary_ooo_over, {
        let mut r = super::reasm::Reasm::<4>::new(10);
        assert_eq!(r.insert(10, 16, 5), super::reasm::Insert::Dropped);
    });
case!(reasm_len_u32_max, {
        let mut r = super::reasm::Reasm::<4>::new(4294967295);
        assert_eq!(r.insert(10, 0, 4294967295), super::reasm::Insert::Duplicate);
    });
case!(reasm_len_u32_max_over, {
        let mut r = super::reasm::Reasm::<4>::new(4294967294);
        assert_eq!(r.insert(10, 0, 4294967295), super::reasm::Insert::Duplicate);
    });
case!(reasm_wrap_cap, {
        let mut r = super::reasm::Reasm::<4>::new(32);
        assert_eq!(r.insert(10, 4294967280, 32), super::reasm::Insert::Advanced(16));
    });
case!(sack_sanitize_empty, {
        let blocks = [Block { l: 1, r: 1 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 0);
    });
case!(sack_sanitize_future, {
        let blocks = [Block { l: 8, r: 12 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 0);
    });
case!(sack_sanitize_old, {
        let blocks = [Block { l: 0, r: 2 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 3, 10, &mut out), 0);
    });
case!(sack_sanitize_reversed, {
        let blocks = [Block { l: 8, r: 4 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 0);
    });
case!(sack_sanitize_valid, {
        let blocks = [Block { l: 3, r: 7 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 1);
    });
case!(sack_sanitize_edge_left, {
        let blocks = [Block { l: 0, r: 1 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 1);
    });
case!(sack_sanitize_edge_right, {
        let blocks = [Block { l: 9, r: 10 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 1);
    });
case!(sack_sanitize_mixed, {
        let blocks = [Block { l: 0, r: 1 }, Block { l: 8, r: 12 }, Block { l: 3, r: 4 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 2);
    });
case!(sack_sanitize_four_valid, {
        let blocks = [Block { l: 0, r: 1 }, Block { l: 2, r: 3 }, Block { l: 4, r: 5 }, Block { l: 6, r: 7 }, Block { l: 8, r: 9 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 0, 10, &mut out), 4);
    });
case!(sack_sanitize_wrap_valid, {
        let blocks = [Block { l: 0xffff_fff0, r: 4 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 4294967280, 8, &mut out), 1);
    });
case!(sack_sanitize_wrap_future, {
        let blocks = [Block { l: 0xffff_fff0, r: 12 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 4294967280, 8, &mut out), 0);
    });
case!(sack_sanitize_una_equals_nxt, {
        let blocks = [Block { l: 5, r: 6 }];
        let mut out = [super::sack::Block::default(); 4];
        assert_eq!(super::sack::sanitize_blocks(&blocks, 5, 5, &mut out), 0);
    });
case!(scoreboard_ack_advances, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(5, &[]); assert_eq!(s.snd_una, 5);
    });
case!(scoreboard_old_ack_ignored, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(0, &[]); assert_eq!(s.snd_una, 1);
    });
case!(scoreboard_trim_old, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 0, r: 4 }]); assert!(s.is_sacked(2)); assert!(!s.is_sacked(0));
    });
case!(scoreboard_merge, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }, Block { l: 5, r: 8 }]); assert_eq!(s.block_count(), 1);
    });
case!(scoreboard_highest, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }, Block { l: 8, r: 10 }]); assert_eq!(s.highest_sacked(), Some(10));
    });
case!(scoreboard_hole, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }, Block { l: 8, r: 10 }]); assert_eq!(s.next_hole(1), Some(Block { l: 1, r: 2 }));
    });
case!(scoreboard_hole_skip, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }, Block { l: 8, r: 10 }]); assert_eq!(s.next_hole(5), Some(Block { l: 5, r: 8 }));
    });
case!(scoreboard_timeout_clears, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }]); s.on_timeout(); assert_eq!(s.block_count(), 0);
    });
case!(scoreboard_fully_acked, {
        let mut s = super::sack::Scoreboard::new(1);
        s.update(1, &[Block { l: 2, r: 5 }]); s.update(5, &[]); assert_eq!(s.block_count(), 0);
    });
case!(scoreboard_overflow, {
        let mut s = super::sack::Scoreboard::new(1);
        for i in 0..20 { s.update(1, &[Block { l: 2 + i * 2, r: 3 + i * 2 }]); } assert!(s.overflow > 0);
    });
case!(scoreboard_empty_scoreboard, {
        let mut s = super::sack::Scoreboard::new(1);
        assert_eq!(s.highest_sacked(), None); assert_eq!(s.next_hole(1), None);
    });
case!(scoreboard_wrap_hole, {
        let mut s = super::sack::Scoreboard::new(0xffff_fff0);
        s.update(0xffff_fff0, &[Block { l: 0xffff_fff8, r: 0 }]); assert_eq!(s.next_hole(0xffff_fff0), Some(Block { l: 0xffff_fff0, r: 0xffff_fff8 }));
    });
case!(newreno_initial, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let c = NewReno::new(1000, 0); assert_eq!(c.cwnd(), 10000); assert_eq!(c.ssthresh(), u32::MAX);
    });
case!(newreno_stale, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 10); assert_eq!(c.on_ack(9, 20), AckEvent::Stale);
    });
case!(newreno_beyond_sent, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); assert_eq!(c.on_ack(5000, 4000), AckEvent::Stale);
    });
case!(newreno_no_flight_dup, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); assert_eq!(c.on_ack(0, 0), AckEvent::Stale);
    });
case!(newreno_slow_start, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); assert_eq!(c.on_ack(1000, 10000), AckEvent::NewAck); assert_eq!(c.cwnd(), 11000);
    });
case!(newreno_fast_retransmit, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); c.on_ack(0, 20000); c.on_ack(0, 20000); assert_eq!(c.on_ack(0, 20000), AckEvent::FastRetransmit);
    });
case!(newreno_partial, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); for _ in 0..3 { c.on_ack(0, 20000); } assert_eq!(c.on_ack(3000, 20000), AckEvent::PartialAck);
    });
case!(newreno_full_recovery, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); for _ in 0..3 { c.on_ack(0, 20000); } assert_eq!(c.on_ack(20000, 20000), AckEvent::NewAck); assert!(!c.in_recovery());
    });
case!(newreno_timeout, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); c.on_timeout(20000); assert_eq!(c.cwnd(), 1000); assert_eq!(c.ssthresh(), 10000);
    });
case!(newreno_timeout_dup_guard, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let mut c = NewReno::new(1000, 0); c.on_timeout(20000); for _ in 0..5 { assert_ne!(c.on_ack(0, 20000), AckEvent::FastRetransmit); }
    });
case!(newreno_wrap, {
        use super::cc::{CongestionOps, NewReno, AckEvent};
        let start = 0xffff_fff0u32; let mut c = NewReno::new(16, start); assert_eq!(c.on_ack(start.wrapping_add(16), start.wrapping_add(160)), AckEvent::NewAck);
    });
