use super::*;
use crate::adapter::{POOL_CAPACITY, Search, valid_ranges};
use crate::imports::{ImportSpec, PrefixHeader, parse_header, parse_header_prefix};
use crate::render::{measure, tag};
use serde_json::Value;
use std::path::Path;
use std::process::{Command, Stdio};

fn agrees(doc: &Value, flat: bool, margin: i64, width: usize) {
    let rust = measure(doc, flat, margin, width);
    let lean = layout::model::measure(
        flat,
        leanfran::Int::from(margin),
        layout::doc_of(doc),
        nat(width),
    );
    assert_eq!(
        (rust.line, rust.hard, rust.end, rust.size),
        (lean.line, lean.hard, lean.finish, index(lean.size)),
        "flat {flat}, margin {margin}, width {width}: {doc}"
    );
}

fn random_doc(next: &mut impl FnMut(u64) -> u64, depth: u64) -> Value {
    let texts = [
        "",
        "a",
        "abc",
        "héllo wörld",
        "x\ny",
        "\n",
        "  ",
        "long text here\n  ",
    ];
    match next(if depth == 0 { 10 } else { 16 }) {
        0 => serde_json::json!(["nil"]),
        1..=3 => serde_json::json!(["text", texts[next(8) as usize]]),
        4 => serde_json::json!(["line"]),
        5 => serde_json::json!(["softblock"]),
        6 => serde_json::json!(["attrline"]),
        7 => {
            let kind = ["break", "block"][next(2) as usize];
            serde_json::json!([kind, next(9) as i64 - 4])
        }
        8 => serde_json::json!(["align", next(2) == 0]),
        9 => {
            let kind = ["command", "fieldcolumn", "unknown"][next(3) as usize];
            serde_json::json!([kind])
        }
        10..=12 => {
            serde_json::json!([
                "append",
                random_doc(next, depth - 1),
                random_doc(next, depth - 1)
            ])
        }
        13 => serde_json::json!(["nest", next(9) as i64 - 2, random_doc(next, depth - 1)]),
        _ => serde_json::json!(["group", random_doc(next, depth - 1), next(2) == 0]),
    }
}

fn subtrees<'a>(doc: &'a Value, result: &mut Vec<&'a Value>) {
    result.push(doc);
    match tag(doc) {
        "append" => {
            subtrees(&doc[1], result);
            subtrees(&doc[2], result);
        }
        "nest" => subtrees(&doc[2], result),
        "group" => subtrees(&doc[1], result),
        _ => {}
    }
}

#[test]
fn rules_handle_large_inputs_on_a_worker_stack() {
    std::thread::spawn(|| {
        let trees: Vec<String> = (0..100_000).map(|i| i.to_string()).collect();
        let mut other = trees.clone();
        other[50_000] = "x".into();
        other[99_999] = "y".into();
        assert!(fallback::syntax_verdict(&trees, &trees, 5, 5).is_none());
        assert!(matches!(
            fallback::syntax_verdict(&trees, &other, 5, 5),
            Some(Blame::Commands(found)) if found == [49_999, 99_998]
        ));
        let ranges: Vec<[usize; 2]> = (0..100_000).map(|i| [2 * i, 2 * i + 1]).collect();
        assert!(fallback::valid_ranges(200_000, &ranges));
        assert!(!fallback::valid_ranges(199_998, &ranges));
        assert!(valid_ranges(200_000, &ranges));
        let starts: Vec<usize> = (0..100_000).map(|i| 10 * i).collect();
        assert!(matches!(
            fallback::stability_verdict(&starts, Some(123_456)),
            Some(Blame::Commands(found)) if found == [12_345]
        ));
        let comments: Vec<Vec<String>> = (0..100_000).map(|i| vec![format!("-- {i}")]).collect();
        let mut changed = comments.clone();
        changed[70_000].clear();
        assert!(matches!(
            fallback::comment_verdict(comments.concat(), changed.concat(), comments, changed),
            Some(Blame::Commands(found)) if found == [70_000]
        ));
        let stamps = |with: bool| -> Vec<(String, Option<cache::Stamp>)> {
            (0..100_000u64)
                .map(|i| {
                    let stamp = (with || i % 2 == 0).then(|| cache::Stamp {
                        path: format!("/lib/M{i}.olean"),
                        size: i,
                        modified: std::time::Duration::new(i, 7),
                    });
                    (format!("M{i}"), stamp)
                })
                .collect()
        };
        assert_ne!(
            cache::key("0.3.0", "adapter", 100, "def f := 1\n", stamps(true)),
            cache::key("0.3.0", "adapter", 100, "def f := 1\n", stamps(false))
        );
        let outcomes = |changed: bool| -> Vec<policy::Outcome> {
            (0..100_000)
                .map(|i| policy::Outcome {
                    failed: false,
                    changed: changed && i == 99_999,
                })
                .collect()
        };
        assert_eq!(policy::exit_code(true, false, outcomes(false)), 0);
        assert_eq!(policy::exit_code(true, false, outcomes(true)), 254);
        let applied: Vec<usize> = (0..100_000).collect();
        assert_eq!(fallback::line_kept(&applied, &[5]).len(), 99_999);
        let commands: Vec<usize> = (0..3_000).collect();
        let once = fallback::escalate(&Keep::default(), &commands).unwrap();
        let twice = fallback::escalate(&once, &commands).unwrap();
        assert_eq!((twice.lines.len(), twice.verbatim.len()), (3_000, 3_000));
        assert!(fallback::escalate(&twice, &[1_500]).is_none());
    })
    .join()
    .unwrap();
}

#[test]
fn token_ranges_match_the_lean_definition() {
    let mut state = 0xd1342543de82ef95u64;
    let mut next = |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % bound) as usize
    };
    let mut accepted = 0;
    for _ in 0..4000 {
        let mut position = 0;
        let ranges: Vec<[usize; 2]> = (0..next(6))
            .map(|_| {
                let start = (position + next(4)).saturating_sub(next(8) / 7);
                let stop = (start + next(5)).saturating_sub(next(8) / 7);
                position = stop;
                [start, stop]
            })
            .collect();
        let length = position.saturating_sub(next(8) / 7) + next(3);
        let valid = valid_ranges(length, &ranges);
        assert_eq!(
            valid,
            fallback::valid_ranges(length, &ranges),
            "{length}: {ranges:?}"
        );
        accepted += usize::from(valid);
    }
    assert!((500..3500).contains(&accepted), "{accepted}");
}

#[test]
fn measure_matches_the_lean_definition_on_random_documents() {
    let mut state = 0x9e3779b97f4a7c15u64;
    let mut next = |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % bound
    };
    for _ in 0..1500 {
        let doc = random_doc(&mut next, 6);
        for flat in [false, true] {
            for margin in [-3, 0, 5, 40, i64::MAX / 4] {
                for width in [0, 1, 7, 30, 100] {
                    agrees(&doc, flat, margin, width);
                }
            }
        }
    }
}

#[test]
fn measure_matches_the_lean_definition_on_formatter_documents() {
    let mut adapter = Adapter::start(&SyntaxAdapter::locate().unwrap(), None).unwrap();
    for source in [
        include_str!("../tests/fixtures/Basics.lean"),
        include_str!("../tests/fixtures/PracticeBasics.lean"),
        include_str!("../tests/fixtures/PracticeProofs.lean"),
    ] {
        let parsed = adapter.parse(source, &Keep::default(), true).unwrap();
        let mut nodes = Vec::new();
        subtrees(&parsed.document, &mut nodes);
        let step = (nodes.len() / 300).max(1);
        for doc in nodes.into_iter().step_by(step) {
            for flat in [false, true] {
                for (margin, width) in [(0, 0), (0, 40), (20, 40), (0, 100), (i64::MAX / 4, 99)] {
                    agrees(doc, flat, margin, width);
                }
            }
        }
    }
}

fn mock_adapter(script: &str) -> Adapter {
    let mut command = Command::new("sh");
    crate::process::isolate(&mut command);
    command
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Adapter::spawn(&mut command).unwrap()
}

#[test]
fn pool_discards_desynchronized_adapters_and_bounds_lru() {
    let mut pool = Pool::default();
    let mut malformed = mock_adapter("read _; printf 'not-json\\n'; sleep 10");
    assert!(
        malformed
            .parse("def a := 1\n", &Keep::default(), true)
            .is_err()
    );
    assert!(!malformed.synchronized);
    pool.put(None, malformed);
    assert!(pool.adapters.is_empty());

    for idx in 0..=POOL_CAPACITY {
        let path = std::path::PathBuf::from(format!("/tmp/proj-{idx}"));
        pool.put(Some(&path), mock_adapter("sleep 10"));
    }
    assert_eq!(pool.adapters.len(), POOL_CAPACITY);
    assert_eq!(
        pool.adapters[0].0.as_deref(),
        Some(std::path::Path::new("/tmp/proj-1"))
    );

    let src = "example : True := by trivial;\ntrivial\ndef b := 1\n";
    let parsed = Parsed {
        trees: vec![],
        document: Value::Null,
        trivia: vec![],
        tokens: vec![
            [0, 7],
            [8, 9],
            [10, 14],
            [15, 17],
            [18, 20],
            [21, 28],
            [28, 29],
            [30, 37],
            [38, 41],
            [42, 43],
            [44, 46],
            [47, 48],
        ],
        blocks: vec![[18, 37]],
        commands: vec![[0, 37], [38, 48]],
        kept: vec![],
        lines: vec![],
    };
    let rendered = "example : True := by trivial;\n  trivial\ndef b := 1\n".to_owned();
    let mut marks = vec![0, 40];
    let laid_out = layout_blocks(src, &parsed, rendered, &mut marks);
    assert_eq!(
        laid_out,
        "example : True := by\n  trivial;\n  trivial\ndef b := 1\n"
    );
    assert_eq!(&laid_out[marks[1]..], "def b := 1\n");
}

#[test]
fn escalation_to_source_reports_latest_failure_reason() {
    // Attempt 1 (original + clean reparse): syntax tree mismatch -> escalates to line-breaks.
    // Attempt 2 (original + checked reparse): parse failure -> escalates to source.
    // Attempt 3: command 0 is kept verbatim -> Kept.reason must be the attempt-2 reason.
    let script = concat!(
        "read _\n",
        "printf '%s\\n' '{\"Trees\":[\"h\",\"t1\"],\"Document\":[\"append\",[\"command\",0],[\"text\",\"y\"]],\"Trivia\":[],\"Tokens\":[[0,1]],\"Blocks\":[],\"Commands\":[[0,1]],\"Kept\":[],\"Lines\":[]}'\n",
        "read _\n",
        "printf '%s\\n' '{\"Trees\":[\"h\",\"t2\"],\"Document\":[\"nil\"],\"Trivia\":[],\"Tokens\":[[0,1]],\"Blocks\":[],\"Commands\":[[0,1]],\"Kept\":[],\"Lines\":[]}'\n",
        "read _\n",
        "printf '%s\\n' '{\"Trees\":[\"h\",\"t1\"],\"Document\":[\"append\",[\"command\",0],[\"text\",\"x\"]],\"Trivia\":[],\"Tokens\":[[0,1]],\"Blocks\":[],\"Commands\":[[0,1]],\"Kept\":[],\"Lines\":[0]}'\n",
        "read _\n",
        "printf '%s\\n' '{\"Error\":\"input.lean:1:1: error: simulated failure\"}'\n",
        "read _\n",
        "printf '%s\\n' '{\"Trees\":[\"h\",\"t1\"],\"Document\":[\"append\",[\"command\",0],[\"text\",\"x\"]],\"Trivia\":[],\"Tokens\":[[0,1]],\"Blocks\":[],\"Commands\":[[0,1]],\"Kept\":[[0,0,\"requested\"]],\"Lines\":[0]}'\n",
        "read _\n",
        "printf '%s\\n' '{\"Trees\":[\"h\",\"t1\"],\"Document\":[\"append\",[\"command\",0],[\"text\",\"x\"]],\"Trivia\":[],\"Tokens\":[[0,1]],\"Blocks\":[],\"Commands\":[[0,1]],\"Kept\":[[0,0,\"requested\"]],\"Lines\":[0]}'\n",
    );
    let mut adapter = mock_adapter(script);
    let result = format_with(&mut adapter, "x\n", 80).unwrap();
    assert_eq!(result.kept.len(), 1);
    assert_eq!(result.kept[0].mode, KeptMode::Source);
    assert_eq!(result.kept[0].reason, "formatted text does not parse");
}

#[test]
fn error_offset_and_header_parser_cover_boundary_inputs() {
    let text = "def a := \"input.lean:bad:0\"\ndef «α» := 1\n";
    let msg = "note mentioning input.lean:bad:0 and input.lean:99:1: then input.lean:2:5: error: unexpected";
    let offset = error_offset(text, msg).unwrap();
    assert_eq!(&text[offset..], "α» := 1\n");
    assert_eq!(error_offset("abc\n", "input.lean:1:99: error"), Some(3));
    assert_eq!(error_offset("abc\n", "no location"), None);

    let header = parse_header(
        "module\n/- outer /- inner -/ -/\nprelude\npublic meta import all Foo.Bar\nimport Baz_1.Q'\ndef «α» : Nat := 1\n",
    )
    .unwrap();
    assert!(header.is_module);
    assert!(header.prelude);
    assert_eq!(
        header.imports,
        vec![
            ImportSpec {
                module: "Foo.Bar".into(),
                is_public: true,
                is_meta: true,
                import_all: true,
            },
            ImportSpec {
                module: "Baz_1.Q'".into(),
                is_public: false,
                is_meta: false,
                import_all: false,
            },
        ]
    );
    assert_eq!(
        imported_modules("/--/ -/\ndef «β» : Nat := 1\n"),
        Some(vec![])
    );
    assert_eq!(parse_header("import «Escaped.Mod»\ndef x := 1\n"), None);
    assert_eq!(
        parse_header_prefix("import Foo.Ba", true),
        PrefixHeader::Incomplete
    );
    assert_eq!(
        parse_header_prefix("/- unclosed /- comment", true),
        PrefixHeader::Incomplete
    );
    assert_eq!(
        parse_header_prefix("public meta imp", true),
        PrefixHeader::Incomplete
    );
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir();
        loop {
            let ticket = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("leanwisp-{prefix}-{}-{ticket}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return TempDir(path.canonicalize().unwrap()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("cannot create {}: {e}", path.display()),
            }
        }
    }

    fn file(&self, name: &str, mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn adapter_search_prefers_the_configured_then_path_then_libexec() {
    let dir = TempDir::new("search");
    let configured = dir.file("own/adapter", 0o755);
    let on_path = dir.file("path/leanwisp-syntax", 0o755);
    let bundled = dir.file("pkg/libexec/leanwisp-syntax", 0o755);
    let source = dir.file("native/Format.lean", 0o644);
    dir.file("plain/leanwisp-syntax", 0o644);
    let search = |configured: Option<&Path>, path: &[&str], executable: &str| Search {
        configured: configured.map(ToOwned::to_owned),
        path: path.iter().map(|name| dir.0.join(name)).collect(),
        executable: Some(dir.0.join(executable)),
        source: None,
    };
    let found = |search: Search| search.locate().unwrap();
    let executable = |path: &PathBuf| SyntaxAdapter::Executable(path.clone());
    assert_eq!(
        found(search(Some(&configured), &["path"], "pkg/bin/leanwisp")),
        executable(&configured)
    );
    assert_eq!(
        found(search(
            Some(Path::new("leanwisp-syntax")),
            &["plain", "path"],
            "other/bin/leanwisp"
        )),
        executable(&on_path)
    );
    // An empty LEANWISP_SYNTAX counts as unset, and a file that is not executable is skipped.
    assert_eq!(
        found(search(
            Some(Path::new("")),
            &["plain", "path"],
            "pkg/bin/leanwisp"
        )),
        executable(&on_path)
    );
    assert_eq!(
        found(search(None, &["plain"], "pkg/bin/leanwisp")),
        executable(&bundled)
    );
    // A configured adapter that is missing never falls back to another one.
    assert!(matches!(
        search(Some(&dir.0.join("missing")), &["path"], "pkg/bin/leanwisp").locate(),
        Err(Error::AdapterMissing(_))
    ));
    let mut relative = search(None, &[], "other/bin/leanwisp");
    relative.path = vec![PathBuf::new(), PathBuf::from(".")];
    let message = relative.locate().unwrap_err().to_string();
    for part in [
        "LEANWISP_SYNTAX",
        "PATH",
        "libexec",
        "lake -d native build",
        "Nix",
    ] {
        assert!(message.contains(part), "{message}");
    }
    relative.source = Some(source.clone());
    assert_eq!(found(relative), SyntaxAdapter::Source(source));
}

#[test]
fn a_silent_or_unread_adapter_is_stopped_at_the_time_limit() {
    let limit = Duration::from_millis(200);
    let large = "x".repeat(1 << 20);
    for (script, source) in [
        ("read _; sleep 60", "def a := 1\n"),
        ("sleep 60 & wait", "def a := 1\n"),
        ("sleep 60", large.as_str()),
    ] {
        let started = std::time::Instant::now();
        let mut adapter = mock_adapter(script);
        adapter.timeout = limit;
        let error = format_with(&mut adapter, source, 100).unwrap_err();
        assert!(
            matches!(error, Error::Timeout(found) if found == limit),
            "{error}"
        );
        assert!(!adapter.synchronized);
        drop(adapter);
        assert!(started.elapsed() < Duration::from_secs(30));
    }
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 60"]);
    assert!(
        process::output_within(&mut command, limit)
            .unwrap()
            .is_none()
    );
    let mut command = Command::new("sh");
    command.args(["-c", "echo out; exit 3"]);
    let output = process::output_within(&mut command, Duration::from_secs(60))
        .unwrap()
        .unwrap();
    assert_eq!(
        (output.stdout, output.status.code()),
        (b"out\n".to_vec(), Some(3))
    );
}

#[test]
fn descendants_of_an_exited_child_are_killed() {
    let dir = TempDir::new("descendants");
    let script = |marker: &str| {
        let marker = dir.0.join(marker);
        format!(
            "(sleep 2; : > '{}') > /dev/null & echo out",
            marker.display()
        )
    };

    let mut command = Command::new("sh");
    command.args(["-c", &script("output")]);
    let output = process::output_within(&mut command, Duration::from_secs(60))
        .unwrap()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"out\n");

    let mut adapter = mock_adapter(&script("pool"));
    assert!(process::exited(&mut adapter.child, true).unwrap());
    assert!(process::exited(&mut adapter.child, false).unwrap());
    let mut pool = Pool::default();
    pool.put(None, adapter);
    assert!(pool.adapters.is_empty());

    std::thread::sleep(Duration::from_secs(3));
    assert!(!dir.0.join("output").exists());
    assert!(!dir.0.join("pool").exists());
}

#[test]
fn projects_pinned_to_another_lean_version_are_rejected() {
    let dir = TempDir::new("toolchain");
    let project = dir.0.join("sub/project");
    std::fs::create_dir_all(&project).unwrap();
    let pin = dir.0.join("lean-toolchain");
    let check = |overridden| toolchain::check_with(Some(&project), overridden);
    for (text, accepted) in [
        (supported_toolchain(), true),
        ("leanprover/lean4:4.35.0\n", true),
        ("v4.35.0", true),
        ("4.35.0", true),
        ("stable", true),
        ("leanprover/lean4:stable\n", true),
        ("my-local-build", true),
        ("leanprover/lean4:v4.34.0\n", false),
        ("leanprover/lean4:v4.35.0-rc1\n", false),
        ("v4.36.0", false),
        ("leanprover/lean4:nightly-2026-12-01", false),
        ("leanprover/lean4-pr-releases:pr-release-12345", false),
    ] {
        std::fs::write(&pin, text).unwrap();
        assert_eq!(check(false).is_ok(), accepted, "{text}");
        assert!(check(true).is_ok(), "{text}");
    }
    let message = check(false).unwrap_err().to_string();
    assert!(message.contains("pr-release-12345"), "{message}");
    assert!(message.contains(supported_toolchain()), "{message}");
    assert!(message.contains("LEAN_SYSROOT"), "{message}");
}

#[test]
fn groups_count_their_following_context() {
    use serde_json::json;
    let doc = json!([
        "append",
        [
            "group",
            [
                "append",
                ["text", "123456"],
                ["append", ["line"], ["text", "789"]]
            ],
            false
        ],
        ["text", " tail"]
    ]);
    assert_eq!(render_marked(&doc, 12).0, "123456\n789 tail\n");
}
