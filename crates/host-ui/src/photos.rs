use slint::{Image, Rgb8Pixel, SharedPixelBuffer};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 400;
const COUNT: usize = 8;

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

const PALETTES: [[Rgb; 3]; COUNT] = [
    [Rgb(14, 111, 122), Rgb(31, 181, 164), Rgb(106, 79, 208)],
    [Rgb(106, 79, 208), Rgb(165, 95, 214), Rgb(47, 111, 208)],
    [Rgb(208, 138, 47), Rgb(224, 179, 90), Rgb(208, 80, 47)],
    [Rgb(47, 111, 208), Rgb(95, 165, 224), Rgb(31, 181, 164)],
    [Rgb(242, 179, 107), Rgb(217, 119, 122), Rgb(65, 80, 126)],
    [Rgb(191, 227, 245), Rgb(79, 155, 209), Rgb(27, 79, 134)],
    [Rgb(47, 107, 74), Rgb(63, 143, 98), Rgb(23, 58, 44)],
    [Rgb(11, 16, 48), Rgb(59, 42, 119), Rgb(199, 106, 154)],
];

#[derive(Default)]
pub struct Photos {
    index: usize,
    zoom: f32,
    rotation: u32,
}

impl Photos {
    pub fn new() -> Self {
        Self {
            index: 0,
            zoom: 1.0,
            rotation: 0,
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn rotation(&self) -> u32 {
        self.rotation
    }

    pub fn select(&mut self, index: usize) {
        if index < COUNT {
            self.index = index;
            self.reset_view();
        }
    }

    pub fn prev(&mut self) {
        self.index = (self.index + COUNT - 1) % COUNT;
        self.reset_view();
    }

    pub fn next(&mut self) {
        self.index = (self.index + 1) % COUNT;
        self.reset_view();
    }

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom * 1.25).min(4.0);
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom / 1.25).max(0.25);
    }

    pub fn rotate(&mut self) {
        self.rotation = (self.rotation + 90) % 360;
    }

    pub fn reset_view(&mut self) {
        self.zoom = 1.0;
        self.rotation = 0;
    }

    pub fn image(&self) -> Image {
        Image::from_rgb8(rotate(base_image(self.index), self.rotation))
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0);
    Rgb(
        (f32::from(a.0) + (f32::from(b.0) - f32::from(a.0)) * t).round() as u8,
        (f32::from(a.1) + (f32::from(b.1) - f32::from(a.1)) * t).round() as u8,
        (f32::from(a.2) + (f32::from(b.2) - f32::from(a.2)) * t).round() as u8,
    )
}

fn base_image(index: usize) -> SharedPixelBuffer<Rgb8Pixel> {
    let mut buffer = SharedPixelBuffer::new(WIDTH, HEIGHT);
    let [c1, c2, c3] = PALETTES[index];
    for (offset, bytes) in buffer
        .make_mut_bytes()
        .as_chunks_mut::<3>()
        .0
        .iter_mut()
        .enumerate()
    {
        let x = (offset % WIDTH as usize) as f32 / WIDTH as f32;
        let y = (offset / WIDTH as usize) as f32 / HEIGHT as f32;
        let diagonal = (x + y) * 0.5;
        let mut color = mix(c1, c2, diagonal);
        let glow = (1.0 - ((x - 0.72).powi(2) + (y - 0.28).powi(2)) * 4.0).max(0.0);
        color = mix(color, c3, glow * 0.55);
        let ridge = (y - (0.62 + 0.12 * (x * 7.0 + index as f32).sin())).abs();
        if ridge < 0.025 {
            color = mix(color, Rgb(255, 255, 255), 0.22);
        }
        bytes.copy_from_slice(&[color.0, color.1, color.2]);
    }
    buffer
}

fn rotate(source: SharedPixelBuffer<Rgb8Pixel>, rotation: u32) -> SharedPixelBuffer<Rgb8Pixel> {
    let sideways = rotation == 90 || rotation == 270;
    let width = if sideways { HEIGHT } else { WIDTH };
    let height = if sideways { WIDTH } else { HEIGHT };
    let mut target = SharedPixelBuffer::new(width, height);
    let src = source.as_bytes();
    let dst = target.make_mut_bytes();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (tx, ty) = match rotation {
                90 => (HEIGHT - 1 - y, x),
                180 => (WIDTH - 1 - x, HEIGHT - 1 - y),
                270 => (y, WIDTH - 1 - x),
                _ => (x, y),
            };
            let from = ((y * WIDTH + x) * 3) as usize;
            let to = ((ty * width + tx) * 3) as usize;
            dst[to..to + 3].copy_from_slice(&src[from..from + 3]);
        }
    }
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_wraps_and_resets_view() {
        let mut photos = Photos::new();
        photos.zoom_in();
        photos.rotate();
        photos.prev();
        assert_eq!(photos.index(), COUNT - 1);
        assert_eq!(photos.zoom(), 1.0);
        assert_eq!(photos.rotation(), 0);
        photos.next();
        assert_eq!(photos.index(), 0);
    }

    #[test]
    fn zoom_is_clamped() {
        let mut photos = Photos::new();
        for _ in 0..20 {
            photos.zoom_in();
        }
        assert_eq!(photos.zoom(), 4.0);
        for _ in 0..20 {
            photos.zoom_out();
        }
        assert_eq!(photos.zoom(), 0.25);
    }

    #[test]
    fn rotation_changes_dimensions_and_wraps() {
        let mut photos = Photos::new();
        let size = photos.image().size();
        assert_eq!((size.width, size.height), (WIDTH, HEIGHT));
        photos.rotate();
        let size = photos.image().size();
        assert_eq!((size.width, size.height), (HEIGHT, WIDTH));
        for _ in 0..3 {
            photos.rotate();
        }
        assert_eq!(photos.rotation(), 0);
    }
}
