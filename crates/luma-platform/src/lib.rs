#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionStatus {
    Granted,
    Denied,
}

pub trait PlatformServices {
    fn screen_capture_permission(&self) -> PermissionStatus;
    fn request_screen_capture_permission(&self);
    fn open_screen_capture_settings(&self);
}
