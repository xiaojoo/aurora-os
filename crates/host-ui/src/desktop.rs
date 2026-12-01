//! 桌面图标布局:网格吸附、避免重叠、多选整体移动、整理。纯逻辑,可单元测试。
//!
//! 坐标系:桌面工作区左上角为原点,单位为逻辑像素。
//! 网格单元 78×92;图标 76×80,放在单元内偏移 (3, 6) 处。

pub const CELL_W: f32 = 78.0;
pub const CELL_H: f32 = 92.0;
pub const PAD_X: f32 = 18.0;
pub const PAD_Y: f32 = 16.0;
pub const OFFSET_X: f32 = 0.0;
pub const OFFSET_Y: f32 = 0.0;
pub const ICON_W: f32 = 78.0;
pub const ICON_H: f32 = 92.0;

const _: () = assert!(ICON_W <= CELL_W && ICON_H <= CELL_H);

pub const COUNT: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub col: i32,
    pub row: i32,
}

#[derive(Clone, Debug)]
pub struct Desktop {
    cells: [Cell; COUNT],
    /// 工作区尺寸(用来算每列能放几行、一共有几列)。
    width: f32,
    height: f32,
}

impl Desktop {
    pub fn new(width: f32, height: f32) -> Self {
        let mut desktop = Self {
            cells: [Cell { col: 0, row: 0 }; COUNT],
            width,
            height,
        };
        desktop.arrange();
        desktop
    }

    pub fn set_area(&mut self, width: f32, height: f32) {
        self.width = width;
        self.height = height;
        // 工作区变小后,放不下的图标重新整理,避免出界后互相叠在边缘
        if (0..COUNT).any(|i| !self.fits(self.cells[i])) {
            self.arrange();
        }
    }

    /// 每列可放的行数(至少 1)。
    pub fn rows(&self) -> i32 {
        (((self.height - PAD_Y - OFFSET_Y) / CELL_H).floor() as i32).max(1)
    }

    /// 可用的列数(至少 1)。
    pub fn cols(&self) -> i32 {
        (((self.width - PAD_X - OFFSET_X) / CELL_W).floor() as i32).max(1)
    }

    fn fits(&self, cell: Cell) -> bool {
        cell.col >= 0 && cell.row >= 0 && cell.col < self.cols() && cell.row < self.rows()
    }

    /// 图标左上角的像素坐标。
    pub fn position(&self, index: usize) -> (f32, f32) {
        let cell = self.cells[index];
        (
            PAD_X + cell.col as f32 * CELL_W + OFFSET_X,
            PAD_Y + cell.row as f32 * CELL_H + OFFSET_Y,
        )
    }

    #[cfg(test)]
    pub fn cell(&self, index: usize) -> Cell {
        self.cells[index]
    }

    /// 列优先自动排布:一列放满再换下一列。
    pub fn arrange(&mut self) {
        let rows = self.rows();
        for i in 0..COUNT {
            let n = i as i32;
            self.cells[i] = Cell { col: n / rows, row: n % rows };
        }
    }

    fn occupied_by_other(&self, cell: Cell, moving: &[usize]) -> bool {
        (0..COUNT).any(|i| !moving.contains(&i) && self.cells[i] == cell)
    }

    /// 像素坐标 → 最近的格(并限制在工作区内)。
    fn nearest_cell(&self, x: f32, y: f32) -> Cell {
        let col = ((x - PAD_X - OFFSET_X) / CELL_W).round() as i32;
        let row = ((y - PAD_Y - OFFSET_Y) / CELL_H).round() as i32;
        Cell {
            col: col.clamp(0, self.cols() - 1),
            row: row.clamp(0, self.rows() - 1),
        }
    }

    /// 从 `start` 开始,按"本列向下 → 下一列从头"的顺序找第一个空格。
    /// 搜索范围覆盖整个网格,所以只要网格里还有空位就一定找得到。
    fn first_free_from(&self, start: Cell, moving: &[usize], reserved: &[Cell]) -> Option<Cell> {
        let rows = self.rows();
        let cols = self.cols();
        let start_index = start.col * rows + start.row;
        for step in 0..(rows * cols) {
            let linear = (start_index + step) % (rows * cols);
            let cell = Cell { col: linear / rows, row: linear % rows };
            if !self.occupied_by_other(cell, moving) && !reserved.contains(&cell) {
                return Some(cell);
            }
        }
        None
    }

    /// 拖放结束:`moving` 里每个图标带着自己的落点像素。
    /// 每个图标落到最近的空格;被占用就顺延到下一个空格,保证两两不重叠。
    pub fn drop_icons(&mut self, drops: &[(usize, f32, f32)]) {
        let moving: Vec<usize> = drops.iter().map(|d| d.0).collect();
        let mut placed: Vec<Cell> = Vec::new();
        for &(index, x, y) in drops {
            if index >= COUNT {
                continue;
            }
            let wanted = self.nearest_cell(x, y);
            if let Some(cell) = self.first_free_from(wanted, &moving, &placed) {
                self.cells[index] = cell;
                placed.push(cell);
            }
        }
    }

    /// 是否存在两个图标落在同一格(用于断言与自检)。
    #[cfg(test)]
    pub fn has_overlap(&self) -> bool {
        (0..COUNT).any(|i| (i + 1..COUNT).any(|j| self.cells[i] == self.cells[j]))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Desktop, CELL_H, CELL_W, COUNT, OFFSET_X, OFFSET_Y, PAD_X, PAD_Y};

    fn desk() -> Desktop {
        // 贴近真实工作区:1280 宽、676 高(800 - 88 - 36)
        Desktop::new(1280.0, 676.0)
    }

    #[test]
    fn arrange_is_column_major_and_overlap_free() {
        let d = desk();
        assert_eq!(d.rows(), 7);
        assert!(!d.has_overlap());
        assert_eq!(d.cell(0), Cell { col: 0, row: 0 });
        assert_eq!(d.cell(5), Cell { col: 0, row: 5 });
    }

    #[test]
    fn short_area_wraps_to_second_column() {
        let d = Desktop::new(1280.0, 300.0);
        assert_eq!(d.rows(), 3);
        assert_eq!(d.cell(3), Cell { col: 1, row: 0 });
        assert!(!d.has_overlap());
    }

    #[test]
    fn position_matches_grid_formula() {
        let d = desk();
        let (x, y) = d.position(1);
        assert_eq!(x, PAD_X + OFFSET_X);
        assert_eq!(y, PAD_Y + CELL_H + OFFSET_Y);
    }

    #[test]
    fn dropping_on_an_empty_cell_snaps_exactly_there() {
        let mut d = desk();
        let x = PAD_X + OFFSET_X + 3.0 * CELL_W + 9.0; // 偏一点,应吸附到第 3 列
        let y = PAD_Y + OFFSET_Y + 2.0 * CELL_H - 11.0;
        d.drop_icons(&[(0, x, y)]);
        assert_eq!(d.cell(0), Cell { col: 3, row: 2 });
        assert!(!d.has_overlap());
    }

    #[test]
    fn dropping_on_an_occupied_cell_never_overlaps() {
        let mut d = desk();
        // 把 0 号拖到 1 号所在的格
        let (x, y) = d.position(1);
        d.drop_icons(&[(0, x, y)]);
        assert!(!d.has_overlap());
        assert_ne!(d.cell(0), d.cell(1));
    }

    #[test]
    fn dropping_far_outside_is_clamped_into_the_area() {
        let mut d = desk();
        d.drop_icons(&[(2, -500.0, -500.0)]);
        assert!(d.cell(2).col >= 0 && d.cell(2).row >= 0);
        d.drop_icons(&[(2, 9000.0, 9000.0)]);
        assert!(d.cell(2).col < d.cols() && d.cell(2).row < d.rows());
        assert!(!d.has_overlap());
    }

    #[test]
    fn multi_drop_places_each_icon_in_a_distinct_free_cell() {
        let mut d = desk();
        // 三个图标同时落在同一点:应各占一格
        d.drop_icons(&[(0, 400.0, 300.0), (1, 400.0, 300.0), (2, 400.0, 300.0)]);
        assert!(!d.has_overlap());
        let cells = [d.cell(0), d.cell(1), d.cell(2)];
        assert!(cells[0] != cells[1] && cells[1] != cells[2] && cells[0] != cells[2]);
    }

    #[test]
    fn shrinking_the_area_rearranges_instead_of_overlapping() {
        let mut d = desk();
        d.drop_icons(&[(5, 1000.0, 600.0)]);
        d.set_area(1280.0, 200.0);
        assert!(!d.has_overlap());
        for i in 0..COUNT {
            let c = d.cell(i);
            assert!(c.col < d.cols() && c.row < d.rows());
        }
    }

    #[test]
    fn arrange_after_scatter_restores_a_clean_layout() {
        let mut d = desk();
        d.drop_icons(&[(0, 900.0, 500.0), (3, 700.0, 100.0)]);
        d.arrange();
        assert!(!d.has_overlap());
        assert_eq!(d.cell(0), Cell { col: 0, row: 0 });
    }
}
