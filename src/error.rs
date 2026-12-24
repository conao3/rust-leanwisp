use std::path::PathBuf;
use std::time::Duration;

/// Why a source could not be formatted. The input is never changed on an error.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The line width is outside the supported range.
    InvalidWidth(usize),
    /// No syntax adapter was found.
    AdapterNotFound,
    /// `LEANWISP_SYNTAX` names an executable that does not exist.
    AdapterMissing(PathBuf),
    /// The project pins a Lean version other than the supported one.
    Toolchain { file: PathBuf, pinned: String },
    /// The syntax adapter could not be started.
    Start(std::io::Error),
    /// The syntax adapter gave no response within the time limit.
    Timeout(Duration),
    /// The syntax adapter stopped or sent an invalid response.
    Protocol(String),
    /// Lean rejected the source: invalid syntax or a missing import.
    Source(String),
    /// The formatted text failed validation and no fallback applies.
    Validation(String),
}

/// The Lean toolchain this version of leanwisp supports.
pub fn supported_toolchain() -> &'static str {
    include_str!("../lean-toolchain").trim()
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::InvalidWidth(_) => write!(
                f,
                "line width must be between {} and {}",
                crate::policy::min_width(),
                crate::policy::max_width()
            ),
            Error::AdapterNotFound => write!(
                f,
                "Lean syntax adapter not found: put `leanwisp-syntax` on PATH or in ../libexec next to the leanwisp executable, or build it with `lake -d native build` and set LEANWISP_SYNTAX to `native/.lake/build/bin/leanwisp-syntax`, or install leanwisp with Nix"
            ),
            Error::AdapterMissing(path) => {
                write!(f, "LEANWISP_SYNTAX: no executable file {}", path.display())
            }
            Error::Toolchain { file, pinned } => write!(
                f,
                "{}: the project uses {pinned}, but this leanwisp supports {}; set LEAN_SYSROOT to a matching toolchain to skip this check",
                file.display(),
                supported_toolchain()
            ),
            Error::Start(error) => write!(f, "cannot start Lean parser: {error}"),
            Error::Timeout(limit) => write!(
                f,
                "Lean parser gave no response within {} s; raise --timeout or `timeout` in leanwisp.toml",
                limit.as_secs_f64()
            ),
            Error::Protocol(message) | Error::Source(message) => f.write_str(message),
            Error::Validation(reason) => write!(f, "{reason}; input unchanged"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Start(error) => Some(error),
            _ => None,
        }
    }
}
