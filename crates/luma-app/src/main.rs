use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use luma_capture::{CaptureBackend, CaptureError};
use luma_capture_macos::SckBackend;
use luma_core::coords::{LogicalRect, crop_rgba, to_pixel_rect};
use luma_core::export::encode_png;
use luma_core::session::{
    CaptureMode, Effect, EffectOutcome, Event, OutputError, PendingEffect, Phase, Selection,
    Session, reduce,
};
use luma_core::types::FrozenFrame;
use luma_platform::{PermissionStatus, PlatformServices};
use luma_platform_macos::{
    MacosPlatform, copy_png_to_pasteboard, dress_overlay_window, dress_pin_window, force_frame,
    set_accessory_policy, window_with_title,
};
use luma_ui::{
    MaskEvent,
    mask::MaskView,
    pin::{PinEvent, PinView},
};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

const MASK_LEVEL: isize = 1000;
const PIN_LEVEL: isize = 3;
const HELPER_SIZE: f32 = 300.0;

struct MaskUi {
    view: MaskView,
    tweaked: bool,
}

struct PinUi {
    view: PinView,
    /// 创建时算好的 cocoa 全局 frame（左下原点）。会话结束时冻结帧先被
    /// 释放，主屏高度不能再从 frames 推，必须在创建那刻定死。
    cocoa_frame: (f64, f64, f64, f64),
    window: Option<objc2::rc::Retained<objc2_app_kit::NSWindow>>,
    tweaked: bool,
}

struct App {
    session: Session,
    backend: SckBackend,
    platform: MacosPlatform,
    hotkey: HotKey,
    hk_mask_copy: HotKey,
    hk_mask_save: HotKey,
    hk_mask_pin: HotKey,
    hk_mask_all: HotKey,
    mask_keys_live: bool,
    _manager: GlobalHotKeyManager,
    _tray: tray_icon::TrayIcon,
    masks: Vec<MaskUi>,
    pins: Vec<PinUi>,
    frames: Vec<FrozenFrame>,
    next_pin_id: u64,
    pin_tx: mpsc::Sender<PinEvent>,
    pin_rx: mpsc::Receiver<PinEvent>,
}

impl App {
    fn dispatch(&mut self, event: Event) {
        let effects = reduce(&mut self.session, event);
        for effect in effects {
            self.execute(effect);
        }
    }

    fn execute(&mut self, effect: PendingEffect) {
        match effect.kind {
            Effect::CheckPermission => {
                let event = match self.platform.screen_capture_permission() {
                    PermissionStatus::Granted => Event::PermissionGranted,
                    PermissionStatus::Denied => Event::PermissionDenied,
                };
                self.dispatch(event);
            }
            Effect::CaptureDisplays => match self.backend.freeze_all() {
                Ok(frames) => {
                    let infos = frames.iter().map(|f| f.display).collect();
                    self.frames = frames;
                    self.dispatch(Event::DisplaysCaptured(infos));
                }
                Err(CaptureError::PermissionDenied) => self.dispatch(Event::PermissionDenied),
                Err(_) => self.dispatch(Event::CapturesFailed),
            },
            Effect::CopyImage(selection) => {
                let outcome = match self.selection_pixels(&selection) {
                    None => EffectOutcome::OutputFailed(OutputError::Encode),
                    Some((pixels, px_per_pt)) => match encode_png(&pixels, px_per_pt) {
                        Ok(bytes) => {
                            if copy_png_to_pasteboard(&bytes) {
                                EffectOutcome::Done
                            } else {
                                EffectOutcome::OutputFailed(OutputError::Clipboard)
                            }
                        }
                        Err(_) => EffectOutcome::OutputFailed(OutputError::Encode),
                    },
                };
                self.dispatch(Event::EffectDone {
                    id: effect.id,
                    outcome,
                });
            }
            Effect::SaveImage(selection) => {
                let prepared = self
                    .selection_pixels(&selection)
                    .and_then(|(pixels, px_per_pt)| encode_png(&pixels, px_per_pt).ok());
                match prepared {
                    None => self.dispatch(Event::EffectDone {
                        id: effect.id,
                        outcome: EffectOutcome::OutputFailed(OutputError::Encode),
                    }),
                    Some(bytes) => {
                        let name = format!("luma-{}.png", now_secs());
                        match rfd::FileDialog::new().set_file_name(&name).save_file() {
                            // 对话框里点取消等于没有按过 ⌘S：会话停在原状态。
                            None => {}
                            Some(path) => {
                                let outcome = match std::fs::write(path, bytes) {
                                    Ok(()) => EffectOutcome::Done,
                                    Err(_) => EffectOutcome::OutputFailed(OutputError::WriteFile),
                                };
                                self.dispatch(Event::EffectDone {
                                    id: effect.id,
                                    outcome,
                                });
                            }
                        }
                    }
                }
            }
            Effect::PinImage(selection) => {
                let prepared = self.selection_pixels(&selection);
                match prepared {
                    None => self.dispatch(Event::EffectDone {
                        id: effect.id,
                        outcome: EffectOutcome::OutputFailed(OutputError::Encode),
                    }),
                    Some((pixels, _)) => {
                        let id = self.next_pin_id;
                        self.next_pin_id += 1;
                        let rect = selection.rect;
                        let primary_top = self.primary_top();
                        let view = PinView::new(
                            id,
                            egui::Pos2::new(rect.x as f32, rect.y as f32),
                            egui::Vec2::new(rect.w as f32, rect.h as f32),
                            pixels.as_raw().clone(),
                            [pixels.width() as usize, pixels.height() as usize],
                            self.pin_tx.clone(),
                        );
                        self.pins.push(PinUi {
                            view,
                            cocoa_frame: (rect.x, primary_top - rect.y - rect.h, rect.w, rect.h),
                            window: None,
                            tweaked: false,
                        });
                        eprintln!(
                            "luma: pin #{id} at ({:.0},{:.0}) {:.0}x{:.0}",
                            rect.x, rect.y, rect.w, rect.h
                        );
                        self.dispatch(Event::EffectDone {
                            id: effect.id,
                            outcome: EffectOutcome::Done,
                        });
                    }
                }
            }
            Effect::ShowPermissionGuide => self.platform.request_screen_capture_permission(),
            Effect::ShowTransient(msg) => eprintln!("luma: {msg:?}"),
            Effect::RestoreFocus => {}
        }
    }

    fn selection_pixels(&self, selection: &Selection) -> Option<(image::RgbaImage, f64)> {
        let frame = self
            .frames
            .iter()
            .find(|f| f.display.id == selection.display_id)?;
        let local = LogicalRect::from_xywh(
            selection.rect.x - frame.display.logical.x,
            selection.rect.y - frame.display.logical.y,
            selection.rect.w,
            selection.rect.h,
        );
        Some((
            crop_rgba(&frame.rgba, to_pixel_rect(local, frame.px_per_pt())),
            frame.px_per_pt(),
        ))
    }

    fn trigger_capture(&mut self) {
        if self.session.phase == Phase::Idle {
            self.dispatch(Event::HotkeyPressed(CaptureMode::Area));
        }
    }

    /// 遮罩会话期间的输出键走临时全局热键：键盘事件的 AppKit 路由
    /// （IME + 菜单等价键）会把 ⌘ 组合的 keyDown 吃掉，global-hotkey
    /// 不经过那条路。会话结束注销，系统键位恢复原状。
    fn set_mask_keys_live(&mut self, live: bool) {
        if self.mask_keys_live == live {
            return;
        }
        let keys = [
            self.hk_mask_copy,
            self.hk_mask_save,
            self.hk_mask_pin,
            self.hk_mask_all,
        ];
        for hk in keys {
            let result = if live {
                self._manager.register(hk)
            } else {
                self._manager.unregister(hk)
            };
            if let Err(e) = result {
                eprintln!(
                    "luma: mask hotkey {:?} {}: {e}",
                    hk,
                    if live { "register" } else { "unregister" }
                );
            }
        }
        self.mask_keys_live = live;
    }

    /// 主显示器顶部在 cocoa 全局坐标里的 y（左下原点、y 向上）。
    fn primary_top(&self) -> f64 {
        self.frames
            .iter()
            .find(|f| f.display.is_primary)
            .map(|f| f.display.logical.y + f.display.logical.h)
            .unwrap_or(0.0)
    }

    /// ⌘A：选中整屏。已有确认选区时选中它所在的那块屏，否则主屏。
    fn select_whole_display(&mut self) {
        let display_id = self.session.selection.map(|s| s.display_id).or_else(|| {
            self.frames
                .iter()
                .find(|f| f.display.is_primary)
                .map(|f| f.display.id)
        });
        if let Some(id) = display_id
            && let Some(rect) = self
                .frames
                .iter()
                .find(|f| f.display.id == id)
                .map(|f| f.display.logical)
        {
            self.dispatch(Event::SelectionConfirmed {
                display_id: id,
                rect,
            });
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            if ev.id == self.hotkey.id() {
                self.trigger_capture();
            } else if self.session.phase == Phase::Selecting {
                if ev.id == self.hk_mask_copy.id() {
                    self.dispatch(Event::CopyRequested);
                } else if ev.id == self.hk_mask_save.id() {
                    self.dispatch(Event::SaveRequested);
                } else if ev.id == self.hk_mask_pin.id() {
                    self.dispatch(Event::PinRequested);
                } else if ev.id == self.hk_mask_all.id() {
                    self.select_whole_display();
                }
            }
        }
        while let Ok(ev) = tray_icon::menu::MenuEvent::receiver().try_recv() {
            match ev.id().as_ref() {
                "capture" => self.trigger_capture(),
                "quit" => std::process::exit(0),
                _ => {}
            }
        }
        while let Ok(PinEvent::Closed(id)) = self.pin_rx.try_recv() {
            self.pins.retain(|p| p.view.id() != id);
        }

        let mut mask_events = Vec::new();
        if self.session.phase == Phase::Selecting {
            if self.masks.is_empty() {
                self.masks = self
                    .frames
                    .iter()
                    .map(|f| MaskUi {
                        view: MaskView::new(f, &ctx),
                        tweaked: false,
                    })
                    .collect();
                self.set_mask_keys_live(true);
            }
            let mtm = MainThreadMarker::new().expect("main thread");
            let primary_top = self.primary_top();
            let app = NSApplication::sharedApplication(mtm);
            let mut activated = false;
            for m in &mut self.masks {
                if let Some(ev) = m.view.show(&ctx) {
                    mask_events.push(ev);
                }
                if !m.tweaked
                    && let Some(w) = window_with_title(mtm, &m.view.title())
                {
                    let d = m.view.display();
                    force_frame(
                        &w,
                        d.logical.x,
                        primary_top - d.logical.y - d.logical.h,
                        d.logical.w,
                        d.logical.h,
                    );
                    dress_overlay_window(&w, MASK_LEVEL);
                    // 主屏遮罩立刻接键：⌘C/⌘S/⌘T/Esc 不依赖用户先点一下。
                    if !activated {
                        #[allow(deprecated)]
                        app.activateIgnoringOtherApps(true);
                        activated = true;
                    }
                    if d.is_primary {
                        w.makeKeyAndOrderFront(None);
                    }
                    m.tweaked = true;
                }
            }
        } else if !self.masks.is_empty() {
            // 会话结束释放冻结画面（内存策略第 1 条）。
            self.masks.clear();
            self.frames.clear();
            self.set_mask_keys_live(false);
        }

        let mtm = MainThreadMarker::new().expect("main thread");
        for pin in &mut self.pins {
            pin.view.show(&ctx);
            if !pin.tweaked
                && let Some(w) = window_with_title(mtm, &pin.view.title())
            {
                let (x, y, fw, fh) = pin.cocoa_frame;
                force_frame(&w, x, y, fw, fh);
                dress_pin_window(&w, PIN_LEVEL);
                pin.window = Some(w);
                pin.tweaked = true;
            }
        }

        for ev in mask_events {
            eprintln!("luma: mask event {ev:?}");
            match ev {
                MaskEvent::SelectionConfirmed { display_id, rect } => {
                    self.dispatch(Event::SelectionConfirmed { display_id, rect });
                }
                MaskEvent::SelectWholeDisplay { display_id } => {
                    if let Some(rect) = self
                        .frames
                        .iter()
                        .find(|f| f.display.id == display_id)
                        .map(|f| f.display.logical)
                    {
                        self.dispatch(Event::SelectionConfirmed { display_id, rect });
                    }
                }
                MaskEvent::CopyRequested => self.dispatch(Event::CopyRequested),
                MaskEvent::SaveRequested => self.dispatch(Event::SaveRequested),
                MaskEvent::PinRequested => self.dispatch(Event::PinRequested),
                MaskEvent::Cancelled => self.dispatch(Event::Cancelled),
            }
        }

        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn tray_icon() -> tray_icon::TrayIcon {
    let menu = tray_icon::menu::Menu::new();
    let mi_capture = tray_icon::menu::MenuItem::with_id("capture", "截屏（⌥⇧⌘M）", true, None);
    let _ = menu.append(&mi_capture);
    let _ = menu.append(&tray_icon::menu::PredefinedMenuItem::separator());
    let mi_quit = tray_icon::menu::MenuItem::with_id("quit", "退出", true, None);
    let _ = menu.append(&mi_quit);

    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32u32 {
        for x in 0..32u32 {
            let on = (x + y) % 2 == 0;
            rgba.extend_from_slice(&[230, 80, 60, if on { 255 } else { 200 }]);
        }
    }
    let icon = tray_icon::Icon::from_rgba(rgba, 32, 32).expect("icon");
    tray_icon::TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_tooltip("luma")
        .with_icon(icon)
        .build()
        .expect("tray icon")
}

fn main() {
    let mut native = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("luma")
            .with_position(egui::Pos2::new(20.0, 20.0))
            .with_inner_size(egui::Vec2::new(HELPER_SIZE, 90.0))
            .with_active(false),
        ..Default::default()
    };
    // 关掉 winit 的默认应用菜单：它把 ⌘C/⌘S/⌘A/⌘M 的 keyDown 当作菜单
    // 快捷键在 performKeyEquivalent 里吃掉，遮罩永远收不到。egui 自己的
    // 剪贴板快捷键不依赖系统菜单，M2 文字标注的编辑由 egui-winit 处理。
    native.event_loop_builder = Some(Box::new(|builder| {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        builder.with_default_menu(false);
    }));

    eframe::run_native(
        "luma",
        native,
        Box::new(move |_cc| {
            let mtm = MainThreadMarker::new().expect("main thread");
            set_accessory_policy(mtm);
            let manager = GlobalHotKeyManager::new().expect("hotkey manager");
            let hotkey = HotKey::new(
                Some(Modifiers::ALT | Modifiers::SHIFT | Modifiers::META),
                Code::KeyM,
            );
            manager.register(hotkey).expect("register hotkey");
            let cmd = Modifiers::META;
            let (hk_mask_copy, hk_mask_save, hk_mask_pin, hk_mask_all) = (
                HotKey::new(Some(cmd), Code::KeyC),
                HotKey::new(Some(cmd), Code::KeyS),
                HotKey::new(Some(cmd), Code::KeyT),
                HotKey::new(Some(cmd), Code::KeyA),
            );
            let (pin_tx, pin_rx) = mpsc::channel();
            println!(
                "luma: ready — ⌥⇧⌘M capture · drag to select · ⌘C copy ⌘S save ⌘T pin · Esc cancel"
            );
            Ok(Box::new(App {
                session: Session::new(),
                backend: SckBackend::new().expect("capture backend"),
                platform: MacosPlatform,
                hotkey,
                hk_mask_copy,
                hk_mask_save,
                hk_mask_pin,
                hk_mask_all,
                mask_keys_live: false,
                _manager: manager,
                _tray: tray_icon(),
                masks: Vec::new(),
                pins: Vec::new(),
                frames: Vec::new(),
                next_pin_id: 0,
                pin_tx,
                pin_rx,
            }))
        }),
    )
    .expect("eframe run");
}
