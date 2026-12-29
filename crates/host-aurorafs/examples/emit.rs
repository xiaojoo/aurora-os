use host_aurorafs::alloc::{self, AllocatorRecord};
use host_aurorafs::{encode_slot, Superblock, Slot, SLOT_BYTES};
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--manifest")) {
        let manifest = host_aurorafs::namespace::RootManifest { btree_root_lba: 99, entry_count: 2 };
        let bytes = host_aurorafs::namespace::encode_manifest(&manifest)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--inode")) {
        let mut record = host_aurorafs::namespace::InodeRecord {
            kind: host_aurorafs::namespace::EntryKind::File,
            path: [0u8; host_aurorafs::namespace::PATH_FIELD_BYTES],
            path_len: 6,
            data_lba: 20,
            size_bytes: 600,
            mode: 0,
        };
        record.path[..6].copy_from_slice(b"/A.TXT");
        let bytes = host_aurorafs::namespace::encode_inode(&record)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--btree-node")) {
        let mut node = host_aurorafs::btree::BTreeNode::leaf();
        node.count = 3;
        node.keys[..3].copy_from_slice(&[10, 20, 30]);
        node.slots[..3].copy_from_slice(&[100, 200, 300]);
        let mut bytes = [0u8; host_aurorafs::SLOT_BYTES];
        node.encode(&mut bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        io::stdout().write_all(&bytes)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--replicated-object")) {
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        let primary = host_aurorafs::data::encode_replicated_header(8, 600, &payload, 7)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        let replica = host_aurorafs::data::encode_replicated_header(8, 600, &payload, 4)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        io::stdout().write_all(&primary)?;
        io::stdout().write_all(&payload)?;
        io::stdout().write_all(&replica)?;
        io::stdout().write_all(&payload)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--data-object")) {
        let mut payload = [0u8; 1024];
        payload[..600].fill(0x5a);
        let header = host_aurorafs::data::encode_header(8, 600, &payload)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        io::stdout().write_all(&header)?;
        io::stdout().write_all(&payload)?;
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--transaction")) {
        let older = Superblock {
            feature_flags: 0x5a5a,
            generation: 7,
            root_lba: 0x1234_5678,
            root_generation: 7,
            snapshot_id: 0x8877_6655,
            snapshot_parent: 0x1122_3344,
        };
        let newer = Superblock { generation: 8, root_lba: 0x9999, root_generation: 8, ..older };
        let mut bitmap_a = [0u64; alloc::BITMAP_WORDS];
        bitmap_a[0] = 7;
        let mut bitmap_b = [0u64; alloc::BITMAP_WORDS];
        bitmap_b[0] = 31;
        let record_a = AllocatorRecord { slot: Slot::A, generation: 7, used: 3, bitmap: bitmap_a };
        let record_b = AllocatorRecord { slot: Slot::B, generation: 8, used: 5, bitmap: bitmap_b };
        let mut sectors = [[0u8; SLOT_BYTES]; 4];
        encode_slot(&older, &mut sectors[0])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        encode_slot(&newer, &mut sectors[1])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        alloc::encode_record_sector(&record_a, &mut sectors[2])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        alloc::encode_record_sector(&record_b, &mut sectors[3])
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        for sector in sectors {
            io::stdout().write_all(&sector)?;
        }
        return Ok(());
    }
    let older = Superblock {
        feature_flags: 0x5a5a,
        generation: 7,
        root_lba: 0x1234_5678,
        root_generation: 7,
        snapshot_id: 0x8877_6655,
        snapshot_parent: 0x1122_3344,
    };
    let newer = Superblock { generation: 8, ..older };
    let mut older_slot = [0u8; SLOT_BYTES];
    let mut newer_slot = [0u8; SLOT_BYTES];
    encode_slot(&older, &mut older_slot)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    encode_slot(&newer, &mut newer_slot)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    io::stdout().write_all(&older_slot)?;
    io::stdout().write_all(&newer_slot)?;
    Ok(())
}
