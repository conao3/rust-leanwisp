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
    /// Target line width (default: `line-width` in leanwisp.toml, otherwise 100).
    #[arg(long)]
    line_width: Option<usize>,
    /// Lake project to load imports from (default: found upward from the input).
    #[arg(long)]
    project_dir: Option<PathBuf>,
    /// Files formatted in parallel with --paths (default: the number of CPUs).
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

fn line_width(opts: &Options, start: &Path) -> Result<usize, String> {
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
            config.line_width
        }
        None => None,
    };
    Ok(policy::line_width(opts.line_width, configured))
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
    let project = opts
        .project_dir
        .clone()
        .or_else(|| find_upward(start, &["lakefile.toml", "lakefile.lean"]));
    let width = line_width(opts, start)?;
    let key = (!opts.no_cache)
        .then(|| cache_key(source, width, project.as_deref()))
        .flatten();
    if let Some(entry) = key.as_ref().and_then(|k| std::fs::read(k).ok())
        && let Ok(formatted) = serde_json::from_slice::<leanwisp::Formatted>(&entry)
    {
        return Ok(formatted);
    }
    let formatted = leanwisp::format_document_with(pool, source, width, project.as_deref())?;
    if let Some(key) = key {
        store_cached(&key, &formatted);
    }
    Ok(formatted)
}

fn store_cached(key: &Path, formatted: &leanwisp::Formatted) {
    use std::{
        fs,
        sync::atomic::{AtomicUsize, Ordering},
    };
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    let Some(dir) = key.parent() else { return };
    let Ok(data) = serde_json::to_vec(formatted) else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
    let temporary = key.with_extension(format!("tmp-{}-{ticket}", std::process::id()));
    if let Ok(mut file) = fs::File::create_new(&temporary) {
        let written = file.write_all(&data).is_ok();
        drop(file);
        if !written || fs::rename(&temporary, key).is_err() {
            let _ = fs::remove_file(&temporary);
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
    let output = std::process::Command::new("lake")
        .args(["env", "printenv", "LEAN_PATH"])
        .current_dir(dir)
        .output()
        .ok()?;
    let path = output
        .status
        .success()
        .then(|| {
            let mut path = String::from_utf8(output.stdout).ok()?;
            if path.ends_with('\n') {
                path.pop();
            }
            Some(path)
        })
        .flatten();
    paths.lock().ok()?.insert(dir.to_owned(), path.clone());
    path
}

fn cache_version() -> &'static str {
    concat!(env!("CARGO_PKG_VERSION"), "+", env!("LEANWISP_BUILD_ID"))
}

fn cache_key(source: &str, width: usize, project: Option<&Path>) -> Option<PathBuf> {
    let root = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?
        .join("leanwisp");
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
    let modules = leanwisp::imported_modules(source)?;
    for module in std::iter::once("Init").chain(modules.iter().map(String::as_str)) {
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
    Some(root.join(format!("{hash:016x}.json")))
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

fn input_metadata(path: &Path) -> Result<std::fs::Metadata, String> {
    // Strip trailing slashes, which otherwise make symlink_metadata follow a
    // symlink to a directory on Unix.
    let path = path
        .file_name()
        .zip(path.parent())
        .map_or_else(|| path.to_owned(), |(name, parent)| parent.join(name));
    let meta = path.symlink_metadata().map_err(|e| e.to_string())?;
    if meta.is_symlink() {
        return Err("refusing a symlink input".into());
    }
    Ok(meta)
}

fn read_regular(path: &Path) -> Result<String, String> {
    if !input_metadata(path)?.is_file() {
        return Err("expected a regular file".into());
    }
    std::fs::read_to_string(path).map_err(|e| e.to_string())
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
        let source = read_regular(path)?;
        let formatted = format_text(opts, &source, Some(path), pool)?;
        report.changed = source != formatted.source;
        report.kept = formatted.kept;
        report.source = formatted.source;
        if policy::writes(opts.write, report.changed) {
            if read_regular(path)? != source {
                return Err("file changed during formatting".into());
            }
            std::fs::write(path, &report.source).map_err(|e| e.to_string())?;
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

fn schedule(files: &[PathBuf], jobs: usize) -> Vec<Vec<usize>> {
    let mut groups: std::collections::BTreeMap<Option<Vec<String>>, Vec<(usize, usize)>> =
        Default::default();
    for (i, file) in files.iter().enumerate() {
        let source = read_regular(file).ok();
        let size = source.as_ref().map_or(0, String::len) + 1;
        let key = source.and_then(|s| leanwisp::imported_modules(&s));
        groups.entry(key).or_default().push((i, size));
    }
    leanwisp::schedule::assign(jobs, groups.into_values().collect())
}

fn run_paths(opts: &Options, paths: &[PathBuf]) -> Result<Vec<Report>, String> {
    let files = lean_files(paths)?;
    let jobs = policy::jobs(
        opts.jobs,
        std::thread::available_parallelism().map_or(1, usize::from),
    );
    let groups = schedule(&files, jobs);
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

fn run(cli: Cli) -> Result<i32, String> {
    leanwisp::DEBUG.store(cli.debug, std::sync::atomic::Ordering::Relaxed);
    let Commands::Source { command } = cli.command;
    let check = matches!(command, Source::CheckSource(_));
    let (Source::FormatSource(opts) | Source::CheckSource(opts)) = command;
    if !policy::writable(opts.write, check, opts.input.source.is_some()) {
        return Err("--write requires format-source with --file or --paths".into());
    }
    if let Some(paths) = &opts.input.paths {
        let reports = run_paths(&opts, paths)?;
        match cli.output {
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
                println!("{}", json!({ "Files": files }));
            }
            Output::Text | Output::Table => {
                if matches!(cli.output, Output::Table) {
                    println!("Status\tKept\tPath");
                }
                for r in &reports {
                    let status = match policy::status(outcome(r), opts.write) {
                        Status::Error => "error",
                        Status::Formatted => "formatted",
                        Status::Changed => "changed",
                        Status::Unchanged => "unchanged",
                    };
                    let path = r.path.as_ref().map(|p| p.display().to_string());
                    println!("{status}\t{}\t{}", r.kept.len(), path.unwrap_or_default());
                }
            }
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
    match cli.output {
        Output::Json => println!(
            "{}",
            json!({"Changed": report.changed, "Source": report.source, "Kept": kept_json(&report.kept)})
        ),
        Output::Text => std::io::stdout()
            .write_all(report.source.as_bytes())
            .map_err(|e| e.to_string())?,
        Output::Table => println!("Changed\tKept\n{}\t{}", report.changed, report.kept.len()),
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
    #[test]
    fn schedule_splits_shared_imports_across_jobs() {
        let dir = std::env::temp_dir().join(format!("leanwisp-schedule-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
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
        std::fs::remove_dir_all(dir).unwrap();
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
}
