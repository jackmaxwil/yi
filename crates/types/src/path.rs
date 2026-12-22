//! The complete path a person is shown and the file URI a link opens it by.

use std::fmt;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// An absolute path as shown and linked: no environment lookup, no filesystem call.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AbsPath(String);

impl AbsPath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for AbsPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for AbsPath {
    fn from(path: String) -> Self {
        Self(path)
    }
}

impl From<AbsPath> for String {
    fn from(path: AbsPath) -> Self {
        path.0
    }
}

impl From<&str> for AbsPath {
    fn from(path: &str) -> Self {
        Self(path.to_owned())
    }
}

/// The complete path a person is shown, resolved by the worker that touched the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub path: AbsPath,
    /// Identity of the file the worker saw, when it could read it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<FileIdentity>,
}

/// The device and inode a file had when the worker resolved its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileIdentity {
    pub device: u64,
    pub inode: u64,
}

/// The absolute path shown for `raw`, with a relative `raw` joined to `cwd`. Lexical only:
/// `.` segments are dropped, and `..` is kept because only the OS can resolve it.
pub fn absolute(raw: &str, cwd: &str) -> AbsPath {
    let joined = match Path::new(raw).is_absolute() || cwd.is_empty() {
        true => PathBuf::from(raw),
        false => Path::new(cwd).join(raw),
    };
    let mut out = PathBuf::new();
    for component in joined.components() {
        if component != Component::CurDir {
            out.push(component.as_os_str());
        }
    }
    out.to_string_lossy().into_owned().into()
}

/// The `file://` URI an OSC 8 hyperlink opens `path` by, one rule for terminals and the app.
pub fn file_uri(path: &AbsPath) -> String {
    let mut uri = String::from("file://");
    for byte in path.as_str().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'.' | b'_' | b'-' | b'~' => {
                uri.push(char::from(byte));
            }
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relative_path_is_joined_to_the_working_folder() {
        assert_eq!(
            absolute("src/lib.rs", "/work/api").as_str(),
            "/work/api/src/lib.rs"
        );
        assert_eq!(
            absolute("./src/lib.rs", "/work/api").as_str(),
            "/work/api/src/lib.rs"
        );
    }

    #[test]
    fn parent_marks_are_left_for_the_os() {
        assert_eq!(
            absolute("../other/x.rs", "/work/api").as_str(),
            "/work/api/../other/x.rs"
        );
        assert_eq!(
            absolute("/work/a/../b/x.rs", "/elsewhere").as_str(),
            "/work/a/../b/x.rs"
        );
    }

    #[test]
    fn an_absolute_path_is_kept_whole() {
        assert_eq!(absolute("/etc/hosts", "/work/api").as_str(), "/etc/hosts");
    }

    #[test]
    fn a_file_uri_encodes_what_a_terminal_would_split() {
        assert_eq!(
            file_uri(&AbsPath::from("/work/a b/x.rs")),
            "file:///work/a%20b/x.rs"
        );
        assert_eq!(
            file_uri(&AbsPath::from("/work/api/x.rs")),
            "file:///work/api/x.rs"
        );
    }
}
