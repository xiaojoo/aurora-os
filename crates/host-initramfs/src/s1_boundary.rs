//! S1 收口：newc 字段、对齐、载荷与路径边界。
use super::*;

macro_rules! case {
    ($name:ident, $body:block) => {
        #[test]
        fn $name() $body
    };
}

case!(newc_header_ino_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[6] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_mode_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[14] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_uid_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[22] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_gid_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[30] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_nlink_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[38] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_mtime_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[46] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_filesize_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[54] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_devmajor_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[62] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_devminor_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[70] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_rdevmajor_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[78] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_rdevminor_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[86] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_namesize_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[94] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_header_check_rejects_nonhex, {
        let mut img = super::tests::build(&[("a", super::tests::F, b"x")]);
        img[102] = b'G';
        assert_eq!(super::Initramfs::mount(&img).err(), Some(super::InitramfsError::BadHeader));
    });
case!(newc_name_alignment_01, {
        let name = "a".repeat(1);
        let data = [0x5au8; 1];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 1];
        assert_eq!(f.read(&mut out), 1);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_02, {
        let name = "a".repeat(2);
        let data = [0x5au8; 2];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 2];
        assert_eq!(f.read(&mut out), 2);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_03, {
        let name = "a".repeat(3);
        let data = [0x5au8; 3];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 3];
        assert_eq!(f.read(&mut out), 3);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_04, {
        let name = "a".repeat(4);
        let data = [0x5au8; 4];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 4];
        assert_eq!(f.read(&mut out), 4);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_05, {
        let name = "a".repeat(5);
        let data = [0x5au8; 5];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 5];
        assert_eq!(f.read(&mut out), 5);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_06, {
        let name = "a".repeat(6);
        let data = [0x5au8; 6];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 6];
        assert_eq!(f.read(&mut out), 6);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_07, {
        let name = "a".repeat(7);
        let data = [0x5au8; 7];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 7];
        assert_eq!(f.read(&mut out), 7);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_08, {
        let name = "a".repeat(8);
        let data = [0x5au8; 8];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 8];
        assert_eq!(f.read(&mut out), 8);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_09, {
        let name = "a".repeat(9);
        let data = [0x5au8; 9];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 9];
        assert_eq!(f.read(&mut out), 9);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_10, {
        let name = "a".repeat(10);
        let data = [0x5au8; 10];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 10];
        assert_eq!(f.read(&mut out), 10);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_11, {
        let name = "a".repeat(11);
        let data = [0x5au8; 11];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 11];
        assert_eq!(f.read(&mut out), 11);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_12, {
        let name = "a".repeat(12);
        let data = [0x5au8; 12];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 12];
        assert_eq!(f.read(&mut out), 12);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_13, {
        let name = "a".repeat(13);
        let data = [0x5au8; 13];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 13];
        assert_eq!(f.read(&mut out), 13);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_14, {
        let name = "a".repeat(14);
        let data = [0x5au8; 14];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 14];
        assert_eq!(f.read(&mut out), 14);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_15, {
        let name = "a".repeat(15);
        let data = [0x5au8; 15];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 15];
        assert_eq!(f.read(&mut out), 15);
        assert_eq!(out, data);
    });
case!(newc_name_alignment_16, {
        let name = "a".repeat(16);
        let data = [0x5au8; 16];
        let img = super::tests::build(&[(name.as_str(), super::tests::F, &data)]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open(&format!("/{name}")).unwrap();
        let mut out = [0u8; 16];
        assert_eq!(f.read(&mut out), 16);
        assert_eq!(out, data);
    });
case!(newc_payload_length_00, {
        let data = vec![0xa5u8; 0];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 0];
        assert_eq!(f.read(&mut out), 0);
        assert_eq!(out, data);
    });
case!(newc_payload_length_01, {
        let data = vec![0xa5u8; 1];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 1];
        assert_eq!(f.read(&mut out), 1);
        assert_eq!(out, data);
    });
case!(newc_payload_length_02, {
        let data = vec![0xa5u8; 2];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 2];
        assert_eq!(f.read(&mut out), 2);
        assert_eq!(out, data);
    });
case!(newc_payload_length_03, {
        let data = vec![0xa5u8; 3];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 3];
        assert_eq!(f.read(&mut out), 3);
        assert_eq!(out, data);
    });
case!(newc_payload_length_04, {
        let data = vec![0xa5u8; 4];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 4];
        assert_eq!(f.read(&mut out), 4);
        assert_eq!(out, data);
    });
case!(newc_payload_length_05, {
        let data = vec![0xa5u8; 5];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 5];
        assert_eq!(f.read(&mut out), 5);
        assert_eq!(out, data);
    });
case!(newc_payload_length_06, {
        let data = vec![0xa5u8; 6];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 6];
        assert_eq!(f.read(&mut out), 6);
        assert_eq!(out, data);
    });
case!(newc_payload_length_07, {
        let data = vec![0xa5u8; 7];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 7];
        assert_eq!(f.read(&mut out), 7);
        assert_eq!(out, data);
    });
case!(newc_payload_length_08, {
        let data = vec![0xa5u8; 8];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 8];
        assert_eq!(f.read(&mut out), 8);
        assert_eq!(out, data);
    });
case!(newc_payload_length_09, {
        let data = vec![0xa5u8; 9];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 9];
        assert_eq!(f.read(&mut out), 9);
        assert_eq!(out, data);
    });
case!(newc_payload_length_10, {
        let data = vec![0xa5u8; 10];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 10];
        assert_eq!(f.read(&mut out), 10);
        assert_eq!(out, data);
    });
case!(newc_payload_length_11, {
        let data = vec![0xa5u8; 11];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 11];
        assert_eq!(f.read(&mut out), 11);
        assert_eq!(out, data);
    });
case!(newc_payload_length_12, {
        let data = vec![0xa5u8; 12];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 12];
        assert_eq!(f.read(&mut out), 12);
        assert_eq!(out, data);
    });
case!(newc_payload_length_13, {
        let data = vec![0xa5u8; 13];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 13];
        assert_eq!(f.read(&mut out), 13);
        assert_eq!(out, data);
    });
case!(newc_payload_length_14, {
        let data = vec![0xa5u8; 14];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 14];
        assert_eq!(f.read(&mut out), 14);
        assert_eq!(out, data);
    });
case!(newc_payload_length_15, {
        let data = vec![0xa5u8; 15];
        let img = super::tests::build(&[("p", super::tests::F, data.as_slice())]);
        let fs = super::Initramfs::mount(&img).unwrap();
        let mut f = fs.open("/p").unwrap();
        let mut out = vec![0u8; 15];
        assert_eq!(f.read(&mut out), 15);
        assert_eq!(out, data);
    });
case!(lookup_empty, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("").err(), Some(super::InitramfsError::NotAbsolute));
    });
case!(lookup_relative, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("a").err(), Some(super::InitramfsError::NotAbsolute));
    });
case!(lookup_trailing_slash, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/a/").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_double_slash, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/a//b").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_dot, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/./a").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_dotdot, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/../a").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_dotdot_middle, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/a/../a").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_leading_double, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("//a").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_missing, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/missing").err(), Some(super::InitramfsError::NotFound));
    });
case!(lookup_file_child, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/a/b").err(), Some(super::InitramfsError::NotFound));
    });
case!(lookup_dir_trailing, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/d/").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_dir_double, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/d//x").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_root_dot, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/.").err(), Some(super::InitramfsError::BadPath));
    });
case!(lookup_root_dotdot, {
        let img = super::tests::build(&[("a", super::tests::F, b"x"), ("d", super::tests::D, b"")]);
        let fs = super::Initramfs::mount(&img).unwrap();
        assert_eq!(fs.lookup("/..").err(), Some(super::InitramfsError::BadPath));
    });
