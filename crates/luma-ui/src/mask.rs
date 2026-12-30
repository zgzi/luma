use egui::{
    Color32, ColorImage, Context, Frame, Id, Key, Pos2, Rect, TextureHandle, TextureOptions, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId, WindowLevel,
};
use luma_core::coords::{LogicalPoint, LogicalRect};
use luma_core::types::FrozenFrame;

use crate::MaskEvent;

/// 选区外的压暗程度。
const DIM_ALPHA: u8 = 100;
/// 短于这个距离的拖拽按误触处理，不产生选区。
const DRAG_MIN_PT: f32 = 4.0;

struct InputSample {
    pressed: bool,
    released: bool,
    pos: Option<Pos2>,
    esc: bool,
    cmd_a: bool,
    copy: bool,
    save: bool,
    pin: bool,
}

pub struct MaskView {
    display: luma_core::types::DisplayInfo,
    texture: TextureHandle,
    viewport_id: ViewportId,
    /// 全局逻辑坐标，视口原点加局部点。
    anchor: Option<Pos2>,
    cursor: Option<Pos2>,
    confirmed: Option<LogicalRect>,
}

impl MaskView {
    pub fn new(frame: &FrozenFrame, ctx: &Context) -> Self {
        let (w, h) = (frame.rgba.width() as usize, frame.rgba.height() as usize);
        let texture = ctx.load_texture(
            format!("freeze-{}", frame.display.id),
            ColorImage::from_rgba_unmultiplied([w, h], frame.rgba.as_raw()),
            TextureOptions::default(),
        );
        Self {
            display: frame.display,
            texture,
            viewport_id: ViewportId(Id::unique(format!("luma-mask-{}", frame.display.id))),
            anchor: None,
            cursor: None,
            confirmed: None,
        }
    }

    pub fn display_id(&self) -> u32 {
        self.display.id
    }

    pub fn display(&self) -> luma_core::types::DisplayInfo {
        self.display
    }

    pub fn title(&self) -> String {
        format!("luma-mask-{}", self.display.id)
    }

    pub fn confirmed(&self) -> Option<LogicalRect> {
        self.confirmed
    }

    /// 每帧调用一次。返回的事件交由调用方送入会话 reducer。
    pub fn show(&mut self, ctx: &Context) -> Option<MaskEvent> {
        let origin = Pos2::new(self.display.logical.x as f32, self.display.logical.y as f32);
        let size = Vec2::new(self.display.logical.w as f32, self.display.logical.h as f32);
        let display_id = self.display.id;
        let texture_id = self.texture.id();
        let viewport_id = self.viewport_id;
        let mut out: Option<MaskEvent> = None;

        ctx.show_viewport_immediate(
            viewport_id,
            ViewportBuilder::default()
                .with_title(format!("luma-mask-{display_id}"))
                .with_position(origin)
                .with_inner_size(size)
                .with_decorations(false)
                .with_transparent(true)
                .with_active(true)
                .with_resizable(false)
                .with_window_level(WindowLevel::AlwaysOnTop),
            |ui, _class| {
                // 遮罩没有文本输入，开着 IME 会让 ⌘ 组合键的 keyDown 被
                // interpretKeyEvents 的输入法管线消费掉，只剩 keyUp。
                ui.ctx()
                    .send_viewport_cmd(ViewportCommand::IMEAllowed(false));
                Frame::new().fill(Color32::TRANSPARENT).show(ui, |ui| {
                    let screen = Rect::from_min_size(Pos2::ZERO, size);
                    ui.painter().image(
                        texture_id,
                        screen,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    let sample = ui.input(|i| InputSample {
                        pressed: i.pointer.primary_pressed(),
                        released: i.pointer.primary_released(),
                        pos: i.pointer.latest_pos(),
                        esc: i.key_pressed(Key::Escape),
                        cmd_a: i.key_pressed(Key::A) && i.modifiers.command,
                        copy: i.key_pressed(Key::C) && i.modifiers.command,
                        save: i.key_pressed(Key::S) && i.modifiers.command,
                        pin: i.key_pressed(Key::T) && i.modifiers.command,
                    });

                    let to_global = |p: Pos2| origin + p.to_vec2();

                    if sample.esc {
                        out = Some(MaskEvent::Cancelled);
                        return;
                    }
                    if sample.cmd_a {
                        self.confirmed = Some(self.display.logical);
                        out = Some(MaskEvent::SelectWholeDisplay { display_id });
                        return;
                    }
                    if sample.copy || sample.save || sample.pin {
                        if self.confirmed.is_some() {
                            out = Some(if sample.copy {
                                MaskEvent::CopyRequested
                            } else if sample.save {
                                MaskEvent::SaveRequested
                            } else {
                                MaskEvent::PinRequested
                            });
                        }
                        return;
                    }

                    if sample.pressed {
                        self.anchor = sample.pos.map(to_global);
                        self.cursor = None;
                        self.confirmed = None;
                    }
                    if let Some(p) = sample.pos.filter(|_| self.anchor.is_some()) {
                        self.cursor = Some(to_global(p));
                    }
                    if sample.released {
                        let picked = match (self.anchor.take(), self.cursor.take()) {
                            (Some(a), Some(b))
                                if (a.x - b.x).abs() >= DRAG_MIN_PT
                                    || (a.y - b.y).abs() >= DRAG_MIN_PT =>
                            {
                                let rect = LogicalRect::from_corners(
                                    LogicalPoint::new(a.x as f64, a.y as f64),
                                    LogicalPoint::new(b.x as f64, b.y as f64),
                                );
                                self.confirmed = Some(rect);
                                Some(MaskEvent::SelectionConfirmed { display_id, rect })
                            }
                            _ => None,
                        };
                        out = picked;
                    }

                    let selection = drag_rect(self.anchor, self.cursor).or(self.confirmed);
                    paint_dim(ui, screen, origin, selection);
                    if let Some(r) = selection {
                        let local = to_egui_rect(r, origin);
                        ui.painter().rect_stroke(
                            local,
                            0.0,
                            egui::Stroke::new(1.0, Color32::WHITE),
                            egui::StrokeKind::Inside,
                        );
                    }
                });
            },
        );
        out
    }
}

fn drag_rect(anchor: Option<Pos2>, cursor: Option<Pos2>) -> Option<LogicalRect> {
    match (anchor, cursor) {
        (Some(a), Some(b)) => Some(LogicalRect::from_corners(
            LogicalPoint::new(a.x as f64, a.y as f64),
            LogicalPoint::new(b.x as f64, b.y as f64),
        )),
        _ => None,
    }
}

fn paint_dim(ui: &mut egui::Ui, screen: Rect, origin: Pos2, selection: Option<LogicalRect>) {
    let dim = Color32::from_black_alpha(DIM_ALPHA);
    let painter = ui.painter();
    match selection {
        None => {
            painter.rect_filled(screen, 0.0, dim);
        }
        Some(r) => {
            let r = to_egui_rect(r, origin);
            for gap in [
                Rect::from_min_max(screen.left_top(), Pos2::new(screen.right(), r.top())),
                Rect::from_min_max(Pos2::new(screen.left(), r.top()), r.left_bottom()),
                Rect::from_min_max(r.right_top(), screen.right_bottom()),
                Rect::from_min_max(Pos2::new(screen.left(), r.bottom()), screen.right_bottom()),
            ] {
                if gap.area() > 0.0 {
                    painter.rect_filled(gap, 0.0, dim);
                }
            }
        }
    }
}

fn to_egui_rect(r: LogicalRect, origin: Pos2) -> Rect {
    Rect::from_min_max(
        Pos2::new(
            (r.x - origin.x as f64) as f32,
            (r.y - origin.y as f64) as f32,
        ),
        Pos2::new(
            (r.x + r.w - origin.x as f64) as f32,
            (r.y + r.h - origin.y as f64) as f32,
        ),
    )
}
