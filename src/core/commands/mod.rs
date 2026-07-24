pub mod registry;

use crate::core::types::{BufferId, Direction, EditorMode};

#[derive(PartialEq, Debug, Clone)]
pub enum EditorAction {
    MoveCursor(Direction),
    InsertCommandChar(char),
    DeleteCommandChar,
    InsertChar(char),
    DeleteChar,
    InsertNewline,
    StartCommandLine,
    ExecuteCommand,
    SwitchBuffer(BufferId),
    SaveCurrentBuffer,
    ChangeMode(EditorMode),
    QuitRequested,
    Undo,
    Redo
}
