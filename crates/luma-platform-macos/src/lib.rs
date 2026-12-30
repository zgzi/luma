//! 权限预检、系统设置跳转，以及遮罩 / 贴图窗口的层级配方。
//! 显隐配方是 m0/mask-spike 的实测结论：alphaValue + ignoresMouseEvents +
//! orderFrontRegardless，多桌面空间和全屏下可靠；orderOut / orderFront 不可靠。

use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSWindow, NSWindowCollectionBehavior, NSWorkspace,
};
use objc2_foundation::{NSString, NSURL};

use luma_platform::{PermissionStatus, PlatformServices};

pub struct MacosPlatform;

impl PlatformServices for MacosPlatform {
    fn screen_capture_permission(&self) -> PermissionStatus {
        if objc2_core_graphics::CGPreflightScreenCaptureAccess() {
            PermissionStatus::Granted
        } else {
            PermissionStatus::Denied
        }
    }

    fn request_screen_capture_permission(&self) {
        objc2_core_graphics::CGRequestScreenCaptureAccess();
    }

    fn open_screen_capture_settings(&self) {
        let url = NSURL::URLWithString(&NSString::from_str(
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
        ));
        if let Some(url) = url {
            NSWorkspace::sharedWorkspace().openURL(&url);
        }
    }
}

pub fn set_accessory_policy(mtm: MainThreadMarker) {
    NSApplication::sharedApplication(mtm)
        .setActivationPolicy(NSApplicationActivationPolicy::Accessory);
}

/// 全屏覆盖窗口三件套：Accessory 策略之外，窗口级别 + 跨桌面空间 + 无阴影。
pub fn dress_overlay_window(window: &NSWindow, level: isize) {
    window.setLevel(level);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    window.setHasShadow(false);
}

pub fn set_window_shown(window: &NSWindow, shown: bool) {
    window.setAlphaValue(if shown { 1.0 } else { 0.0 });
    window.setIgnoresMouseEvents(!shown);
    if shown {
        window.orderFrontRegardless();
    }
}

pub fn window_with_title(
    mtm: MainThreadMarker,
    title: &str,
) -> Option<objc2::rc::Retained<NSWindow>> {
    NSApplication::sharedApplication(mtm)
        .windows()
        .iter()
        .find(|w| w.title().to_string() == title)
}

/// 坑 8 配方：建窗时 macOS 会 constrainFrameRect（位置下移、尺寸被改），
/// 显示前用 setFrame 钉回请求的 frame。坐标是 cocoa 全局（左下原点、y 向上）。
pub fn force_frame(window: &NSWindow, x: f64, y: f64, w: f64, h: f64) {
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    window.setFrame_display(
        CGRect {
            origin: CGPoint { x, y },
            size: CGSize {
                width: w,
                height: h,
            },
        },
        false,
    );
}

/// 贴图窗口：浮动级别（egui 没有对应值，走 NSWindow 后置设定）+ 跨桌面空间，保留阴影。
/// movableByWindowBackground：整个窗口当背景拖，WindowServer 原生跟手。
pub fn dress_pin_window(window: &NSWindow, level: isize) {
    window.setLevel(level);
    window.setMovableByWindowBackground(true);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
}

/// 设计 217 行预案：绕过 arboard，直接写 NSPasteboard 的 PNG 表示，
/// pHYs 元数据随 PNG 一起带上。只允许在主线程调用。
pub fn copy_png_to_pasteboard(png_bytes: &[u8]) -> bool {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSData, NSString};

    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    let png_type = NSString::from_str("public.png");
    let data = NSData::with_bytes(png_bytes);
    pasteboard.setData_forType(Some(&data), &png_type)
}
