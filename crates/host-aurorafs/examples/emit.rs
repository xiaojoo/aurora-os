use host_aurorafs::{encode_slot, Superblock, SLOT_BYTES};
use std::io::{self, Write};

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
