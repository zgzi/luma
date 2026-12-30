use crate::coords::LogicalRect;
use crate::types::DisplayInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CaptureMode {
    Area,
    FullScreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Capturing,
    Selecting,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Selection {
    pub display_id: u32,
    pub rect: LogicalRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Copy,
    Save,
    Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputError {
    Clipboard,
    Encode,
    WriteFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransientMessage {
    CaptureFailed,
    CopyFailed,
    SaveFailed,
    PinFailed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Effect {
    CheckPermission,
    CaptureDisplays,
    CopyImage(Selection),
    SaveImage(Selection),
    PinImage(Selection),
    ShowPermissionGuide,
    ShowTransient(TransientMessage),
    RestoreFocus,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingEffect {
    pub id: EffectId,
    pub kind: Effect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EffectOutcome {
    Done,
    OutputFailed(OutputError),
}

pub enum Event {
    HotkeyPressed(CaptureMode),
    PermissionGranted,
    PermissionDenied,
    DisplaysCaptured(Vec<DisplayInfo>),
    CapturesFailed,
    SelectionConfirmed {
        display_id: u32,
        rect: LogicalRect,
    },
    CopyRequested,
    SaveRequested,
    PinRequested,
    Cancelled,
    EffectDone {
        id: EffectId,
        outcome: EffectOutcome,
    },
}

pub struct Session {
    pub phase: Phase,
    pub selection: Option<Selection>,
    pub displays: Vec<DisplayInfo>,
    in_flight: Option<(EffectId, OutputKind)>,
    capture_attempts: u32,
    next_effect_id: u64,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            selection: None,
            displays: Vec::new(),
            in_flight: None,
            capture_attempts: 0,
            next_effect_id: 0,
        }
    }
}

struct Emitter {
    next: u64,
    out: Vec<PendingEffect>,
}

impl Emitter {
    fn from(state: &Session) -> Self {
        Self {
            next: state.next_effect_id,
            out: Vec::new(),
        }
    }

    fn emit(&mut self, kind: Effect) -> EffectId {
        let id = EffectId(self.next);
        self.next += 1;
        self.out.push(PendingEffect { id, kind });
        id
    }

    fn finish(self, state: &mut Session) -> Vec<PendingEffect> {
        state.next_effect_id = self.next;
        self.out
    }
}

pub fn reduce(state: &mut Session, event: Event) -> Vec<PendingEffect> {
    let mut fx = Emitter::from(state);
    let phase = state.phase;

    match (phase, event) {
        (Phase::Idle, Event::HotkeyPressed(_)) => {
            state.phase = Phase::Capturing;
            state.selection = None;
            state.displays.clear();
            state.capture_attempts = 0;
            fx.emit(Effect::CheckPermission);
        }
        (Phase::Capturing, Event::PermissionGranted) => {
            fx.emit(Effect::CaptureDisplays);
            state.capture_attempts += 1;
        }
        (Phase::Capturing, Event::PermissionDenied) => {
            state.phase = Phase::Idle;
            fx.emit(Effect::ShowPermissionGuide);
        }
        (Phase::Capturing, Event::DisplaysCaptured(displays)) => {
            state.displays = displays;
            state.phase = Phase::Selecting;
        }
        (Phase::Capturing, Event::CapturesFailed) => {
            if state.capture_attempts < 2 {
                fx.emit(Effect::CaptureDisplays);
                state.capture_attempts += 1;
            } else {
                state.phase = Phase::Idle;
                fx.emit(Effect::ShowTransient(TransientMessage::CaptureFailed));
            }
        }
        (Phase::Selecting, Event::SelectionConfirmed { display_id, rect }) => {
            state.selection = Some(Selection { display_id, rect });
        }
        (Phase::Selecting, Event::Cancelled) => {
            state.selection = None;
            state.phase = Phase::Idle;
            fx.emit(Effect::RestoreFocus);
        }
        (Phase::Selecting, Event::EffectDone { id, outcome }) => match state.in_flight {
            Some((pending, kind)) if pending == id => {
                state.in_flight = None;
                match outcome {
                    EffectOutcome::Done => {
                        state.selection = None;
                        state.phase = Phase::Idle;
                        fx.emit(Effect::RestoreFocus);
                    }
                    EffectOutcome::OutputFailed(err) => {
                        let _ = err;
                        let msg = match kind {
                            OutputKind::Copy => TransientMessage::CopyFailed,
                            OutputKind::Save => TransientMessage::SaveFailed,
                            OutputKind::Pin => TransientMessage::PinFailed,
                        };
                        fx.emit(Effect::ShowTransient(msg));
                    }
                }
            }
            _ => {}
        },
        (Phase::Selecting, Event::CopyRequested) => {
            request_output(state, OutputKind::Copy, &mut fx)
        }
        (Phase::Selecting, Event::SaveRequested) => {
            request_output(state, OutputKind::Save, &mut fx)
        }
        (Phase::Selecting, Event::PinRequested) => request_output(state, OutputKind::Pin, &mut fx),
        _ => {}
    }

    fx.finish(state)
}

fn request_output(state: &mut Session, kind: OutputKind, fx: &mut Emitter) {
    if state.in_flight.is_some() {
        return;
    }
    let Some(selection) = state.selection else {
        return;
    };
    let effect = match kind {
        OutputKind::Copy => Effect::CopyImage(selection),
        OutputKind::Save => Effect::SaveImage(selection),
        OutputKind::Pin => Effect::PinImage(selection),
    };
    let id = fx.emit(effect);
    state.in_flight = Some((id, kind));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coords::LogicalRect;
    use crate::types::DisplayInfo;

    fn display(id: u32) -> DisplayInfo {
        DisplayInfo {
            id,
            logical: LogicalRect::from_xywh(0.0, 0.0, 1512.0, 982.0),
            physical: (3024, 1964),
            is_primary: id == 1,
        }
    }

    fn selection() -> Selection {
        Selection {
            display_id: 1,
            rect: LogicalRect::from_xywh(100.0, 100.0, 200.0, 100.0),
        }
    }

    fn drive(state: &mut Session, effects: Vec<PendingEffect>) {
        for effect in effects {
            let next = match effect.kind {
                Effect::CheckPermission => reduce(state, Event::PermissionGranted),
                Effect::CaptureDisplays => reduce(state, Event::DisplaysCaptured(vec![display(1)])),
                _ => Vec::new(),
            };
            drive(state, next);
        }
    }

    fn start_capture(state: &mut Session) {
        let effects = reduce(state, Event::HotkeyPressed(CaptureMode::Area));
        drive(state, effects);
    }

    #[test]
    fn hotkey_starts_permission_check() {
        let mut state = Session::new();
        let effects = reduce(&mut state, Event::HotkeyPressed(CaptureMode::Area));
        assert_eq!(state.phase, Phase::Capturing);
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].kind, Effect::CheckPermission);
    }

    #[test]
    fn permission_denied_shows_guide_and_returns_to_idle() {
        let mut state = Session::new();
        reduce(&mut state, Event::HotkeyPressed(CaptureMode::Area));
        let effects = reduce(&mut state, Event::PermissionDenied);
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(effects[0].kind, Effect::ShowPermissionGuide);
    }

    #[test]
    fn capture_failure_retries_once_then_aborts() {
        let mut state = Session::new();
        reduce(&mut state, Event::HotkeyPressed(CaptureMode::Area));
        reduce(&mut state, Event::PermissionGranted);
        let effects = reduce(&mut state, Event::CapturesFailed);
        assert_eq!(state.phase, Phase::Capturing);
        assert_eq!(effects[0].kind, Effect::CaptureDisplays);
        let effects = reduce(&mut state, Event::CapturesFailed);
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(
            effects[0].kind,
            Effect::ShowTransient(TransientMessage::CaptureFailed)
        );
    }

    #[test]
    fn copy_after_selection_ends_session() {
        let mut state = Session::new();
        start_capture(&mut state);
        reduce(
            &mut state,
            Event::SelectionConfirmed {
                display_id: 1,
                rect: selection().rect,
            },
        );
        let effects = reduce(&mut state, Event::CopyRequested);
        assert_eq!(effects.len(), 1);
        let PendingEffect { id, kind } = effects[0];
        assert!(matches!(kind, Effect::CopyImage(_)));
        let effects = reduce(
            &mut state,
            Event::EffectDone {
                id,
                outcome: EffectOutcome::Done,
            },
        );
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(effects[0].kind, Effect::RestoreFocus);
    }

    #[test]
    fn output_failure_keeps_session_alive_with_transient() {
        let mut state = Session::new();
        start_capture(&mut state);
        reduce(
            &mut state,
            Event::SelectionConfirmed {
                display_id: 1,
                rect: selection().rect,
            },
        );
        let effects = reduce(&mut state, Event::CopyRequested);
        let effects = reduce(
            &mut state,
            Event::EffectDone {
                id: effects[0].id,
                outcome: EffectOutcome::OutputFailed(OutputError::Clipboard),
            },
        );
        assert_eq!(state.phase, Phase::Selecting);
        assert_eq!(
            effects[0].kind,
            Effect::ShowTransient(TransientMessage::CopyFailed)
        );
    }

    #[test]
    fn requests_without_selection_are_ignored() {
        let mut state = Session::new();
        start_capture(&mut state);
        assert!(reduce(&mut state, Event::CopyRequested).is_empty());
        assert!(reduce(&mut state, Event::SaveRequested).is_empty());
        assert!(reduce(&mut state, Event::PinRequested).is_empty());
    }

    #[test]
    fn hotkey_while_selecting_is_ignored() {
        let mut state = Session::new();
        start_capture(&mut state);
        reduce(&mut state, Event::Cancelled);
        assert_eq!(state.phase, Phase::Idle);
        start_capture(&mut state);
        let effects = reduce(&mut state, Event::HotkeyPressed(CaptureMode::Area));
        assert!(effects.is_empty());
        assert_eq!(state.phase, Phase::Selecting);
    }
}
