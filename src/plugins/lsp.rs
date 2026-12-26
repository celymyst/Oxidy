use serde::{Deserialize, Serialize};

/// A language server for some file types. An empty `command` switches the built-in server for
/// those types off.
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct LspConfig {
    pub extensions: Vec<String>,
    pub command: String,
    pub args: Vec<String>,
}
