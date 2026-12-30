#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalPoint {
    pub x: f64,
    pub y: f64,
}

impl LogicalPoint {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalSize {
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl LogicalRect {
    pub fn from_xywh(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    /// 拖拽的两个端点（任意方向）换算成左上原点的正矩形。
    pub fn from_corners(a: crate::coords::LogicalPoint, b: crate::coords::LogicalPoint) -> Self {
        Self {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            w: (a.x - b.x).abs(),
            h: (a.y - b.y).abs(),
        }
    }

    pub fn contains(&self, p: LogicalPoint) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }

    pub fn intersection(&self, other: &LogicalRect) -> Option<LogicalRect> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = (self.x + self.w).min(other.x + other.w);
        let y2 = (self.y + self.h).min(other.y + other.h);
        (x2 > x1 && y2 > y1).then(|| LogicalRect::from_xywh(x1, y1, x2 - x1, y2 - y1))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

pub fn to_physical_px(pts: f64, px_per_pt: f64) -> u32 {
    (pts * px_per_pt).round().max(0.0) as u32
}

pub fn to_pixel_rect(rect: LogicalRect, px_per_pt: f64) -> PixelRect {
    let x = to_physical_px(rect.x, px_per_pt);
    let y = to_physical_px(rect.y, px_per_pt);
    let w = to_physical_px(rect.w, px_per_pt);
    let h = to_physical_px(rect.h, px_per_pt);
    PixelRect { x, y, w, h }
}

pub fn crop_rgba(base: &image::RgbaImage, rect: PixelRect) -> image::RgbaImage {
    let x = rect.x.min(base.width());
    let y = rect.y.min(base.height());
    let w = rect.w.min(base.width() - x);
    let h = rect.h.min(base.height() - y);
    image::imageops::crop_imm(base, x, y, w, h).to_image()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> LogicalRect {
        LogicalRect::from_xywh(x, y, w, h)
    }

    #[test]
    fn contains_excludes_right_bottom_edge() {
        let r = rect(10.0, 20.0, 100.0, 50.0);
        assert!(r.contains(LogicalPoint { x: 10.0, y: 20.0 }));
        assert!(r.contains(LogicalPoint { x: 109.5, y: 69.5 }));
        assert!(!r.contains(LogicalPoint { x: 110.0, y: 20.0 }));
        assert!(!r.contains(LogicalPoint { x: 10.0, y: 70.0 }));
    }

    #[test]
    fn from_corners_normalizes_any_drag_direction() {
        let tl = LogicalPoint { x: 100.0, y: 50.0 };
        let br = LogicalPoint { x: 40.0, y: 90.0 };
        assert_eq!(
            LogicalRect::from_corners(tl, br),
            rect(40.0, 50.0, 60.0, 40.0)
        );
    }

    #[test]
    fn physical_conversion_rounds_per_axis() {
        let px = to_pixel_rect(rect(1.5, 2.25, 10.0, 20.0), 2.0);
        assert_eq!(
            px,
            PixelRect {
                x: 3,
                y: 5,
                w: 20,
                h: 40
            }
        );
    }

    #[test]
    fn crop_takes_overlap_region() {
        let img = image::RgbaImage::from_pixel(100, 80, image::Rgba([9, 8, 7, 255]));
        let px = to_pixel_rect(rect(10.0, 20.0, 50.0, 30.0), 1.0);
        let out = crop_rgba(&img, px);
        assert_eq!((out.width(), out.height()), (50, 30));
        assert_eq!(out.get_pixel(0, 0), &image::Rgba([9, 8, 7, 255]));
    }
}
