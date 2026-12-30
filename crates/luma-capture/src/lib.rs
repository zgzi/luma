use image::RgbaImage;
use luma_core::types::{DisplayInfo, FrozenFrame, WindowInfo};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureError {
    PermissionDenied,
    Transient,
    Timeout,
    NoDisplays,
    NoWindows,
    WindowUnavailable,
}

pub trait CaptureBackend {
    fn displays(&self) -> Result<Vec<DisplayInfo>, CaptureError>;
    fn windows(&self) -> Result<Vec<WindowInfo>, CaptureError>;
    fn freeze_all(&self) -> Result<Vec<FrozenFrame>, CaptureError>;
    fn capture_window(&self, id: u64) -> Result<RgbaImage, CaptureError>;
}
