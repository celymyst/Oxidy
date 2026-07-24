use crate::core::commands::EditorAction;
use crate::core::types::{Direction, EditorMode};
use crate::keymap::Keymap;

/// Builds the vim keymap table over the shared command layer.
pub fn build() -> Keymap {
    let mut keymap = Keymap::new();

    keymap
        .normal()
            .map("i", EditorAction::ChangeMode(EditorMode::Insert))
            .map(":", EditorAction::ChangeMode(EditorMode::Command))
            .map("<Up>", EditorAction::MoveCursor(Direction::Up))
            .map("<Down>", EditorAction::MoveCursor(Direction::Down))
            .map("<Left>", EditorAction::MoveCursor(Direction::Left))
            .map("<Right>", EditorAction::MoveCursor(Direction::Right))
            .map("w", EditorAction::SaveCurrentBuffer)
            .map("q", EditorAction::QuitRequested);
    keymap.insert()
            .map("<Backspace>", EditorAction::DeleteChar)
            .map("<Enter>", EditorAction::InsertNewline)
            .map("<Up>", EditorAction::MoveCursor(Direction::Up))
            .map("<Down>", EditorAction::MoveCursor(Direction::Down))
            .map("<Left>", EditorAction::MoveCursor(Direction::Left))
            .map("<Right>", EditorAction::MoveCursor(Direction::Right))
            .map("<Esc>", EditorAction::ChangeMode(EditorMode::Normal));
    keymap.command()
            .map("<Left>", EditorAction::MoveCursor(Direction::Left))
            .map("<Right>", EditorAction::MoveCursor(Direction::Right))
            .map("<Backspace>", EditorAction::DeleteCommandChar)
            .map("<Enter>", EditorAction::ExecuteCommand)
            .map("<Esc>", EditorAction::ChangeMode(EditorMode::Normal));

    keymap
}
