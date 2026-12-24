use clap::{Parser, Subcommand, ValueEnum};
use leanwisp::internal::policy::{self, Entry, Location, Outcome, Status};
use leanwisp::internal::{cache, schedule};
use leanwisp::{Formatted, Formatter, Kept, KeptMode, SyntaxAdapter};
use serde::Deserialize;
use serde_json::json;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, ValueEnum)]
enum Output {
    Json,
    Text,
    Table,
}
#[derive(Parser)]
#[command(version, about = "Format Lean 4 source with parser-checked layout")]
struct Cli {
    #[arg(long, global = true, value_enum, default_value = "json")]
    output: Output,
    #[arg(long, global = true, overrides_with = "no_debug")]
    debug: bool,
    #[arg(long, global = true, overrides_with = "debug")]
    no_debug: bool,
    /// Cache directory (default: `leanwisp` in $XDG_CACHE_HOME or ~/.cache).
    #[arg(long, global = true)]
    cache_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    /// Format or check Lean sources.
    Source {
        #[command(subcommand)]
        command: Source,
    },
    /// Manage the cached results.
    Cache {
        #[command(subcommand)]
        command: Cache,
    },
}
#[derive(Subcommand)]
enum Source {
    /// Format one input, or every `.lean` file under --paths.
    FormatSource(FormatOptions),
    /// Report whether formatting would change the input (exit 254 if so).
    CheckSource(Options),
}
#[derive(Subcommand)]
enum Cache {
    /// Delete the cached results of every leanwisp version.
    Clear,
}
#[derive(clap::Args)]
#[group(required = true, multiple = false)]
struct Input {
    /// A UTF-8 Lean file.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Literal source text, or `file://PATH` (`file:///dev/stdin` reads stdin).
    #[arg(long)]
    source: Option<String>,
    /// Read stdin, like `--source file:///dev/stdin`.
    #[arg(long)]
    stdin: bool,
    /// Files and directories; directories are searched for `.lean` files.
    #[arg(long, num_args = 1..)]
    paths: Option<Vec<PathBuf>>,
}
#[derive(clap::Args)]
struct FormatOptions {
    #[command(flatten)]
    options: Options,
    /// Write changes back to --file or --paths.
    #[arg(long, overrides_with = "no_write")]
    write: bool,
    #[arg(long, overrides_with = "write")]
    no_write: bool,
}
#[derive(clap::Args)]
struct Options {
    #[command(flatten)]
    input: Input,
    /// Discover configuration and imports for stdin as if editing this filename.
    #[arg(long)]
    stdin_filename: Option<PathBuf>,
    /// Report a unified diff of the changes instead of the formatted text.
    #[arg(long, overrides_with = "no_diff")]
    diff: bool,
    #[arg(long, overrides_with = "diff")]
    no_diff: bool,
    /// Target line width in 20..=300 (default: `line-width` in leanwisp.toml, otherwise 100).
    #[arg(long)]
    line_width: Option<usize>,
    /// Lake project to load imports from (default: found upward from the input).
    #[arg(long)]
    project_dir: Option<PathBuf>,
    /// Seconds to wait for each response of the Lean parser, in 1..=3600
    /// (default: `timeout` in leanwisp.toml, otherwise 120).
    #[arg(long)]
    timeout: Option<usize>,
    /// Files formatted in parallel with --paths, clamped to 1..=64
    /// (default: `jobs` in leanwisp.toml, otherwise the number of CPUs).
    #[arg(long)]
    jobs: Option<usize>,
    /// With --paths, start no further file after one that makes the run fail.
    #[arg(long, overrides_with = "no_fail_fast")]
    fail_fast: bool,
    #[arg(long, overrides_with = "fail_fast")]
    no_fail_fast: bool,
    /// With --paths, report each finished file on stderr.
    #[arg(long, overrides_with = "no_progress")]
    progress: bool,
    #[arg(long, overrides_with = "progress")]
    no_progress: bool,
    /// Reuse results for unchanged inputs from the cache directory
    /// (default: `cache` in leanwisp.toml, otherwise on).
    #[arg(long, overrides_with = "no_cache")]
    cache: bool,
    #[arg(long, overrides_with = "cache")]
    no_cache: bool,
}

/// An error that ends the run, by the exit status it leads to.
enum Failure {
    /// Options that cannot be combined.
    Usage(String),
    Failed(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::Failed(message)
    }
}

/// What every input of a run shares.
struct Run {
    opts: Options,
    check: bool,
    write: bool,
    debug: bool,
    syntax: SyntaxAdapter,
    cache_root: Option<PathBuf>,
}

impl Run {
    fn formatter(&self) -> Formatter {
        Formatter::with_adapter(self.syntax.clone()).debug(self.debug)
    }
}

const CONFIG_FILE: &str = "leanwisp.toml";

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Config {
    line_width: Option<usize>,
    timeout: Option<usize>,
    jobs: Option<usize>,
    cache: Option<bool>,
    #[serde(default)]
    exclude: Vec<String>,
}

impl Config {
    /// Read the nearest `leanwisp.toml` at or above `start`, with its directory.
    fn find(start: &Path) -> Result<Option<(PathBuf, Config)>, String> {
        let Some(dir) = find_upward(start, &[CONFIG_FILE]) else {
            return Ok(None);
        };
        let path = dir.join(CONFIG_FILE);
        let config = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|text| toml::from_str::<Config>(&text).map_err(|e| e.to_string()))
            .and_then(|config| {
                config.line_width.map(validate_width).transpose()?;
                config.timeout.map(validate_timeout).transpose()?;
                config.excluded()?;
                Ok(config)
            })
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Some((dir, config)))
    }

    /// The components of each `exclude` path, relative to the configuration file.
    fn excluded(&self) -> Result<Vec<Vec<String>>, String> {
        self.exclude
            .iter()
            .map(|pattern| {
                let parts = components(Path::new(pattern)).filter(|parts| !parts.is_empty());
                parts.ok_or_else(|| {
                    format!("exclude: {pattern:?} is not a path below the configuration file")
                })
            })
            .collect()
    }
}

/// The components of a relative path without `..`.
fn components(path: &Path) -> Option<Vec<String>> {
    use std::path::Component;
    path.components()
        .filter(|part| !matches!(part, Component::CurDir))
        .map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

struct Report {
    path: Option<PathBuf>,
    changed: bool,
    source: String,
    diff: Option<String>,
    kept: Vec<Kept>,
    error: Option<String>,
}

fn find_upward(start: &Path, names: &[&str]) -> Option<PathBuf> {
    // An editor may supply a buffer name in a directory that does not exist yet.
    let start = std::path::absolute(start).ok()?;
    start
        .ancestors()
        .find(|p| names.iter().any(|n| p.join(n).is_file()))
        .and_then(|p| p.canonicalize().ok())
}

fn validate_width(width: usize) -> Result<usize, String> {
    if !policy::valid_width(width) {
        return Err(leanwisp::Error::InvalidWidth(width).to_string());
    }
    Ok(width)
}

fn validate_timeout(seconds: usize) -> Result<usize, String> {
    if !policy::valid_timeout(seconds) {
        return Err(format!(
            "timeout must be between {} and {} seconds",
            policy::min_timeout(),
            policy::max_timeout()
        ));
    }
    Ok(seconds)
}

fn parent_dir(path: Option<&Path>) -> &Path {
    path.and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn resolve_project(explicit: Option<&Path>, path: Option<&Path>) -> Option<PathBuf> {
    explicit
        .map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()))
        .or_else(|| find_upward(parent_dir(path), &["lakefile.toml", "lakefile.lean"]))
}

/// The value of a pair of flags such as `--cache` and `--no-cache`.
fn flag(on: bool, off: bool) -> Option<bool> {
    (on || off).then_some(on)
}

fn unified_diff(path: Option<&Path>, before: &str, after: &str) -> String {
    let name = path.map_or("<input>".into(), |p| p.display().to_string());
    similar::TextDiff::from_lines(before, after)
        .unified_diff()
        .header(&name, &name)
        .to_string()
}

const CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(serde::Serialize, Deserialize)]
struct CachedEntry {
    schema_version: u32,
    input_len: usize,
    input_sha256: String,
    output_sha256: String,
    formatted: Formatted,
}

fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, &word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(s0.wrapping_add(maj));
        }
        for (dst, add) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *dst = dst.wrapping_add(add);
        }
    }
    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

fn entry_output_digest(key: &Path, input_sha256: &str, formatted: &Formatted) -> String {
    let mut material = Vec::new();
    if let Some(name) = key.file_name() {
        material.extend_from_slice(name.as_encoded_bytes());
    }
    material.push(0);
    material.extend_from_slice(input_sha256.as_bytes());
    material.push(0);
    material.extend_from_slice(formatted.source.as_bytes());
    material.push(0);
    if let Ok(kept_bytes) = serde_json::to_vec(&formatted.kept) {
        material.extend_from_slice(&kept_bytes);
    }
    sha256_hex(&material)
}

fn format_text(
    run: &Run,
    source: &str,
    path: Option<&Path>,
    formatter: &mut Formatter,
) -> Result<Formatted, String> {
    let config = Config::find(parent_dir(path))?
        .map(|(_, config)| config)
        .unwrap_or_default();
    let options = leanwisp::Options {
        width: policy::line_width(run.opts.line_width, config.line_width),
        project: resolve_project(run.opts.project_dir.as_deref(), path),
        timeout: policy::timeout(run.opts.timeout, config.timeout),
    };
    options.validate().map_err(|e| e.to_string())?;
    let key = policy::cached(flag(run.opts.cache, run.opts.no_cache), config.cache)
        .then(|| cache_key(run, source, &options))
        .flatten();
    let input_sha256 = key.as_ref().map(|_| sha256_hex(source.as_bytes()));
    if let (Some(k), Some(expected_input)) = (&key, &input_sha256)
        && let Ok(bytes) = std::fs::read(k)
        && let Ok(cached) = serde_json::from_slice::<CachedEntry>(&bytes)
        && cached.schema_version == CACHE_SCHEMA_VERSION
        && cached.input_len == source.len()
        && &cached.input_sha256 == expected_input
        && cached.output_sha256 == entry_output_digest(k, expected_input, &cached.formatted)
    {
        return Ok(cached.formatted);
    }
    let formatted = formatter
        .format(source, &options)
        .map_err(|e| e.to_string())?;
    if let (Some(key), Some(input_sha256)) = (key, input_sha256) {
        store_cached(&key, source.len(), input_sha256, &formatted);
    }
    Ok(formatted)
}

fn create_private_cache_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700).create(dir)?;
        if let Some(root) = dir.parent()
            && root.file_name().is_some_and(|name| name == "leanwisp")
        {
            let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
        }
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Whether a name is one that leanwisp creates in its cache directory: a
/// `<version>+<build ID>` directory or a `<key>.json` file.
fn is_cache_entry(name: &str, directory: bool) -> bool {
    let hash = |text: &str| text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit());
    if directory {
        name.split_once('+').is_some_and(|(version, build)| {
            version.starts_with(|c: char| c.is_ascii_digit()) && hash(build)
        })
    } else {
        name.strip_suffix(".json").is_some_and(hash)
    }
}

/// Delete the entries of the cache directory except those of `active`, and
/// return the deleted paths. Other files are never touched.
fn clear_cache(root: &Path, active: Option<&str>) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut removed = Vec::new();
    let mut failure = None;
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if active == Some(name)
            || !(kind.is_dir() || kind.is_file())
            || !is_cache_entry(name, kind.is_dir())
        {
            continue;
        }
        let path = entry.path();
        let result = if kind.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        match result {
            Ok(()) => removed.push(path),
            // Another process may clear the same entry.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => failure = Some(e),
        }
    }
    removed.sort();
    failure.map_or(Ok(removed), Err)
}

fn open_private_new_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(file)
}

fn next_temp_ticket() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn store_cached(key: &Path, input_len: usize, input_sha256: String, formatted: &Formatted) {
    let Some(dir) = key.parent() else { return };
    let entry = CachedEntry {
        schema_version: CACHE_SCHEMA_VERSION,
        input_len,
        output_sha256: entry_output_digest(key, &input_sha256, formatted),
        input_sha256,
        formatted: formatted.clone(),
    };
    let Ok(data) = serde_json::to_vec(&entry) else {
        return;
    };
    if create_private_cache_dir(dir).is_err() {
        return;
    }
    if let Some(root) = dir.parent()
        && let Some(active) = dir.file_name().and_then(|n| n.to_str())
    {
        let _ = clear_cache(root, Some(active));
    }
    let ticket = next_temp_ticket();
    let temporary = key.with_extension(format!("tmp-{}-{ticket}", std::process::id()));
    if let Ok(mut file) = open_private_new_file(&temporary) {
        let written = file.write_all(&data).is_ok();
        drop(file);
        if !written || std::fs::rename(&temporary, key).is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }
}

fn lean_path(dir: &Path, timeout: std::time::Duration, debug: bool) -> Option<String> {
    static PATHS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, Option<String>>>,
    > = std::sync::OnceLock::new();
    let paths = PATHS.get_or_init(Default::default);
    if let Some(path) = paths.lock().ok()?.get(dir) {
        return path.clone();
    }
    let mut command = std::process::Command::new("lake");
    command
        .args(["env", "printenv", "LEAN_PATH"])
        .current_dir(dir);
    let trace = |message: String| {
        if debug {
            eprintln!("leanwisp: {message}");
        }
    };
    let path = match leanwisp::internal::output_within(&mut command, timeout) {
        Ok(Some(output)) if output.status.success() => {
            String::from_utf8(output.stdout).ok().map(|mut p| {
                if p.ends_with('\n') {
                    p.pop();
                    if p.ends_with('\r') {
                        p.pop();
                    }
                }
                p
            })
        }
        Ok(Some(output)) => {
            trace(format!(
                "lake env printenv LEAN_PATH in {} exited with {}",
                dir.display(),
                output.status
            ));
            None
        }
        Ok(None) => {
            trace(format!("lake env in {} timed out", dir.display()));
            None
        }
        Err(error) => {
            trace(format!("cannot run lake in {}: {error}", dir.display()));
            None
        }
    };
    if let Ok(mut guard) = paths.lock() {
        guard.insert(dir.to_owned(), path.clone());
    }
    path
}

fn cache_version() -> &'static str {
    concat!(env!("CARGO_PKG_VERSION"), "+", env!("LEANWISP_BUILD_ID"))
}

fn cache_root(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = explicit {
        return std::path::absolute(dir).ok();
    }
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".cache"))
        })
        .map(|base| base.join("leanwisp"))
}

fn cache_key(run: &Run, source: &str, options: &leanwisp::Options) -> Option<PathBuf> {
    let root = run.cache_root.as_deref()?;
    let project = options.project.as_deref();
    let search = match project {
        Some(dir) => lean_path(dir, options.timeout, run.debug)?,
        None => std::env::var("LEAN_PATH").unwrap_or_default(),
    };
    let cwd = project.map_or_else(
        || std::env::current_dir().ok(),
        |dir| dir.canonicalize().ok(),
    )?;
    let search: Vec<_> = std::env::split_paths(&search)
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| cwd.join(path))
        .collect();
    let mut imports = Vec::new();
    let header = leanwisp::internal::parse_header(source)?;
    let implicit_init = (!header.prelude).then_some("Init");
    for module in implicit_init
        .into_iter()
        .chain(header.imports.iter().map(|i| i.module.as_str()))
    {
        let root = module.split('.').next()?;
        let relative: PathBuf = module
            .split('.')
            .collect::<PathBuf>()
            .with_extension("olean");
        // Lean resolves the top-level module prefix first. It doesn't try the
        // next directory when a child of the first matching prefix is missing.
        let primary = search
            .iter()
            .find(|dir| dir.join(root).is_dir() || dir.join(root).with_extension("olean").exists())
            .map(|dir| dir.join(&relative));
        if let Some(primary) = &primary {
            for extension in ["olean", "olean.private", "olean.server", "ir", "ir.sig"] {
                let stamp = artifact_stamp(&primary.with_extension(extension)).ok()?;
                if extension == "olean" && stamp.is_none() {
                    return None;
                }
                imports.push((format!("{module}:{extension}"), stamp));
            }
        } else {
            imports.push((module.to_owned(), None));
        }
    }
    let stamp = artifact_stamp(run.syntax.path()).ok().flatten()?;
    let adapter = format!("{:?}", (stamp.path, stamp.size, stamp.modified));
    let hash = cache::key(cache_version(), &adapter, options.width, source, imports);
    Some(root.join(cache_version()).join(format!("{hash:016x}.json")))
}

fn artifact_stamp(path: &Path) -> std::io::Result<Option<cache::Stamp>> {
    let meta = match path.metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let resolved = path.canonicalize()?;
    let modified = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(std::io::Error::other)?;
    Ok(Some(cache::Stamp {
        path: resolved
            .to_str()
            .ok_or_else(|| std::io::Error::other("non-UTF-8 cache path"))?
            .to_owned(),
        size: meta.len(),
        modified,
    }))
}

fn normalized_path(path: &Path) -> PathBuf {
    // Strip trailing slashes, which otherwise make symlink_metadata follow a
    // symlink to a directory on Unix.
    path.file_name()
        .zip(path.parent())
        .map_or_else(|| path.to_owned(), |(name, parent)| parent.join(name))
}

fn input_metadata(path: &Path) -> Result<std::fs::Metadata, String> {
    let path = normalized_path(path);
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if meta.is_symlink() {
        return Err("refusing a symlink input".into());
    }
    Ok(meta)
}

fn read_regular_with_metadata(path: &Path) -> Result<(String, std::fs::Metadata), String> {
    let meta = input_metadata(path)?;
    if !meta.is_file() {
        return Err("expected a regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(normalized_path(path))
            .map_err(|e| e.to_string())?;
        let opened_meta = file.metadata().map_err(|e| e.to_string())?;
        if !opened_meta.is_file() {
            return Err("expected a regular file".into());
        }
        let mut text = String::new();
        file.read_to_string(&mut text).map_err(|e| e.to_string())?;
        Ok((text, opened_meta))
    }
    #[cfg(not(unix))]
    {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok((text, meta))
    }
}

fn read_regular(path: &Path) -> Result<String, String> {
    read_regular_with_metadata(path).map(|(text, _)| text)
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn same_file_identity(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file_identity(_a: &std::fs::Metadata, _b: &std::fs::Metadata) -> bool {
    true
}

fn atomic_write_regular(
    path: &Path,
    expected_source: &str,
    initial_meta: &std::fs::Metadata,
    contents: &str,
) -> Result<(), String> {
    let target = normalized_path(path);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temporary = parent.join(format!(
        ".leanwisp-tmp-{}-{}",
        std::process::id(),
        next_temp_ticket()
    ));
    let mut file = open_private_new_file(&temporary).map_err(|e| e.to_string())?;
    let mut guard = TempFileGuard::new(temporary.clone());
    file.write_all(contents.as_bytes())
        .map_err(|e| e.to_string())?;
    file.set_permissions(initial_meta.permissions())
        .map_err(|e| e.to_string())?;
    file.sync_all().map_err(|e| e.to_string())?;
    drop(file);
    let (current_source, current_meta) = read_regular_with_metadata(&target)?;
    if !same_file_identity(initial_meta, &current_meta) || current_source != expected_source {
        return Err("file changed during formatting".into());
    }
    std::fs::rename(&temporary, &target).map_err(|e| e.to_string())?;
    guard.disarm();
    Ok(())
}

fn format_file(run: &Run, path: &Path, formatter: &mut Formatter) -> Report {
    let mut report = Report {
        path: Some(path.to_owned()),
        changed: false,
        source: String::new(),
        diff: None,
        kept: Vec::new(),
        error: None,
    };
    let result = (|| {
        let (source, initial_meta) = read_regular_with_metadata(path)?;
        let formatted = format_text(run, &source, Some(path), formatter)?;
        report.changed = source != formatted.source;
        report.kept = formatted.kept;
        report.source = formatted.source;
        report.diff = run
            .opts
            .diff
            .then(|| unified_diff(Some(path), &source, &report.source));
        if policy::writes(run.write, report.changed) {
            atomic_write_regular(path, &source, &initial_meta, &report.source)?;
        }
        Ok(())
    })();
    report.error = result.err();
    report
}

/// The `exclude` paths that apply in a directory.
#[derive(Clone, Default)]
struct Excludes {
    root: PathBuf,
    patterns: Vec<Vec<String>>,
}

impl Excludes {
    fn find(dir: &Path) -> Result<Excludes, String> {
        Ok(match Config::find(dir)? {
            Some((root, config)) => Excludes {
                root,
                patterns: config.excluded()?,
            },
            None => Excludes::default(),
        })
    }

    fn contains(&self, path: &Path) -> bool {
        !self.patterns.is_empty()
            && path
                .strip_prefix(&self.root)
                .ok()
                .and_then(components)
                .is_some_and(|path| policy::excluded(&self.patterns, &path))
    }
}

fn lean_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    // `real` is the canonical path of `dir`, which the `exclude` paths refer to.
    fn walk(
        dir: &Path,
        real: &Path,
        excludes: &Excludes,
        out: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            let real = real.join(&name);
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            match policy::entry(name.to_string_lossy(), kind.is_symlink(), kind.is_dir()) {
                Entry::Skip => {}
                _ if excludes.contains(&real) => {}
                Entry::Descend if real.join(CONFIG_FILE).is_file() => {
                    walk(&path, &real, &Excludes::find(&real)?, out)?;
                }
                Entry::Descend => walk(&path, &real, excludes, out)?,
                Entry::Format if kind.is_file() => out.push(path),
                Entry::Format => {}
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    for path in paths {
        let kind = input_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if kind.is_dir() {
            let real = path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            walk(path, &real, &Excludes::find(&real)?, &mut files)?;
        } else if kind.is_file() {
            files.push(path.clone());
        } else {
            return Err(format!(
                "{}: expected a regular file or directory",
                path.display()
            ));
        }
    }
    // Keep the first spelling and order, but never format or write the same
    // path twice when arguments overlap.
    let mut seen = std::collections::HashSet::new();
    files
        .into_iter()
        .filter_map(|path| match path.canonicalize() {
            Ok(resolved) => seen.insert(resolved).then_some(Ok(path)),
            Err(e) => Some(Err(format!("{}: {e}", path.display()))),
        })
        .collect()
}

#[cfg(test)]
fn assign(files: &[PathBuf], jobs: usize) -> Vec<Vec<usize>> {
    schedule_with_project(None, files, jobs)
}

const SCHEDULE_PREFIX_BYTES: usize = 8192;

fn read_schedule_header(path: &Path) -> (usize, Option<leanwisp::internal::HeaderInfo>) {
    let Ok(meta) = input_metadata(path) else {
        return (1, None);
    };
    if !meta.is_file() {
        return (1, None);
    }
    let file_len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    let size = file_len.saturating_add(1);
    let open_result = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(normalized_path(path))
        }
        #[cfg(not(unix))]
        {
            std::fs::File::open(path)
        }
    };
    let Ok(mut file) = open_result else {
        return (size, None);
    };
    let mut buf = [0u8; SCHEDULE_PREFIX_BYTES];
    let mut read_len = 0;
    while read_len < buf.len() {
        match file.read(&mut buf[read_len..]) {
            Ok(0) => break,
            Ok(n) => read_len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return (size, None),
        }
    }
    let truncated = read_len == buf.len() && file_len > read_len;
    let prefix = match std::str::from_utf8(&buf[..read_len]) {
        Ok(s) => s,
        Err(e) if truncated && e.error_len().is_none() => {
            match std::str::from_utf8(&buf[..e.valid_up_to()]) {
                Ok(s) => s,
                Err(_) => return (size, None),
            }
        }
        Err(_) => return (size, None),
    };
    let header = match leanwisp::internal::parse_header_prefix(prefix, truncated) {
        leanwisp::internal::PrefixHeader::Parsed(h) => Some(h),
        leanwisp::internal::PrefixHeader::Unsupported => None,
        leanwisp::internal::PrefixHeader::Incomplete => {
            drop(file);
            read_regular(path)
                .ok()
                .and_then(|s| leanwisp::internal::parse_header(&s))
        }
    };
    (size, header)
}

type ScheduleKey = (Option<PathBuf>, Option<leanwisp::internal::HeaderInfo>);

fn schedule_with_project(
    explicit_project: Option<&Path>,
    files: &[PathBuf],
    jobs: usize,
) -> Vec<Vec<usize>> {
    let mut groups: std::collections::BTreeMap<ScheduleKey, Vec<(usize, usize)>> =
        Default::default();
    for (i, file) in files.iter().enumerate() {
        let (size, header) = read_schedule_header(file);
        let project = resolve_project(explicit_project, Some(file));
        groups.entry((project, header)).or_default().push((i, size));
    }
    schedule::assign(jobs, groups.into_values().collect())
}

/// The reports of the formatted files, and the number of files that --fail-fast skipped.
fn run_paths(run: &Run, paths: &[PathBuf]) -> Result<(Vec<Report>, usize), String> {
    let files = lean_files(paths)?;
    let configured = Config::find(Path::new("."))?.and_then(|(_, config)| config.jobs);
    let jobs = policy::jobs(
        run.opts.jobs,
        configured,
        std::thread::available_parallelism().map_or(1, usize::from),
    );
    let groups = schedule_with_project(run.opts.project_dir.as_deref(), &files, jobs);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let stopped = std::sync::atomic::AtomicBool::new(false);
    let reports = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..policy::workers(jobs, groups.len()) {
            scope.spawn(|| {
                use std::sync::atomic::Ordering::Relaxed;
                let mut formatter = run.formatter();
                while let Some(group) = groups.get(next.fetch_add(1, Relaxed)) {
                    for &i in group {
                        if stopped.load(Relaxed) {
                            return;
                        }
                        let report = format_file(run, &files[i], &mut formatter);
                        if policy::stops(run.opts.fail_fast, run.check, run.write, outcome(&report))
                        {
                            stopped.store(true, Relaxed);
                        }
                        let mut reports = reports.lock().unwrap();
                        if run.opts.progress {
                            eprintln!(
                                "[{}/{}] {} {}",
                                reports.len() + 1,
                                files.len(),
                                status_name(&report, run.write),
                                files[i].display()
                            );
                        }
                        reports.push((i, report));
                    }
                }
            });
        }
    });
    let mut reports = reports.into_inner().unwrap();
    reports.sort_by_key(|(i, _)| *i);
    let skipped = files.len() - reports.len();
    Ok((reports.into_iter().map(|(_, r)| r).collect(), skipped))
}

fn status_name(report: &Report, write: bool) -> &'static str {
    match policy::status(outcome(report), write) {
        Status::Error => "error",
        Status::Formatted => "formatted",
        Status::Changed => "changed",
        Status::Unchanged => "unchanged",
    }
}

fn outcome(report: &Report) -> Outcome {
    Outcome {
        failed: report.error.is_some(),
        changed: report.changed,
    }
}

fn kept_mode(kept: &Kept) -> &'static str {
    match kept.mode {
        KeptMode::Source => "source",
        KeptMode::LineBreaks => "line-breaks",
    }
}

fn kept_json(kept: &[Kept]) -> serde_json::Value {
    kept.iter()
        .map(|k| json!({"Line": k.line, "Reason": k.reason, "Kept": kept_mode(k)}))
        .collect()
}

fn warn_kept(report: &Report) {
    let name = report
        .path
        .as_ref()
        .map_or("<input>".into(), |p| p.display().to_string());
    for kept in &report.kept {
        eprintln!(
            "{name}:{}: kept {}: {}",
            kept.line,
            kept_mode(kept),
            kept.reason
        );
    }
}

enum StdoutOutcome {
    Written,
    BrokenPipe,
}

fn write_stdout(bytes: &[u8]) -> Result<StdoutOutcome, String> {
    let mut out = std::io::stdout().lock();
    match out.write_all(bytes).and_then(|()| out.flush()) {
        Ok(()) => Ok(StdoutOutcome::Written),
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(StdoutOutcome::BrokenPipe),
        Err(e) => Err(e.to_string()),
    }
}

/// Print the output of a run. Returns whether anyone read it.
fn emit(text: &str) -> Result<bool, String> {
    Ok(matches!(
        write_stdout(text.as_bytes())?,
        StdoutOutcome::Written
    ))
}

fn run_cache(output: Output, root: Option<PathBuf>, command: Cache) -> Result<i32, String> {
    let Cache::Clear = command;
    let root = root.ok_or("no cache directory: set --cache-dir, XDG_CACHE_HOME or HOME")?;
    let removed = clear_cache(&root, None).map_err(|e| format!("{}: {e}", root.display()))?;
    let removed: Vec<_> = removed.iter().map(|p| p.display().to_string()).collect();
    let lines: String = removed.iter().map(|path| format!("{path}\n")).collect();
    emit(&match output {
        Output::Json => format!(
            "{}\n",
            json!({"Path": root.display().to_string(), "Removed": removed})
        ),
        Output::Text => lines,
        Output::Table => format!("Removed\n{lines}"),
    })?;
    Ok(0)
}

fn report_paths(run: &Run, output: Output, paths: &[PathBuf]) -> Result<i32, String> {
    let (reports, skipped) = run_paths(run, paths)?;
    let text = match output {
        Output::Json => {
            let files: Vec<_> = reports
                .iter()
                .map(|r| {
                    let mut file = json!({
                        "Path": r.path.as_ref().map(|p| p.display().to_string()),
                        "Changed": r.changed,
                        "Kept": kept_json(&r.kept),
                        "Error": r.error,
                    });
                    if run.opts.diff {
                        file["Diff"] = json!(r.diff);
                    }
                    file
                })
                .collect();
            format!("{}\n", json!({ "Files": files, "Skipped": skipped }))
        }
        Output::Text if run.opts.diff => reports.iter().filter_map(|r| r.diff.as_deref()).collect(),
        Output::Text | Output::Table => {
            use std::fmt::Write as _;
            let mut buf = String::new();
            if matches!(output, Output::Table) {
                buf.push_str("Status\tKept\tPath\n");
            }
            for r in &reports {
                let path = r.path.as_ref().map(|p| p.display().to_string());
                let _ = writeln!(
                    buf,
                    "{}\t{}\t{}",
                    status_name(r, run.write),
                    r.kept.len(),
                    path.unwrap_or_default()
                );
            }
            buf
        }
    };
    if !emit(&text)? {
        return Ok(0);
    }
    for r in &reports {
        warn_kept(r);
        if let Some(error) = &r.error {
            let path = r.path.as_ref().map(|p| p.display().to_string());
            eprintln!("{}: {error}", path.unwrap_or_default());
        }
    }
    if skipped > 0 {
        eprintln!("{skipped} files skipped after the first failure");
    }
    Ok(policy::exit_code(
        run.check,
        run.write,
        reports.iter().map(outcome).collect(),
    ))
}

fn format_location(run: &Run, location: Location) -> Result<Report, String> {
    let (source, path) = match location {
        Location::Stdin => {
            let mut data = String::new();
            std::io::stdin()
                .read_to_string(&mut data)
                .map_err(|e| e.to_string())?;
            (data, run.opts.stdin_filename.clone())
        }
        Location::File { path } => {
            let path = PathBuf::from(path);
            let source = read_regular(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            (source, Some(path))
        }
        Location::Literal { text } => (text, None),
    };
    let formatted = format_text(run, &source, path.as_deref(), &mut run.formatter()).map_err(
        |e| match &path {
            Some(path) => format!("{}: {e}", path.display()),
            None => e,
        },
    )?;
    Ok(Report {
        changed: source != formatted.source,
        diff: run
            .opts
            .diff
            .then(|| unified_diff(path.as_deref(), &source, &formatted.source)),
        path,
        source: formatted.source,
        kept: formatted.kept,
        error: None,
    })
}

fn report_single(run: &Run, output: Output, location: Option<Location>) -> Result<i32, String> {
    let report = match (location, &run.opts.input.file) {
        (Some(location), _) => format_location(run, location)?,
        (None, Some(path)) => format_file(run, path, &mut run.formatter()),
        (None, None) => unreachable!("clap requires an input"),
    };
    if let Some(error) = report.error {
        return Err(match report.path {
            Some(path) => format!("{}: {error}", path.display()),
            None => error,
        });
    }
    warn_kept(&report);
    let text = match output {
        Output::Json => {
            let mut value = json!({
                "Changed": report.changed,
                "Source": report.source,
                "Kept": kept_json(&report.kept),
            });
            if let Some(diff) = &report.diff {
                value["Diff"] = json!(diff);
            }
            format!("{value}\n")
        }
        Output::Text => report.diff.clone().unwrap_or_else(|| report.source.clone()),
        Output::Table => format!("Changed\tKept\n{}\t{}\n", report.changed, report.kept.len()),
    };
    if !emit(&text)? {
        return Ok(0);
    }
    Ok(policy::exit_code(
        run.check,
        run.write,
        vec![outcome(&report)],
    ))
}

fn run(cli: Cli) -> Result<i32, Failure> {
    let cache_root = cache_root(cli.cache_dir.as_deref());
    let (opts, check, write) = match cli.command {
        Commands::Cache { command } => return Ok(run_cache(cli.output, cache_root, command)?),
        Commands::Source { command } => match command {
            Source::FormatSource(format) => (format.options, false, format.write),
            Source::CheckSource(opts) => (opts, true, false),
        },
    };
    let location = if opts.input.stdin {
        Some(Location::Stdin)
    } else {
        opts.input.source.as_deref().map(policy::locate)
    };
    if !policy::writable(write, location.is_some()) {
        return Err(Failure::Usage("--write requires --file or --paths".into()));
    }
    let stdin = matches!(location, Some(Location::Stdin));
    if !policy::filename_allowed(opts.stdin_filename.is_some(), stdin) {
        return Err(Failure::Usage(
            "--stdin-filename requires --stdin or --source file:///dev/stdin".into(),
        ));
    }
    if opts.diff && matches!(cli.output, Output::Table) {
        return Err(Failure::Usage(
            "--diff requires --output json or --output text".into(),
        ));
    }
    opts.line_width.map(validate_width).transpose()?;
    opts.timeout.map(validate_timeout).transpose()?;
    let run = Run {
        opts,
        check,
        write,
        debug: cli.debug,
        syntax: SyntaxAdapter::locate().map_err(|e| e.to_string())?,
        cache_root,
    };
    Ok(match &run.opts.input.paths {
        Some(paths) => report_paths(&run, cli.output, paths)?,
        None => report_single(&run, cli.output, location)?,
    })
}

/// Accept `help` after a command that takes options, as its groups do.
fn expand_help(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    if let [.., group, command, last] = args.as_mut_slice()
        && last == "help"
        && ((group == "source" && (command == "format-source" || command == "check-source"))
            || (group == "cache" && command == "clear"))
    {
        *last = "--help".into();
    }
    args
}

fn main() {
    let args = expand_help(std::env::args_os().collect());
    let cli = Cli::try_parse_from(args).unwrap_or_else(|e| {
        let success = matches!(
            e.kind(),
            clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
        );
        let _ = e.print();
        std::process::exit(if success { 0 } else { policy::usage_status() });
    });
    let (message, status) = match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(Failure::Usage(message)) => (message, policy::usage_status()),
        Err(Failure::Failed(message)) => (message, policy::failure_status()),
    };
    eprintln!("{message}");
    std::process::exit(status);
}

#[cfg(test)]
mod tests {
    use super::{cache, schedule};

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new(prefix: &str) -> Self {
            use std::sync::atomic::{AtomicUsize, Ordering};
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let base = std::env::temp_dir();
            loop {
                let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = base.join(format!("leanwisp-{prefix}-{}-{ticket}", std::process::id()));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("cannot create {}: {e}", path.display()),
                }
            }
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = std::path::Path;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn schedule_splits_shared_imports_across_jobs() {
        let dir = TempDir::new("schedule");
        let mut files = Vec::new();
        for (i, import) in ["A", "A", "A", "A", "B"].iter().enumerate() {
            let file = dir.join(format!("F{i}.lean"));
            std::fs::write(&file, format!("import {import}\ndef f : Nat := {i}\n")).unwrap();
            files.push(file);
        }
        let sorted = |mut groups: Vec<Vec<usize>>| {
            groups.iter_mut().for_each(|g| g.sort());
            groups.sort();
            groups
        };
        assert_eq!(
            sorted(super::assign(&files, 1)),
            [vec![0, 1, 2, 3], vec![4]]
        );
        assert_eq!(
            sorted(super::assign(&files, 3)),
            [vec![0, 2], vec![1, 3], vec![4]]
        );
        assert_eq!(sorted(super::assign(&files, 8)).len(), 5);
    }

    #[test]
    fn schedule_handles_many_files_on_a_worker_stack() {
        std::thread::spawn(|| {
            let one: Vec<Vec<(usize, usize)>> =
                vec![(0..100_000).map(|i| (i, i % 97 + 1)).collect()];
            let groups = schedule::assign(6, one);
            assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), 100_000);
            let many: Vec<Vec<(usize, usize)>> =
                (0..100_000).map(|i| vec![(i, i % 97 + 1)]).collect();
            assert_eq!(schedule::assign(6, many).len(), 100_000);
        })
        .join()
        .unwrap();
    }

    #[test]
    fn cache_key_version_includes_build_id() {
        let pkg_version = env!("CARGO_PKG_VERSION");
        let version = super::cache_version();
        let build_id = version
            .strip_prefix(&format!("{pkg_version}+"))
            .expect("cache version should include +<build_id>");
        assert!(!build_id.is_empty());
        assert_ne!(version, pkg_version);
        assert_ne!(
            cache::key(version, "", 100, "def a := 1\n", vec![]),
            cache::key(pkg_version, "", 100, "def a := 1\n", vec![]),
        );
    }

    #[test]
    fn sha256_and_schedule_groups_respect_projects_headers_and_long_prefixes() {
        assert_eq!(
            super::sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            super::sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        let dir = TempDir::new("multi-schedule");
        let p1 = dir.join("p1");
        let p2 = dir.join("p2");
        std::fs::create_dir_all(&p1).unwrap();
        std::fs::create_dir_all(&p2).unwrap();
        std::fs::write(p1.join("lakefile.toml"), "name = \"p1\"\n").unwrap();
        std::fs::write(p2.join("lakefile.toml"), "name = \"p2\"\n").unwrap();

        let f0 = p1.join("A1.lean");
        let f1 = p1.join("A2.lean");
        let f2 = p2.join("B1.lean");
        let f3 = p1.join("Mod.lean");
        let f4 = p1.join("LongHeader.lean");
        std::fs::write(&f0, "import A\ndef x := 1\n").unwrap();
        std::fs::write(&f1, "import A\ndef y := 2\n").unwrap();
        std::fs::write(&f2, "import A\ndef z := 3\n").unwrap();
        std::fs::write(&f3, "module\nimport A\ndef m := 4\n").unwrap();
        let long_comment = "-- ".to_owned() + &"x".repeat(9000) + "\nimport A\ndef l := 5\n";
        std::fs::write(&f4, long_comment).unwrap();

        let mut groups = super::assign(&[f0, f1, f2, f3, f4], 1);
        groups.iter_mut().for_each(|g| g.sort());
        groups.sort();
        // f0, f1, and f4 share (p1, non-module import A); f2 is in p2; f3 has `module`.
        assert_eq!(groups, vec![vec![0, 1, 4], vec![2], vec![3]]);

        #[cfg(unix)]
        {
            let target = dir.join("Target.lean");
            let victim = dir.join("Victim.lean");
            std::fs::write(&target, "def a:=1\n").unwrap();
            std::fs::write(&victim, "untouched\n").unwrap();
            let (src, meta) = super::read_regular_with_metadata(&target).unwrap();
            std::fs::remove_file(&target).unwrap();
            std::os::unix::fs::symlink(&victim, &target).unwrap();
            let err =
                super::atomic_write_regular(&target, &src, &meta, "def a := 1\n").unwrap_err();
            assert!(err.contains("symlink"), "{err}");
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "untouched\n");
        }
    }
}
