use oxidy_core::{Editor, Mode, VKind};

/// Name and color of the current mode, using the mode colors from the design.
pub struct ModeInfo {
    pub label: &'static str,
    pub rgb: (u8, u8, u8),
}

pub fn mode_info(core: &Editor) -> ModeInfo {
    const NORMAL: (u8, u8, u8) = (0x6A, 0x9F, 0xE8);
    const INSERT: (u8, u8, u8) = (0x62, 0xC2, 0xA8);
    const VISUAL: (u8, u8, u8) = (0xB3, 0x9C, 0xF0);
    const COMMAND: (u8, u8, u8) = (0xE3, 0xB0, 0x62);
    const PENDING: (u8, u8, u8) = (0xD8, 0x84, 0xC8);
    const REPLACE: (u8, u8, u8) = (0xE6, 0xA2, 0x6A);

    let (label, rgb) = match core.mode() {
        Mode::Insert => ("INSERT", INSERT),
        Mode::Replace => ("REPLACE", REPLACE),
        Mode::Visual(VKind::Char) => ("VISUAL", VISUAL),
        Mode::Visual(VKind::Line) => ("V-LINE", VISUAL),
        Mode::Visual(VKind::Block) => ("V-BLOCK", VISUAL),
        Mode::Cmdline(_) => ("COMMAND", COMMAND),
        Mode::Normal if core.pending_op().is_some() => ("OP-PENDING", PENDING),
        Mode::Normal => ("NORMAL", NORMAL),
    };
    ModeInfo { label, rgb }
}
