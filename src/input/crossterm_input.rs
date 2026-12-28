use std::{io, time::Duration};

use crossterm::event::{poll, read, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind};

use crate::core::types::Direction;
use crate::input::InputHandler;
use crate::keymap::event::{InputEvent, Key, Modifiers};

pub struct CrosstermInput;

/// The timeout for asking crossterm about input that is already there. With the `/dev/tty`
/// reader (Linux) a zero timeout never looks at the buffer, so it gets a few microseconds. The
/// reader rounds that down to a zero-millisecond poll, so nothing waits.
#[cfg(target_os = "linux")]
const NOW: Duration = Duration::from_micros(20);
#[cfg(not(target_os = "linux"))]
const NOW: Duration = Duration::ZERO;

/// Whether stdin was a terminal when the editor started. `isatty` cannot be asked later,
/// because it fails on a terminal that has hung up.
static WAS_TTY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

#[cfg(unix)]
fn stdin_is_tty() -> bool {
    // SAFETY: isatty on a standard descriptor.
    *WAS_TTY.get_or_init(|| unsafe { libc::isatty(0) == 1 })
}

/// What `poll(2)` says about stdin.
#[cfg(unix)]
enum Wait {
    Readable,
    Gone,
    Nothing,
}

/// Waits up to `ms` for stdin. crossterm cannot be left to wait: when the terminal hangs up
/// (the emulator was killed, the SSH connection dropped) its reader gets end of file, takes
/// that for "try again", and loops inside the call for ever, so no signal flag or error count
/// is ever looked at. `poll(2)` reports the hangup, and crossterm is only called when there
/// is something to read.
#[cfg(unix)]
fn wait_stdin(ms: i32) -> Wait {
    let mut fd = libc::pollfd { fd: 0, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd; EINTR (a signal arrived) comes back as a negative count.
    let n = unsafe { libc::poll(&mut fd, 1, ms) };
    if n <= 0 {
        return Wait::Nothing;
    }
    if fd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0 {
        Wait::Gone
    } else {
        Wait::Readable
    }
}

/// True when the terminal has gone away.
#[cfg(unix)]
pub fn terminal_gone() -> bool {
    stdin_is_tty() && matches!(wait_stdin(0), Wait::Gone)
}

#[cfg(not(unix))]
pub fn terminal_gone() -> bool {
    false
}

fn gone_error() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the terminal is gone")
}

impl InputHandler for CrosstermInput {
    fn poll(&mut self) -> io::Result<Option<InputEvent>> {
        if self.wait()? {
            self.read_one()
        } else {
            Ok(None)
        }
    }

    /// An event that is already waiting, without any delay.
    fn poll_ready(&mut self) -> io::Result<Option<InputEvent>> {
        #[cfg(unix)]
        if stdin_is_tty() && terminal_gone() {
            return Err(gone_error());
        }
        if poll(NOW)? {
            self.read_one()
        } else {
            Ok(None)
        }
    }
}

impl CrosstermInput {
    /// Reads one event that is known to be there and turns it into ours.
    fn read_one(&mut self) -> io::Result<Option<InputEvent>> {
        match read()? {
            Event::Key(e) => {
                // Windows also reports key releases
                if e.kind == KeyEventKind::Release {
                    return Ok(None);
                }
                Ok(Some(self.translate_key_event(e)))
            }
            Event::Resize(cols, rows) => Ok(Some(InputEvent::Resize { cols, rows })),
            Event::Paste(text) => Ok(Some(InputEvent::Paste(text))),
            Event::Mouse(e) => match e.kind {
                MouseEventKind::ScrollDown => Ok(Some(InputEvent::Scroll(Direction::Down))),
                MouseEventKind::ScrollUp => Ok(Some(InputEvent::Scroll(Direction::Up))),
                _ => Ok(None),
            },
            _ => Ok(None),
        }
    }

    /// True when an event can be read without waiting. Waits up to 16 ms for one.
    fn wait(&self) -> io::Result<bool> {
        #[cfg(unix)]
        if stdin_is_tty() {
            if terminal_gone() {
                // the caller counts these errors and ends the session; do not spin meanwhile
                std::thread::sleep(Duration::from_millis(16));
                return Err(gone_error());
            }
            // events crossterm already holds, or bytes that are there right now
            if poll(NOW)? {
                return Ok(true);
            }
            return match wait_stdin(16) {
                Wait::Gone => Err(gone_error()),
                // new bytes are picked up by the next call, after the caller looked at its flags
                _ => Ok(false),
            };
        }
        poll(Duration::from_millis(16))
    }

    pub fn new() -> Self {
        // remember now, while the terminal is alive, whether stdin is one
        #[cfg(unix)]
        stdin_is_tty();
        Self
    }

    fn translate_key_event(&mut self, event: KeyEvent) -> InputEvent {
        let mut shift = event.modifiers.contains(KeyModifiers::SHIFT);

        let key = match event.code {
            KeyCode::Char(c) => Key::Char(c),
            KeyCode::Enter => Key::Enter,
            KeyCode::Backspace => Key::Backspace,
            KeyCode::Tab => Key::Tab,
            KeyCode::BackTab => {
                shift = true;
                Key::Tab
            }
            KeyCode::Esc => Key::Esc,
            KeyCode::Left => Key::Left,
            KeyCode::Right => Key::Right,
            KeyCode::Up => Key::Up,
            KeyCode::Down => Key::Down,
            KeyCode::Home => Key::Home,
            KeyCode::End => Key::End,
            KeyCode::PageUp => Key::PageUp,
            KeyCode::PageDown => Key::PageDown,
            KeyCode::Delete => Key::Delete,
            KeyCode::Insert => Key::Insert,
            KeyCode::F(n) => Key::F(n),
            _ => Key::Unknown,
        };

        InputEvent::Key {
            key,
            modifiers: Modifiers {
                ctrl: event.modifiers.contains(KeyModifiers::CONTROL),
                alt: event.modifiers.contains(KeyModifiers::ALT),
                shift,
                super_key: event.modifiers.contains(KeyModifiers::SUPER),
            },
        }
    }
}
