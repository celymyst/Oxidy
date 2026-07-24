use crossterm::style::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BufferId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ViewId(pub u64);

#[derive(PartialEq, Debug, Clone)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
}

#[derive(Debug, Clone)]
pub struct ScrollOffset {
    pub horizontal: usize,
    pub vertical: usize,
}

#[derive(Debug, Clone)]
pub struct Size {
    pub cols: u16,
    pub rows: u16
}

#[derive(Debug, PartialEq, Clone)]
pub enum EditorMode {
    Insert,
    Command,
    Normal
}

#[derive(PartialEq, Debug, Clone)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right
}

#[derive(PartialEq)]
pub enum EditorEvent {
    CursorMoved(Cursor),
    CommandCursorMoved(isize),
    BufferOpened(BufferId),
    SaveRequested(BufferId),
    QuitRequested,
    CommandCharInserted(char),
    CommandCharDeleted,
    ExecuteCommand,
    ShowCommand,
    HideCommand,
    StartLsp(String),
    RequestDeltaSemantics,
    None
}

#[derive(PartialEq)]
pub struct Location {
    pub col: u16,
    pub row: u16
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub row: usize,
    pub text: String,
    pub offset: usize,
    pub style: Option<Color>
}

pub struct SyntaxRegex {
    pub keywords: String,
    pub types: String,
    pub literals: String,
    pub comments: String,
    pub functions: String,
    pub attributes: String,
    pub punctuations: String,
}
