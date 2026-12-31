//! With two strictly alternating slots, the spare has age zero (uninitialized)
//! or two (the frame before the visible one). CPU ticks do not age buffers.

use super::damage::Damage;

pub(crate) enum FlipHistory {
    Fresh,
    Available(Damage),
    InFlight(Damage),
}

impl FlipHistory {
    pub(super) fn pending(&self) -> bool {
        matches!(self, Self::InFlight(_))
    }

    /// The caller keeps painting into the CPU canvas and accumulating damage
    /// while busy. Only an accepted snapshot can consume that damage.
    pub(super) fn submit<E>(
        &mut self,
        dirty: &mut Damage,
        (w, h): (u32, u32),
        publish: impl FnOnce(&Damage) -> Result<(), E>,
    ) -> Result<bool, E> {
        if dirty.is_empty() {
            return Ok(false);
        }
        let mut upload = *dirty;
        match self {
            Self::InFlight(_) => return Ok(false),
            Self::Fresh => upload.add(0, 0, w, h, w, h),
            Self::Available(previous) => {
                for r in previous.rects() {
                    upload.add(r.x, r.y, r.width, r.height, w, h);
                }
            }
        }
        publish(&upload)?;
        // Store only the logical delta. Persisting the repair rectangles
        // here would make the first full upload repeat on every flip.
        *self = Self::InFlight(core::mem::replace(dirty, Damage::new()));
        Ok(true)
    }

    pub(super) fn poll<E>(
        &mut self,
        completed: impl FnOnce() -> Result<bool, E>,
    ) -> Result<(), E> {
        if let Self::InFlight(delta) = self {
            if completed()? {
                *self = Self::Available(*delta);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODE: (u32, u32) = (32, 8);

    fn mark(d: &mut Damage, x: u32) {
        d.add(x, 2, 1, 1, MODE.0, MODE.1);
    }

    #[test]
    fn busy_ticks_coalesce_and_only_original_damage_ages() {
        let mut state = FlipHistory::Fresh;
        let mut dirty = Damage::new();
        let send = |state: &mut FlipHistory, d: &mut Damage, xs: &[u32]| {
            let mut called = false;
            let submitted = state.submit(d, MODE, |upload| {
                called = true;
                if xs == [0] {
                    let rect = upload.rects()[0];
                    assert_eq!((rect.x, rect.y, rect.width, rect.height), (0, 0, 32, 8));
                } else {
                    assert!(xs.iter().all(|&x| upload.rects().iter().any(|r|
                        (r.x, r.y, r.width, r.height) == (x, 2, 1, 1))));
                }
                assert_eq!(upload.rects().len(), xs.len());
                Ok::<_, ()>(())
            });
            assert_eq!((submitted, called), (Ok(!xs.is_empty()), !xs.is_empty()));
        };
        send(&mut state, &mut dirty, &[]);
        mark(&mut dirty, 2);
        send(&mut state, &mut dirty, &[0]);
        for x in [8, 16, 8] {
            mark(&mut dirty, x);
            state.poll(|| Ok::<_, ()>(false)).unwrap();
            send(&mut state, &mut dirty, &[]);
        }
        assert_eq!(dirty.rects().len(), 2);
        state.poll(|| Ok::<_, ()>(true)).unwrap();
        send(&mut state, &mut dirty, &[2, 8, 16]);
        state.poll(|| Ok::<_, ()>(true)).unwrap();
        mark(&mut dirty, 26);
        send(&mut state, &mut dirty, &[8, 16, 26]);
        assert!(dirty.is_empty());
    }

    #[test]
    fn ten_thousand_delayed_flips_match_full_snapshots() {
        const FRAMES: u32 = 10_000;
        let mut state = FlipHistory::Fresh;
        let mut dirty = Damage::new();
        let mut canvas = [[0u32; MODE.0 as usize]; MODE.1 as usize];
        let mut front = canvas;
        let mut spare = [[u32::MAX; MODE.0 as usize]; MODE.1 as usize];
        canvas[2][2] = 1;
        mark(&mut dirty, 2);

        for frame in 1..=FRAMES {
            // No new paint on the retry tick. Copy only the requested regions
            // into the older slot, then compare it to an independent full copy.
            let snapshot = canvas;
            let sent = state.submit(&mut dirty, MODE, |upload| {
                let mut copied = 0;
                for r in upload.rects() {
                    for y in r.y..r.y + r.height {
                        let xs = r.x as usize..(r.x + r.width) as usize;
                        spare[y as usize][xs.clone()].copy_from_slice(&canvas[y as usize][xs]);
                    }
                    copied += r.width * r.height;
                }
                assert_eq!(copied == MODE.0 * MODE.1, frame == 1, "frame {frame}");
                Ok::<_, ()>(())
            });
            assert_eq!(sent, Ok(true));
            assert!(dirty.is_empty());

            if frame < FRAMES {
                // Repaint one pixel twice and move two others across rows.
                let points = [(1, 1), (frame % MODE.0, 4), (1, 1), (3 * frame % MODE.0, 7)];
                for (tick, (x, y)) in points.into_iter().enumerate() {
                    canvas[y as usize][x as usize] = 4 * frame + tick as u32;
                    dirty.add(x, y, 1, 1, MODE.0, MODE.1);
                    state.poll(|| Ok::<_, ()>(false)).unwrap();
                    assert_eq!(state.submit(&mut dirty, MODE, |_| Err(())), Ok(false));
                    assert_eq!(spare, snapshot, "frame {frame} tick {tick}");
                }
            }
            state.poll(|| Ok::<_, ()>(true)).unwrap();
            core::mem::swap(&mut front, &mut spare);
            assert_eq!(front, snapshot, "frame {frame}");
        }
        assert_eq!(front, canvas);
        assert!(!state.pending() && dirty.is_empty());
    }

    #[test]
    fn errors_do_not_claim_a_slot_or_forget_damage() {
        let mut state = FlipHistory::Fresh;
        let mut dirty = Damage::new();
        mark(&mut dirty, 2);
        assert_eq!(state.submit(&mut dirty, MODE, |_| Err(1)), Err(1));
        assert!(!state.pending() && !dirty.is_empty());
        assert_eq!(state.submit(&mut dirty, MODE, |_| Ok::<_, ()>(())), Ok(true));
        mark(&mut dirty, 8);
        assert_eq!(state.poll(|| Err(2)), Err(2));
        assert!(state.pending());
        assert_eq!(state.submit(&mut dirty, MODE, |_| Err(3)), Ok(false));
        assert!(!dirty.is_empty());
    }
}
