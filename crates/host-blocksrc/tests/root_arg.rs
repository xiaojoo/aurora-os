//! ADR-883：`root_arg` 解析纯函数测试（正样本、格式边界与失败覆盖语义）。

use host_blocksrc::root_arg::{parse_root_fstype, RootFsType};
use host_blocksrc::root_arg::{format_partuuid, join_at_path, parse, parse_w, ranges_overlap, AtJoinError, RootArgError, RootSelector, MAX_ROOT_CMDLINE_BYTES};

fn must_ok(b: &[u8]) -> RootSelector {
    match parse(b) {
        Ok(s) => s,
        Err(e) => panic!("expected Ok, got Err {e:?}"),
    }
}

fn must_err(b: &[u8]) -> RootArgError {
    match parse(b) {
        Ok(s) => panic!("expected Err, got Ok {s:?}"),
        Err(e) => e,
    }
}

const ESP_HEX: &[u8] = b"C12A7328-F81F-11D2-BA4B-00A0C93EC93B";
const ESP_RAW: [u8; 16] = [
    0x28, 0x73, 0x2A, 0xC1, 0x1F, 0xF8, 0xD2, 0x11, 0xBA, 0x4B, 0x00, 0xA0, 0xC9, 0x3E, 0xC9, 0x3B,
];

#[test]
fn default_when_no_root_or_empty_cmdline() {
    assert_eq!(must_ok(b""), RootSelector::Default);
    assert_eq!(must_ok(b"   \t\n "), RootSelector::Default);
    assert_eq!(must_ok(b"quiet loglevel=3 rootpath=/foo"), RootSelector::Default);
}

#[test]
fn partuuid_matches_gpt_mixed_endian_layout_anchor() {
    let mut line = b"root=PARTUUID=".to_vec();
    line.extend_from_slice(ESP_HEX);
    assert_eq!(must_ok(&line), RootSelector::PartUuid(ESP_RAW));
}

#[test]
fn lowercase_hex_accepted_for_partuuid() {
    let line = b"root=PARTUUID=c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
    assert_eq!(must_ok(line), RootSelector::PartUuid(ESP_RAW));
}

#[test]
fn format_partuuid_roundtrip_and_exact_inverse() {
    let raw = [
        0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x10, 0x32, 0x54, 0x76, 0x98, 0xBA, 0xDC, 0xFE,
    ];
    let s = format_partuuid(&raw);
    assert_eq!(&s[0..8], b"67452301");
    assert_eq!(&s[9..13], b"AB89");
    assert_eq!(&s[14..18], b"EFCD");
    assert_eq!(&s[19..23], b"1032");
    assert_eq!(&s[24..36], b"547698BADCFE");
    let mut line = b"root=PARTUUID=".to_vec();
    line.extend_from_slice(&s);
    assert_eq!(must_ok(&line), RootSelector::PartUuid(raw));
}

#[test]
fn bad_partuuid_formats_rejected() {
    for bad in [
        &b"root=PARTUUID="[..],
        b"root=PARTUUID=C12A7328F81F11D2BA4B00A0C93EC93B",
        b"root=PARTUUID=C12A7328-F81F-11D2-BA4B-00A0C93EC93",
        b"root=PARTUUID=C12A7328-F81F-11D2-BA4B-00A0C93EC93BB",
        b"root=PARTUUID=C12A732X-F81F-11D2-BA4B-00A0C93EC93B",
        b"root=PARTUUID={C12A7328-F81F-11D2-BA4B-00A0C93EC93B}",
    ] {
        assert_eq!(must_err(bad), RootArgError::BadPartUuidFormat, "input={:?}", std::str::from_utf8(bad));
    }
}

#[test]
fn fat_volid_exact_8_hex_accepted() {
    assert_eq!(must_ok(b"root=UUID=1a2b3c4d"), RootSelector::FatVolId(0x1A2B_3C4D));
    assert_eq!(must_ok(b"root=UUID=ABCDEF01"), RootSelector::FatVolId(0xABCD_EF01));
    assert_eq!(must_ok(b"root=UUID=00000000"), RootSelector::FatVolId(0));
}

#[test]
fn bad_fat_volid_rejected() {
    for bad in [&b"root=UUID="[..], b"root=UUID=1234567", b"root=UUID=123456789", b"root=UUID=1234567g", b"root=UUID=0x123456"] {
        assert_eq!(must_err(bad), RootArgError::BadFatUuidFormat);
    }
}

#[test]
fn unknown_root_scheme_rejected() {
    for bad in [&b"root="[..], b"root=/dev/sda1", b"root=partuuid=C12A7328-F81F-11D2-BA4B-00A0C93EC93B"] {
        assert_eq!(must_err(bad), RootArgError::UnknownRootScheme);
    }
}

#[test]
fn repeated_root_last_wins_and_last_error_wins() {
    let mut l1 = b"root=UUID=00000001 root=PARTUUID=".to_vec();
    l1.extend_from_slice(ESP_HEX);
    assert_eq!(must_ok(&l1), RootSelector::PartUuid(ESP_RAW));

    let l2 = b"root=PARTUUID=C12A7328-F81F-11D2-BA4B-00A0C93EC93B root=UUID=00000002";
    assert_eq!(must_ok(l2), RootSelector::FatVolId(2));

    assert_eq!(must_ok(b"root=bogus root=UUID=0000000a"), RootSelector::FatVolId(0x0A));
    assert_eq!(must_err(b"root=UUID=0000000a root=bogus"), RootArgError::UnknownRootScheme);
}

#[test]
fn ascii_whitespace_variants_separate_tokens() {
    assert_eq!(
        must_ok(b"quiet\troot=UUID=DEADBEEF\nloglevel=7\r"),
        RootSelector::FatVolId(0xDEAD_BEEF)
    );
}

#[test]
fn non_utf8_in_unrelated_tokens_ignored_safely_and_bad_root_hex_clean() {
    assert_eq!(must_ok(b"\xff\xfe root=UUID=00000010 \x80"), RootSelector::FatVolId(0x10));
    assert_eq!(must_err(b"root=UUID=000000\xff"), RootArgError::BadFatUuidFormat);
}

#[test]
fn cmdline_max_constant_matches_architecture_choice() {
    assert_eq!(MAX_ROOT_CMDLINE_BYTES, 1024);
}

#[test]
fn spaces_around_equals_break_the_root_token_like_linux_parse_args() {
    // 与内核参数解析一致：空白先切分 token，「root」不是「root=...」，「=UUID=...」也不是。
    assert_eq!(must_ok(b"root =UUID=00000001"), RootSelector::Default);
}

#[test]
fn w_default_when_absent_or_other_keys() {
    assert_eq!(parse_w(b"").unwrap(), RootSelector::Default);
    assert_eq!(parse_w(b"root=UUID=12345678 quiet wpath=/w").unwrap(), RootSelector::Default);
}

#[test]
fn w_partuuid_and_uuid_parse_and_override() {
    let mut line = b"root=UUID=DEADBEEF w=PARTUUID=".to_vec();
    line.extend_from_slice(ESP_HEX);
    assert_eq!(parse_w(&line).unwrap(), RootSelector::PartUuid(ESP_RAW));
    assert_eq!(parse_w(b"w=PARTUUID=bad w=UUID=1A2b3C4d").unwrap(), RootSelector::FatVolId(0x1A2B3C4D));
    assert_eq!(parse_w(b"w=UUID=00000001\tw=UUID=FFFFFFFF").unwrap(), RootSelector::FatVolId(0xFFFF_FFFF));
}

#[test]
fn w_last_bad_value_is_error_not_default() {
    assert_eq!(parse_w(b"w=UUID=12345678 w=bogus").unwrap_err(), RootArgError::UnknownRootScheme);
    assert_eq!(parse_w(b"w=").unwrap_err(), RootArgError::UnknownRootScheme);
    assert_eq!(parse_w(b"w=PARTUUID=1234 w=UUID=zzzzzzzz").unwrap_err(), RootArgError::BadFatUuidFormat);
    assert_eq!(parse_w(b"w=UUID=123").unwrap_err(), RootArgError::BadFatUuidFormat);
}

#[test]
fn ranges_overlap_boundaries() {
    assert!(!ranges_overlap(10, 20, 21, 30));
    assert!(ranges_overlap(10, 20, 20, 30));
    assert!(ranges_overlap(10, 30, 15, 20));
    assert!(ranges_overlap(0, u64::MAX, 100, 200));
    assert!(!ranges_overlap(20, 10, 15, 18));
    assert!(!ranges_overlap(1, 1, 2, 2));
}

#[test]
fn join_at_path_absolute_and_at_fdcwd() {
    let mut out = [0u8; 256];
    assert_eq!(join_at_path(Some(b"/base/dir"), b"/abs/./p", &mut out).unwrap(), 6);
    assert_eq!(&out[..6], b"/abs/p");
    assert_eq!(join_at_path(None, b"/a/b", &mut out).unwrap(), 4);
    assert_eq!(&out[..4], b"/a/b");
    assert_eq!(join_at_path(None, b"rel", &mut out).unwrap_err(), AtJoinError::BadPath);
}

#[test]
fn join_at_path_relative_normalizes_dot_and_dotdot() {
    let mut out = [0u8; 256];
    let n = join_at_path(Some(b"/aurora/dir"), b"sub/.././file.txt", &mut out).unwrap();
    assert_eq!(&out[..n], b"/aurora/dir/file.txt");
    // .. at root cannot escape above root
    let n2 = join_at_path(Some(b"/"), b"../../x", &mut out).unwrap();
    assert_eq!(&out[..n2], b"/x");
    let n3 = join_at_path(Some(b"/aurora"), b".", &mut out).unwrap();
    assert_eq!(&out[..n3], b"/aurora");
}

#[test]
fn join_at_path_rejects_empty_and_overlong() {
    let mut small = [0u8; 8];
    assert_eq!(join_at_path(Some(b"/a"), b"", &mut small).unwrap_err(), AtJoinError::BadPath);
    assert_eq!(join_at_path(Some(b"/abcdef"), b"ghijkl", &mut small).unwrap_err(), AtJoinError::TooLong);
}


#[test]
fn rootfstype_absent_and_explicit_values() {
    assert_eq!(parse_root_fstype(b""), Ok(None));
    assert_eq!(parse_root_fstype(b"quiet rootfstype=aurorafs debug"), Ok(Some(RootFsType::Aurora)));
    assert_eq!(parse_root_fstype(b"rootfstype=fat"), Ok(Some(RootFsType::Fat)));
    assert_eq!(parse_root_fstype(b"rootfstype=aurorafs rootfstype=fat"), Ok(Some(RootFsType::Fat)));
}

#[test]
fn rootfstype_rejects_unknown_and_empty_fail_closed() {
    assert_eq!(parse_root_fstype(b"rootfstype=ext4"), Err(RootArgError::BadRootFsType));
    assert_eq!(parse_root_fstype(b"rootfstype="), Err(RootArgError::BadRootFsType));
    assert_eq!(parse_root_fstype(b"rootfstype=fat rootfstype=ext4"), Err(RootArgError::BadRootFsType));
}

#[test]
fn rootfstype_last_valid_overrides_bad_and_does_not_touch_root() {
    assert_eq!(parse_root_fstype(b"rootfstype=bogus rootfstype=aurorafs"), Ok(Some(RootFsType::Aurora)));
    assert_eq!(parse(b"rootfstype=aurorafs"), Ok(RootSelector::Default));
}
