//! S1 收口：字节码形状、包字段与截断边界。
use super::*;
use super::insn::op;
use super::packet::field;
use super::parse::{parse_eth, Parsed};

macro_rules! case {
    ($name:ident, $body:block) => {
        #[test]
        fn $name() $body
    };
}

case!(insn_roundtrip_ldf, {
        let i = Insn::ldf(2, 13);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_ldi, {
        let i = Insn::ldi(3, 0xdead_beef);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_and, {
        let i = Insn::and(1, 0xff00ff00);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_jeq, {
        let i = Insn::jeq(2, 7, 3);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_jne, {
        let i = Insn::jne(1, 9, 5);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_jlt, {
        let i = Insn::jlt(0, 11, 7);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_jgt, {
        let i = Insn::jgt(3, 13, 9);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_ja, {
        let i = Insn::ja(4);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(insn_roundtrip_ret, {
        let i = Insn::ret(1);
        assert_eq!(Insn::decode(i.encode()), i);
    });
case!(verifier_bad_reg_ldf, {
        let bad = Insn::ldf(4, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_ldi, {
        let bad = Insn::ldi(4, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_and, {
        let bad = Insn::and(4, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_jeq, {
        let bad = Insn::jeq(4, 0, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_jne, {
        let bad = Insn::jne(4, 0, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_jlt, {
        let bad = Insn::jlt(4, 0, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_jgt, {
        let bad = Insn::jgt(4, 0, 0);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::BadReg { .. })));
    });
case!(verifier_bad_reg_ja, {
        let bad = Insn { op: op::JA, a: 1, off: 0, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::Reserved { .. })));
    });
case!(verifier_bad_reg_ret, {
        let bad = Insn { op: op::RET, a: 1, off: 0, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(matches!(verify(&bytes), Err(VerifyError::Reserved { .. })));
    });
case!(verifier_shape_ldf_off, {
        let bad = Insn { op: op::LDF, a: 0, off: 1, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_ldi_off, {
        let bad = Insn { op: op::LDI, a: 0, off: 1, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_and_off, {
        let bad = Insn { op: op::AND, a: 0, off: 1, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_ja_imm, {
        let bad = Insn { op: op::JA, a: 0, off: 0, imm: 1 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_ret_off, {
        let bad = Insn { op: op::RET, a: 0, off: 1, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_ldf_field, {
        let bad = Insn::ldf(0, 14);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_backward, {
        let bad = Insn::jeq(0, 0, -1);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_bad_opcode, {
        let bad = Insn { op: 0x7f, a: 0, off: 0, imm: 0 };
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(verifier_shape_bad_verdict, {
        let bad = Insn::ret(2);
        let mut bytes = bad.encode().to_vec();
        bytes.extend(Insn::ret(1).encode());
        assert!(verify(&bytes).is_err());
    });
case!(parse_truncation_00, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..0], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_01, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..1], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_02, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..2], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_03, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..3], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_04, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..4], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_05, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..5], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_06, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..6], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_07, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..7], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_08, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..8], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_09, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..9], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_10, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..10], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_11, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..11], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_12, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..12], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_13, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..13], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_14, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..14], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_15, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..15], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_16, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..16], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_17, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..17], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_18, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..18], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_19, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..19], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_20, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..20], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_21, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..21], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_22, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..22], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_23, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..23], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_24, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..24], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_25, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..25], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_26, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..26], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_27, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..27], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_28, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..28], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_29, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..29], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_30, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..30], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_31, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..31], Dir::In), Parsed::Packet(_)));
    });
case!(parse_truncation_32, {
        let frame = super::tests::udp4_frame(5353, 5);
        assert!(!matches!(parse_eth(&frame[..32], Dir::In), Parsed::Packet(_)));
    });
case!(packet_field_family, {
        let p = Packet::udp4([1, 2, 3, 4], [5, 6, 7, 8], 1234, 65535, Dir::Out);
        assert_eq!(p.field(field::FAMILY), Some(4));
        assert_eq!(p.field(field::COUNT), None);
    });
case!(packet_field_proto, {
        let p = Packet::udp4([1, 2, 3, 4], [5, 6, 7, 8], 1234, 65535, Dir::Out);
        assert_eq!(p.field(field::PROTO), Some(17));
        assert_eq!(p.field(field::COUNT), None);
    });
case!(packet_field_direction, {
        let p = Packet::udp4([1, 2, 3, 4], [5, 6, 7, 8], 1234, 65535, Dir::Out);
        assert_eq!(p.field(field::DIR), Some(1));
        assert_eq!(p.field(field::COUNT), None);
    });
case!(packet_field_dport, {
        let p = Packet::udp4([1, 2, 3, 4], [5, 6, 7, 8], 1234, 65535, Dir::Out);
        assert_eq!(p.field(field::DPORT), Some(65535));
        assert_eq!(p.field(field::COUNT), None);
    });
