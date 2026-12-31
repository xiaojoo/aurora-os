//! Bounded damage for one frame at a fixed resolution. Rectangles describe
//! uploads from the complete back buffer, never permission to read more of a
//! caller's surface. A bounding box may include unchanged pixels.

#![forbid(unsafe_code)]

pub(super) const CAPACITY: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    const EMPTY: Self = Self { x: 0, y: 0, width: 0, height: 0 };

    // add() clips before computing either half-open endpoint.
    fn right(self) -> u32 {
        self.x + self.width
    }

    fn bottom(self) -> u32 {
        self.y + self.height
    }

    fn area(self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }

    fn touches(self, other: Self) -> bool {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        // A shared edge is useful for consecutive rows. A single shared
        // corner would turn a diagonal line into a large filled square.
        left <= right && top <= bottom && (left < right || top < bottom)
    }

    fn bounds(self, other: Self) -> Self {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        Self {
            x,
            y,
            width: self.right().max(other.right()) - x,
            height: self.bottom().max(other.bottom()) - y,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Damage {
    rects: [Rect; CAPACITY],
    len: usize,
    // Disjoint after merging, so even a u32::MAX square fits in u64.
    area: u64,
    // First possible contact when growing the last rectangle to the right.
    next_x: u32,
}

impl Damage {
    pub(crate) const fn new() -> Self {
        Self { rects: [Rect::EMPTY; CAPACITY], len: 0, area: 0, next_x: u32::MAX }
    }

    pub(crate) fn rects(&self) -> &[Rect] {
        &self.rects[..self.len]
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub(crate) fn add(&mut self, x: u32, y: u32, w: u32, h: u32, screen_w: u32, screen_h: u32) {
        let width = w.min(screen_w.saturating_sub(x));
        let height = h.min(screen_h.saturating_sub(y));
        if width == 0 || height == 0 {
            return;
        }
        let r = Rect { x, y, width, height };
        // Painting left-to-right: interior pixels and new spans extending
        // the same run don't need to search the list on every store.
        if self.len != 0 {
            let last = &mut self.rects[self.len - 1];
            if x >= last.x && x <= last.right() && y >= last.y && r.bottom() <= last.bottom() {
                if r.right() <= last.right() {
                    return;
                }
                if r.right() < self.next_x {
                    self.area -= last.area();
                    last.width = r.right() - last.x;
                    self.area += last.area();
                    self.check_coverage(screen_w, screen_h);
                    return;
                }
            }
        }
        self.merge(r);
        self.check_coverage(screen_w, screen_h);
    }

    fn merge(&mut self, mut r: Rect) {
        let mut i = 0;
        while i < self.len {
            let old = self.rects[i];
            if old.touches(r) {
                r = r.bounds(old);
                self.area -= old.area();
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                // The enlarged box might now touch an earlier rectangle.
                i = 0;
            } else {
                i += 1;
            }
        }
        if self.len == CAPACITY {
            // Include the incoming rectangle too. Never drop the 17th mark.
            for &old in self.rects() {
                r = r.bounds(old);
            }
            self.len = 0;
            self.area = 0;
        }
        self.next_x = self.rects().iter().map(|old| old.x)
            .filter(|&x| x >= r.right()).min().unwrap_or(u32::MAX);
        self.rects[self.len] = r;
        self.len += 1;
        self.area += r.area();
    }

    fn check_coverage(&mut self, width: u32, height: u32) {
        let total = u64::from(width) * u64::from(height);
        // At least 75% coverage. Subtract instead of multiplying by 3 or 4.
        if self.area >= total - total / 4 {
            self.rects[0] = Rect { x: 0, y: 0, width, height };
            self.len = 1;
            self.area = total;
            self.next_x = u32::MAX;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_offscreen_and_overflowing_extents() {
        let mut d = Damage::new();
        for (x, y, w, h) in [(5, 0, 2, 3), (0, 4, 5, 1), (0, 0, 0, 1), (0, 0, 4, 0)] {
            d.add(x, y, w, h, 5, 4);
        }
        d.add(0, 0, 1, 1, 0, 0);
        assert!(d.is_empty());
        d.add(3, 3, u32::MAX, u32::MAX, 5, 4);
        assert_eq!(d.rects(), &[Rect { x: 3, y: 3, width: 2, height: 1 }]);

        let mut largest = Damage::new();
        let n = u32::MAX;
        largest.add(0, 0, n, n, n, n);
        largest.add(n - 1, n - 1, n, n, n, n);
        assert_eq!(largest.area, u64::from(n).pow(2));
    }

    #[test]
    fn two_distant_cursor_patches_stay_local() {
        let mut d = Damage::new();
        for y in 37..69 {
            d.add(2, y, 32, 1, 1920, 1080);
            for x in 1800..1832 {
                d.add(x, y, 1, 1, 1920, 1080);
            }
        }
        assert_eq!(d.rects().len(), 2);
        assert_eq!(d.area * 4, 2 * 4096);
    }

    #[test]
    fn growth_bridges_earlier_rectangles_but_not_corners() {
        let mut d = Damage::new();
        d.add(8, 0, 2, 2, 20, 20);
        d.add(0, 0, 1, 2, 20, 20);
        for x in 1..8 {
            d.add(x, 0, 1, 2, 20, 20);
        }
        assert_eq!(d.rects(), &[Rect { x: 0, y: 0, width: 10, height: 2 }]);
        d.add(10, 2, 1, 1, 20, 20);
        assert_eq!(d.rects().len(), 2);
        d.add(9, 1, 3, 3, 20, 20);
        assert_eq!(d.rects(), &[Rect { x: 0, y: 0, width: 12, height: 4 }]);
    }

    #[test]
    fn capacity_includes_new_mark_and_coverage_counts_distinct_pixels() {
        let mut d = Damage::new();
        for i in 0..=CAPACITY {
            d.add(3 * i as u32, 0, 1, 1, 64, 64);
        }
        assert_eq!(d.rects(), &[Rect { x: 0, y: 0, width: 49, height: 1 }]);
        let mut d = Damage::new();
        for _ in 0..10 {
            d.add(0, 0, 4, 10, 12, 10);
        }
        d.add(6, 0, 4, 10, 12, 10);
        assert_eq!(d.area, 80);
        d.add(10, 0, 1, 10, 12, 10);
        assert_eq!(d.rects(), &[Rect { x: 0, y: 0, width: 12, height: 10 }]);
    }

    #[test]
    fn randomized_batches_keep_every_dirty_pixel_without_duplicate_uploads() {
        const W: usize = 41;
        const H: usize = 23;
        let mut seed = 12345u32;
        let mut rand = |n| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % n
        };
        for _ in 0..120 {
            let mut d = Damage::new();
            let mut marked = [[false; W]; H];
            for _ in 0..32 {
                let (x, y, w, h) = (rand(W + 3), rand(H + 2), rand(9), rand(7));
                d.add(x as u32, y as u32, w as u32, h as u32, W as u32, H as u32);
                for row in marked.iter_mut().skip(y).take(h) {
                    for pixel in row.iter_mut().skip(x).take(w) {
                        *pixel = true;
                    }
                }
                let mut sent = [[false; W]; H];
                for &r in d.rects() {
                    for row in &mut sent[r.y as usize..r.bottom() as usize] {
                        for pixel in &mut row[r.x as usize..r.right() as usize] {
                            assert!(!*pixel);
                            *pixel = true;
                        }
                    }
                }
                let sent = sent.iter().flatten();
                assert_eq!(sent.clone().filter(|&&p| p).count() as u64, d.area);
                assert!(sent.zip(marked.iter().flatten()).all(|(&s, &m)| s || !m));
            }
        }
    }
}
