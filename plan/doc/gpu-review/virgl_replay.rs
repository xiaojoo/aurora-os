//! Replay the G7 QEMU trace through Aurora's control queue on the host.
//! From aurora-os/ run the test binary with the filter `replay_virgl_capture`.
//! Set VIRGL_WIRE to replay another recording of the same two-capset fixture.

#![forbid(unsafe_code)]
#![allow(dead_code)]

#[path = "../../aurora-os/kernel/src/driver/virtio/gpu/control.rs"]
mod control;
#[path = "../../aurora-os/kernel/src/driver/virtio/gpu/protocol.rs"]
mod protocol;
#[path = "../../aurora-os/kernel/src/driver/virtio/transport.rs"]
mod transport;

use control::{ControlQueue, QueueError, QueueTransport};
use protocol::{ProtocolError, HEADER_BYTES};
use transport::{feature_bits, feature_word, select_features, REQUIRED_TRANSPORT_FEATURES};

const VIRGL: u64 = 1;
const PAGE: usize = 4096;
// The Windows fixture requests the advertised maximum version of each capset.
const EXPECTED: [(u32, u32, u32); 2] = [(1, 1, 308), (2, 2, 1408)];

#[derive(Clone)]
struct Capture {
    offered: u64,
    accepted: u64,
    packets: Vec<(Vec<u8>, Vec<u8>)>,
}

fn capture() -> Capture {
    let path =
        std::env::var_os("VIRGL_WIRE").unwrap_or_else(|| "../doc/gpu-review/virgl-wire.txt".into());
    let text = std::fs::read_to_string(path).expect("missing G7 capture");
    let mut lines = text.lines();
    let header: Vec<_> = lines.next().expect("missing features").split(' ').collect();
    assert_eq!(header.len(), 4);
    assert_eq!(header[0], "features");
    assert_eq!(header[3], "2");
    let hex = |s: &str| {
        assert!(!s.is_empty() && s.len() % 2 == 0 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect::<Vec<_>>()
    };
    let features = |s: &str| u64::from_be_bytes(hex(s).try_into().expect("expected 64 bits"));
    let packets = lines
        .map(|line| {
            let (request, response) = line.split_once(' ').expect("missing reply");
            (hex(request), hex(response))
        })
        .collect::<Vec<_>>();
    assert_eq!(packets.len(), 2 * EXPECTED.len());
    Capture {
        offered: features(header[1]),
        accepted: features(header[2]),
        packets,
    }
}

struct Wire<'a>(std::slice::Iter<'a, (Vec<u8>, Vec<u8>)>);

impl QueueTransport for Wire<'_> {
    fn submit(&mut self, request: &[u8], response: &mut [u8]) -> Result<usize, QueueError> {
        let (sent, received) = self.0.next().ok_or(QueueError::Transport)?;
        // Leave header and payload validation to the guest code under test.
        if request != sent || received.len() > response.len() {
            return Err(QueueError::Transport);
        }
        response[..received.len()].copy_from_slice(received);
        Ok(received.len())
    }
}

fn query_pair(capture: &Capture, count: u32) -> Result<Vec<(u32, u32, u32)>, QueueError> {
    let mut queue = ControlQueue::new(Wire(capture.packets.iter()));
    let mut seen = Vec::new();
    queue.virgl_pair(count, &mut [0; PAGE], |index, info, payload| {
        assert_eq!(index as usize, seen.len());
        let recorded = &capture.packets[2 * seen.len() + 1].1[HEADER_BYTES..];
        assert_eq!(payload, recorded);
        seen.push((info.id, info.max_version, info.max_size));
    })?;
    Ok(seen)
}

fn replay(capture: &Capture) -> Result<(), QueueError> {
    let low = capture.offered as u32;
    let high = (capture.offered >> 32) as u32;
    let accepted = select_features(feature_bits(low, high), REQUIRED_TRANSPORT_FEATURES, VIRGL)
        .map_err(|_| QueueError::Transport)?;
    if [feature_word(accepted, 0), feature_word(accepted, 1)] != [1, 1]
        || accepted != capture.accepted
    {
        return Err(QueueError::Transport);
    }
    if query_pair(capture, EXPECTED.len() as u32)? != EXPECTED {
        return Err(ProtocolError::InvalidCapset.into());
    }
    Ok(())
}

#[test]
fn replay_virgl_capture() {
    assert_eq!(replay(&capture()), Ok(()));
}

#[test]
fn replay_virgl_capture_keeps_2d_selection() {
    let gl = capture().offered;
    let control = 0x0000_0101_3000_0002; // virtio-gpu-pci in virgl.json
    let base = REQUIRED_TRANSPORT_FEATURES;
    for offered in [gl, control] {
        assert_eq!(select_features(offered, base, 0), Ok(base));
    }
    assert_eq!(select_features(control, base, VIRGL), Ok(base));
    assert_eq!(select_features(gl, base, VIRGL), Ok(base | VIRGL));
}

#[test]
fn replay_virgl_capture_follows_advertised_layout() {
    let mut alternate = capture();
    // Reverse the IDs, change both versions, and exercise the full reply page.
    let caps = [(2u32, 3u32, (PAGE - HEADER_BYTES) as u32), (1, 4, 97)];
    for (pair, (id, version, size)) in alternate.packets.chunks_exact_mut(2).zip(caps) {
        let [(_, info), (request, reply)] = pair else {
            unreachable!()
        };
        info[24..28].copy_from_slice(&id.to_le_bytes());
        info[28..32].copy_from_slice(&version.to_le_bytes());
        info[32..36].copy_from_slice(&size.to_le_bytes());
        request[24..32].copy_from_slice(&info[24..32]);
        reply.resize(HEADER_BYTES + size as usize, 0xa5);
    }
    assert_eq!(query_pair(&alternate, 2).unwrap(), caps);
    assert!(replay(&alternate).is_err()); // valid exchange, different recording
}

#[test]
fn replay_virgl_capture_rejects_invalid_advertisements() {
    let good = capture();
    let invalid = Err(QueueError::Protocol(ProtocolError::InvalidCapset));
    for count in [0, 1, 3, u32::MAX] {
        assert_eq!(query_pair(&good, count), invalid);
    }
    // A replay mismatch returns Transport. Require rejection by the parser
    // itself, before a request using invalid metadata reaches the wire.
    for (packet, offset, value) in [(2, 24, 1u32), (0, 24, 3), (0, 28, 0), (0, 32, 0)] {
        let mut bad = good.clone();
        bad.packets[packet].1[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        assert_eq!(query_pair(&bad, 2), invalid);
    }
    let mut oversized = good.clone();
    let size = (PAGE + 1 - HEADER_BYTES) as u32;
    oversized.packets[0].1[32..36].copy_from_slice(&size.to_le_bytes());
    assert_eq!(
        query_pair(&oversized, 2),
        Err(QueueError::Protocol(ProtocolError::BufferTooSmall {
            needed: PAGE + 1,
            actual: PAGE,
        }))
    );
}

#[test]
fn replay_virgl_capture_rejects_mutations() {
    let good = capture();
    assert_eq!(replay(&good), Ok(()));
    let reject = |change: fn(&mut Capture)| {
        let mut bad = good.clone();
        change(&mut bad);
        assert!(replay(&bad).is_err());
    };
    reject(|c| c.offered &= !VIRGL);
    reject(|c| c.offered &= !REQUIRED_TRANSPORT_FEATURES);
    reject(|c| c.accepted |= 2);
    reject(|c| c.packets.swap(0, 2));
    reject(|c| c.packets[0].0[31] ^= 1);
    reject(|c| c.packets[0].1[39] ^= 1);
    reject(|c| c.packets[1].1[16] ^= 1);
    reject(|c| c.packets[2].1[24] = 0);
    reject(|c| c.packets[1].1[HEADER_BYTES..].fill(0));
    for i in 0..good.packets.len() {
        let mut short = good.clone();
        short.packets[i].1.pop();
        assert!(replay(&short).is_err(), "truncated packet {i}");
        let mut stale = good.clone();
        stale.packets[i].1[8] ^= 1;
        assert!(matches!(
            replay(&stale),
            Err(QueueError::Protocol(ProtocolError::FenceMismatch { .. }))
        ));
    }
}
