//! Keeps a panic, a signal or a lost terminal from taking unsaved work with it.

use std::panic;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::ThreadId;

/// True while the app runs code that catches panics. The hook then leaves the terminal alone.
pub static GUARDED: AtomicBool = AtomicBool::new(false);
static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();
static LAST: Mutex<Option<String>> = Mutex::new(None);
static LOG: OnceLock<PathBuf> = OnceLock::new();

/// Where Oxidy keeps what must outlive a session: recovery copies, backups, the crash log.
/// `OXIDY_STATE_DIR` overrides it.
pub fn state_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("OXIDY_STATE_DIR") {
        return Some(PathBuf::from(d));
    }
    dirs::state_dir().or_else(dirs::data_local_dir).map(|d| d.join("oxidy"))
}

/// Prints to stderr and ignores a failure. `eprintln!` panics when stderr is gone, and a panic
/// inside the panic hook aborts the process.
pub fn say(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{text}");
}

/// The description of the panic that was caught last, once.
pub fn take_last_panic() -> Option<String> {
    LAST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn log_crash(text: &str) {
    let Some(path) = LOG.get() else { return };
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(f, "--- {secs}\n{text}");
    }
}

pub fn crash_log() -> Option<PathBuf> {
    LOG.get().cloned()
}

/// Installs the panic hook. Call it once, from the main thread.
pub fn install_hook(restore_terminal: fn()) {
    let _ = MAIN_THREAD.set(std::thread::current().id());
    if let Some(dir) = state_dir() {
        let _ = LOG.set(dir.join("crash.log"));
    }
    panic::set_hook(Box::new(move |info| {
        let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
            s.to_string()
        } else if let Some(s) = info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "unknown panic".to_string()
        };
        let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_else(|| "unknown location".into());
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log_crash(&format!("{msg}\n  at {location} (thread {thread})\n{}", std::backtrace::Backtrace::force_capture()));
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{msg} ({location})"));

        let on_main = MAIN_THREAD.get() == Some(&std::thread::current().id());
        if on_main && !GUARDED.load(Ordering::SeqCst) {
            restore_terminal();
            let details = LOG.get().map(|p| format!("\nDetails are in {}.", p.display())).unwrap_or_default();
            say(&format!(
                "\n\nOxidy crashed!\n\nReason: {msg}\nAt: {location}{details}\nUnsaved buffers are copied for :recover when Oxidy starts next time."
            ));
        }
    }));
}

static HEARTBEAT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The main loop calls this once per step.
pub fn beat() {
    HEARTBEAT.fetch_add(1, Ordering::Relaxed);
}

/// Ends the process when the terminal is gone and the main loop has stopped answering, which
/// can still happen if the hangup lands while crossterm is reading. The main loop normally
/// notices on its own and saves everything first; this only stops a process that would
/// otherwise spin for ever. Unsaved text is then as old as the last copy in the journal.
pub fn start_terminal_watchdog(gone: fn() -> bool) {
    let _ = std::thread::Builder::new().name("terminal-watchdog".into()).spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if !gone() {
            continue;
        }
        let seen = HEARTBEAT.load(Ordering::Relaxed);
        std::thread::sleep(std::time::Duration::from_secs(4));
        if gone() && HEARTBEAT.load(Ordering::Relaxed) == seen {
            log_crash("the terminal went away while the editor was reading from it; ending the process");
            std::process::exit(129);
        }
    });
}
