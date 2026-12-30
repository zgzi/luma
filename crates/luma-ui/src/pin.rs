use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use egui::{
    CentralPanel, Color32, ColorImage, Context, Frame, Id, Key, PointerButton, Pos2, Rect,
    TextureHandle, TextureOptions, Vec2, ViewportBuilder, ViewportId,
};

/// 贴图窗口发给会话层的事件。窗口移动由 platform 层原生拖动负责。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PinEvent {
    Closed(u64),
}

struct PinState {
    rgba: Option<Vec<u8>>,
    size_px: [usize; 2],
    texture: Option<TextureHandle>,
}

pub struct PinView {
    id: u64,
    position: Pos2,
    size: Vec2,
    state: Arc<Mutex<PinState>>,
    events: Sender<PinEvent>,
}

impl PinView {
    /// `rgba` 是选区裁切的像素，长宽为物理像素；窗口按逻辑尺寸显示，
    /// 在截取时的那块显示器上恰好 1:1。
    pub fn new(
        id: u64,
        position: Pos2,
        size: Vec2,
        rgba: Vec<u8>,
        size_px: [usize; 2],
        events: Sender<PinEvent>,
    ) -> Self {
        Self {
            id,
            position,
            size,
            state: Arc::new(Mutex::new(PinState {
                rgba: Some(rgba),
                size_px,
                texture: None,
            })),
            events,
        }
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn title(&self) -> String {
        format!("luma-pin-{}", self.id)
    }

    pub fn window_frame(&self) -> (Pos2, Vec2) {
        (self.position, self.size)
    }

    /// 每帧调用。贴图是延迟视口，独立重绘。
    pub fn show(&mut self, ctx: &Context) {
        {
            let mut state = self.state.lock().expect("pin state");
            if state.texture.is_none()
                && let Some(rgba) = state.rgba.take()
            {
                let image = ColorImage::from_rgba_unmultiplied(state.size_px, &rgba);
                state.texture = Some(ctx.load_texture(
                    format!("luma-pin-tex-{}", self.id),
                    image,
                    TextureOptions::default(),
                ));
            }
        }

        let state = Arc::clone(&self.state);
        let events = self.events.clone();
        let id = self.id;
        let size = self.size;
        ctx.show_viewport_deferred(
            ViewportId(Id::unique(format!("luma-pin-{}", self.id))),
            ViewportBuilder::default()
                .with_title(self.title())
                .with_position(self.position)
                .with_inner_size(size)
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false),
            move |ui, _class| {
                let state = state.lock().expect("pin state");
                CentralPanel::default()
                    .frame(Frame::new().fill(Color32::TRANSPARENT))
                    .show(ui, |ui| {
                        let Some(texture) = state.texture.as_ref() else {
                            return;
                        };
                        let rect = Rect::from_min_size(Pos2::ZERO, size);
                        ui.painter().image(
                            texture.id(),
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    });
                // 窗口移动完全由 platform 层的原生拖动负责
                // （performWindowDragWithEvent，WindowServer 跟手），
                // egui 只处理关闭语义。
                let close = ui.input(|i| {
                    i.key_pressed(Key::Escape)
                        || i.pointer.button_double_clicked(PointerButton::Primary)
                });
                if close {
                    let _ = events.send(PinEvent::Closed(id));
                }
            },
        );
    }
}
