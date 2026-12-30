//! SCK 截屏后端。全部结论来自 m0/capture-spike、m0/window-spike 的实测：
//! 物理分辨率走 CGDisplayMode 的像素字段；逻辑坐标走 CGDisplayBounds（左上
//! 原点、y 向下）；completion handler 经 channel 带超时等待；CF 对象用
//! CFRetained::retain，ObjC 对象用 retain_autoreleased。

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use image::RgbaImage;
use luma_capture::{CaptureBackend, CaptureError};
use luma_core::coords::{LogicalPoint, LogicalRect};
use luma_core::types::{DisplayInfo, FrozenFrame, WindowInfo};
use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_core_foundation::{CFDictionary, CFNumber, CFNumberType, CFRange, CFRetained, CFString};
use objc2_core_graphics::{
    CGDataProvider, CGDirectDisplayID, CGDisplayBounds, CGDisplayCopyDisplayMode, CGImage,
    CGMainDisplayID, CGWindowListCopyWindowInfo, CGWindowListOption,
};
use objc2_core_graphics::{
    kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowNumber, kCGWindowOwnerName,
    kCGWindowOwnerPID,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCCaptureResolutionType, SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent,
    SCStreamConfiguration, SCWindow,
};

const FOURCC_BGRA: u32 = u32::from_be_bytes(*b"BGRA");
const WAIT: Duration = Duration::from_secs(2);
const MIN_WINDOW_W: f64 = 80.0;
const MIN_WINDOW_H: f64 = 60.0;

struct SendPtr<T>(T);

unsafe impl<T> Send for SendPtr<T> {}

fn wait_error(e: mpsc::RecvTimeoutError) -> CaptureError {
    match e {
        mpsc::RecvTimeoutError::Timeout => CaptureError::Timeout,
        mpsc::RecvTimeoutError::Disconnected => CaptureError::Transient,
    }
}

fn permission_denied() -> bool {
    !objc2_core_graphics::CGPreflightScreenCaptureAccess()
}

fn shareable_content() -> Result<Retained<SCShareableContent>, CaptureError> {
    let (tx, rx) = mpsc::channel::<SendPtr<Option<Retained<SCShareableContent>>>>();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, _err: *mut NSError| {
            let owned = unsafe { Retained::retain_autoreleased(content) };
            let _ = tx.send(SendPtr(owned));
        },
    );
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            false, true, &block,
        );
    }
    match rx.recv_timeout(WAIT) {
        Ok(SendPtr(Some(content))) => Ok(content),
        Ok(SendPtr(None)) => Err(CaptureError::Transient),
        Err(e) => Err(wait_error(e)),
    }
}

fn capture_image(
    filter: &SCContentFilter,
    cfg: &SCStreamConfiguration,
) -> Result<CFRetained<CGImage>, CaptureError> {
    let (tx, rx) = mpsc::channel::<SendPtr<Option<CFRetained<CGImage>>>>();
    let block = RcBlock::new(move |image: *mut CGImage, _err: *mut NSError| {
        let owned = unsafe { NonNull::new(image).map(|p| CFRetained::retain(p)) };
        let _ = tx.send(SendPtr(owned));
    });
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            cfg,
            Some(&block),
        );
    }
    match rx.recv_timeout(WAIT) {
        Ok(SendPtr(Some(image))) => Ok(image),
        Ok(SendPtr(None)) => Err(CaptureError::Transient),
        Err(e) => Err(wait_error(e)),
    }
}

fn to_rgba(cg: &CGImage) -> Result<RgbaImage, CaptureError> {
    let width = CGImage::width(Some(cg));
    let height = CGImage::height(Some(cg));
    let stride = CGImage::bytes_per_row(Some(cg));
    if stride < width * 4 {
        return Err(CaptureError::Transient);
    }
    let provider = CGImage::data_provider(Some(cg)).ok_or(CaptureError::Transient)?;
    let data = CGDataProvider::data(Some(&provider)).ok_or(CaptureError::Transient)?;
    let len = data.length() as usize;
    let mut raw = vec![0u8; len];
    unsafe {
        data.bytes(
            CFRange {
                location: 0,
                length: len as isize,
            },
            raw.as_mut_ptr(),
        )
    };
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let src = &raw[y * stride..y * stride + width * 4];
        let dst = &mut rgba[y * width * 4..(y + 1) * width * 4];
        for (s, d) in src
            .as_chunks::<4>()
            .0
            .iter()
            .zip(dst.as_chunks_mut::<4>().0.iter_mut())
        {
            *d = [s[2], s[1], s[0], s[3]];
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, rgba).ok_or(CaptureError::Transient)
}

fn physical_pixels(id: CGDirectDisplayID) -> (u32, u32) {
    match CGDisplayCopyDisplayMode(id) {
        Some(mode) => (
            objc2_core_graphics::CGDisplayMode::pixel_width(Some(&mode)) as u32,
            objc2_core_graphics::CGDisplayMode::pixel_height(Some(&mode)) as u32,
        ),
        None => (0, 0),
    }
}

fn display_info(id: CGDirectDisplayID) -> DisplayInfo {
    let bounds = CGDisplayBounds(id);
    DisplayInfo {
        id,
        logical: LogicalRect::from_xywh(
            bounds.origin.x,
            bounds.origin.y,
            bounds.size.width,
            bounds.size.height,
        ),
        physical: physical_pixels(id),
        is_primary: CGMainDisplayID() == id,
    }
}

fn capture_display(display: &SCDisplay, info: &DisplayInfo) -> Result<FrozenFrame, CaptureError> {
    let excluded: Retained<objc2_foundation::NSArray<SCWindow>> = NSArray::new();
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            display,
            &excluded,
        )
    };
    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setWidth(info.physical.0 as usize);
        cfg.setHeight(info.physical.1 as usize);
        cfg.setShowsCursor(false);
        cfg.setPixelFormat(FOURCC_BGRA);
        cfg.setCaptureResolution(SCCaptureResolutionType::Best);
    }
    let cg = capture_image(&filter, &cfg)?;
    Ok(FrozenFrame {
        display: *info,
        rgba: to_rgba(&cg)?,
    })
}

fn dict_f64(dict: &CFDictionary, key: &CFString) -> Option<f64> {
    let value = unsafe { dict.value(key as *const CFString as *const c_void) };
    if value.is_null() {
        return None;
    }
    let mut out = 0f64;
    let ok = unsafe {
        (*(value as *const CFNumber)).value(
            CFNumberType::DoubleType,
            &mut out as *mut f64 as *mut c_void,
        )
    };
    ok.then_some(out)
}

fn dict_str(dict: &CFDictionary, key: &CFString) -> String {
    let value = unsafe { dict.value(key as *const CFString as *const c_void) };
    if value.is_null() {
        return String::new();
    }
    unsafe { &*(value as *const CFString) }.to_string()
}

fn window_bounds(dict: &CFDictionary, bounds_key: &CFString) -> Option<LogicalRect> {
    let value = unsafe { dict.value(bounds_key as *const CFString as *const c_void) };
    if value.is_null() {
        return None;
    }
    let bounds = unsafe { &*(value as *const CFDictionary) };
    let side = |name: &str| {
        let key = CFString::from_str(name);
        dict_f64(bounds, &key).unwrap_or(0.0)
    };
    Some(LogicalRect::from_xywh(
        side("X"),
        side("Y"),
        side("Width"),
        side("Height"),
    ))
}

pub struct SckBackend;

impl SckBackend {
    pub fn new() -> Result<Self, CaptureError> {
        MainThreadMarker::new().ok_or(CaptureError::Transient)?;
        Ok(Self)
    }
}

impl CaptureBackend for SckBackend {
    fn displays(&self) -> Result<Vec<DisplayInfo>, CaptureError> {
        let content = shareable_content()?;
        let displays = unsafe { content.displays() };
        Ok(displays
            .iter()
            .map(|d| display_info(unsafe { d.displayID() }))
            .collect())
    }

    fn windows(&self) -> Result<Vec<WindowInfo>, CaptureError> {
        let Some(array) = CGWindowListCopyWindowInfo(
            CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
            0,
        ) else {
            return Err(CaptureError::Transient);
        };
        let my_pid = std::process::id() as i64;
        let (k_layer, k_pid, k_num, k_owner, k_title, k_bounds) = unsafe {
            (
                kCGWindowLayer,
                kCGWindowOwnerPID,
                kCGWindowNumber,
                kCGWindowOwnerName,
                kCGWindowName,
                kCGWindowBounds,
            )
        };
        let mut out = Vec::new();
        for i in 0..array.count() {
            let p = unsafe { array.value_at_index(i) };
            if p.is_null() {
                continue;
            }
            let dict = unsafe { &*(p as *const CFDictionary) };
            let Some(layer) = dict_f64(dict, k_layer).map(|v| v as i64) else {
                continue;
            };
            if layer != 0 {
                continue;
            }
            let Some(pid) = dict_f64(dict, k_pid).map(|v| v as i64) else {
                continue;
            };
            if pid == my_pid {
                continue;
            }
            let Some(id) = dict_f64(dict, k_num).map(|v| v as i64) else {
                continue;
            };
            let Some(rect) = window_bounds(dict, k_bounds) else {
                continue;
            };
            if rect.w < MIN_WINDOW_W || rect.h < MIN_WINDOW_H {
                continue;
            }
            out.push(WindowInfo {
                id: id as u64,
                logical: rect,
                layer: layer as i32,
                z: i as u32,
                owner: dict_str(dict, k_owner),
                title: dict_str(dict, k_title),
            });
        }
        Ok(out)
    }

    fn freeze_all(&self) -> Result<Vec<FrozenFrame>, CaptureError> {
        if permission_denied() {
            return Err(CaptureError::PermissionDenied);
        }
        let content = shareable_content()?;
        let displays = unsafe { content.displays() };
        let mut frames = Vec::new();
        for d in displays.iter() {
            let id = unsafe { d.displayID() };
            frames.push(capture_display(&d, &display_info(id))?);
        }
        Ok(frames)
    }

    fn capture_window(&self, id: u64) -> Result<RgbaImage, CaptureError> {
        let content = shareable_content()?;
        let Some(sc) = unsafe { content.windows() }
            .iter()
            .find(|w| unsafe { w.windowID() } as u64 == id)
        else {
            return Err(CaptureError::WindowUnavailable);
        };
        let frame = unsafe { sc.frame() };
        let center = LogicalPoint {
            x: frame.origin.x + frame.size.width / 2.0,
            y: frame.origin.y + frame.size.height / 2.0,
        };
        let displays = unsafe { content.displays() };
        let info = displays
            .iter()
            .map(|d| display_info(unsafe { d.displayID() }))
            .find(|i| i.logical.contains(center))
            .ok_or(CaptureError::NoDisplays)?;
        let filter = unsafe {
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &sc)
        };
        let cfg = unsafe { SCStreamConfiguration::new() };
        unsafe {
            cfg.setWidth((frame.size.width * info.px_per_pt()).round() as usize);
            cfg.setHeight((frame.size.height * info.px_per_pt()).round() as usize);
            cfg.setIgnoreShadowsSingleWindow(true);
            cfg.setShowsCursor(false);
            cfg.setPixelFormat(FOURCC_BGRA);
            cfg.setCaptureResolution(SCCaptureResolutionType::Best);
        }
        let cg = capture_image(&filter, &cfg)?;
        to_rgba(&cg)
    }
}
