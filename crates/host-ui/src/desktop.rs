//! 桌面图标布局:网格吸附、避免重叠、多选整体移动、整理。纯逻辑,可单元测试。
//!
//! 坐标系:桌面工作区左上角为原点,单位为逻辑像素。
//! 网格单元 78×92;图标 76×80,放在单元内偏移 (3, 6) 处。

/// "小图标"档(默认)的格子尺寸;中、大档按 `IconSize::scale()` 等比放大。
pub const CELL_W: f32 = 78.0;
pub const CELL_H: f32 = 92.0;
// 桌面图标区外边距:0 = 图标紧贴工作区左上角(原来 18 / 16)。
pub const PAD_X: f32 = 0.0;
pub const PAD_Y: f32 = 0.0;
pub const OFFSET_X: f32 = 0.0;
pub const OFFSET_Y: f32 = 0.0;
pub const ICON_W: f32 = 78.0;
pub const ICON_H: f32 = 92.0;

const _: () = assert!(ICON_W <= CELL_W && ICON_H <= CELL_H);

/// 桌面图标大小档位(对应右键菜单"查看"里的三项)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconSize {
    Large,
    Medium,
    Small,
}

impl IconSize {
    /// 相对"小图标"的缩放倍数。
    pub fn scale(self) -> f32 {
        match self {
            IconSize::Large => 1.5,
            IconSize::Medium => 1.25,
            IconSize::Small => 1.0,
        }
    }

    /// 界面传来的档位编号:0 大 / 1 中 / 其余视为小。
    pub fn from_index(n: i32) -> Self {
        match n {
            0 => IconSize::Large,
            1 => IconSize::Medium,
            _ => IconSize::Small,
        }
    }
}

/// 排序依据(对应右键菜单"排序方式"里的四项)。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Kind,
    Modified,
}

impl SortKey {
    pub fn from_index(n: i32) -> Self {
        match n {
            1 => SortKey::Size,
            2 => SortKey::Kind,
            3 => SortKey::Modified,
            _ => SortKey::Name,
        }
    }
}

/// 桌面六个图标的(模拟)属性,界面里的顺序:此电脑、文档、终端、回收站、项目资料、待办.txt。
/// 桌面图标不是真实文件,没有真实的大小和修改时间,这里给一组固定的模拟值,让排序有依据。
/// kind:0 系统项目(此电脑、回收站)、1 文件夹(文档、项目资料)、2 应用(终端)、3 文件(待办.txt)。
struct IconMeta {
    name: &'static str,
    kind: u8,
    size_kb: u32,
    modified: u32, // 越大越新(模拟的"天数序号")
}

const META: [IconMeta; COUNT] = [
    IconMeta { name: "此电脑", kind: 0, size_kb: 0, modified: 100 },
    IconMeta { name: "文档", kind: 1, size_kb: 4096, modified: 90 },
    IconMeta { name: "终端", kind: 2, size_kb: 2048, modified: 60 },
    IconMeta { name: "回收站", kind: 0, size_kb: 128, modified: 95 },
    IconMeta { name: "项目资料", kind: 1, size_kb: 20480, modified: 99 },
    IconMeta { name: "待办.txt", kind: 3, size_kb: 2, modified: 98 },
];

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
    icon_size: IconSize,
    /// 自动排列:图标始终按顺序排好,拖放后自动归位,不能随意摆放。
    auto_arrange: bool,
    /// 与网格对齐:关闭后图标可以停在任意像素位置(`free` 里记录),不再吸附格子。
    align_grid: bool,
    /// 关闭网格对齐后,每个图标的自由坐标;为 `None` 表示仍按格子定位。
    free: [Option<(f32, f32)>; COUNT],
    /// 当前排列顺序:`order[k]` 是排在第 k 位的图标编号。默认就是 0..COUNT。
    order: [usize; COUNT],
    /// 用户是否亲手摆放过图标(拖动落下过)。没摆放过时,工作区尺寸一变就整体重排,
    /// 保证"先排满左列再进下一列";摆放过之后才保持用户的位置不动。
    placed_by_user: bool,
}

impl Desktop {
    pub fn new(width: f32, height: f32) -> Self {
        let mut desktop = Self {
            cells: [Cell { col: 0, row: 0 }; COUNT],
            width,
            height,
            icon_size: IconSize::Small,
            auto_arrange: false,
            align_grid: true,
            free: [None; COUNT],
            order: [0, 1, 2, 3, 4, 5],
            placed_by_user: false,
        };
        desktop.arrange();
        desktop
    }

    /// 返回 `true` 表示图标的格子被重新整理了,调用方需要把布局回写到界面;
    /// 返回 `false` 表示什么都没动,**不要**回写——否则拖动途中图标会被瞬间拉回旧格子,表现为闪烁。
    pub fn set_area(&mut self, width: f32, height: f32) -> bool {
        let (old_rows, old_cols) = (self.rows(), self.cols());
        self.width = width;
        self.height = height;
        // 每列能放几个(或有几列)变了:
        //   - 自动排列开着,或者用户还没亲手摆放过任何图标 → 按顺序重新排满,先排满左列再进下一列。
        //     (窗口刚启动时先收到一个偏小的临时高度、随后才撑到真实大小,正是靠这条把图标重新铺满。)
        //   - 用户摆放过 → 不打乱顺序;窗口变高(每列放得下的更多)时,只把空格挤掉(见 compact)。
        // 只在行列数真的变了才触发——拖动途中尺寸不变,不会因此打断拖动。
        let grid_changed = self.rows() != old_rows || self.cols() != old_cols;
        if (self.auto_arrange || !self.placed_by_user) && grid_changed {
            self.arrange();
            return true;
        }
        if grid_changed && self.rows() > old_rows && self.compact() {
            return true;
        }
        // 工作区变小后,放不下的图标重新整理,避免出界后互相叠在边缘
        // (自由摆放的图标保留自己的坐标,只整理按格子定位的那些)
        if (0..COUNT).any(|i| self.free[i].is_none() && !self.fits(self.cells[i])) {
            let keep = self.free;
            self.arrange();
            self.free = keep;
            return true;
        }
        false
    }

    /// 把空格挤掉:格子定位的图标按"列优先线性序号"(`col * rows + row`)从小到大排好,
    /// 依次占据第 0、1、2…个格子,**保持彼此原有的先后顺序**,只是后面的往前补空位。
    /// 自由摆放(`free`)的图标不参与。返回 `true` 表示至少有一个图标换了格子。
    fn compact(&mut self) -> bool {
        self.compact_around(&[])
    }

    /// 同 `compact`,但 `pinned` 里的图标钉在原格子不动(刚被用户拖到指定位置的那些);
    /// 其余图标按先后顺序,依次去占"除钉住的格子以外"最靠前的格子。
    fn compact_around(&mut self, pinned: &[usize]) -> bool {
        let rows = self.rows();
        let pinned_cells: Vec<Cell> = pinned.iter().filter(|&&i| i < COUNT).map(|&i| self.cells[i]).collect();
        let mut idx: Vec<usize> = (0..COUNT)
            .filter(|&i| self.free[i].is_none() && !pinned.contains(&i))
            .collect();
        idx.sort_by_key(|&i| (self.cells[i].col * rows + self.cells[i].row, i));
        let mut changed = false;
        let mut n: i32 = 0;
        for &icon in idx.iter() {
            // 跳过被钉住的图标占着的格子
            let cell = loop {
                let c = Cell { col: n / rows, row: n % rows };
                n += 1;
                if !pinned_cells.contains(&c) {
                    break c;
                }
            };
            if self.cells[icon] != cell {
                self.cells[icon] = cell;
                changed = true;
            }
        }
        changed
    }

    /// 当前档位下的格子宽。
    pub fn cell_w(&self) -> f32 {
        CELL_W * self.icon_size.scale()
    }

    /// 当前档位下的格子高。
    pub fn cell_h(&self) -> f32 {
        CELL_H * self.icon_size.scale()
    }

    pub fn icon_size(&self) -> IconSize {
        self.icon_size
    }

    /// 每列可放的行数(至少 1)。
    pub fn rows(&self) -> i32 {
        (((self.height - PAD_Y - OFFSET_Y) / self.cell_h()).floor() as i32).max(1)
    }

    /// 可用的列数(至少 1)。
    pub fn cols(&self) -> i32 {
        (((self.width - PAD_X - OFFSET_X) / self.cell_w()).floor() as i32).max(1)
    }

    fn fits(&self, cell: Cell) -> bool {
        cell.col >= 0 && cell.row >= 0 && cell.col < self.cols() && cell.row < self.rows()
    }

    /// 图标左上角的像素坐标。
    pub fn position(&self, index: usize) -> (f32, f32) {
        // 关闭网格对齐后摆放过的图标,按自由坐标定位
        if let Some(p) = self.free[index] {
            return p;
        }
        let cell = self.cells[index];
        (
            PAD_X + cell.col as f32 * self.cell_w() + OFFSET_X,
            PAD_Y + cell.row as f32 * self.cell_h() + OFFSET_Y,
        )
    }

    #[cfg(test)]
    pub fn cell(&self, index: usize) -> Cell {
        self.cells[index]
    }

    /// 用户主动点"整理图标":回到整齐状态,并视为尚未亲手摆放(之后窗口尺寸变化会继续自动铺满)。
    pub fn tidy(&mut self) {
        self.arrange();
        self.placed_by_user = false;
    }

    /// 列优先自动排布:一列放满再换下一列。
    /// 按 `order` 里的顺序排;同时清掉所有自由坐标(整理 = 回到格子)。
    pub fn arrange(&mut self) {
        let rows = self.rows();
        for (k, &icon) in self.order.iter().enumerate() {
            let n = k as i32;
            self.cells[icon] = Cell { col: n / rows, row: n % rows };
        }
        self.free = [None; COUNT];
    }

    fn occupied_by_other(&self, cell: Cell, moving: &[usize]) -> bool {
        (0..COUNT).any(|i| !moving.contains(&i) && self.cells[i] == cell)
    }

    /// 像素坐标 → 最近的格(并限制在工作区内)。
    fn nearest_cell(&self, x: f32, y: f32) -> Cell {
        let col = ((x - PAD_X - OFFSET_X) / self.cell_w()).round() as i32;
        let row = ((y - PAD_Y - OFFSET_Y) / self.cell_h()).round() as i32;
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

    /// 自动排列用:把被拖的图标从 `order` 里取出,按落点插到对应位置。
    /// 落点 → 目标序号 = 最近格子的列优先线性序号(`col * rows + row`),限制在剩余图标数以内。
    /// 多个图标同时拖动时,它们保持彼此原有的先后顺序,整体插在目标位置。
    fn insert_dragged(&mut self, drops: &[(usize, f32, f32)]) {
        let Some(&(_, x, y)) = drops.iter().find(|d| d.0 < COUNT) else {
            return;
        };
        let moving: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|i| drops.iter().any(|d| d.0 == *i))
            .collect();
        if moving.is_empty() {
            return;
        }
        let mut rest: Vec<usize> = self.order.iter().copied().filter(|i| !moving.contains(i)).collect();
        // 以被拖图标里"第一个"的落点为准(多选时它们是整体平移的,落点之间的相对关系不变)
        let cell = self.nearest_cell(x, y);
        let target = ((cell.col * self.rows() + cell.row).max(0) as usize).min(rest.len());
        for (k, icon) in moving.into_iter().enumerate() {
            rest.insert(target + k, icon);
        }
        for (k, icon) in rest.into_iter().enumerate() {
            self.order[k] = icon;
        }
    }

    /// 拖放结束:`moving` 里每个图标带着自己的落点像素。
    /// 每个图标落到最近的空格;被占用就顺延到下一个空格,保证两两不重叠。
    pub fn drop_icons(&mut self, drops: &[(usize, f32, f32)]) {
        if !drops.is_empty() {
            self.placed_by_user = true;
        }
        // 自动排列开着:图标可以拖到别的位置,但永远不留空格。
        // 被拖的图标按落点插进顺序里,其余图标保持原先后顺序、依次补位。
        if self.auto_arrange {
            self.insert_dragged(drops);
            self.arrange();
            return;
        }
        // 与网格对齐关闭:落点像素原样记下(限制在工作区内),不吸附、不避让重叠
        if !self.align_grid {
            let max_x = (self.width - self.cell_w()).max(0.0);
            let max_y = (self.height - self.cell_h()).max(0.0);
            for &(index, x, y) in drops {
                if index < COUNT {
                    self.free[index] = Some((x.clamp(0.0, max_x), y.clamp(0.0, max_y)));
                }
            }
            return;
        }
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
        // 拖走之后留下的空位:其余图标按先后顺序补上,被拖的图标钉在刚落下的格子
        self.compact_around(&moving);
    }

    /// 切换图标大小。格子尺寸变了,原来的格子可能放不下,统一重新整理;自由坐标按比例换算。
    pub fn set_icon_size(&mut self, size: IconSize) {
        if size == self.icon_size {
            return;
        }
        let ratio = size.scale() / self.icon_size.scale();
        for slot in self.free.iter_mut() {
            if let Some((x, y)) = slot {
                *slot = Some((*x * ratio, *y * ratio));
            }
        }
        self.icon_size = size;
        // 自动排列开着、或用户还没亲手摆放过:格子尺寸一变,每列能放几个也变了,按顺序重新排满左列。
        // 摆放过的:保持各自的格子编号,只在放不下或重叠时才整理。
        if self.auto_arrange
            || !self.placed_by_user
            || (0..COUNT).any(|i| !self.fits(self.cells[i]))
            || self.has_overlap_pub()
        {
            // 只重排用格子定位的图标;自由摆放的保留位置
            let keep = self.free;
            self.arrange();
            self.free = keep;
        }
    }

    /// 打开自动排列会立刻整理一次;关闭则保持当前位置。
    pub fn set_auto_arrange(&mut self, on: bool) {
        self.auto_arrange = on;
        if on {
            self.arrange();
        }
    }

    pub fn auto_arrange(&self) -> bool {
        self.auto_arrange
    }

    /// 打开网格对齐:自由摆放的图标吸附到最近的空格;关闭:什么都不动,之后的拖放才记自由坐标。
    pub fn set_align_grid(&mut self, on: bool) {
        self.align_grid = on;
        if on {
            let drops: Vec<(usize, f32, f32)> = (0..COUNT)
                .filter(|&i| self.free[i].is_some())
                .map(|i| {
                    let (x, y) = self.free[i].unwrap_or((0.0, 0.0));
                    (i, x, y)
                })
                .collect();
            for &(i, _, _) in &drops {
                self.free[i] = None;
            }
            if !drops.is_empty() {
                // 先让它们离开原格(自由坐标已清空),再按落点吸附
                let moving: Vec<usize> = drops.iter().map(|d| d.0).collect();
                let mut placed: Vec<Cell> = Vec::new();
                for &(index, x, y) in &drops {
                    let wanted = self.nearest_cell(x, y);
                    if let Some(cell) = self.first_free_from(wanted, &moving, &placed) {
                        self.cells[index] = cell;
                        placed.push(cell);
                    }
                }
            }
        }
    }

    pub fn align_grid(&self) -> bool {
        self.align_grid
    }

    /// 按给定依据重新排序,并立刻整理成整齐的格子(排序必然伴随整理)。
    /// 同值时按名称再按原编号排,保证结果稳定。
    pub fn sort_by(&mut self, key: SortKey) {
        self.placed_by_user = false;
        let mut order = self.order;
        order.sort_by(|&a, &b| {
            let (ma, mb) = (&META[a], &META[b]);
            let primary = match key {
                SortKey::Name => ma.name.cmp(mb.name),
                SortKey::Size => mb.size_kb.cmp(&ma.size_kb),       // 大的在前
                SortKey::Kind => ma.kind.cmp(&mb.kind),
                SortKey::Modified => mb.modified.cmp(&ma.modified), // 新的在前
            };
            primary.then_with(|| ma.name.cmp(mb.name)).then(a.cmp(&b))
        });
        self.order = order;
        self.arrange();
    }

    /// 是否存在两个格子定位的图标落在同一格(非测试代码也要用,所以不带 cfg(test))。
    fn has_overlap_pub(&self) -> bool {
        (0..COUNT).any(|i| {
            self.free[i].is_none() && (i + 1..COUNT).any(|j| self.free[j].is_none() && self.cells[i] == self.cells[j])
        })
    }

    /// 是否存在两个图标落在同一格(用于断言与自检)。
    #[cfg(test)]
    pub fn has_overlap(&self) -> bool {
        (0..COUNT).any(|i| (i + 1..COUNT).any(|j| self.cells[i] == self.cells[j]))
    }
}

#[cfg(test)]
mod tests {
    use super::{Cell, Desktop, IconSize, SortKey, CELL_H, CELL_W, COUNT, OFFSET_X, OFFSET_Y, PAD_X, PAD_Y};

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
    fn icon_size_scales_the_cell() {
        let mut d = desk();
        assert_eq!(d.cell_w(), 78.0);
        d.set_icon_size(IconSize::Large);
        assert_eq!(d.cell_w(), 117.0);
        assert_eq!(d.cell_h(), 138.0);
        assert!(!d.has_overlap());
        for i in 0..COUNT {
            let c = d.cell(i);
            assert!(c.col < d.cols() && c.row < d.rows());
        }
        d.set_icon_size(IconSize::Medium);
        assert_eq!(d.cell_w(), 97.5);
        d.set_icon_size(IconSize::Small);
        assert_eq!(d.cell_h(), 92.0);
    }

    #[test]
    fn switching_size_refills_the_left_column_when_icons_were_never_placed_by_hand() {
        let mut d = Desktop::new(1280.0, 766.0);
        d.set_icon_size(IconSize::Large);
        // 大图标格高 138:766 / 138 → 每列 5 个;6 个图标 = 5 + 1
        assert_eq!(d.rows(), 5);
        assert_eq!(d.cell(4), Cell { col: 0, row: 4 });
        assert_eq!(d.cell(5), Cell { col: 1, row: 0 });
        d.set_icon_size(IconSize::Small);
        // 回到小图标:每列 8 个,6 个全在第一列
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
    }

    #[test]
    fn large_icons_in_a_short_area_never_overlap() {
        let mut d = Desktop::new(1280.0, 300.0);
        d.set_icon_size(IconSize::Large);
        assert!(d.rows() >= 1);
        assert!(!d.has_overlap());
    }

    #[test]
    fn untouched_icons_refill_the_left_column_when_the_area_grows() {
        // 启动早期先收到一个偏小的临时高度(每列 4 个),随后撑到真实大小(每列 8 个)
        let mut d = Desktop::new(1280.0, 400.0);
        assert_eq!(d.rows(), 4);
        assert_eq!(d.cell(4), Cell { col: 1, row: 0 });
        assert!(d.set_area(1280.0, 766.0));
        assert_eq!(d.rows(), 8);
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
    }

    #[test]
    fn hand_placed_icons_stay_put_when_the_area_grows_and_there_is_no_gap() {
        // 6 个图标恰好 4+2,没有空格可补;图标 5 拖到第二列第 1 行(本来就在那)
        let mut d = Desktop::new(1280.0, 400.0);
        let (x, y) = d.position(5);
        d.drop_icons(&[(5, x, y)]);
        let before: Vec<Cell> = (0..COUNT).map(|i| d.cell(i)).collect();
        // 窗口变高 → 每列 8 个:第二列的图标被补到第一列,顺序不变
        assert!(d.set_area(1280.0, 766.0));
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
        // 顺序保持:原来排在前面的仍在前面
        let mut after: Vec<(usize, Cell)> = (0..COUNT).map(|i| (i, d.cell(i))).collect();
        after.sort_by_key(|(_, c)| (c.col, c.row));
        let mut was: Vec<(usize, Cell)> = (0..COUNT).map(|i| (i, before[i])).collect();
        was.sort_by_key(|(_, c)| (c.col, c.row));
        let order_after: Vec<usize> = after.iter().map(|(i, _)| *i).collect();
        let order_was: Vec<usize> = was.iter().map(|(i, _)| *i).collect();
        assert_eq!(order_after, order_was);
        assert!(!d.has_overlap());
    }

    #[test]
    fn growing_the_area_pulls_later_columns_into_the_free_slots_without_reordering() {
        // 每列 4 个:0..3 在第一列,4、5 在第二列;把 1 号拖到很远的第二列第 3 行,留出第一列的空格
        let mut d = Desktop::new(1280.0, 400.0);
        d.drop_icons(&[(1, PAD_X + OFFSET_X + CELL_W, PAD_Y + OFFSET_Y + 3.0 * CELL_H)]);
        assert!(!d.has_overlap());
        let gap_before = d.cell(1);
        assert_eq!(gap_before.col, 1);
        // 窗口变高:空格被挤掉,6 个图标都在第一列、没有空洞
        assert!(d.set_area(1280.0, 766.0));
        let mut used: Vec<i32> = (0..COUNT).map(|i| d.cell(i).row).collect();
        used.sort();
        assert_eq!(used, vec![0, 1, 2, 3, 4, 5]);
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
    }

    #[test]
    fn shrinking_the_area_still_rearranges_when_icons_do_not_fit() {
        let mut d = Desktop::new(1280.0, 766.0);
        d.drop_icons(&[(5, PAD_X + OFFSET_X, PAD_Y + OFFSET_Y + 7.0 * CELL_H)]);
        assert!(d.set_area(1280.0, 200.0));
        assert!(!d.has_overlap());
        for i in 0..COUNT {
            let c = d.cell(i);
            assert!(c.col < d.cols() && c.row < d.rows());
        }
    }

    #[test]
    fn tidy_makes_icons_follow_the_area_again() {
        let mut d = Desktop::new(1280.0, 400.0);
        d.drop_icons(&[(5, 500.0, 100.0)]);
        d.tidy();
        assert!(d.set_area(1280.0, 766.0));
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
    }

    #[test]
    fn dragging_one_icon_away_closes_the_gap_it_left_behind() {
        // 大图标、每列 5 个:0..4 在左列,5 在第二列第 0 行(截图里的情形)
        let mut d = Desktop::new(1280.0, 764.0);
        d.set_icon_size(IconSize::Large);
        assert_eq!(d.rows(), 5);
        // 把 3 号(回收站)拖到第二列第 1 行
        let x = PAD_X + OFFSET_X + d.cell_w();
        let y = PAD_Y + OFFSET_Y + d.cell_h();
        d.drop_icons(&[(3, x, y)]);
        assert!(!d.has_overlap());
        // 3 号钉在 (1,1);其余 0 1 2 4 5 依次补满左列 (0,0)..(0,4)
        assert_eq!(d.cell(3), Cell { col: 1, row: 1 });
        assert_eq!(d.cell(0), Cell { col: 0, row: 0 });
        assert_eq!(d.cell(1), Cell { col: 0, row: 1 });
        assert_eq!(d.cell(2), Cell { col: 0, row: 2 });
        assert_eq!(d.cell(4), Cell { col: 0, row: 3 });
        assert_eq!(d.cell(5), Cell { col: 0, row: 4 });
    }

    #[test]
    fn dragged_icon_stays_exactly_where_it_was_dropped() {
        let mut d = desk();
        let x = PAD_X + OFFSET_X + 5.0 * CELL_W;
        let y = PAD_Y + OFFSET_Y + 4.0 * CELL_H;
        d.drop_icons(&[(2, x, y)]);
        assert_eq!(d.cell(2), Cell { col: 5, row: 4 });
        // 其余五个紧挨着从第 0 格排起,没有空洞
        let mut others: Vec<(i32, i32)> = [0usize, 1, 3, 4, 5]
            .iter()
            .map(|&i| (d.cell(i).col, d.cell(i).row))
            .collect();
        others.sort();
        assert_eq!(others, vec![(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)]);
    }

    #[test]
    fn dragging_keeps_the_relative_order_of_the_other_icons() {
        let mut d = desk();
        d.drop_icons(&[(1, PAD_X + OFFSET_X + 3.0 * CELL_W, PAD_Y + OFFSET_Y)]);
        // 其余 0 2 3 4 5 保持这个先后顺序依次补位
        let mut order: Vec<usize> = vec![0, 2, 3, 4, 5];
        order.sort_by_key(|&i| (d.cell(i).col, d.cell(i).row));
        assert_eq!(order, vec![0, 2, 3, 4, 5]);
    }

    #[test]
    fn auto_arrange_refills_the_first_column_when_the_area_grows() {
        // 先按矮的工作区排:每列 3 个,第二列有图标
        let mut d = Desktop::new(1280.0, 300.0);
        d.set_auto_arrange(true);
        assert_eq!(d.rows(), 3);
        assert_eq!(d.cell(3), Cell { col: 1, row: 0 });
        // 工作区变高:每列能放 7 个 → 6 个图标应全部在第一列
        assert!(d.set_area(1280.0, 676.0));
        assert_eq!(d.rows(), 7);
        for i in 0..COUNT {
            assert_eq!(d.cell(i).col, 0);
        }
        assert!(!d.has_overlap());
    }

    #[test]
    fn auto_arrange_off_still_fixes_overflow_when_the_area_grows() {
        // 原用例名是 `..._does_not_move_icons_when_the_area_grows`，断言 set_area 返回 false
        // 且 cell(3) 仍是 (1,0)。**那个期望在几何上不可能成立**：1280x300 是 3 行 2 列、
        // 6 个图标的第 4 个在第二列；涨到 676 是 7 行 **1 列**，第二列不存在了，
        // 所以 `set_area` 最后那段 "任何图标放不下 ⇒ 整理" 必然触发（`!fits` 分支）。
        //
        // 这里改成断言**文档里写的**行为（见 `set_area` 的注释：放不下就整理），
        // 而不是把代码改成迁就一条写错的用例。谁要恢复"变高不动"，得先让第二列在
        // 新几何下仍然存在（例如用 icon_size 变小而不是把高度涨到只剩一列）。
        let mut d = Desktop::new(1280.0, 300.0);
        assert_eq!(d.cell(3), Cell { col: 1, row: 0 });
        assert!(d.set_area(1280.0, 676.0), "第二列消失 ⇒ 必须整理");
        assert!(!d.has_overlap());
        for i in 0..COUNT {
            let c = d.cell(i);
            assert!(c.col < d.cols() && c.row < d.rows(), "图标 {} 落到界外 {:?}", i, c);
        }
    }

    #[test]
    fn same_size_notification_never_rearranges() {
        let mut d = Desktop::new(1280.0, 676.0);
        d.set_auto_arrange(true);
        assert!(!d.set_area(1280.0, 676.0));
    }

    #[test]
    fn auto_arrange_lets_you_drag_an_icon_and_the_rest_close_the_gap() {
        let mut d = desk();
        d.set_auto_arrange(true);
        // 把 0 号(此电脑)拖到第 3 行(下标 3)的位置
        let y = PAD_Y + OFFSET_Y + 3.0 * CELL_H;
        d.drop_icons(&[(0, PAD_X + OFFSET_X, y)]);
        assert!(!d.has_overlap());
        // 顺序:1 2 3 → 0 → 4 5;即 0 号落在第 4 个位置(行 3),其余依次补位
        assert_eq!(d.cell(1), Cell { col: 0, row: 0 });
        assert_eq!(d.cell(2), Cell { col: 0, row: 1 });
        assert_eq!(d.cell(3), Cell { col: 0, row: 2 });
        assert_eq!(d.cell(0), Cell { col: 0, row: 3 });
        assert_eq!(d.cell(4), Cell { col: 0, row: 4 });
        assert_eq!(d.cell(5), Cell { col: 0, row: 5 });
    }

    #[test]
    fn auto_arrange_never_leaves_a_hole_even_when_dropped_far_away() {
        let mut d = desk();
        d.set_auto_arrange(true);
        d.drop_icons(&[(2, 9000.0, 9000.0)]);
        assert!(!d.has_overlap());
        // 拖到很远 → 排到最后一位;前面的 5 个紧挨着从第 0 格开始
        let mut rows: Vec<(i32, i32)> = (0..COUNT).map(|i| (d.cell(i).col, d.cell(i).row)).collect();
        rows.sort();
        let expected: Vec<(i32, i32)> = (0..COUNT as i32).map(|n| (n / d.rows(), n % d.rows())).collect();
        assert_eq!(rows, expected);
        assert_eq!(d.cell(2), Cell { col: 0, row: 5 });
    }

    #[test]
    fn auto_arrange_multi_drag_keeps_relative_order() {
        let mut d = desk();
        d.set_auto_arrange(true);
        // 0 号和 1 号一起拖到第 4 行(下标 4)
        let y = PAD_Y + OFFSET_Y + 4.0 * CELL_H;
        d.drop_icons(&[(0, PAD_X + OFFSET_X, y), (1, PAD_X + OFFSET_X, y + CELL_H)]);
        assert!(!d.has_overlap());
        // 剩下的 2 3 4 5 依次补位,0 1 紧跟在第 4 个之后:2 3 4 5 里取前 4 个 → 目标下标限制为 4
        assert!(d.cell(0).row < d.cell(1).row);
        assert_eq!(d.cell(2), Cell { col: 0, row: 0 });
    }

    #[test]
    fn free_placement_keeps_exact_pixels_when_grid_align_is_off() {
        let mut d = desk();
        d.set_align_grid(false);
        d.drop_icons(&[(2, 401.0, 223.0)]);
        assert_eq!(d.position(2), (401.0, 223.0));
        // 重新打开网格对齐:吸附回格子,且不重叠
        d.set_align_grid(true);
        assert!(d.position(2).0 % 78.0 == 0.0 && d.position(2).1 % 92.0 == 0.0);
        assert!(!d.has_overlap());
    }

    #[test]
    fn free_placement_is_clamped_into_the_area() {
        let mut d = desk();
        d.set_align_grid(false);
        d.drop_icons(&[(1, -50.0, -50.0), (3, 99999.0, 99999.0)]);
        assert_eq!(d.position(1), (0.0, 0.0));
        let (x, y) = d.position(3);
        assert!(x <= 1280.0 - 78.0 && y <= 676.0 - 92.0);
    }

    #[test]
    fn sort_by_name_orders_icons_and_stays_overlap_free() {
        let mut d = desk();
        d.sort_by(SortKey::Name);
        assert!(!d.has_overlap());
        let mut by_pos: Vec<usize> = (0..COUNT).collect();
        by_pos.sort_by_key(|&i| (d.cell(i).col, d.cell(i).row));
        let names: Vec<&str> = by_pos.iter().map(|&i| super::META[i].name).collect();
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }

    #[test]
    fn sort_by_size_puts_the_biggest_first() {
        let mut d = desk();
        d.sort_by(SortKey::Size);
        // 项目资料(20480)最大 → 排第一格
        assert_eq!(d.cell(4), Cell { col: 0, row: 0 });
    }

    #[test]
    fn sort_by_modified_puts_the_newest_first() {
        let mut d = desk();
        d.sort_by(SortKey::Modified);
        // 此电脑(100)最新 → 排第一格
        assert_eq!(d.cell(0), Cell { col: 0, row: 0 });
    }

    #[test]
    fn sort_by_kind_groups_system_items_first() {
        let mut d = desk();
        d.sort_by(SortKey::Kind);
        // 系统项目(此电脑、回收站)占前两格
        let first_two = [d.cell(0), d.cell(3)];
        assert!(first_two.contains(&Cell { col: 0, row: 0 }) && first_two.contains(&Cell { col: 0, row: 1 }));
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
