pub mod mask;
pub mod pin;

use luma_core::coords::LogicalRect;

/// 遮罩发给会话层的事件，luma-app 负责转换成 core 的 Event。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskEvent {
    SelectionConfirmed { display_id: u32, rect: LogicalRect },
    SelectWholeDisplay { display_id: u32 },
    CopyRequested,
    SaveRequested,
    PinRequested,
    Cancelled,
}
