//! Language server client.
//!
//! One process runs per server command and serves every file of its
//! language. The hub sends the text of open files, asks for answers and
//! hands back events. It does not know about the editor: positions stay in
//! the server's terms (line, UTF-16 column) and the app converts them.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};

use serde_json::{json, Value};

use crate::plugins::lsp::LspConfig;

/// A position as the server counts it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: usize,
    /// UTF-16 units from the start of the line.
    pub col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Range {
    pub start: Pos,
    pub end: Pos,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range,
    pub new_text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<TextEdit>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawDiag {
    pub range: Range,
    /// 1 error, 2 warning, 3 information, 4 hint
    pub severity: u8,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub path: PathBuf,
    pub pos: Pos,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub label: String,
    pub detail: String,
    pub kind: u8,
    /// What replaces the word before the cursor.
    pub insert: String,
    pub filter: String,
    pub sort: String,
    /// An edit that replaces a different range than the word, when the server gave one.
    pub edit: Option<TextEdit>,
    /// `insert` is a snippet, with placeholders.
    pub snippet: bool,
    /// Edits elsewhere that go with the item: an import, or the receiver of a postfix completion.
    pub extra: Vec<TextEdit>,
}

/// A command the server runs itself, through `workspace/executeCommand`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerCommand {
    pub command: String,
    pub arguments: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub title: String,
    pub edits: Vec<FileEdit>,
    /// Run after the edits, when there are any.
    pub command: Option<ServerCommand>,
}

#[derive(Debug)]
pub enum Event {
    Diagnostics { path: PathBuf, items: Vec<RawDiag> },
    Semantic { path: PathBuf, data: Vec<i32>, types: Vec<String> },
    /// The server dropped a semantic token request, usually because the text changed meanwhile.
    SemanticFailed(PathBuf),
    Hover(Option<String>),
    Definition(Vec<Place>),
    Completion { path: PathBuf, items: Vec<Item> },
    Format { path: PathBuf, edits: Vec<TextEdit> },
    /// The server answered a format request with an error.
    FormatFailed { path: PathBuf, reason: String },
    Rename(Vec<FileEdit>),
    Actions(Vec<Action>),
    /// The server asks for edits, usually while it runs a command.
    ApplyEdit { label: String, files: Vec<FileEdit> },
    /// A command that was sent with `execute_command` finished.
    CommandDone(String),
    /// What the servers are busy with, for the status line. Empty when they are idle.
    Progress(String),
    /// A server finished starting.
    Ready(String),
    /// Something to show to the user as an error.
    Error(String),
}

enum Pending {
    Init(String),
    Semantic(PathBuf),
    Hover,
    Definition,
    Completion(PathBuf),
    Format(PathBuf),
    Rename,
    Actions,
    Command(String),
}

struct Server {
    name: String,
    child: Child,
    to_server: Sender<String>,
    from_server: Receiver<Value>,
    ready: bool,
    caps: Value,
    /// Messages that wait for the handshake to finish.
    queue: Vec<String>,
    root: PathBuf,
}

struct Busy {
    title: String,
    message: String,
    percent: Option<u64>,
    /// Newer work is shown first.
    order: u64,
}

struct DocInfo {
    server: String,
    version: i64,
    language: String,
}

#[derive(Default)]
pub struct Hub {
    servers: HashMap<String, Server>,
    failed: HashSet<String>,
    docs: HashMap<PathBuf, DocInfo>,
    /// The problems each file has, as the server sent them, for code action requests.
    raw_diags: HashMap<PathBuf, Vec<Value>>,
    /// Work the servers report: (server, token) to what it is and when it started.
    busy: HashMap<(String, String), Busy>,
    busy_text: String,
    next_id: u64,
    pending: HashMap<u64, Pending>,
    events: VecDeque<Event>,
}

/// Servers that start without any configuration when their program is installed.
const DEFAULTS: &[(&str, &str, &[&str], &str)] = &[
    ("rs", "rust-analyzer", &[], "rust"),
    ("py", "pyright-langserver", &["--stdio"], "python"),
    ("ts", "typescript-language-server", &["--stdio"], "typescript"),
    ("tsx", "typescript-language-server", &["--stdio"], "typescriptreact"),
    ("js", "typescript-language-server", &["--stdio"], "javascript"),
    ("jsx", "typescript-language-server", &["--stdio"], "javascriptreact"),
    ("go", "gopls", &[], "go"),
    ("c", "clangd", &[], "c"),
    ("h", "clangd", &[], "c"),
    ("cpp", "clangd", &[], "cpp"),
    ("cc", "clangd", &[], "cpp"),
    ("hpp", "clangd", &[], "cpp"),
    ("swift", "sourcekit-lsp", &[], "swift"),
];

fn language_id(ext: &str) -> String {
    match ext {
        "rs" => "rust",
        "py" => "python",
        "ts" => "typescript",
        "tsx" => "typescriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "jsx" => "javascriptreact",
        "go" => "go",
        "c" | "h" => "c",
        "cpp" | "cc" | "cxx" | "hpp" => "cpp",
        "swift" => "swift",
        "json" => "json",
        "toml" => "toml",
        "lua" => "lua",
        other => other,
    }
    .to_string()
}

/// The server that handles files with this extension: its command, arguments
/// and a key that is the same for every extension that shares the process.
pub fn server_for(ext: &str, configured: &HashMap<String, LspConfig>) -> Option<(String, Vec<String>)> {
    if let Some(c) = configured
        .get(ext)
        .or_else(|| configured.values().find(|c| c.extensions.iter().any(|e| e == ext)))
    {
        if c.command.is_empty() {
            return None;
        }
        return Some((c.command.clone(), c.args.clone()));
    }
    DEFAULTS
        .iter()
        .find(|(e, ..)| *e == ext)
        .map(|(_, cmd, args, _)| (cmd.to_string(), args.iter().map(|a| a.to_string()).collect()))
}

pub fn uri_of(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(v) = hex {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    Some(PathBuf::from(String::from_utf8_lossy(&out).to_string()))
}

/// With `OXIDY_LSP_LOG=/some/file` set, every message to and from a server is appended there.
fn trace(direction: &str, text: &str) {
    use std::sync::{Mutex, OnceLock};
    static LOG: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    let log = LOG.get_or_init(|| {
        let path = std::env::var_os("OXIDY_LSP_LOG")?;
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(Mutex::new)
    });
    if let Some(f) = log {
        if let Ok(mut f) = f.lock() {
            let short: String = text.chars().take(400).collect();
            let _ = writeln!(f, "{direction} {short}");
        }
    }
}

fn frame(value: &Value) -> String {
    let body = value.to_string();
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body)
}

fn parse_pos(v: &Value) -> Pos {
    Pos {
        line: v["line"].as_u64().unwrap_or(0) as usize,
        col: v["character"].as_u64().unwrap_or(0) as usize,
    }
}

fn parse_range(v: &Value) -> Range {
    Range { start: parse_pos(&v["start"]), end: parse_pos(&v["end"]) }
}

fn parse_edits(v: &Value) -> Vec<TextEdit> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| {
                    Some(TextEdit {
                        range: parse_range(e.get("range")?),
                        new_text: e["newText"].as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_workspace_edit(v: &Value) -> Vec<FileEdit> {
    let mut out: Vec<FileEdit> = Vec::new();
    if let Some(changes) = v["changes"].as_object() {
        for (uri, edits) in changes {
            if let Some(path) = path_of(uri) {
                out.push(FileEdit { path, edits: parse_edits(edits) });
            }
        }
    }
    if let Some(docs) = v["documentChanges"].as_array() {
        for d in docs {
            // create, rename and delete operations have a "kind"; only text edits are handled
            if d.get("kind").is_some() {
                continue;
            }
            if let Some(path) = d["textDocument"]["uri"].as_str().and_then(path_of) {
                out.push(FileEdit { path, edits: parse_edits(&d["edits"]) });
            }
        }
    }
    out
}

/// The command of a code action, which is either a `Command` itself or the `command` field of a `CodeAction`.
fn parse_command(v: &Value) -> Option<ServerCommand> {
    match &v["command"] {
        Value::String(c) => Some(ServerCommand { command: c.clone(), arguments: v["arguments"].as_array().cloned().unwrap_or_default() }),
        Value::Object(o) => Some(ServerCommand {
            command: o.get("command")?.as_str()?.to_string(),
            arguments: o.get("arguments").and_then(|a| a.as_array()).cloned().unwrap_or_default(),
        }),
        _ => None,
    }
}

fn parse_place(v: &Value) -> Option<Place> {
    // Location has "uri" and "range"; LocationLink has "targetUri" and "targetSelectionRange"
    let (uri, range) = match v.get("targetUri") {
        Some(u) => (u.as_str()?, v.get("targetSelectionRange").or_else(|| v.get("targetRange"))?),
        None => (v["uri"].as_str()?, v.get("range")?),
    };
    Some(Place { path: path_of(uri)?, pos: parse_range(range).start })
}

/// Plain text of a hover answer, which can be a string, a marked string or markup content.
fn hover_text(v: &Value) -> String {
    fn one(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => o.get("value").and_then(|x| x.as_str()).unwrap_or("").to_string(),
            _ => String::new(),
        }
    }
    let raw = match v {
        Value::Array(a) => a.iter().map(one).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n"),
        other => one(other),
    };
    // keep the code, drop the fence lines of markdown
    raw.lines()
        .filter(|l| !l.trim_start().starts_with("```"))
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

impl Hub {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.docs.contains_key(path)
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn send(&mut self, server: &str, value: Value) {
        let Some(s) = self.servers.get_mut(server) else { return };
        let text = frame(&value);
        if s.ready || value["method"] == "initialize" {
            let _ = s.to_server.send(text);
        } else {
            s.queue.push(text);
        }
    }

    fn start(&mut self, key: &str, command: &str, args: &[String], root: &Path) -> bool {
        if self.servers.contains_key(key) {
            return true;
        }
        if self.failed.contains(key) {
            return false;
        }
        let child = Command::new(command)
            .args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match child {
            Ok(c) => c,
            Err(_) => {
                self.failed.insert(key.to_string());
                return false;
            }
        };
        let mut stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();

        let (to_server, rx_out): (Sender<String>, Receiver<String>) = mpsc::channel();
        let (tx_in, from_server): (Sender<Value>, Receiver<Value>) = mpsc::channel();

        std::thread::spawn(move || {
            while let Ok(text) = rx_out.recv() {
                trace("->", &text);
                if stdin.write_all(text.as_bytes()).is_err() || stdin.flush().is_err() {
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut len = None;
                loop {
                    let mut line = String::new();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {}
                    }
                    let line = line.trim();
                    if line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.strip_prefix("Content-Length:") {
                        len = v.trim().parse::<usize>().ok();
                    }
                }
                let Some(len) = len else { continue };
                let mut body = vec![0u8; len];
                if reader.read_exact(&mut body).is_err() {
                    return;
                }
                if let Ok(v) = serde_json::from_slice::<Value>(&body) {
                    trace("<-", &String::from_utf8_lossy(&body));
                    if tx_in.send(v).is_err() {
                        return;
                    }
                }
            }
        });

        self.servers.insert(
            key.to_string(),
            Server {
                name: command.to_string(),
                child,
                to_server,
                from_server,
                ready: false,
                caps: Value::Null,
                queue: Vec::new(),
                root: root.to_path_buf(),
            },
        );

        let id = self.id();
        self.pending.insert(id, Pending::Init(key.to_string()));
        let uri = uri_of(root);
        let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.send(
            key,
            json!({
                "jsonrpc": "2.0", "id": id, "method": "initialize",
                "params": {
                    "processId": std::process::id(),
                    "clientInfo": {"name": "oxidy"},
                    "rootUri": uri,
                    "workspaceFolders": [{"uri": uri, "name": name}],
                    "capabilities": {
                        "general": {"positionEncodings": ["utf-16"]},
                        "workspace": {"workspaceFolders": true, "configuration": false, "applyEdit": true, "executeCommand": {}},
                        "window": {"workDoneProgress": true},
                        "textDocument": {
                            "synchronization": {"didSave": true},
                            "publishDiagnostics": {"relatedInformation": false},
                            "hover": {"contentFormat": ["plaintext", "markdown"]},
                            "definition": {"linkSupport": true},
                            "completion": {"completionItem": {"snippetSupport": true, "documentationFormat": ["plaintext"]}},
                            "rename": {"prepareSupport": false},
                            "formatting": {},
                            "codeAction": {"codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                                "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source"
                            ]}}},
                            "semanticTokens": {
                                "requests": {"full": true},
                                "tokenTypes": [
                                    "namespace", "type", "class", "enum", "interface", "struct", "typeParameter",
                                    "parameter", "variable", "property", "enumMember", "event", "function", "method",
                                    "macro", "keyword", "modifier", "comment", "string", "number", "regexp", "operator",
                                    "decorator"
                                ],
                                "tokenModifiers": [],
                                "formats": ["relative"]
                            }
                        }
                    }
                }
            }),
        );
        true
    }

    /// Tells the server about an open file, starting the server if needed.
    /// Returns false when no server handles this kind of file.
    pub fn open(&mut self, path: &Path, text: &str, root: &Path, configured: &HashMap<String, LspConfig>) -> bool {
        if self.docs.contains_key(path) {
            return true;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return false };
        let Some((command, args)) = server_for(ext, configured) else { return false };
        let key = command.clone();
        let root = if path.starts_with(root) { root.to_path_buf() } else { path.parent().unwrap_or(root).to_path_buf() };
        if !self.start(&key, &command, &args, &root) {
            return false;
        }
        let language = language_id(ext);
        self.docs.insert(path.to_path_buf(), DocInfo { server: key.clone(), version: 1, language: language.clone() });
        self.send(
            &key,
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didOpen",
                "params": {"textDocument": {"uri": uri_of(path), "languageId": language, "version": 1, "text": text}}
            }),
        );
        true
    }

    /// Sends the whole new text of a file.
    pub fn change(&mut self, path: &Path, text: &str) {
        let Some(d) = self.docs.get_mut(path) else { return };
        d.version += 1;
        let (server, version) = (d.server.clone(), d.version);
        self.send(
            &server,
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": {"textDocument": {"uri": uri_of(path), "version": version}, "contentChanges": [{"text": text}]}
            }),
        );
    }

    pub fn saved(&mut self, path: &Path) {
        let Some(d) = self.docs.get(path) else { return };
        let server = d.server.clone();
        self.send(
            &server,
            json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {"textDocument": {"uri": uri_of(path)}}}),
        );
    }

    pub fn close(&mut self, path: &Path) {
        let Some(d) = self.docs.remove(path) else { return };
        self.send(
            &d.server,
            json!({"jsonrpc": "2.0", "method": "textDocument/didClose", "params": {"textDocument": {"uri": uri_of(path)}}}),
        );
    }

    fn request(&mut self, path: &Path, method: &str, params: Value, kind: Pending) -> bool {
        let Some(d) = self.docs.get(path) else { return false };
        let server = d.server.clone();
        let supported = self.servers.get(&server).map(|s| !s.ready || capability(&s.caps, method)).unwrap_or(false);
        if !supported {
            self.events.push_back(Event::Error(format!("{}: the language server does not support this", method_name(method))));
            return false;
        }
        let id = self.id();
        self.pending.insert(id, kind);
        self.send(&server, json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        true
    }

    fn at(path: &Path, pos: Pos) -> Value {
        json!({"textDocument": {"uri": uri_of(path)}, "position": {"line": pos.line, "character": pos.col}})
    }

    pub fn semantic_tokens(&mut self, path: &Path) {
        // colors are asked for on every change; a server without them is not an error to report
        let supported = self
            .docs
            .get(path)
            .and_then(|d| self.servers.get(&d.server))
            .map(|s| !s.ready || capability(&s.caps, "textDocument/semanticTokens/full"))
            .unwrap_or(false);
        if !supported {
            self.events.push_back(Event::SemanticFailed(path.to_path_buf()));
            return;
        }
        self.request(path, "textDocument/semanticTokens/full", json!({"textDocument": {"uri": uri_of(path)}}), Pending::Semantic(path.to_path_buf()));
    }

    pub fn hover(&mut self, path: &Path, pos: Pos) {
        self.request(path, "textDocument/hover", Self::at(path, pos), Pending::Hover);
    }

    pub fn definition(&mut self, path: &Path, pos: Pos) {
        self.request(path, "textDocument/definition", Self::at(path, pos), Pending::Definition);
    }

    pub fn completion(&mut self, path: &Path, pos: Pos) {
        self.request(path, "textDocument/completion", Self::at(path, pos), Pending::Completion(path.to_path_buf()));
    }

    pub fn format(&mut self, path: &Path, tab_size: usize, insert_spaces: bool) {
        self.request(
            path,
            "textDocument/formatting",
            json!({"textDocument": {"uri": uri_of(path)}, "options": {"tabSize": tab_size, "insertSpaces": insert_spaces}}),
            Pending::Format(path.to_path_buf()),
        );
    }

    /// True when the server of this file can be asked to format it, or has not finished starting
    /// and may be able to. Nothing is reported when it cannot.
    pub fn can_format(&self, path: &Path) -> bool {
        let Some(d) = self.docs.get(path) else { return false };
        self.servers.get(&d.server).is_some_and(|s| !s.ready || capability(&s.caps, "textDocument/formatting"))
    }

    pub fn rename(&mut self, path: &Path, pos: Pos, name: &str) {
        let mut params = Self::at(path, pos);
        params["newName"] = json!(name);
        self.request(path, "textDocument/rename", params, Pending::Rename);
    }

    /// Code actions at a range. Problems that touch the range go along, since some servers
    /// offer their fixes only for those.
    pub fn code_actions(&mut self, path: &Path, range: Range) {
        let near: Vec<Value> = self
            .raw_diags
            .get(path)
            .map(|all| {
                all.iter()
                    .filter(|d| {
                        let r = parse_range(&d["range"]);
                        r.start.line <= range.end.line && r.end.line >= range.start.line
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let r = json!({
            "start": {"line": range.start.line, "character": range.start.col},
            "end": {"line": range.end.line, "character": range.end.col}
        });
        self.request(
            path,
            "textDocument/codeAction",
            json!({"textDocument": {"uri": uri_of(path)}, "range": r, "context": {"diagnostics": near}}),
            Pending::Actions,
        );
    }

    /// Asks the server that serves `path` to run one of its commands.
    pub fn execute_command(&mut self, path: &Path, title: &str, command: &ServerCommand) {
        self.request(
            path,
            "workspace/executeCommand",
            json!({"command": command.command, "arguments": command.arguments}),
            Pending::Command(title.to_string()),
        );
    }

    /// Collects what the servers sent since the last call.
    pub fn poll(&mut self) -> Vec<Event> {
        let keys: Vec<String> = self.servers.keys().cloned().collect();
        for key in keys {
            loop {
                let msg = match self.servers.get(&key).map(|s| s.from_server.try_recv()) {
                    Some(Ok(m)) => m,
                    Some(Err(mpsc::TryRecvError::Empty)) | None => break,
                    Some(Err(mpsc::TryRecvError::Disconnected)) => {
                        let name = self.servers.remove(&key).map(|s| s.name).unwrap_or_default();
                        self.docs.retain(|_, d| d.server != key);
                        self.pending.retain(|_, p| !matches!(p, Pending::Init(k) if *k == key));
                        self.failed.insert(key.clone());
                        self.busy.retain(|(server, _), _| *server != key);
                        self.show_busy();
                        self.events.push_back(Event::Error(format!("{name} stopped")));
                        break;
                    }
                };
                self.handle(&key, msg);
            }
        }
        self.events.drain(..).collect()
    }

    fn handle(&mut self, key: &str, msg: Value) {
        let method = msg["method"].as_str().map(|s| s.to_string());
        let id = msg.get("id").filter(|v| !v.is_null()).cloned();

        match (method, id) {
            // the server asks the client for something: answer so it does not wait
            (Some(method), Some(id)) => {
                let result = match method.as_str() {
                    "workspace/configuration" => {
                        let n = msg["params"]["items"].as_array().map(|a| a.len()).unwrap_or(0);
                        Value::Array(vec![Value::Null; n])
                    }
                    "workspace/workspaceFolders" => {
                        let root = self.servers.get(key).map(|s| s.root.clone()).unwrap_or_default();
                        json!([{"uri": uri_of(&root), "name": ""}])
                    }
                    "workspace/applyEdit" => {
                        let files = parse_workspace_edit(&msg["params"]["edit"]);
                        if files.is_empty() {
                            json!({"applied": false, "failureReason": "nothing to change"})
                        } else {
                            let label = msg["params"]["label"].as_str().unwrap_or("").to_string();
                            self.events.push_back(Event::ApplyEdit { label, files });
                            json!({"applied": true})
                        }
                    }
                    _ => Value::Null,
                };
                self.send(key, json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            (Some(method), None) => match method.as_str() {
                "textDocument/publishDiagnostics" => {
                    let p = &msg["params"];
                    let Some(path) = p["uri"].as_str().and_then(path_of) else { return };
                    if let Some(all) = p["diagnostics"].as_array() {
                        self.raw_diags.insert(path.clone(), all.clone());
                    }
                    let items = p["diagnostics"]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|d| RawDiag {
                                    range: parse_range(&d["range"]),
                                    severity: d["severity"].as_u64().unwrap_or(1) as u8,
                                    message: d["message"].as_str().unwrap_or("").to_string(),
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    self.events.push_back(Event::Diagnostics { path, items });
                }
                "$/progress" => self.progress(key, &msg["params"]),
                "window/showMessage" if msg["params"]["type"].as_u64() == Some(1) => {
                    if let Some(m) = msg["params"]["message"].as_str() {
                        self.events.push_back(Event::Error(m.lines().next().unwrap_or("").to_string()));
                    }
                }
                _ => {}
            },
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { return };
                let Some(kind) = self.pending.remove(&id) else { return };
                if let Some(err) = msg.get("error") {
                    if let Pending::Semantic(p) = &kind {
                        self.events.push_back(Event::SemanticFailed(p.clone()));
                    }
                    let code = err["code"].as_i64().unwrap_or(0);
                    // content modified and cancelled requests are routine while typing
                    if code != -32801 && code != -32802 && code != -32800 {
                        let text = err["message"].as_str().unwrap_or("request failed");
                        self.events.push_back(Event::Error(text.lines().next().unwrap_or("").to_string()));
                    }
                    // after the error, so the host can add to what that shows
                    if let Pending::Format(p) = &kind {
                        let reason = err["message"].as_str().unwrap_or("request failed").lines().next().unwrap_or("").to_string();
                        self.events.push_back(Event::FormatFailed { path: p.clone(), reason });
                    }
                    if let Pending::Init(k) = kind {
                        self.servers.remove(&k);
                        self.failed.insert(k);
                    }
                    return;
                }
                self.answer(key, kind, &msg["result"]);
            }
            _ => {}
        }
    }

    /// `$/progress`: work a server reports, with a title, a message and a percentage.
    fn progress(&mut self, key: &str, params: &Value) {
        let token = match &params["token"] {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => return,
        };
        let v = &params["value"];
        let id = (key.to_string(), token);
        match v["kind"].as_str() {
            Some("begin") => {
                self.next_id += 1;
                let order = self.next_id;
                self.busy.insert(
                    id,
                    Busy {
                        title: v["title"].as_str().unwrap_or("").to_string(),
                        message: v["message"].as_str().unwrap_or("").to_string(),
                        percent: v["percentage"].as_u64(),
                        order,
                    },
                );
            }
            Some("report") => {
                if let Some(b) = self.busy.get_mut(&id) {
                    if let Some(m) = v["message"].as_str() {
                        b.message = m.to_string();
                    }
                    if let Some(p) = v["percentage"].as_u64() {
                        b.percent = Some(p);
                    }
                }
            }
            Some("end") => {
                self.busy.remove(&id);
            }
            _ => return,
        }
        self.show_busy();
    }

    /// Sends the line for the status bar when it differs from the last one.
    fn show_busy(&mut self) {
        let text = self
            .busy
            .values()
            .max_by_key(|b| b.order)
            .map(|b| {
                let mut t = b.title.clone();
                if !b.message.is_empty() {
                    t.push(' ');
                    t.push_str(&b.message);
                }
                if let Some(p) = b.percent {
                    t.push_str(&format!(" {p}%"));
                }
                t.trim().to_string()
            })
            .unwrap_or_default();
        if text != self.busy_text {
            self.busy_text = text.clone();
            self.events.push_back(Event::Progress(text));
        }
    }

    fn answer(&mut self, key: &str, kind: Pending, result: &Value) {
        match kind {
            Pending::Init(k) => {
                let queued = {
                    let Some(s) = self.servers.get_mut(&k) else { return };
                    s.caps = result["capabilities"].clone();
                    s.ready = true;
                    std::mem::take(&mut s.queue)
                };
                self.send(&k, json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
                if let Some(s) = self.servers.get(&k) {
                    for text in queued {
                        let _ = s.to_server.send(text);
                    }
                }
                let name = self.servers.get(&k).map(|s| s.name.clone()).unwrap_or_default();
                self.events.push_back(Event::Ready(name));
            }
            Pending::Semantic(path) => {
                let types: Vec<String> = self
                    .servers
                    .get(key)
                    .map(|s| &s.caps["semanticTokensProvider"]["legend"]["tokenTypes"])
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|t| t.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                let data = result["data"]
                    .as_array()
                    .map(|a| a.iter().filter_map(|n| n.as_i64().map(|n| n as i32)).collect())
                    .unwrap_or_default();
                self.events.push_back(Event::Semantic { path, data, types });
            }
            Pending::Hover => {
                let text = if result.is_null() { None } else { Some(hover_text(&result["contents"])).filter(|t| !t.is_empty()) };
                self.events.push_back(Event::Hover(text));
            }
            Pending::Definition => {
                let places: Vec<Place> = match result {
                    Value::Array(a) => a.iter().filter_map(parse_place).collect(),
                    Value::Object(_) => parse_place(result).into_iter().collect(),
                    _ => Vec::new(),
                };
                self.events.push_back(Event::Definition(places));
            }
            Pending::Completion(path) => {
                let list = if result.is_array() { result } else { &result["items"] };
                let mut items: Vec<Item> = list
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| {
                                let label = c["label"].as_str()?.to_string();
                                let edit = c.get("textEdit").and_then(|t| {
                                    // an InsertReplaceEdit has "insert" and "replace" ranges; the insert range ends at the cursor
                                    let range = t.get("range").or_else(|| t.get("insert"))?;
                                    Some(TextEdit { range: parse_range(range), new_text: t["newText"].as_str()?.to_string() })
                                });
                                let insert = edit
                                    .as_ref()
                                    .map(|e| e.new_text.clone())
                                    .or_else(|| c["insertText"].as_str().map(|s| s.to_string()))
                                    .unwrap_or_else(|| label.clone());
                                Some(Item {
                                    detail: c["detail"].as_str().unwrap_or("").to_string(),
                                    kind: c["kind"].as_u64().unwrap_or(0) as u8,
                                    filter: c["filterText"].as_str().unwrap_or(&label).to_string(),
                                    sort: c["sortText"].as_str().unwrap_or(&label).to_string(),
                                    label,
                                    insert,
                                    edit,
                                    snippet: c["insertTextFormat"].as_u64() == Some(2),
                                    extra: parse_edits(&c["additionalTextEdits"]),
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                items.sort_by(|a, b| a.sort.cmp(&b.sort));
                self.events.push_back(Event::Completion { path, items });
            }
            Pending::Format(path) => {
                self.events.push_back(Event::Format { path, edits: parse_edits(result) });
            }
            Pending::Rename => {
                self.events.push_back(Event::Rename(parse_workspace_edit(result)));
            }
            Pending::Actions => {
                let known: Option<Vec<String>> = self
                    .servers
                    .get(key)
                    .and_then(|s| s.caps["executeCommandProvider"]["commands"].as_array())
                    .map(|a| a.iter().filter_map(|c| c.as_str().map(|s| s.to_string())).collect());
                let actions = result
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|c| {
                                let edits = c.get("edit").map(parse_workspace_edit).unwrap_or_default();
                                // a command is the server's to run only when it says so; the others
                                // belong to an editor extension and fail when sent to the server
                                let command = parse_command(c).filter(|cmd| known.as_ref().is_some_and(|k| k.contains(&cmd.command)));
                                if edits.is_empty() && command.is_none() {
                                    return None;
                                }
                                Some(Action { title: c["title"].as_str()?.to_string(), edits, command })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                self.events.push_back(Event::Actions(actions));
            }
            Pending::Command(title) => self.events.push_back(Event::CommandDone(title)),
        }
    }

    /// Stops every server.
    pub fn shutdown(&mut self) {
        for (_, s) in self.servers.iter_mut() {
            let _ = s.to_server.send(frame(&json!({"jsonrpc": "2.0", "method": "exit"})));
            let _ = s.child.kill();
            let _ = s.child.wait();
        }
        self.servers.clear();
        self.docs.clear();
        self.raw_diags.clear();
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn method_name(method: &str) -> &str {
    method.rsplit('/').next().unwrap_or(method)
}

/// Whether the server announced support for a request.
fn capability(caps: &Value, method: &str) -> bool {
    let key = match method {
        "textDocument/hover" => "hoverProvider",
        "textDocument/definition" => "definitionProvider",
        "textDocument/completion" => "completionProvider",
        "textDocument/formatting" => "documentFormattingProvider",
        "textDocument/rename" => "renameProvider",
        "textDocument/codeAction" => "codeActionProvider",
        "textDocument/semanticTokens/full" => "semanticTokensProvider",
        "workspace/executeCommand" => "executeCommandProvider",
        _ => return true,
    };
    let v = &caps[key];
    !(v.is_null() || *v == Value::Bool(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_round_trip_with_spaces_and_unicode() {
        let p = PathBuf::from("/tmp/my project/src/ä.rs");
        let u = uri_of(&p);
        assert_eq!(u, "file:///tmp/my%20project/src/%C3%A4.rs");
        assert_eq!(path_of(&u), Some(p));
    }

    #[test]
    fn hover_text_drops_fences() {
        let v = json!({"kind": "markdown", "value": "```rust\nfn main()\n```\n\nEntry point."});
        assert_eq!(hover_text(&v), "fn main()\n\nEntry point.");
        let v = json!(["a", {"language": "rust", "value": "b"}]);
        assert_eq!(hover_text(&v), "a\n\nb");
    }

    #[test]
    fn workspace_edit_reads_both_shapes() {
        let a = json!({"changes": {"file:///a.rs": [{"range": {"start": {"line": 1, "character": 2}, "end": {"line": 1, "character": 4}}, "newText": "x"}]}});
        let e = parse_workspace_edit(&a);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].path, PathBuf::from("/a.rs"));
        assert_eq!(e[0].edits[0].range.start, Pos { line: 1, col: 2 });
        let b = json!({"documentChanges": [
            {"textDocument": {"uri": "file:///b.rs", "version": 1}, "edits": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "newText": "y"}]},
            {"kind": "rename", "oldUri": "file:///c", "newUri": "file:///d"}
        ]});
        let e = parse_workspace_edit(&b);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].path, PathBuf::from("/b.rs"));
    }

    #[test]
    fn place_reads_location_and_link() {
        let loc = json!({"uri": "file:///a.rs", "range": {"start": {"line": 3, "character": 1}, "end": {"line": 3, "character": 5}}});
        assert_eq!(parse_place(&loc), Some(Place { path: PathBuf::from("/a.rs"), pos: Pos { line: 3, col: 1 } }));
        let link = json!({"targetUri": "file:///b.rs", "targetRange": {"start": {"line": 0, "character": 0}, "end": {"line": 9, "character": 0}},
            "targetSelectionRange": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 8}}});
        assert_eq!(parse_place(&link), Some(Place { path: PathBuf::from("/b.rs"), pos: Pos { line: 2, col: 4 } }));
    }

    #[test]
    fn defaults_and_config_choose_a_server() {
        let none = HashMap::new();
        assert_eq!(server_for("rs", &none).unwrap().0, "rust-analyzer");
        assert!(server_for("zzz", &none).is_none());
        let mut cfg = HashMap::new();
        cfg.insert("rs".to_string(), LspConfig { extensions: vec![], command: "my-ra".into(), args: vec!["-v".into()] });
        assert_eq!(server_for("rs", &cfg).unwrap(), ("my-ra".to_string(), vec!["-v".to_string()]));
        // an empty command switches the server off
        cfg.insert("py".to_string(), LspConfig { extensions: vec![], command: String::new(), args: vec![] });
        assert!(server_for("py", &cfg).is_none());
    }

    // ----- against a fake server -----

    use std::time::{Duration, Instant};

    const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/fake_lsp.py");

    fn python_available() -> bool {
        Command::new("python3").arg("--version").output().is_ok()
    }

    fn setup(name: &str) -> (Hub, PathBuf, PathBuf, HashMap<String, LspConfig>) {
        let dir = std::env::temp_dir().join(format!("oxidy-hub-{}-{}", name, std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.zz");
        std::fs::write(&file, "fn x() {}\n").unwrap();
        let mut cfg = HashMap::new();
        cfg.insert("zz".to_string(), LspConfig { extensions: vec![], command: "python3".into(), args: vec![FAKE.into()] });
        (Hub::new(), dir, file, cfg)
    }

    /// Polls until `pick` finds an event it wants, for up to five seconds.
    fn wait_for<T>(hub: &mut Hub, mut pick: impl FnMut(&Event) -> Option<T>) -> T {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            for e in hub.poll() {
                if let Some(v) = pick(&e) {
                    return v;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no matching event in 5 seconds");
    }

    #[test]
    fn a_server_starts_and_reports_problems() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("diag");
        assert!(hub.open(&file, "fn x() {}\n", &dir, &cfg));
        let items = wait_for(&mut hub, |e| match e {
            Event::Diagnostics { path, items } if *path == file => Some(items.clone()),
            _ => None,
        });
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].severity, 1);
        assert_eq!(items[0].range.start, Pos { line: 0, col: 1 });
        assert_eq!(items[0].message, "boom\nsecond line");
    }

    #[test]
    fn requests_from_the_server_are_answered() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("req");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        // the fake sends a configuration request after didOpen and reports what it got back
        let msg = wait_for(&mut hub, |e| match e {
            Event::Error(m) if m.contains("configuration") => Some(m.clone()),
            _ => None,
        });
        assert_eq!(msg, "configuration answered");
    }

    #[test]
    fn hover_definition_and_tokens() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("hov");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        hub.hover(&file, Pos { line: 0, col: 0 });
        let text = wait_for(&mut hub, |e| if let Event::Hover(t) = e { Some(t.clone()) } else { None });
        assert_eq!(text.as_deref(), Some("fn thing()\nDoes a thing."));

        hub.definition(&file, Pos { line: 0, col: 0 });
        let places = wait_for(&mut hub, |e| if let Event::Definition(p) = e { Some(p.clone()) } else { None });
        assert_eq!(places, vec![Place { path: file.clone(), pos: Pos { line: 2, col: 4 } }]);

        hub.semantic_tokens(&file);
        let (data, types) = wait_for(&mut hub, |e| match e {
            Event::Semantic { data, types, .. } => Some((data.clone(), types.clone())),
            _ => None,
        });
        assert_eq!(data, vec![0, 0, 2, 0, 0]);
        assert_eq!(types, vec!["keyword", "function"]);
    }

    #[test]
    fn completion_items_come_sorted_with_insert_text() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("comp");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        hub.completion(&file, Pos { line: 0, col: 0 });
        let items = wait_for(&mut hub, |e| if let Event::Completion { items, .. } = e { Some(items.clone()) } else { None });
        let labels: Vec<_> = items.iter().map(|i| (i.label.as_str(), i.insert.as_str())).collect();
        assert_eq!(labels, vec![("alpha", "alpha_x"), ("beta", "beta"), ("snippet", "snip(${1:a}, ${2:b})"), ("pf", "wrap($0)")]);
        assert_eq!(items[1].detail, "fn()");
        assert!(!items[0].snippet && items[2].snippet);
        // the edit that goes with an item comes along
        assert!(items[0].extra.is_empty());
        assert_eq!(items[3].extra.len(), 1);
        assert_eq!(items[3].extra[0].range, Range { start: Pos { line: 0, col: 0 }, end: Pos { line: 0, col: 9 } });
    }

    #[test]
    fn format_rename_and_actions_return_edits() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("edit");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);

        hub.format(&file, 4, true);
        let edits = wait_for(&mut hub, |e| if let Event::Format { edits, .. } = e { Some(edits.clone()) } else { None });
        assert_eq!(edits[0].new_text, "FORMATTED");

        hub.rename(&file, Pos { line: 0, col: 0 }, "renamed");
        let files = wait_for(&mut hub, |e| if let Event::Rename(f) = e { Some(f.clone()) } else { None });
        assert_eq!(files[0].path, file);
        assert_eq!(files[0].edits[0].new_text, "renamed");

        hub.code_actions(&file, Range::default());
        let actions = wait_for(&mut hub, |e| if let Event::Actions(a) = e { Some(a.clone()) } else { None });
        // a command the server lists stays; one it does not list, and an action with neither
        // an edit nor a command, are left out
        let titles: Vec<_> = actions.iter().map(|a| a.title.as_str()).collect();
        assert_eq!(titles, vec!["Fix it", "Run a command"]);
        assert_eq!(actions[0].edits[0].edits[0].new_text, "// fixed\n");
        assert!(actions[0].command.is_none());
        let cmd = actions[1].command.as_ref().unwrap();
        assert_eq!(cmd.command, "do");
        assert_eq!(cmd.arguments, vec![json!(uri_of(&file))]);
        assert!(actions[1].edits.is_empty());
    }

    /// Everything that arrives until `done` says the events so far are enough.
    fn collect_until(hub: &mut Hub, done: impl Fn(&[Event]) -> bool) -> Vec<Event> {
        let end = Instant::now() + Duration::from_secs(5);
        let mut all = Vec::new();
        while Instant::now() < end {
            all.extend(hub.poll());
            if done(&all) {
                return all;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the expected events did not arrive in 5 seconds: {all:?}");
    }

    #[test]
    fn a_command_runs_on_the_server_and_the_edit_it_asks_for_comes_back() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("command");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        hub.code_actions(&file, Range::default());
        let actions = wait_for(&mut hub, |e| if let Event::Actions(a) = e { Some(a.clone()) } else { None });
        let run = &actions[1];
        hub.execute_command(&file, &run.title, run.command.as_ref().unwrap());
        let events = collect_until(&mut hub, |ev| {
            ev.iter().any(|e| matches!(e, Event::CommandDone(_))) && ev.iter().any(|e| matches!(e, Event::Error(m) if m.starts_with("edit ")))
        });
        let apply = events.iter().find_map(|e| if let Event::ApplyEdit { label, files } = e { Some((label.clone(), files.clone())) } else { None });
        let (label, files) = apply.expect("the server asked for an edit");
        assert_eq!(label, "Do it");
        assert_eq!(files[0].path, file);
        assert_eq!(files[0].edits[0].new_text, "// by command\n");
        // the server was told the edit was taken
        assert!(events.iter().any(|e| matches!(e, Event::Error(m) if m == "edit applied")));
        let done = events.iter().find_map(|e| if let Event::CommandDone(t) = e { Some(t.clone()) } else { None });
        assert_eq!(done.as_deref(), Some("Run a command"));
    }

    #[test]
    fn a_server_without_colors_is_not_an_error() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, _) = setup("notokens");
        let mut cfg = HashMap::new();
        cfg.insert("zz".to_string(), LspConfig { extensions: vec![], command: "python3".into(), args: vec![FAKE.into(), "--no-tokens".into()] });
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        wait_for(&mut hub, |e| matches!(e, Event::Ready(_)).then_some(()));
        hub.semantic_tokens(&file);
        let events = collect_until(&mut hub, |ev| ev.iter().any(|e| matches!(e, Event::SemanticFailed(_))));
        assert!(!events.iter().any(|e| matches!(e, Event::Error(m) if m.contains("does not support"))), "{events:?}");
    }

    #[test]
    fn progress_is_reported_and_clears_when_the_work_ends() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("progress");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        let events = collect_until(&mut hub, |ev| ev.iter().any(|e| matches!(e, Event::Progress(t) if t.is_empty())));
        let texts: Vec<String> = events.iter().filter_map(|e| if let Event::Progress(t) = e { Some(t.clone()) } else { None }).collect();
        assert_eq!(texts, vec!["Indexing 1/2 50%", "Indexing 2/2 100%", ""]);
    }

    #[test]
    fn a_missing_program_is_remembered_and_not_retried() {
        let (mut hub, dir, file, _) = setup("missing");
        let mut cfg = HashMap::new();
        cfg.insert("zz".to_string(), LspConfig { extensions: vec![], command: "no-such-language-server-xyz".into(), args: vec![] });
        assert!(!hub.open(&file, "x", &dir, &cfg));
        assert!(!hub.open(&file, "x", &dir, &cfg));
        assert!(!hub.is_open(&file));
    }

    #[test]
    fn a_request_before_the_handshake_waits_for_it() {
        if !python_available() {
            return;
        }
        let (mut hub, dir, file, cfg) = setup("early");
        hub.open(&file, "fn x() {}\n", &dir, &cfg);
        // sent at once, before the server has answered initialize
        hub.hover(&file, Pos { line: 0, col: 0 });
        let text = wait_for(&mut hub, |e| if let Event::Hover(t) = e { Some(t.clone()) } else { None });
        assert!(text.is_some());
    }
}
