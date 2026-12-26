//! Vim key parser: turns key events into commands.

use crate::cmd::*;
use crate::key::{Key, KeyEvent};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Parse {
    Pending,
    Cancel,
    Done(Cmd),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ParseCtx {
    pub visual: Option<VKind>,
    pub recording: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Prefix {
    #[default]
    None,
    Register,
    G,
    Z,
    BigZ,
    Find { fwd: bool, till: bool },
    Replace,
    SetMark,
    Jump { exact: bool },
    RecordMacro,
    PlayMacro,
    Obj { inner: bool },
    CtrlW,
}

#[derive(Default)]
pub struct Parser {
    count: Option<usize>,
    count2: Option<usize>,
    register: Option<char>,
    op: Option<Op>,
    prefix: Prefix,
    shown: String,
}

fn op_double_key(op: Op) -> char {
    match op {
        Op::Delete => 'd',
        Op::Change => 'c',
        Op::Yank => 'y',
        Op::Indent => '>',
        Op::Dedent => '<',
        Op::Lower => 'u',
        Op::Upper => 'U',
        Op::Toggle => '~',
    }
}

fn key_label(ev: &KeyEvent) -> String {
    match ev.key {
        Key::Char(c) if ev.mods.ctrl => format!("^{}", c.to_ascii_uppercase()),
        Key::Char(c) => c.to_string(),
        Key::Esc => "".into(),
        Key::Enter => "↵".into(),
        _ => String::new(),
    }
}

impl Parser {
    pub fn is_idle(&self) -> bool {
        self.count.is_none()
            && self.count2.is_none()
            && self.register.is_none()
            && self.op.is_none()
            && self.prefix == Prefix::None
    }

    /// Keys typed so far in the pending command, for the echo line.
    pub fn pending_text(&self) -> &str {
        &self.shown
    }

    pub fn pending_op(&self) -> Option<Op> {
        self.op
    }

    pub fn in_g_prefix(&self) -> bool {
        self.prefix == Prefix::G
    }

    pub fn reset(&mut self) {
        *self = Parser::default();
    }

    fn total_count(&self) -> Option<usize> {
        match (self.count, self.count2) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(1).max(1) * b.unwrap_or(1).max(1)),
        }
    }

    fn done(&mut self, kind: CmdKind) -> Parse {
        let cmd = Cmd { count: self.total_count(), register: self.register, kind };
        self.reset();
        Parse::Done(cmd)
    }

    fn motion(&mut self, m: Motion) -> Parse {
        match self.op {
            Some(op) => self.done(CmdKind::Op { op, target: Target::Motion(m) }),
            None => self.done(CmdKind::Move(m)),
        }
    }

    fn set_op(&mut self, op: Op, ctx: &ParseCtx) -> Parse {
        if ctx.visual.is_some() {
            return self.done(CmdKind::Op { op, target: Target::Selection });
        }
        self.op = Some(op);
        Parse::Pending
    }

    fn cancel(&mut self) -> Parse {
        self.reset();
        Parse::Cancel
    }

    pub fn feed(&mut self, ev: KeyEvent, ctx: &ParseCtx) -> Parse {
        let k = ev.key;
        if self.is_idle() {
            self.shown.clear();
        }
        self.shown.push_str(&key_label(&ev));
        if k == Key::Esc {
            let was_idle = self.is_idle();
            self.reset();
            if ctx.visual.is_some() && was_idle {
                return Parse::Done(Cmd { count: None, register: None, kind: CmdKind::Act(Action::ExitVisual) });
            }
            return Parse::Cancel;
        }

        let prefix = std::mem::take(&mut self.prefix);
        match prefix {
            Prefix::None => {}
            Prefix::Register => {
                return match k {
                    Key::Char(c) => {
                        self.register = Some(c);
                        Parse::Pending
                    }
                    _ => self.cancel(),
                };
            }
            Prefix::Find { fwd, till } => {
                return match k {
                    Key::Char(ch) => self.motion(Motion::Find { ch, fwd, till }),
                    _ => self.cancel(),
                };
            }
            Prefix::Replace => {
                return match k {
                    Key::Char(c) => self.done(CmdKind::Act(Action::Replace(c))),
                    Key::Enter => self.done(CmdKind::Act(Action::Replace('\n'))),
                    _ => self.cancel(),
                };
            }
            Prefix::SetMark => {
                return match k {
                    Key::Char(c) => self.done(CmdKind::Act(Action::SetMark(c))),
                    _ => self.cancel(),
                };
            }
            Prefix::Jump { exact } => {
                return match k {
                    Key::Char(ch) => self.motion(Motion::Mark { ch, exact }),
                    _ => self.cancel(),
                };
            }
            Prefix::RecordMacro => {
                return match k {
                    Key::Char(c) if c.is_ascii_alphanumeric() => self.done(CmdKind::Act(Action::RecordMacro(c))),
                    _ => self.cancel(),
                };
            }
            Prefix::PlayMacro => {
                return match k {
                    Key::Char(c) => self.done(CmdKind::Act(Action::PlayMacro(c))),
                    _ => self.cancel(),
                };
            }
            Prefix::Obj { inner } => {
                let Key::Char(c) = k else { return self.cancel() };
                let obj = match c {
                    'w' => TextObj::Word(false),
                    'W' => TextObj::Word(true),
                    'p' => TextObj::Paragraph,
                    '"' | '\'' | '`' => TextObj::Quote(c),
                    '(' | ')' | 'b' => TextObj::Pair('(', ')'),
                    '[' | ']' => TextObj::Pair('[', ']'),
                    '{' | '}' | 'B' => TextObj::Pair('{', '}'),
                    '<' | '>' => TextObj::Pair('<', '>'),
                    't' => TextObj::Tag,
                    's' => TextObj::Sentence,
                    _ => return self.cancel(),
                };
                return match self.op {
                    Some(op) => self.done(CmdKind::Op { op, target: Target::Object { obj, inner } }),
                    None => self.done(CmdKind::Act(Action::SelectObject { obj, inner })),
                };
            }
            Prefix::CtrlW => return self.cancel(),
            Prefix::BigZ => {
                return match k {
                    Key::Char('Z') => self.done(CmdKind::Act(Action::WriteQuit)),
                    Key::Char('Q') => self.done(CmdKind::Act(Action::QuitForce)),
                    _ => self.cancel(),
                };
            }
            Prefix::Z => {
                return match k {
                    Key::Char('z') | Key::Char('.') => self.done(CmdKind::Act(Action::Scroll(Scroll::Center))),
                    Key::Char('t') | Key::Enter => self.done(CmdKind::Act(Action::Scroll(Scroll::Top))),
                    Key::Char('b') | Key::Char('-') => self.done(CmdKind::Act(Action::Scroll(Scroll::Bottom))),
                    _ => self.cancel(),
                };
            }
            Prefix::G => return self.feed_g(ev, ctx),
        }

        if ev.mods.ctrl {
            return self.feed_ctrl(ev, ctx);
        }

        // digits
        if let Key::Char(d @ '0'..='9') = k {
            let cur = if self.op.is_some() { &mut self.count2 } else { &mut self.count };
            if d != '0' || cur.is_some() {
                let v = cur.unwrap_or(0).saturating_mul(10).saturating_add(d as usize - '0' as usize);
                *cur = Some(v.min(1_000_000));
                return Parse::Pending;
            }
        }

        // a doubled operator acts on whole lines
        if let (Some(op), Key::Char(c)) = (self.op, k) {
            if c == op_double_key(op) {
                return self.done(CmdKind::Op { op, target: Target::Lines });
            }
        }

        let visual = ctx.visual;
        match k {
            Key::Char(c) => match c {
                '"' => {
                    self.prefix = Prefix::Register;
                    Parse::Pending
                }
                'g' => {
                    self.prefix = Prefix::G;
                    Parse::Pending
                }
                'z' if self.op.is_none() => {
                    self.prefix = Prefix::Z;
                    Parse::Pending
                }
                'Z' if self.op.is_none() => {
                    self.prefix = Prefix::BigZ;
                    Parse::Pending
                }
                'd' => self.set_op(Op::Delete, ctx),
                'c' => self.set_op(Op::Change, ctx),
                'y' => self.set_op(Op::Yank, ctx),
                '>' => self.set_op(Op::Indent, ctx),
                '<' => self.set_op(Op::Dedent, ctx),
                'x' if visual.is_some() => self.done(CmdKind::Op { op: Op::Delete, target: Target::Selection }),
                's' if visual.is_some() => self.done(CmdKind::Op { op: Op::Change, target: Target::Selection }),
                'X' | 'D' if visual.is_some() => {
                    self.done(CmdKind::Op { op: Op::Delete, target: Target::SelectionLines })
                }
                'C' | 'S' | 'R' if visual.is_some() => {
                    self.done(CmdKind::Op { op: Op::Change, target: Target::SelectionLines })
                }
                'Y' if visual.is_some() => self.done(CmdKind::Op { op: Op::Yank, target: Target::SelectionLines }),
                'u' if visual.is_some() => self.done(CmdKind::Op { op: Op::Lower, target: Target::Selection }),
                'U' if visual.is_some() => self.done(CmdKind::Op { op: Op::Upper, target: Target::Selection }),
                '~' if visual.is_some() => self.done(CmdKind::Op { op: Op::Toggle, target: Target::Selection }),
                'x' => self.shorthand(Op::Delete, Target::Motion(Motion::Right)),
                'X' => self.shorthand(Op::Delete, Target::Motion(Motion::Left)),
                'D' => self.shorthand(Op::Delete, Target::Motion(Motion::LineEnd)),
                'C' => self.shorthand(Op::Change, Target::Motion(Motion::LineEnd)),
                's' => self.shorthand(Op::Change, Target::Motion(Motion::Right)),
                'S' => self.shorthand(Op::Change, Target::Lines),
                'Y' => self.shorthand(Op::Yank, Target::Lines),
                'i' | 'a' if self.op.is_some() || visual.is_some() => {
                    self.prefix = Prefix::Obj { inner: c == 'i' };
                    Parse::Pending
                }
                'K' if self.op.is_none() && visual.is_none() => self.act(Action::HostEx("hover")),
                'i' => self.act(Action::Insert(InsertAt::Cursor)),
                'a' => self.act(Action::Insert(InsertAt::After)),
                'I' if visual == Some(VKind::Block) => self.act(Action::BlockInsert { append: false }),
                'A' if visual == Some(VKind::Block) => self.act(Action::BlockInsert { append: true }),
                'I' => self.act(Action::Insert(InsertAt::LineStart)),
                'A' => self.act(Action::Insert(InsertAt::LineEnd)),
                'o' if visual.is_some() => self.act(Action::VisualSwap),
                'O' if visual.is_some() => self.act(Action::VisualSwapCorner),
                'o' => self.act(Action::Insert(InsertAt::Below)),
                'O' => self.act(Action::Insert(InsertAt::Above)),
                'R' => self.act(Action::ReplaceMode),
                'r' => {
                    self.prefix = Prefix::Replace;
                    Parse::Pending
                }
                'u' => self.act(Action::Undo),
                '.' => self.act(Action::Dot),
                'p' => self.act(Action::Paste { before: false, cursor_after: false }),
                'P' => self.act(Action::Paste { before: true, cursor_after: false }),
                'J' => self.act(Action::Join { spaces: true }),
                '~' => self.act(Action::ToggleCase),
                'v' => self.act(Action::Visual(VKind::Char)),
                'V' => self.act(Action::Visual(VKind::Line)),
                'm' => {
                    self.prefix = Prefix::SetMark;
                    Parse::Pending
                }
                'q' if ctx.recording => self.act(Action::StopMacro),
                'q' => {
                    self.prefix = Prefix::RecordMacro;
                    Parse::Pending
                }
                '@' => {
                    self.prefix = Prefix::PlayMacro;
                    Parse::Pending
                }
                ':' => self.act(Action::StartEx),
                '/' | '?' if self.op.is_some() => {
                    let op = self.op.unwrap();
                    self.done(CmdKind::Op { op, target: Target::Search { fwd: c == '/' } })
                }
                '/' => self.act(Action::StartSearch { fwd: true }),
                '?' => self.act(Action::StartSearch { fwd: false }),
                '\'' | '`' => {
                    self.prefix = Prefix::Jump { exact: c == '`' };
                    Parse::Pending
                }
                'f' | 'F' | 't' | 'T' => {
                    self.prefix = Prefix::Find { fwd: c == 'f' || c == 't', till: c == 't' || c == 'T' };
                    Parse::Pending
                }
                ';' => self.motion(Motion::RepeatFind { reverse: false }),
                ',' => self.motion(Motion::RepeatFind { reverse: true }),
                'h' => self.motion(Motion::Left),
                'l' | ' ' => self.motion(Motion::Right),
                'j' => self.motion(Motion::Down),
                'k' => self.motion(Motion::Up),
                '0' => self.motion(Motion::LineStart),
                '^' => self.motion(Motion::FirstNonBlank),
                '$' => self.motion(Motion::LineEnd),
                '|' => self.motion(Motion::Column),
                'w' => self.motion(Motion::WordFwd(false)),
                'W' => self.motion(Motion::WordFwd(true)),
                'b' => self.motion(Motion::WordBack(false)),
                'B' => self.motion(Motion::WordBack(true)),
                'e' => self.motion(Motion::WordEnd(false)),
                'E' => self.motion(Motion::WordEnd(true)),
                'G' => self.motion(Motion::FileEnd),
                '{' => self.motion(Motion::ParaBack),
                '}' => self.motion(Motion::ParaFwd),
                '%' => self.motion(Motion::MatchPair),
                'H' => self.motion(Motion::ScreenTop),
                'M' => self.motion(Motion::ScreenMiddle),
                'L' => self.motion(Motion::ScreenBottom),
                'n' => self.motion(Motion::SearchNext { reverse: false }),
                'N' => self.motion(Motion::SearchNext { reverse: true }),
                '*' => self.motion(Motion::Star { fwd: true, whole: true }),
                '#' => self.motion(Motion::Star { fwd: false, whole: true }),
                '+' => self.motion(Motion::LinesDown),
                '-' => self.motion(Motion::LinesUp),
                '_' => self.motion(Motion::Underscore),
                _ => self.cancel(),
            },
            Key::Left | Key::Backspace => self.motion(Motion::Left),
            Key::Right => self.motion(Motion::Right),
            Key::Up => self.motion(Motion::Up),
            Key::Down => self.motion(Motion::Down),
            Key::Enter => self.motion(Motion::LinesDown),
            Key::Home => self.motion(Motion::LineStart),
            Key::End => self.motion(Motion::LineEnd),
            Key::PageDown => self.act(Action::Scroll(Scroll::PageDown)),
            Key::PageUp => self.act(Action::Scroll(Scroll::PageUp)),
            Key::Delete => self.shorthand(Op::Delete, Target::Motion(Motion::Right)),
            _ => self.cancel(),
        }
    }

    fn act(&mut self, a: Action) -> Parse {
        if self.op.is_some() {
            return self.cancel();
        }
        self.done(CmdKind::Act(a))
    }

    fn shorthand(&mut self, op: Op, target: Target) -> Parse {
        if self.op.is_some() {
            return self.cancel();
        }
        self.done(CmdKind::Op { op, target })
    }

    fn feed_ctrl(&mut self, ev: KeyEvent, ctx: &ParseCtx) -> Parse {
        let Key::Char(c) = ev.key else { return self.cancel() };
        match c {
            'r' => self.act(Action::Redo),
            'v' => self.act(Action::Visual(VKind::Block)),
            'd' => self.act(Action::Scroll(Scroll::HalfDown)),
            'u' => self.act(Action::Scroll(Scroll::HalfUp)),
            'f' => self.act(Action::Scroll(Scroll::PageDown)),
            'b' => self.act(Action::Scroll(Scroll::PageUp)),
            'e' => self.act(Action::Scroll(Scroll::LineDown)),
            'y' => self.act(Action::Scroll(Scroll::LineUp)),
            'a' => {
                let n = self.total_count().unwrap_or(1) as i64;
                let r = self.act(Action::Increment(n));
                if let Parse::Done(mut cmd) = r {
                    cmd.count = None;
                    return Parse::Done(cmd);
                }
                r
            }
            'x' => {
                let n = self.total_count().unwrap_or(1) as i64;
                let r = self.act(Action::Increment(-n));
                if let Parse::Done(mut cmd) = r {
                    cmd.count = None;
                    return Parse::Done(cmd);
                }
                r
            }
            'w' => {
                self.prefix = Prefix::CtrlW;
                Parse::Pending
            }
            '[' => {
                let _ = ctx;
                self.cancel()
            }
            _ => self.cancel(),
        }
    }

    fn feed_g(&mut self, ev: KeyEvent, ctx: &ParseCtx) -> Parse {
        let Key::Char(c) = ev.key else { return self.cancel() };
        match c {
            'g' => self.motion(Motion::FileStart),
            'e' => self.motion(Motion::WordEndBack(false)),
            'E' => self.motion(Motion::WordEndBack(true)),
            '_' => self.motion(Motion::LastNonBlank),
            'j' => self.motion(Motion::Down),
            'k' => self.motion(Motion::Up),
            '0' => self.motion(Motion::LineStart),
            '^' => self.motion(Motion::FirstNonBlank),
            '$' => self.motion(Motion::LineEnd),
            '*' => self.motion(Motion::Star { fwd: true, whole: false }),
            '#' => self.motion(Motion::Star { fwd: false, whole: false }),
            'u' => self.g_op(Op::Lower, ctx),
            'U' => self.g_op(Op::Upper, ctx),
            '~' => self.g_op(Op::Toggle, ctx),
            'J' => self.act(Action::Join { spaces: false }),
            'p' => self.act(Action::Paste { before: false, cursor_after: true }),
            'P' => self.act(Action::Paste { before: true, cursor_after: true }),
            'v' => self.act(Action::Reselect),
            'd' if self.op.is_none() => self.act(Action::HostEx("definition")),
            'i' => self.act(Action::Insert(InsertAt::LastInsert)),
            'I' => self.act(Action::Insert(InsertAt::FirstCol)),
            '-' => self.act(Action::UndoTime(-1)),
            '+' => self.act(Action::UndoTime(1)),
            _ => self.cancel(),
        }
    }

    fn g_op(&mut self, op: Op, ctx: &ParseCtx) -> Parse {
        // `gUU` and `gugu` both act on lines; a second g-operator key does too
        if self.op == Some(op) {
            return self.done(CmdKind::Op { op, target: Target::Lines });
        }
        self.set_op(op, ctx)
    }
}
