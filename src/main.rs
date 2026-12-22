use clap::{Parser, Subcommand, ValueEnum};
use leanwisp::policy::{self, Entry, Location, Outcome, Status};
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
    #[command(subcommand)]
    command: Commands,
}
#[derive(Subcommand)]
enum Commands {
    Source {
        #[command(subcommand)]
        command: Source,
    },
}
#[derive(Subcommand)]
enum Source {
    /// Format one input, or every `.lean` file under --paths.
    FormatSource(Options),
    /// Report whether formatting would change the input (exit 254 if so).
    CheckSource(Options),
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
    /// Files and directories; directories are searched for `.lean` files.
    #[arg(long, num_args = 1..)]
    paths: Option<Vec<PathBuf>>,
}
#[derive(clap::Args)]
struct Options {
    #[command(flatten)]
    input: Input,
    /// Discover configuration and imports for stdin as if editing this filename.
    #[arg(long, requires = "source")]
    stdin_filename: Option<PathBuf>,
    /// Write changes back to --file or --paths.
    #[arg(long, overrides_with = "no_write")]
    write: bool,
    #[arg(long, overrides_with = "write")]
    no_write: bool,
    /// Target line width in 20..=300 (default: `line-width` in leanwisp.toml, otherwise 100).
    #[arg(long)]
    line_width: Option<usize>,
    /// Lake project to load imports from (default: found upward from the input).
    #[arg(long)]
    project_dir: Option<PathBuf>,
    /// Files formatted in parallel with --paths, clamped to 1..=64 (default: the number of CPUs).
    #[arg(long)]
    jobs: Option<usize>,
    /// Reuse results for unchanged inputs from the cache directory.
    #[arg(long, overrides_with = "no_cache")]
    cache: bool,
    #[arg(long, overrides_with = "cache")]
    no_cache: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Config {
    line_width: Option<usize>,
}

struct Report {
    path: Option<PathBuf>,
    changed: bool,
    source: String,
    kept: Vec<leanwisp::Kept>,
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
        return Err(format!(
            "line width must be between {} and {}",
            policy::min_width(),
            policy::max_width()
        ));
    }
    Ok(width)
}

fn resolve_project(explicit: Option<&Path>, path: Option<&Path>) -> Option<PathBuf> {
    let start = path
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    explicit
        .map(|p| p.canonicalize().unwrap_or_else(|_| p.to_owned()))
        .or_else(|| find_upward(start, &["lakefile.toml", "lakefile.lean"]))
}

fn line_width(opts: &Options, start: &Path) -> Result<usize, String> {
    if let Some(flag) = opts.line_width {
        validate_width(flag)?;
    }
    let located = match opts.line_width {
        Some(_) => None,
        None => find_upward(start, &["leanwisp.toml"]),
    };
    let configured = match located {
        Some(dir) => {
            let path = dir.join("leanwisp.toml");
            let text =
                std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let config: Config =
                toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(width) = config.line_width {
                validate_width(width).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            config.line_width
        }
        None => None,
    };
    Ok(policy::line_width(opts.line_width, configured))
}

const CACHE_SCHEMA_VERSION: u32 = 1;

#[derive(serde::Serialize, Deserialize)]
struct CachedEntry {
    schema_version: u32,
    input_len: usize,
    input_sha256: String,
    output_sha256: String,
    formatted: leanwisp::Formatted,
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

fn entry_output_digest(key: &Path, input_sha256: &str, formatted: &leanwisp::Formatted) -> String {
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
    opts: &Options,
    source: &str,
    path: Option<&Path>,
    pool: &mut leanwisp::Pool,
) -> Result<leanwisp::Formatted, String> {
    let start = path
        .and_then(Path::parent)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let project = resolve_project(opts.project_dir.as_deref(), path);
    let width = line_width(opts, start)?;
    let key = (!opts.no_cache)
        .then(|| cache_key(source, width, project.as_deref()))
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
    let formatted = leanwisp::format_document_with(pool, source, width, project.as_deref())?;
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

fn cleanup_stale_cache_versions(root: &Path, active_version: &str) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if name_str == active_version {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            continue;
        }
        if kind.is_dir() && name_str.contains('+') {
            let _ = std::fs::remove_dir_all(entry.path());
        } else if kind.is_file() && name_str.ends_with(".json") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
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

fn store_cached(
    key: &Path,
    input_len: usize,
    input_sha256: String,
    formatted: &leanwisp::Formatted,
) {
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
        cleanup_stale_cache_versions(root, active);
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

fn lean_path(dir: &Path) -> Option<String> {
    static PATHS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<PathBuf, Option<String>>>,
    > = std::sync::OnceLock::new();
    let paths = PATHS.get_or_init(Default::default);
    if let Some(path) = paths.lock().ok()?.get(dir) {
        return path.clone();
    }
    let path = match std::process::Command::new("lake")
        .args(["env", "printenv", "LEAN_PATH"])
        .current_dir(dir)
        .output()
    {
        Ok(output) if output.status.success() => {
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
        Ok(output) => {
            if leanwisp::DEBUG.load(std::sync::atomic::Ordering::Relaxed) {
                eprintln!(
                    "leanwisp: lake env printenv LEAN_PATH in {} exited with {}",
                    dir.display(),
                    output.status
                );
            }
            None
        }
        Err(error) => {
            if leanwisp::DEBUG.load(std::sync::atomic::Ordering::Relaxed) {
                eprintln!("leanwisp: cannot run lake in {}: {error}", dir.display());
            }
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

fn cache_root() -> Option<PathBuf> {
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

fn cache_key(source: &str, width: usize, project: Option<&Path>) -> Option<PathBuf> {
    let root = cache_root()?;
    let search = match project {
        Some(dir) => lean_path(dir)?,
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
    let header = leanwisp::parse_header(source)?;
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
    let adapter = match std::env::var_os("LEANWISP_SYNTAX") {
        Some(binary) => {
            let path = PathBuf::from(binary);
            // A PATH lookup can differ under Lake. Skip caching instead of
            // assuming an unresolved executable is the same one.
            let stamp = path
                .is_absolute()
                .then(|| artifact_stamp(&path).ok().flatten())??;
            format!("{:?}", (stamp.path, stamp.size, stamp.modified))
        }
        None => String::new(),
    };
    let hash = leanwisp::cache::key(cache_version(), &adapter, width, source, imports);
    Some(root.join(cache_version()).join(format!("{hash:016x}.json")))
}

fn artifact_stamp(path: &Path) -> std::io::Result<Option<leanwisp::cache::Stamp>> {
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
    Ok(Some(leanwisp::cache::Stamp {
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

fn format_file(opts: &Options, path: &Path, pool: &mut leanwisp::Pool) -> Report {
    let mut report = Report {
        path: Some(path.to_owned()),
        changed: false,
        source: String::new(),
        kept: Vec::new(),
        error: None,
    };
    let result = (|| {
        let (source, initial_meta) = read_regular_with_metadata(path)?;
        let formatted = format_text(opts, &source, Some(path), pool)?;
        report.changed = source != formatted.source;
        report.kept = formatted.kept;
        report.source = formatted.source;
        if policy::writes(opts.write, report.changed) {
            atomic_write_regular(path, &source, &initial_meta, &report.source)?;
        }
        Ok(())
    })();
    report.error = result.err();
    report
}

fn lean_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name();
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            match policy::entry(name.to_string_lossy(), kind.is_symlink(), kind.is_dir()) {
                Entry::Skip => {}
                Entry::Descend => walk(&path, out)?,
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
            walk(path, &mut files)?;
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
fn schedule(files: &[PathBuf], jobs: usize) -> Vec<Vec<usize>> {
    schedule_with_project(None, files, jobs)
}

const SCHEDULE_PREFIX_BYTES: usize = 8192;

fn read_schedule_header(path: &Path) -> (usize, Option<leanwisp::HeaderInfo>) {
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
    let header = match leanwisp::parse_header_prefix(prefix, truncated) {
        leanwisp::PrefixHeader::Parsed(h) => Some(h),
        leanwisp::PrefixHeader::Unsupported => None,
        leanwisp::PrefixHeader::Incomplete => {
            drop(file);
            read_regular(path)
                .ok()
                .and_then(|s| leanwisp::parse_header(&s))
        }
    };
    (size, header)
}

type ScheduleKey = (Option<PathBuf>, Option<leanwisp::HeaderInfo>);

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
    leanwisp::schedule::assign(jobs, groups.into_values().collect())
}

fn run_paths(opts: &Options, paths: &[PathBuf]) -> Result<Vec<Report>, String> {
    let files = lean_files(paths)?;
    let jobs = policy::jobs(
        opts.jobs,
        std::thread::available_parallelism().map_or(1, usize::from),
    );
    let groups = schedule_with_project(opts.project_dir.as_deref(), &files, jobs);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let reports = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..policy::workers(jobs, groups.len()) {
            scope.spawn(|| {
                let mut pool = leanwisp::Pool::default();
                loop {
                    let g = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(group) = groups.get(g) else { break };
                    for &i in group {
                        let report = format_file(opts, &files[i], &mut pool);
                        reports.lock().unwrap().push((i, report));
                    }
                }
            });
        }
    });
    let mut reports = reports.into_inner().unwrap();
    reports.sort_by_key(|(i, _)| *i);
    Ok(reports.into_iter().map(|(_, r)| r).collect())
}

fn outcome(report: &Report) -> Outcome {
    Outcome {
        failed: report.error.is_some(),
        changed: report.changed,
    }
}

fn kept_mode(kept: &leanwisp::Kept) -> &'static str {
    if kept.verbatim {
        "source"
    } else {
        "line-breaks"
    }
}

fn kept_json(kept: &[leanwisp::Kept]) -> serde_json::Value {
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

fn run(cli: Cli) -> Result<i32, String> {
    leanwisp::DEBUG.store(cli.debug, std::sync::atomic::Ordering::Relaxed);
    let Commands::Source { command } = cli.command;
    let check = matches!(command, Source::CheckSource(_));
    let (Source::FormatSource(opts) | Source::CheckSource(opts)) = command;
    if !policy::writable(opts.write, check, opts.input.source.is_some()) {
        return Err("--write requires format-source with --file or --paths".into());
    }
    if let Some(width) = opts.line_width {
        validate_width(width)?;
    }
    if let Some(paths) = &opts.input.paths {
        let reports = run_paths(&opts, paths)?;
        let out_text = match cli.output {
            Output::Json => {
                let files: Vec<_> = reports
                    .iter()
                    .map(|r| {
                        json!({
                            "Path": r.path.as_ref().map(|p| p.display().to_string()),
                            "Changed": r.changed,
                            "Kept": kept_json(&r.kept),
                            "Error": r.error,
                        })
                    })
                    .collect();
                format!("{}\n", json!({ "Files": files }))
            }
            Output::Text | Output::Table => {
                use std::fmt::Write as _;
                let mut buf = String::new();
                if matches!(cli.output, Output::Table) {
                    buf.push_str("Status\tKept\tPath\n");
                }
                for r in &reports {
                    let status = match policy::status(outcome(r), opts.write) {
                        Status::Error => "error",
                        Status::Formatted => "formatted",
                        Status::Changed => "changed",
                        Status::Unchanged => "unchanged",
                    };
                    let path = r.path.as_ref().map(|p| p.display().to_string());
                    let _ = writeln!(
                        buf,
                        "{status}\t{}\t{}",
                        r.kept.len(),
                        path.unwrap_or_default()
                    );
                }
                buf
            }
        };
        if matches!(
            write_stdout(out_text.as_bytes())?,
            StdoutOutcome::BrokenPipe
        ) {
            return Ok(0);
        }
        for r in &reports {
            warn_kept(r);
            if let Some(error) = &r.error {
                let path = r.path.as_ref().map(|p| p.display().to_string());
                eprintln!("{}: {error}", path.unwrap_or_default());
            }
        }
        return Ok(policy::exit_code(
            check,
            opts.write,
            reports.iter().map(outcome).collect(),
        ));
    }
    let report = if let Some(path) = &opts.input.file {
        format_file(&opts, path, &mut leanwisp::Pool::default())
    } else {
        let location = policy::locate(opts.input.source.as_deref().expect("input required"));
        if opts.stdin_filename.is_some() && !matches!(&location, Location::Stdin) {
            return Err("--stdin-filename requires --source file:///dev/stdin".into());
        }
        let (source, path) = match location {
            Location::Stdin => {
                let mut data = String::new();
                std::io::stdin()
                    .read_to_string(&mut data)
                    .map_err(|e| e.to_string())?;
                (data, opts.stdin_filename.clone())
            }
            Location::File { path } => {
                let path = PathBuf::from(path);
                let source = read_regular(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                (source, Some(path))
            }
            Location::Literal { text } => (text, None),
        };
        let formatted = format_text(
            &opts,
            &source,
            path.as_deref(),
            &mut leanwisp::Pool::default(),
        )
        .map_err(|e| match &path {
            Some(path) => format!("{}: {e}", path.display()),
            None => e,
        })?;
        Report {
            path,
            changed: source != formatted.source,
            source: formatted.source,
            kept: formatted.kept,
            error: None,
        }
    };
    if let Some(error) = report.error {
        return Err(match report.path {
            Some(path) => format!("{}: {error}", path.display()),
            None => error,
        });
    }
    warn_kept(&report);
    let out_text = match cli.output {
        Output::Json => format!(
            "{}\n",
            json!({"Changed": report.changed, "Source": report.source, "Kept": kept_json(&report.kept)})
        ),
        Output::Text => report.source.clone(),
        Output::Table => format!("Changed\tKept\n{}\t{}\n", report.changed, report.kept.len()),
    };
    if matches!(
        write_stdout(out_text.as_bytes())?,
        StdoutOutcome::BrokenPipe
    ) {
        return Ok(0);
    }
    Ok(policy::exit_code(check, opts.write, vec![outcome(&report)]))
}
fn main() {
    let cli = Cli::try_parse().unwrap_or_else(|e| {
        let success = matches!(
            e.kind(),
            clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
        );
        let _ = e.print();
        std::process::exit(if success { 0 } else { policy::usage_status() });
    });
    match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(policy::failure_status());
        }
    }
}

#[cfg(test)]
mod tests {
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
            sorted(super::schedule(&files, 1)),
            [vec![0, 1, 2, 3], vec![4]]
        );
        assert_eq!(
            sorted(super::schedule(&files, 3)),
            [vec![0, 2], vec![1, 3], vec![4]]
        );
        assert_eq!(sorted(super::schedule(&files, 8)).len(), 5);
    }

    #[test]
    fn schedule_handles_many_files_on_a_worker_stack() {
        std::thread::spawn(|| {
            let one: Vec<Vec<(usize, usize)>> =
                vec![(0..100_000).map(|i| (i, i % 97 + 1)).collect()];
            let groups = leanwisp::schedule::assign(6, one);
            assert_eq!(groups.iter().map(Vec::len).sum::<usize>(), 100_000);
            let many: Vec<Vec<(usize, usize)>> =
                (0..100_000).map(|i| vec![(i, i % 97 + 1)]).collect();
            assert_eq!(leanwisp::schedule::assign(6, many).len(), 100_000);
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
            leanwisp::cache::key(version, "", 100, "def a := 1\n", vec![]),
            leanwisp::cache::key(pkg_version, "", 100, "def a := 1\n", vec![]),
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

        let mut groups = super::schedule(&[f0, f1, f2, f3, f4], 1);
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
