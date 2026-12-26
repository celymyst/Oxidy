//! The commands an input scheme can produce. The vim parser builds these
//! from keys; the editor executes them. Another keymap can build the same
//! commands from different keys.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VKind {
    Char,
    Line,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    FirstNonBlank,
    LineEnd,
    LastNonBlank,
    Column,
    WordFwd(bool),
    WordBack(bool),
    WordEnd(bool),
    WordEndBack(bool),
    Find { ch: char, fwd: bool, till: bool },
    RepeatFind { reverse: bool },
    FileStart,
    FileEnd,
    ParaFwd,
    ParaBack,
    MatchPair,
    ScreenTop,
    ScreenMiddle,
    ScreenBottom,
    SearchNext { reverse: bool },
    Star { fwd: bool, whole: bool },
    Mark { ch: char, exact: bool },
    LinesDown,
    LinesUp,
    Underscore,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextObj {
    Word(bool),
    Paragraph,
    Quote(char),
    Pair(char, char),
    /// An HTML or XML element: `it` is its content, `at` includes the tags.
    Tag,
    Sentence,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Dedent,
    Lower,
    Upper,
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Motion(Motion),
    Object { obj: TextObj, inner: bool },
    /// `dd`, `yy`, `>>`: whole lines, count lines from the cursor.
    Lines,
    Selection,
    /// Visual `X`, `D`, `Y`: the selected lines regardless of kind.
    SelectionLines,
    /// `d/pattern`: from the cursor to where the search lands. The pattern is typed next.
    Search { fwd: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsertAt {
    Cursor,
    After,
    LineStart,
    LineEnd,
    FirstCol,
    Below,
    Above,
    LastInsert,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    LineDown,
    LineUp,
    Center,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Insert(InsertAt),
    BlockInsert { append: bool },
    Replace(char),
    ReplaceMode,
    Undo,
    Redo,
    UndoTime(isize),
    Dot,
    Paste { before: bool, cursor_after: bool },
    Join { spaces: bool },
    ToggleCase,
    Increment(i64),
    Visual(VKind),
    VisualSwap,
    VisualSwapCorner,
    ExitVisual,
    Reselect,
    SelectObject { obj: TextObj, inner: bool },
    SetMark(char),
    RecordMacro(char),
    StopMacro,
    PlayMacro(char),
    StartSearch { fwd: bool },
    StartEx,
    Scroll(Scroll),
    WriteQuit,
    QuitForce,
    /// Asks the host to run this Ex line.
    HostEx(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CmdKind {
    Move(Motion),
    Op { op: Op, target: Target },
    Act(Action),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cmd {
    pub count: Option<usize>,
    pub register: Option<char>,
    pub kind: CmdKind,
}
