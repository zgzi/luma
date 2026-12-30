use crate::coords::LogicalRect;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayInfo {
    pub id: u32,
    /// 全局逻辑坐标，原点是主显示器左上角，y 向下。
    pub logical: LogicalRect,
    pub physical: (u32, u32),
    pub is_primary: bool,
}

impl DisplayInfo {
    pub fn px_per_pt(&self) -> f64 {
        self.physical.0 as f64 / self.logical.w
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WindowInfo {
    pub id: u64,
    pub logical: LogicalRect,
    pub layer: i32,
    pub z: u32,
    pub owner: String,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct FrozenFrame {
    pub display: DisplayInfo,
    pub rgba: image::RgbaImage,
}

impl FrozenFrame {
    pub fn px_per_pt(&self) -> f64 {
        self.display.px_per_pt()
    }

    pub fn size_px(&self) -> (u32, u32) {
        (self.rgba.width(), self.rgba.height())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::LogicalRect;

    fn display() -> DisplayInfo {
        DisplayInfo {
            id: 1,
            logical: LogicalRect::from_xywh(0.0, 0.0, 1512.0, 982.0),
            physical: (3024, 1964),
            is_primary: true,
        }
    }

    #[test]
    fn px_per_pt_matches_physical_over_logical() {
        let d = display();
        assert!((d.px_per_pt() - 2.0).abs() < 1e-9);
    }
}
