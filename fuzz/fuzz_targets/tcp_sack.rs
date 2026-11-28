#![no_main]

use libfuzzer_sys::fuzz_target;
use host_tcp::sack::{Block, Scoreboard};


fuzz_target!(|data: &[u8]| {
    if data.len() < 8 {
        return;
    }
    let word = |o: usize| u32::from_le_bytes(data[o..o + 4].try_into().unwrap());
    let mut blocks = [Block::default(); 4];
    let mut n = 0;
    for i in 0..4 {
        let o = 8 + i * 8;
        if o + 8 > data.len() {
            break;
        }
        blocks[n] = Block { l: word(o), r: word(o + 4) };
        n += 1;
    }
    let mut filtered = [Block::default(); 4];
    let count = host_tcp::sack::sanitize_blocks(&blocks[..n], word(0), word(4), &mut filtered);
    let mut scoreboard = Scoreboard::new(word(0));
    scoreboard.update(word(4), &filtered[..count]);
    let _ = scoreboard.highest_sacked();
    let _ = scoreboard.next_hole(word(0));
    scoreboard.on_timeout();
});
