//! The Lean process that parses sources and returns formatting documents.

use crate::error::Error;
use crate::fallback::Keep;
use crate::process;
use crate::render::attach_block_introducers;
use serde::Deserialize;
use serde_json::Value;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
pub(crate) struct Parsed {
    pub(crate) trees: Vec<String>,
    pub(crate) document: Value,
    pub(crate) trivia: Vec<String>,
    pub(crate) tokens: Vec<[usize; 2]>,
    pub(crate) blocks: Vec<[usize; 2]>,
    pub(crate) commands: Vec<[usize; 2]>,
    pub(crate) kept: Vec<(usize, usize, String)>,
    pub(crate) lines: Vec<usize>,
}

const EXECUTABLE: &str = "leanwisp-syntax";

/// The syntax adapter to run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyntaxAdapter {
    /// A compiled `leanwisp-syntax`.
    Executable(PathBuf),
    /// The Lean source of the adapter, run with `lean --run`.
    Source(PathBuf),
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

/// The places where the adapter is looked for.
pub(crate) struct Search {
    pub(crate) configured: Option<PathBuf>,
    pub(crate) path: Vec<PathBuf>,
    pub(crate) executable: Option<PathBuf>,
    pub(crate) source: Option<PathBuf>,
}

impl Search {
    fn from_env() -> Search {
        Search {
            configured: std::env::var_os("LEANWISP_SYNTAX").map(PathBuf::from),
            path: std::env::var_os("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default(),
            executable: std::env::current_exe()
                .and_then(|path| path.canonicalize())
                .ok(),
            // Only debug builds know the checkout they were built from.
            #[cfg(debug_assertions)]
            source: Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("native/Format.lean")),
            #[cfg(not(debug_assertions))]
            source: None,
        }
    }

    fn on_path(&self, name: &Path) -> Option<PathBuf> {
        // A relative entry would run a file of the directory being formatted.
        self.path
            .iter()
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(name))
            .find(|path| is_executable(path))
    }

    pub(crate) fn locate(&self) -> Result<SyntaxAdapter, Error> {
        if let Some(name) = self
            .configured
            .as_deref()
            .filter(|name| !name.as_os_str().is_empty())
        {
            // The process runs in the Lake project, so the path must be absolute.
            let bare = name.components().count() == 1 && !name.is_absolute();
            let path = if bare {
                self.on_path(name)
            } else {
                std::path::absolute(name)
                    .ok()
                    .filter(|path| is_executable(path))
            };
            return path
                .map(SyntaxAdapter::Executable)
                .ok_or_else(|| Error::AdapterMissing(name.to_owned()));
        }
        let bundled = || {
            let bin = self.executable.as_deref()?.parent()?;
            let path = bin.parent()?.join("libexec").join(EXECUTABLE);
            is_executable(&path).then_some(path)
        };
        if let Some(path) = self.on_path(Path::new(EXECUTABLE)).or_else(bundled) {
            return Ok(SyntaxAdapter::Executable(path));
        }
        self.source
            .as_ref()
            .filter(|path| path.is_file())
            .map(|path| SyntaxAdapter::Source(path.clone()))
            .ok_or(Error::AdapterNotFound)
    }
}

impl SyntaxAdapter {
    /// Find the adapter: `LEANWISP_SYNTAX`, then `leanwisp-syntax` on `PATH`, then
    /// `../libexec/leanwisp-syntax` next to the running executable. Debug builds
    /// fall back to the adapter source of their checkout.
    pub fn locate() -> Result<SyntaxAdapter, Error> {
        Search::from_env().locate()
    }

    /// The file that is run.
    pub fn path(&self) -> &Path {
        match self {
            SyntaxAdapter::Executable(path) | SyntaxAdapter::Source(path) => path,
        }
    }

    fn command(&self, project: Option<&Path>) -> Command {
        let (program, args): (&Path, &[&std::ffi::OsStr]) = match self {
            SyntaxAdapter::Executable(path) => (path, &[]),
            SyntaxAdapter::Source(path) => {
                (Path::new("lean"), &["--run".as_ref(), path.as_os_str()])
            }
        };
        match project {
            Some(dir) => {
                let mut lake = Command::new("lake");
                lake.arg("env").arg(program).args(args).current_dir(dir);
                lake
            }
            None => {
                let mut command = Command::new(program);
                command.args(args);
                command
            }
        }
    }
}

pub(crate) struct Adapter {
    pub(crate) session: u64,
    pub(crate) synchronized: bool,
    pub(crate) debug: bool,
    pub(crate) timeout: Duration,
    pub(crate) child: std::process::Child,
    pub(crate) stdin: std::process::ChildStdin,
    pub(crate) stdout: std::io::BufReader<std::process::ChildStdout>,
}

impl Adapter {
    pub(crate) fn start(syntax: &SyntaxAdapter, project: Option<&Path>) -> Result<Adapter, Error> {
        let mut command = syntax.command(project);
        process::isolate(&mut command);
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Lake and Lean write startup errors to stderr, not the JSON stream.
            .stderr(Stdio::inherit());
        Adapter::spawn(&mut command)
    }

    pub(crate) fn spawn(command: &mut Command) -> Result<Adapter, Error> {
        let mut child = command.spawn().map_err(Error::Start)?;
        let pipe = |name: &str| Error::Protocol(format!("missing parser {name}"));
        let stdin = child.stdin.take().ok_or_else(|| pipe("stdin"))?;
        let stdout = child.stdout.take().ok_or_else(|| pipe("stdout"))?;
        Ok(Adapter {
            session: 0,
            synchronized: true,
            debug: false,
            timeout: Duration::MAX,
            child,
            stdin,
            stdout: std::io::BufReader::new(stdout),
        })
    }

    pub(crate) fn trace(&self, message: impl FnOnce() -> String) {
        if self.debug {
            eprintln!("leanwisp: {}", message());
        }
    }

    fn exchange(&mut self, request: &Value) -> Result<String, Error> {
        writeln!(self.stdin, "{request}")
            .and_then(|()| self.stdin.flush())
            .map_err(|e| Error::Protocol(format!("Lean parser stopped: {e}")))?;
        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| Error::Protocol(e.to_string()))?;
        if read == 0 {
            return Err(Error::Protocol("Lean parser exited".into()));
        }
        Ok(line)
    }

    pub(crate) fn parse(
        &mut self,
        source: &str,
        keep: &Keep,
        document: bool,
    ) -> Result<Parsed, Error> {
        let started = std::time::Instant::now();
        let request = serde_json::json!({
            "source": source,
            "verbatim": keep.verbatim,
            "lines": keep.lines,
            "document": document,
            "session": self.session,
        });
        self.synchronized = false;
        let (child, limit) = (self.child.id(), self.timeout);
        let (line, expired) = process::within(child, limit, || self.exchange(&request));
        if expired {
            return Err(Error::Timeout(limit));
        }
        let line = line?;
        let complete_line = line.ends_with('\n');
        let invalid =
            |detail: String| Error::Protocol(format!("invalid parser response: {detail}"));
        let mut de = serde_json::Deserializer::from_str(&line);
        de.disable_recursion_limit();
        let response = Value::deserialize(&mut de).map_err(|e| invalid(e.to_string()))?;
        de.end().map_err(|e| invalid(e.to_string()))?;
        if let Some(error) = response.get("Error").and_then(Value::as_str) {
            self.synchronized = complete_line;
            return Err(Error::Source(error.to_owned()));
        }
        let mut parsed: Parsed =
            serde_json::from_value(response).map_err(|e| invalid(e.to_string()))?;
        for (name, ranges) in [("token", &parsed.tokens), ("command", &parsed.commands)] {
            if !valid_ranges(source.len(), ranges)
                || ranges
                    .iter()
                    .flatten()
                    .any(|&offset| !source.is_char_boundary(offset))
            {
                return Err(Error::Protocol(format!(
                    "unsupported overlapping or invalid syntax {name} ranges"
                )));
            }
        }
        if parsed
            .kept
            .iter()
            .any(|(_, start, _)| !source.is_char_boundary(*start))
        {
            return Err(invalid("invalid kept command offset".into()));
        }
        self.synchronized = complete_line;
        attach_block_introducers(&mut parsed.document);
        self.trace(|| format!("parsed {} bytes in {:.2?}", source.len(), started.elapsed()));
        Ok(parsed)
    }
}

pub(crate) fn valid_ranges(length: usize, ranges: &[[usize; 2]]) -> bool {
    let mut end = 0;
    for [start, stop] in ranges {
        if *start < end || *stop < *start || *stop > length {
            return false;
        }
        end = *stop;
    }
    true
}

impl Drop for Adapter {
    fn drop(&mut self) {
        process::kill(self.child.id());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) const POOL_CAPACITY: usize = 4;

/// Idle adapter processes, one per project, least recently used first.
#[derive(Default)]
pub(crate) struct Pool {
    pub(crate) adapters: Vec<(Option<PathBuf>, Adapter)>,
    session: u64,
}

impl Pool {
    pub(crate) fn take(
        &mut self,
        syntax: &SyntaxAdapter,
        project: Option<&Path>,
    ) -> Result<Adapter, Error> {
        self.session += 1;
        let found = self
            .adapters
            .iter()
            .position(|(key, _)| key.as_deref() == project);
        let mut adapter = match found {
            Some(i) => self.adapters.remove(i).1,
            None => Adapter::start(syntax, project)?,
        };
        adapter.session = self.session;
        Ok(adapter)
    }

    pub(crate) fn put(&mut self, project: Option<&Path>, mut adapter: Adapter) {
        // The check does not reap the child: dropping the adapter kills its process group.
        if adapter.synchronized && matches!(process::exited(&mut adapter.child, false), Ok(false)) {
            if let Some(existing) = self
                .adapters
                .iter()
                .position(|(key, _)| key.as_deref() == project)
            {
                self.adapters.remove(existing);
            }
            self.adapters
                .push((project.map(ToOwned::to_owned), adapter));
            if self.adapters.len() > POOL_CAPACITY {
                self.adapters.remove(0);
            }
        }
    }
}
