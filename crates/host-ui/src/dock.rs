pub const COUNT: usize = 9;
pub const CENTERS: [f32; COUNT] = [44.0, 115.0, 173.0, 231.0, 289.0, 347.0, 405.0, 476.0, 534.0];
pub const BASE_SIZE: f32 = 52.0;
pub const MAX_SCALE: f32 = 1.45;
pub const RADIUS: f32 = 96.0;
pub const EDGE: f32 = 14.0;
const STIFFNESS: f32 = 300.0;
const DAMPING_RATIO: f32 = 0.68;
const SUB_STEP: f32 = 1.0 / 120.0;

#[derive(Debug)]
pub struct DockAnimation {
    scales: [f32; COUNT],
    velocities: [f32; COUNT],
    offsets: [f32; COUNT],
    pointer: Option<f32>,
    reduced: bool,
}

impl Default for DockAnimation {
    fn default() -> Self {
        Self::new()
    }
}

impl DockAnimation {
    pub fn new() -> Self {
        Self {
            scales: [1.0; COUNT],
            velocities: [0.0; COUNT],
            offsets: [0.0; COUNT],
            pointer: None,
            reduced: false,
        }
    }

    pub fn set_pointer(&mut self, x: f32) {
        if self.reduced {
            self.pointer = None;
            self.reset();
            return;
        }
        self.pointer = Some(x.clamp(0.0, 578.0));
    }

    pub fn leave(&mut self) {
        self.pointer = None;
        if self.reduced {
            self.reset();
        }
    }

    pub fn set_reduced(&mut self, reduced: bool) {
        self.reduced = reduced;
        if reduced {
            self.reset();
        }
    }

    pub fn scales(&self) -> [f32; COUNT] {
        self.scales
    }

    pub fn offsets(&self) -> [f32; COUNT] {
        self.offsets
    }

    pub fn tick(&mut self, dt: f32) -> bool {
        if self.reduced {
            self.reset();
            return false;
        }
        let targets = self.targets();
        let damping = 2.0 * STIFFNESS.sqrt() * DAMPING_RATIO;
        let steps = ((dt / SUB_STEP).ceil() as usize).max(1);
        let step = dt / steps as f32;
        let mut moving = false;
        for (i, target) in targets.into_iter().enumerate() {
            for _ in 0..steps {
                let acceleration = -STIFFNESS * (self.scales[i] - target)
                    - damping * self.velocities[i];
                self.velocities[i] += acceleration * step;
                self.scales[i] += self.velocities[i] * step;
            }
            if (self.scales[i] - target).abs() > 0.0005
                || self.velocities[i].abs() > 0.005
            {
                moving = true;
            }
        }
        self.layout_offsets();
        if !moving && self.pointer.is_none() {
            self.reset();
        }
        moving
    }

    fn targets(&self) -> [f32; COUNT] {
        let mut targets = [1.0; COUNT];
        if let Some(pointer) = self.pointer {
            for i in 0..COUNT {
                let distance = (CENTERS[i] - pointer).abs();
                if distance < RADIUS {
                    let t = distance / RADIUS;
                    targets[i] = 1.0 + (MAX_SCALE - 1.0) * (0.5 + 0.5 * (std::f32::consts::PI * t).cos());
                }
            }
        }
        targets
    }

    fn layout_offsets(&mut self) {
        let extra: [f32; COUNT] = std::array::from_fn(|i| (self.scales[i] - 1.0) * BASE_SIZE);
        let total: f32 = extra.iter().sum();
        let factor = if total > 0.0 { (2.0 * EDGE / total).min(1.0) } else { 1.0 };
        let mut left = 0.0;
        for (i, &extra_i) in extra.iter().enumerate() {
            let right = total - left - extra_i;
            self.offsets[i] = (left - right) * 0.5 * factor;
            left += extra_i;
        }
    }

    fn reset(&mut self) {
        self.scales = [1.0; COUNT];
        self.velocities = [0.0; COUNT];
        self.offsets = [0.0; COUNT];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(dock: &mut DockAnimation) {
        for _ in 0..240 {
            if !dock.tick(1.0 / 120.0) {
                break;
            }
        }
    }

    #[test]
    fn pointer_center_magnifies_and_leave_restores() {
        let mut dock = DockAnimation::new();
        dock.set_pointer(CENTERS[4]);
        settle(&mut dock);
        assert!(dock.scales()[4] > 1.40);
        assert!(dock.scales()[0] < 1.01);
        dock.leave();
        settle(&mut dock);
        assert_eq!(dock.scales(), [1.0; COUNT]);
        assert_eq!(dock.offsets(), [0.0; COUNT]);
    }

    #[test]
    fn neighbors_push_away_without_exceeding_total_budget() {
        let mut dock = DockAnimation::new();
        dock.set_pointer(CENTERS[4]);
        settle(&mut dock);
        let offsets = dock.offsets();
        assert!(offsets[3] < 0.0);
        assert!(offsets[5] > 0.0);
        assert!(offsets.iter().sum::<f32>().abs() < 0.001);
        assert!(offsets.iter().all(|offset| offset.abs() <= EDGE + 0.001));
    }

    #[test]
    fn reduced_motion_disables_pointer_animation() {
        let mut dock = DockAnimation::new();
        dock.set_reduced(true);
        dock.set_pointer(CENTERS[0]);
        assert!(!dock.tick(1.0 / 60.0));
        assert_eq!(dock.scales(), [1.0; COUNT]);
        assert_eq!(dock.offsets(), [0.0; COUNT]);
    }
}
