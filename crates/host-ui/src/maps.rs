//! 地图状态机:地点搜索过滤、选点(居中并出路线)、缩放、定位。纯逻辑,可单元测试。

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: &'static str,
    pub detail: &'static str,
    pub km: f32,
    pub minutes: i32,
    /// 世界坐标(0-1000 × 0-600)。
    pub wx: f32,
    pub wy: f32,
}

pub const ME: (f32, f32) = (200.0, 300.0);
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 3.0;
const ZOOM_STEP: f32 = 1.3;

const PLACES: [Place; 5] = [
    Place { name: "Aurora 实验室", detail: "研发中心", km: 2.4, minutes: 10, wx: 700.0, wy: 180.0 },
    Place { name: "内核团队办公室", detail: "二号楼 4 层", km: 5.1, minutes: 18, wx: 860.0, wy: 430.0 },
    Place { name: "设计评审会议室", detail: "一号楼 3 层", km: 0.3, minutes: 4, wx: 300.0, wy: 260.0 },
    Place { name: "咖啡馆", detail: "园区南门", km: 0.9, minutes: 12, wx: 420.0, wy: 480.0 },
    Place { name: "地铁站", detail: "2 号线", km: 1.6, minutes: 22, wx: 120.0, wy: 520.0 },
];

#[derive(Clone, Debug)]
pub struct Maps {
    query: String,
    selected: Option<usize>,
    zoom: f32,
    center: (f32, f32),
}

impl Default for Maps {
    fn default() -> Self {
        Self::new()
    }
}

impl Maps {
    pub fn new() -> Self {
        let mut maps = Self {
            query: String::new(),
            selected: None,
            zoom: 1.0,
            center: (500.0, 300.0),
        };
        maps.pick(0);
        maps
    }

    pub fn places() -> &'static [Place] {
        &PLACES
    }

    #[allow(dead_code)]
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_string();
        // 当前选中的地点被过滤掉时,取消选择,避免路线指向不可见的点
        if let Some(i) = self.selected {
            if !self.matches(&PLACES[i]) {
                self.selected = None;
            }
        }
    }

    fn matches(&self, place: &Place) -> bool {
        let query = self.query.trim().to_lowercase();
        query.is_empty()
            || place.name.to_lowercase().contains(&query)
            || place.detail.to_lowercase().contains(&query)
    }

    /// 通过过滤的地点下标。
    pub fn visible(&self) -> Vec<usize> {
        PLACES
            .iter()
            .enumerate()
            .filter(|(_, p)| self.matches(p))
            .map(|(i, _)| i)
            .collect()
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_place(&self) -> Option<&'static Place> {
        self.selected.map(|i| &PLACES[i])
    }

    /// 选点:居中到"我的位置"与目的地的中点。
    pub fn pick(&mut self, index: usize) {
        if let Some(place) = PLACES.get(index) {
            self.selected = Some(index);
            self.center = ((place.wx + ME.0) / 2.0, (place.wy + ME.1) / 2.0);
        }
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn center(&self) -> (f32, f32) {
        self.center
    }

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom * ZOOM_STEP).min(MAX_ZOOM);
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom / ZOOM_STEP).max(MIN_ZOOM);
    }

    /// 定位:回到我的位置并复位缩放。
    pub fn locate(&mut self) {
        self.center = ME;
        self.zoom = 1.0;
    }
}

#[cfg(test)]
mod tests {
    use super::{Maps, MAX_ZOOM, ME, MIN_ZOOM};

    #[test]
    fn starts_with_first_place_selected_and_centered_between() {
        let m = Maps::new();
        assert_eq!(m.selected(), Some(0));
        let p = m.selected_place().expect("selected");
        assert_eq!(m.center(), ((p.wx + ME.0) / 2.0, (p.wy + ME.1) / 2.0));
    }

    #[test]
    fn query_filters_by_name_and_detail_case_insensitively() {
        let mut m = Maps::new();
        m.set_query("aurora");
        assert_eq!(m.visible(), vec![0]);
        m.set_query("2 号线");
        assert_eq!(m.visible(), vec![4]);
        m.set_query("  ");
        assert_eq!(m.visible().len(), 5);
        m.set_query("没有这个地方");
        assert!(m.visible().is_empty());
    }

    #[test]
    fn filtering_out_the_selection_clears_it() {
        let mut m = Maps::new();
        m.set_query("咖啡");
        assert_eq!(m.selected(), None);
        m.pick(3);
        assert_eq!(m.selected(), Some(3));
    }

    #[test]
    fn zoom_is_clamped_both_ways() {
        let mut m = Maps::new();
        for _ in 0..20 {
            m.zoom_in();
        }
        assert_eq!(m.zoom(), MAX_ZOOM);
        for _ in 0..40 {
            m.zoom_out();
        }
        assert_eq!(m.zoom(), MIN_ZOOM);
    }

    #[test]
    fn locate_recenters_on_me_and_resets_zoom() {
        let mut m = Maps::new();
        m.zoom_in();
        m.pick(4);
        m.locate();
        assert_eq!(m.center(), ME);
        assert_eq!(m.zoom(), 1.0);
    }

    #[test]
    fn pick_out_of_range_is_ignored() {
        let mut m = Maps::new();
        m.pick(99);
        assert_eq!(m.selected(), Some(0));
    }
}
