use leanwisp::{Error, Formatted, Formatter, KeptMode, Options};

fn format_document(source: &str, width: usize) -> Result<Formatted, Error> {
    let options = Options {
        width,
        ..Options::default()
    };
    Formatter::new()?.format(source, &options)
}

/// Format a source whose commands all have a canonical layout.
fn format_source(source: &str, width: usize) -> Result<String, Error> {
    let result = format_document(source, width)?;
    assert!(result.kept.is_empty(), "{:?}", result.kept);
    Ok(result.source)
}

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

    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl std::ops::Deref for TempDir {
    type Target = std::path::Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AsRef<std::path::Path> for TempDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stable(source: &str, width: usize) -> String {
    let result = format_source(source, width).unwrap();
    assert_eq!(format_source(&result, width).unwrap(), result);
    result
}

fn unchanged(source: &str) {
    assert_eq!(stable(source, 100), source);
}

#[test]
fn declaration_layout() {
    let result = stable(
        "import Std\ndef double(n:Nat):Nat:=n+n\n\n\n\ndef answer:Nat:=42\ndef next:Nat:=43\n",
        100,
    );
    assert_eq!(
        result,
        "import Std\ndef double (n : Nat) : Nat := n + n\n\ndef answer : Nat := 42\ndef next : Nat := 43\n"
    );
}

#[test]
fn proofs_do_match_structures() {
    for source in [
        "example (p q : Prop) (hp : p) (hq : q) : p ∧ q := by\n     constructor\n     · exact hp\n     · exact hq\n",
        "def action : IO Unit := do\n    let x := 1\n    IO.println x\n",
        "def f (x : Nat) : Nat :=\n match x with\n | 0 => 1\n | n+1 => n\n",
        "structure Person where\n    name : String\n    age : Nat\n",
        "namespace Foo\ndef x:Nat:=3\nend Foo\n",
    ] {
        stable(source, 80);
    }
}

#[test]
fn width_changes_layout() {
    let source = "def values : List Nat := [111111, 222222, 333333, 444444, 555555, 666666]\n";
    let wide = stable(source, 100);
    let narrow = stable(source, 35);
    assert_ne!(wide, narrow);
    assert!(narrow.lines().count() > wide.lines().count(), "{narrow}");
}

#[test]
fn comment_and_literal_contents() {
    for source in [
        "-- before\ndef x:Nat:=3 -- after\n-- eof\n",
        "/- outer /- inner -/ unchanged -/\ndef x : Nat := 3\n",
        "def s : String := \"not -- a comment : :=\"\n",
        "def s : String := r#\"raw : -- /- text\"#\n",
        "def c : Char := ':'\n",
        "/-- Documentation. -/\ndef «a:b» : Nat := 3\n",
        "def s : String := \"first\n  second\"\n",
        "def s := s!\"result {(3:Nat)}\"\n",
    ] {
        stable(source, 80);
    }
}

#[test]
fn preserves_spaces_inside_a_trailing_comment() {
    for eol in ["", "\n", "\r\n\r\n"] {
        let source = format!("def x:Nat:=3\n/- outer /- nested -/ -/\n-- trailing \t {eol}");
        assert_eq!(
            stable(&source, 80),
            "def x : Nat := 3\n/- outer /- nested -/ -/\n-- trailing \t \n"
        );
    }
}

#[test]
fn imported_and_local_notation() {
    stable("import Lean\ndef x : Nat := 3\n", 100);
    let result = stable("infixl:65 \" +++ \" => Nat.add\n#check 1+++2\n", 80);
    assert!(result.contains("+++"));
}

#[test]
fn practice_and_large_fixture() {
    for source in [
        include_str!("fixtures/Basics.lean"),
        include_str!("fixtures/PracticeBasics.lean"),
        include_str!("fixtures/PracticeProofs.lean"),
    ] {
        stable(source, 80);
    }
}

#[test]
fn invalid_input_is_rejected() {
    for source in ["#eval (", "/- unclosed", "import Missing.Leanwisp.Module\n"] {
        assert!(format_source(source, 80).is_err());
    }
    assert!(format_source("#check Nat", 5).is_err());
}

#[test]
fn canonical_golden() {
    assert_eq!(
        stable("def double(n:Nat):Nat:=n+n\ndef answer:Nat:=\n  42", 100),
        "def double (n : Nat) : Nat := n + n\ndef answer : Nat := 42\n"
    );
}

#[test]
fn long_module() {
    let source: String = (0..150)
        .map(|i| format!("def number{i}:Nat:={i}\n"))
        .collect();
    let result = stable(&source, 80);
    assert_eq!(result.matches("def number").count(), 150);
}

#[test]
fn compile_formatted_fixtures() {
    let dir = TempDir::new("build");
    for (name, source) in [
        ("Basics", include_str!("fixtures/Basics.lean")),
        ("Proofs", include_str!("fixtures/PracticeProofs.lean")),
    ] {
        let file = dir.join(format!("{name}.lean"));
        std::fs::write(&file, stable(source, 80)).unwrap();
        let output = std::process::Command::new("lean")
            .arg(&file)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
}

#[test]
fn cli_and_lake_project() {
    use std::process::Command;
    let dir = TempDir::new("project");
    std::fs::write(
        dir.join("lakefile.toml"),
        "name = \"fixture\"\n[[lean_lib]]\nname = \"Support\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("Support.lean"),
        "notation \"answer!\" => (42 : Nat)\n",
    )
    .unwrap();
    let build = Command::new("lake")
        .args(["build", "Support"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        build.status.success(),
        "{}{}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    let file = dir.join("Example.lean");
    let source = "import Support\n#check answer!\ndef x:Nat:=3\n";
    std::fs::write(&file, source).unwrap();
    let binary = env!("CARGO_BIN_EXE_leanwisp");
    let cache = dir.join("cache");
    let check = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "check-source", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert_eq!(
        check.status.code(),
        Some(254),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
    let write = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "format-source", "--file"])
        .arg(&file)
        .arg("--write")
        .output()
        .unwrap();
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    let check = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "check-source", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    let relative = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "check-source", "--file", "Example.lean"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        relative.status.success(),
        "{}",
        String::from_utf8_lossy(&relative.stderr)
    );
    for args in [
        vec!["help"],
        vec!["source", "help"],
        vec!["source", "format-source", "--help"],
        vec!["source", "format-source", "help"],
        vec!["source", "check-source", "help"],
        vec!["cache", "help"],
        vec!["cache", "clear", "help"],
    ] {
        assert!(
            Command::new(binary)
                .env("XDG_CACHE_HOME", &cache)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    }
    assert_eq!(
        Command::new(binary)
            .env("XDG_CACHE_HOME", &cache)
            .args(["source", "format-source"])
            .output()
            .unwrap()
            .status
            .code(),
        Some(252)
    );

    use std::io::Write;
    use std::process::Stdio;
    std::fs::write(dir.join("leanwisp.toml"), "line-width = 40\n").unwrap();
    let buffer = "import /- before /- nested -/ after -/ Support\n#check answer!\ndef values : List Nat := [111111, 222222, 333333, 444444]\n";
    let virtual_name = dir.join("unsaved/subdir/Editor.lean");
    let editor = || {
        let mut child = Command::new(binary)
            .env("XDG_CACHE_HOME", &cache)
            .args([
                "--output",
                "text",
                "source",
                "format-source",
                "--source",
                "file:///dev/stdin",
                "--stdin-filename",
            ])
            .arg(&virtual_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(buffer.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let preview = editor();
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let formatted = String::from_utf8(preview.stdout).unwrap();
    assert!(
        formatted
            .lines()
            .filter(|line| !line.starts_with("import"))
            .all(|line| line.chars().count() <= 40),
        "{formatted}"
    );
    assert!(!virtual_name.exists());
    let uri_input = dir.join("Actual.lean");
    std::fs::write(&uri_input, buffer).unwrap();
    let uri = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["--output", "text", "source", "format-source", "--source"])
        .arg(format!("file://{}", uri_input.display()))
        .output()
        .unwrap();
    assert!(
        uri.status.success(),
        "{}",
        String::from_utf8_lossy(&uri.stderr)
    );
    assert_eq!(uri.stdout, formatted.as_bytes());
    assert_eq!(std::fs::read_to_string(uri_input).unwrap(), buffer);

    let invalid = Command::new(binary)
        .args([
            "source",
            "format-source",
            "--source",
            "#check Nat",
            "--stdin-filename",
        ])
        .arg(&virtual_name)
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(252));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("--stdin-filename requires"));

    // The import wrapped in nested, inline trivia must still be stamped. A stale
    // cache hit would incorrectly succeed after removing the Lake dependency.
    std::fs::remove_file(dir.join(".lake/build/lib/lean/Support.olean")).unwrap();
    let missing = editor();
    assert_eq!(missing.status.code(), Some(254), "{missing:?}");
    assert!(String::from_utf8_lossy(&missing.stderr).contains("Support"));
}

#[test]
fn proof_and_comment_golden() {
    let source = "-- before\nexample (p q:Prop) (hp:p) (hq:q):p ∧ q:=by\n    constructor\n    · exact hp -- first\n    · exact hq\n-- after\n";
    let result = stable(source, 100);
    assert!(result.contains(":= by\n  constructor"), "{result}");
    for comment in ["-- before", "-- first", "-- after"] {
        assert_eq!(result.matches(comment).count(), 1, "{result}");
    }
    assert!(result.contains("  · exact hp"), "{result}");
}

#[test]
fn formatter_adapter_source() {
    let source = include_str!("../native/Format.lean");
    let first = format_document(source, 100).unwrap();
    assert!(
        first.kept.iter().all(|k| k.mode != KeptMode::Source),
        "{:?}",
        first.kept
    );
    let second = format_document(&first.source, 100).unwrap();
    assert_eq!(second.source, first.source);
}

#[test]
fn exit_does_not_drop_following_source() {
    let result = stable(
        "#exit\n-- keep the following code\ndef later:Nat:=42\n",
        100,
    );
    assert!(result.contains("def later : Nat"), "{result}");
    assert!(result.contains("-- keep the following code"), "{result}");
}

#[test]
fn mathlib_comment_boundaries() {
    let source = "/-!\n# Basic operations\n\nModule documentation.\n-/\n\nstructure Entry where\n  value : Nat\n\n-- Shortcut instances\ndef entry:Entry:={value:=3}\n";
    let result = stable(source, 80);
    assert!(
        result.starts_with("/-!\n# Basic operations\n\nModule documentation.\n-/\n"),
        "{result}"
    );
    assert!(
        result.contains("\n\n-- Shortcut instances\ndef entry"),
        "{result}"
    );
}

#[test]
fn notation_can_reference_unelaborated_declaration() {
    stable(
        "namespace Local\ndef combine := Nat.add\ninfixl:65 \" +++ \" => combine\n#check 1+++2\nend Local\n",
        80,
    );
}

#[test]
fn wrapped_semicolon_proof_starts_below_by() {
    let source =
        "theorem repeated_true : True := by trivial; trivial; trivial; trivial; trivial; trivial\n";
    let result = stable(source, 40);
    assert!(result.contains(":= by\n  "), "{result}");
}

#[test]
fn preserve_identifier_spelling() {
    let result = stable("def Prop.exists : Nat := 3\n#check Prop.exists\n", 80);
    assert!(result.contains("Prop.exists"), "{result}");
    assert!(!result.contains("«Prop»"), "{result}");
}

#[test]
fn inherit_doc_on_local_notation() {
    let result = stable(
        "namespace Local\ndef combine := Nat.add\n@[inherit_doc] infixl:65 \" +++ \" => combine\n#check 1+++2\nend Local\n",
        80,
    );
    assert!(result.contains("@[inherit_doc]"), "{result}");
}

#[test]
fn do_pattern_let_continuation_is_outside_failure_branch() {
    let source = "def first (xs : List Nat) : Option Nat := do\n  let x :: _ := xs | return none\n  return some x\n";
    let result = stable(source, 80);
    assert!(result.contains("\n  return some x"), "{result}");
}

#[test]
fn by_introducer_counts_toward_line_width() {
    let source = "theorem some_very_long_theorem_name (a b : Nat) : a + b = b + a := by\n  exact Nat.add_comm a b\n";
    let result = stable(source, 60);
    assert!(
        result.lines().all(|line| line.chars().count() <= 60),
        "{result}"
    );
}

#[test]
fn preserve_ascii_operator_spelling() {
    let result = stable("#check (3>=2)\n#check (2<=3)\n", 80);
    assert!(result.contains("3 >= 2"), "{result}");
    assert!(result.contains("2 <= 3"), "{result}");
}

#[test]
fn layout_does_not_depend_on_source_line_breaks() {
    let canonical = "theorem bar (a b : Nat) : a + b = b + a := Nat.add_comm a b\n";
    for source in [
        "theorem bar (a b : Nat) :\n    a + b = b + a :=\n  Nat.add_comm a b\n",
        "theorem bar (a b : Nat) : a + b = b + a :=\n  Nat.add_comm\n    a b\n",
        canonical,
    ] {
        assert_eq!(stable(source, 100), canonical);
    }
    let proof = "example (p : Prop) (hp : p) : p ∧ p := by constructor <;> exact hp\n";
    assert_eq!(
        stable(
            "example (p : Prop) (hp : p) : p ∧ p := by\n  constructor <;>\n  exact hp\n",
            100
        ),
        proof
    );
    let wide = stable(
        "theorem foo (h : 1 < 2) :\n    1 < 2 := by\n      exact h\n",
        100,
    );
    assert_eq!(wide, "theorem foo (h : 1 < 2) : 1 < 2 := by exact h\n");
}

#[test]
fn style_guide_declarations() {
    assert_eq!(
        stable("@[simp] theorem two : 2 = 2 := by\n  skip\n  rfl\n", 100),
        "@[simp]\ntheorem two : 2 = 2 := by\n  skip\n  rfl\n"
    );
    assert_eq!(
        stable("@[simp]\ntheorem one : 1 = 1 := rfl\n", 100),
        "@[simp] theorem one : 1 = 1 := rfl\n"
    );
    let long = stable(
        "@[simp] theorem two (a b c d e f g h : Nat) (h1 : a + b + c + d = e + f + g + h) : a + b + c + d = e + f + g + h := h1\n",
        100,
    );
    assert_eq!(
        long,
        "@[simp]\ntheorem two (a b c d e f g h : Nat) (h1 : a + b + c + d = e + f + g + h) :\n    a + b + c + d = e + f + g + h := h1\n"
    );
    let proof = stable(
        "theorem some_very_long_theorem_name_here (a b : Nat) : a + b = b + a ∧ b + a = a + b ∧ True := by exact ⟨Nat.add_comm a b, Nat.add_comm b a, trivial⟩\n",
        100,
    );
    assert!(
        proof.ends_with(":= by\n  exact ⟨Nat.add_comm a b, Nat.add_comm b a, trivial⟩\n"),
        "{proof}"
    );
    assert_eq!(
        stable("instance : Inhabited Nat where default := 0\n", 100),
        "instance : Inhabited Nat where\n  default := 0\n"
    );
}

#[test]
fn style_guide_blocks() {
    unchanged("def g (n : Nat) : Nat := Id.run do\n  let mut x := n\n  x := x + 1\n  return x\n");
    assert_eq!(
        stable(
            "def g (n : Nat) : Nat :=\n  Id.run do\n      let x := n\n      return x\n",
            100
        ),
        "def g (n : Nat) : Nat := Id.run do\n  let x := n\n  return x\n"
    );
    unchanged(
        "def f (k : Nat) (args : Array Nat) : Array Nat :=\n  if k == 1 then args\n  else if k == 2 then\n    let (a, b) := (args[0]!, args[1]!)\n    #[a, b]\n  else args\n",
    );
    unchanged("inductive Color where\n  | red\n  | green\n  deriving Repr\n");
    unchanged("def empty : List Nat := {}\n");
    assert_eq!(
        stable(
            "example : True := by\n  first\n  | trivial\n  | simp\n",
            100
        ),
        "example : True := by first | trivial | simp\n"
    );
    unchanged("example (a : Nat) : (haveI := a; a) = a := rfl\n");
}

#[test]
fn unsupported_and_disabled_commands_keep_their_source() {
    let source = "import Lean\nsyntax \"twice! \" term : term\nmacro_rules\n  | `(twice! $x) => `($x  +  $x)\ndef a:Nat:=twice! 3\n-- leanwisp: off\ndef   keep  :  Nat:=1\n-- leanwisp: on\ndef b:Nat:=2\n";
    let result = format_document(source, 100).unwrap();
    assert!(result.source.contains("`($x  +  $x)"), "{}", result.source);
    assert!(
        result.source.contains("def a : Nat := twice! 3"),
        "{}",
        result.source
    );
    assert!(
        result.source.contains("def   keep  :  Nat:=1"),
        "{}",
        result.source
    );
    assert!(
        result.source.contains("def b : Nat := 2"),
        "{}",
        result.source
    );
    let lines: Vec<_> = result.kept.iter().map(|k| (k.line, k.mode)).collect();
    assert_eq!(
        lines,
        vec![(3, KeptMode::Source), (7, KeptMode::Source)],
        "{:?}",
        result.kept
    );
    assert_eq!(
        format_document(&result.source, 100).unwrap().source,
        result.source
    );
}

#[test]
fn cli_formats_paths_with_project_config() {
    use std::process::Command;
    let dir = TempDir::new("paths");
    std::fs::create_dir_all(dir.join("src/.hidden")).unwrap();
    std::fs::write(dir.join("leanwisp.toml"), "line-width = 40\n").unwrap();
    let long = "def values : List Nat := [111111, 222222, 333333, 444444]\n";
    std::fs::write(dir.join("src/A.lean"), long).unwrap();
    std::fs::write(dir.join("src/B.lean"), "def b : Nat := 2\n").unwrap();
    std::fs::write(dir.join("src/.hidden/C.lean"), "def   c:Nat:=3\n").unwrap();
    let binary = env!("CARGO_BIN_EXE_leanwisp");
    let cache = dir.join("cache");
    let check = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "check-source", "--paths"])
        .arg(dir.join("src"))
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(254));
    let report: serde_json::Value = serde_json::from_slice(&check.stdout).unwrap();
    let files = report["Files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{report}");
    assert_eq!(files[0]["Changed"], true, "{report}");
    assert_eq!(files[1]["Changed"], false, "{report}");
    let write = Command::new(binary)
        .env("XDG_CACHE_HOME", &cache)
        .args(["source", "format-source", "--write", "--paths"])
        .arg(dir.join("src"))
        .output()
        .unwrap();
    assert!(
        write.status.success(),
        "{}",
        String::from_utf8_lossy(&write.stderr)
    );
    let formatted = std::fs::read_to_string(dir.join("src/A.lean")).unwrap();
    assert!(
        formatted.lines().all(|l| l.chars().count() <= 40),
        "{formatted}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("src/.hidden/C.lean")).unwrap(),
        "def   c:Nat:=3\n"
    );
}

#[cfg(unix)]
#[test]
fn paths_skip_special_files_reject_symlinks_and_deduplicate() {
    use std::os::unix::{fs::symlink, net::UnixListener};
    use std::process::Command;
    let dir = TempDir::new("traversal");
    let sources = dir.join("src");
    std::fs::create_dir_all(&sources).unwrap();
    let file = sources.join("A.lean");
    std::fs::write(&file, "def x:Nat:=3\n").unwrap();
    let socket = sources.join("socket.lean");
    let _listener = UnixListener::bind(&socket).unwrap();
    let alias = dir.join("alias");
    symlink(&sources, &alias).unwrap();
    let link = sources.join("link.lean");
    symlink(&file, &link).unwrap();

    let run = |paths: &[&std::path::Path]| {
        Command::new(env!("CARGO_BIN_EXE_leanwisp"))
            .args([
                "source",
                "format-source",
                "--no-cache",
                "--write",
                "--paths",
            ])
            .args(paths)
            .output()
            .unwrap()
    };
    for invalid in [&alias, &alias.join(""), &link, &socket] {
        let result = run(&[invalid]);
        assert_eq!(result.status.code(), Some(254), "{result:?}");
        assert!(result.stdout.is_empty(), "{result:?}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "def x:Nat:=3\n");

    let result = run(&[&sources, &file, &sources.join("../src/A.lean")]);
    assert!(result.status.success(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    let files = report["Files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{report}");
    assert_eq!(files[0]["Path"], file.to_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(&link).unwrap(),
        "def x : Nat := 3\n"
    );
}

#[test]
fn cli_reuses_cached_results() {
    use std::process::Command;
    let dir = TempDir::new("cache");
    let file = dir.join("Cached.lean");
    std::fs::write(&file, "def cached:Nat:=1\n").unwrap();
    let binary = env!("CARGO_BIN_EXE_leanwisp");
    let run = |args: &[&str]| {
        let output = Command::new(binary)
            .env("XDG_CACHE_HOME", dir.join("cache"))
            .args(["--output", "text", "source", "format-source", "--file"])
            .arg(&file)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let first = run(&[]);
    assert_eq!(first, "def cached : Nat := 1\n");
    assert_eq!(
        std::fs::read_dir(dir.join("cache/leanwisp"))
            .unwrap()
            .count(),
        1
    );
    assert_eq!(run(&[]), first);
    assert_eq!(run(&["--no-cache"]), first);
    std::fs::write(&file, "def cached:Nat:=2\n").unwrap();
    assert_eq!(run(&[]), "def cached : Nat := 2\n");
}

#[test]
fn paths_reuse_one_process_for_shared_imports() {
    use std::process::Command;
    let dir = TempDir::new("shared");
    for i in 0..4 {
        std::fs::write(
            dir.join(format!("S{i}.lean")),
            format!("import Lean\ndef s{i}:Nat:={i}\n"),
        )
        .unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_leanwisp"))
        .args([
            "--output",
            "text",
            "source",
            "format-source",
            "--no-cache",
            "--jobs",
            "1",
            "--write",
            "--paths",
        ])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for i in 0..4 {
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("S{i}.lean"))).unwrap(),
            format!("import Lean\ndef s{i} : Nat := {i}\n")
        );
    }
}

#[test]
fn imported_modules_skip_comments_in_the_header() {
    assert_eq!(
        leanwisp::imported_modules(
            "/- a -- b -/\nmodule -- shake: keep-all\n\npublic import A.B -- note\nimport C\n\ndef x := 1\n"
        ),
        Some(vec!["A.B".to_owned(), "C".to_owned()])
    );
    assert_eq!(
        leanwisp::imported_modules("/-\nCopyright\n-/\nmodule\n\npublic import D\n"),
        Some(vec!["D".to_owned()])
    );
    assert_eq!(
        leanwisp::imported_modules(
            "module /- /- import Z -/ -/ prelude public\nmeta import A.B\nimport all C import /- x -/ D\n/-! docs -/\ndef x := 1"
        ),
        Some(vec!["A.B".into(), "C".into(), "D".into()])
    );
    assert_eq!(leanwisp::imported_modules("import «strange.name»\n"), None);
    assert_eq!(leanwisp::imported_modules("import /- missing end"), None);
}

#[test]
fn structure_update_fields_align_after_with() {
    let fields = [
        "aaaaaaaaaaaa",
        "bbbbbbbbbbbb",
        "cccccccccccc",
        "dddddddddddd",
        "eeeeeeeeeeee",
    ];
    let source = format!(
        "structure P where\n{}\ndef f (p : P) ({} : Nat) : P :=\n  {{ p with {}, ffffffffffff := 1, gggggggggggg }}\n",
        fields
            .iter()
            .chain(&["ffffffffffff", "gggggggggggg"])
            .map(|f| format!("  {f} : Nat"))
            .collect::<Vec<_>>()
            .join("\n"),
        fields
            .iter()
            .chain(&["gggggggggggg"])
            .copied()
            .collect::<Vec<_>>()
            .join(" "),
        fields.join(", "),
    );
    let result = format_document(&source, 100).unwrap();
    assert!(result.kept.is_empty(), "{:?}", result.kept);
    assert!(
        result.source.ends_with(
            "  { p with aaaaaaaaaaaa, bbbbbbbbbbbb, cccccccccccc, dddddddddddd, eeeeeeeeeeee, ffffffffffff := 1,\n           gggggggggggg }\n"
        ),
        "{}",
        result.source
    );
}

#[test]
fn paths_format_files_with_different_imports_in_one_process() {
    use std::process::Command;
    let dir = TempDir::new("imports");
    let sources = [
        (
            "A.lean",
            "import Lean\nopen Lean in\ndef a:Name:=`x\n",
            "import Lean\nopen Lean in\ndef a : Name := `x\n",
        ),
        ("B.lean", "def b:Nat:=1\n", "def b : Nat := 1\n"),
        (
            "C.lean",
            "import Std\ndef c:Std.HashMap Nat Nat:={}\n",
            "import Std\ndef c : Std.HashMap Nat Nat := {}\n",
        ),
        (
            "D.lean",
            "import Lean\ndef d:Nat:=2\n",
            "import Lean\ndef d : Nat := 2\n",
        ),
    ];
    for (name, source, _) in sources {
        std::fs::write(dir.join(name), source).unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_leanwisp"))
        .args([
            "source",
            "format-source",
            "--no-cache",
            "--jobs",
            "1",
            "--write",
            "--paths",
        ])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (name, _, expected) in sources {
        assert_eq!(
            std::fs::read_to_string(dir.join(name)).unwrap(),
            expected,
            "{name}"
        );
    }
}

#[test]
fn cache_validates_entries_permissions_xdg_fallback_and_stale_cleanup() {
    use std::process::Command;
    let bin = env!("CARGO_BIN_EXE_leanwisp");
    let dir = TempDir::new("cache-sec");
    let home = dir.join("home");
    let xdg = dir.join("xdg");
    std::fs::create_dir_all(&home).unwrap();

    let file = dir.join("Main.lean");
    std::fs::write(&file, "def a:Nat:=1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let out = Command::new(bin)
        .current_dir(&dir)
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", &xdg)
        .args(["source", "format-source", "--write", "--paths"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "def a : Nat := 1\n"
    );

    let cache_root = xdg.join("leanwisp");
    let version_dir = std::fs::read_dir(&cache_root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let entry_path = std::fs::read_dir(&version_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o755
        );
        assert_eq!(
            std::fs::metadata(&cache_root).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&version_dir)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(&entry_path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    let stale = cache_root.join("0.0.0+0123456789abcdef");
    std::fs::create_dir_all(&stale).unwrap();
    std::fs::write(stale.join("old.json"), "{}").unwrap();
    let foreign = cache_root.join("notes+todo");
    std::fs::create_dir_all(&foreign).unwrap();
    let tampered = std::fs::read_to_string(&entry_path)
        .unwrap()
        .replace("def a : Nat := 1\\n", "def tampered : Nat := 999\\n");
    std::fs::write(&entry_path, tampered).unwrap();
    std::fs::write(&file, "def a:Nat:=1\n").unwrap();

    let out2 = Command::new(bin)
        .current_dir(&dir)
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", &xdg)
        .args(["source", "format-source", "--write", "--paths"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(out2.status.success());
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "def a : Nat := 1\n"
    );
    assert!(!stale.exists());
    assert!(foreign.exists());

    for bad_xdg in ["", "rel-cache"] {
        let out3 = Command::new(bin)
            .current_dir(&dir)
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", bad_xdg)
            .args(["source", "format-source", "--source", "def b:Nat:=2\n"])
            .output()
            .unwrap();
        assert!(out3.status.success());
    }
    assert!(!dir.join("leanwisp").exists());
    assert!(!dir.join("rel-cache").exists());
    assert!(home.join(".cache/leanwisp").is_dir());
}

#[test]
fn adapter_skips_eval_elaboration_guards_stdout_and_handles_scoped_notation() {
    let eval_src = "#eval open Nat in IO.println \"SIDE_EFFECT_MARKER\"\ndef x:Nat:=1\n";
    let eval_out = stable(eval_src, 80);
    assert_eq!(
        eval_out,
        "#eval open Nat in IO.println \"SIDE_EFFECT_MARKER\"\ndef x : Nat := 1\n"
    );

    let scoped = "set_option quotPrecheck false in\ninfixl:65 \" +++ \" => Nat.add\n#check 1+++2\n";
    let scoped_out = stable(scoped, 80);
    assert!(scoped_out.contains("+++"), "{scoped_out}");
}

#[test]
fn disabled_blocks_id_run_do_large_fill_and_string_comment_markers() {
    let disabled = concat!(
        "def before:Nat:=1\n",
        "-- leanwisp: off\n",
        "example : True ∧ True := by trivial;\n",
        "                            trivial\n",
        "-- leanwisp: on\n",
        "def after:Nat:=2\n",
    );
    let doc = format_document(disabled, 80).unwrap();
    assert_eq!(doc.kept.len(), 1);
    assert!(
        doc.source
            .contains("by trivial;\n                            trivial"),
        "{}",
        doc.source
    );
    assert!(doc.source.starts_with("def before : Nat := 1\n"));
    assert!(doc.source.ends_with("def after : Nat := 2\n"));

    let id_run =
        "def g (n : Nat) : Nat := Id.run do\n  let mut acc := 0\n  acc := acc + n\n  return acc\n";
    for width in 31..=36 {
        let formatted = stable(id_run, width);
        assert!(
            formatted.contains("Id.run do"),
            "width {width}:\n{formatted}"
        );
    }

    let tricky = concat!(
        "def s1 : String := \"a\\n-- leanwisp: off\\nb\"\n",
        "def s2 : String := \"/- unclosed -- comment\"\n",
        "/- block\n-- leanwisp: off\n-/\n",
        "def formatted_after:Nat:=1+2\n",
    );
    let tricky_out = stable(tricky, 80);
    assert!(
        tricky_out.ends_with("def formatted_after : Nat := 1 + 2\n"),
        "{tricky_out}"
    );

    let elems = (0..2000)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let arr = format!("def xs : Array Nat := #[{elems}]\n");
    let arr_out = format_source(&arr, 80).unwrap();
    assert!(arr_out.contains("1999"));
}

#[test]
fn large_module_formats_on_two_mib_worker_stack() {
    let mut src = String::from("prelude\n");
    for i in 0..5000 {
        src.push_str(&format!("axiom a{i} : Type\n"));
    }
    let formatted = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || format_source(&src, 80).unwrap())
        .unwrap()
        .join()
        .unwrap();
    assert!(formatted.contains("axiom a4999 : Type\n"));
}

#[test]
fn crlf_empty_comment_only_no_newline_and_bom_inputs() {
    let crlf = "-- header\r\n/- multi\r\nline -/\r\n/- -/\r\n/--/ -/\r\ndef «α»:Nat:=1 -- end\r\n";
    let out = stable(crlf, 80);
    assert_eq!(
        out,
        "-- header\n/- multi\nline -/\n/- -/\n/-- / -/\ndef «α» : Nat := 1 -- end\n"
    );
    assert!(format_source("/--/\ndef x : Nat := 1\n", 80).is_err());
    assert_eq!(stable("", 80), "\n");
    assert_eq!(stable("-- only comment", 80), "-- only comment\n");
    assert_eq!(stable("def a:Nat:=1", 80), "def a : Nat := 1\n");

    let dir = TempDir::new("bom");
    let bom_file = dir.join("Bom.lean");
    let bom_src = "\u{feff}def a:Nat:=1\n";
    std::fs::write(&bom_file, bom_src).unwrap();
    let res = std::process::Command::new(env!("CARGO_BIN_EXE_leanwisp"))
        .args([
            "source",
            "format-source",
            "--no-cache",
            "--write",
            "--paths",
        ])
        .arg(&bom_file)
        .output()
        .unwrap();
    assert_eq!(res.status.code(), Some(254));
    assert_eq!(std::fs::read_to_string(&bom_file).unwrap(), bom_src);
}

#[test]
fn cli_table_output_partial_paths_errors_config_bounds_and_broken_pipe() {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let bin = env!("CARGO_BIN_EXE_leanwisp");

    let single = Command::new(bin)
        .args([
            "--output",
            "table",
            "source",
            "format-source",
            "--no-cache",
            "--source",
            "def a:Nat:=1\n",
        ])
        .output()
        .unwrap();
    assert!(single.status.success());
    let single_txt = String::from_utf8(single.stdout).unwrap();
    assert_eq!(single_txt, "Changed\tKept\ntrue\t0\n");

    let mix_dir = TempDir::new("mixed");
    let ok_file = mix_dir.join("Ok.lean");
    let bad_file = mix_dir.join("Bad.lean");
    std::fs::write(&ok_file, "def a:Nat:=1\n").unwrap();
    std::fs::write(&bad_file, "def broken :=\n").unwrap();

    let table_multi = Command::new(bin)
        .args([
            "--output",
            "table",
            "source",
            "format-source",
            "--no-cache",
            "--paths",
        ])
        .arg(&ok_file)
        .output()
        .unwrap();
    assert!(table_multi.status.success());
    let multi_txt = String::from_utf8(table_multi.stdout).unwrap();
    assert_eq!(multi_txt.lines().next(), Some("Status\tKept\tPath"));

    let partial = Command::new(bin)
        .args([
            "--output",
            "json",
            "source",
            "format-source",
            "--no-cache",
            "--write",
            "--paths",
        ])
        .arg(mix_dir.path())
        .output()
        .unwrap();
    assert_eq!(partial.status.code(), Some(254));
    assert_eq!(
        std::fs::read_to_string(&ok_file).unwrap(),
        "def a : Nat := 1\n"
    );
    assert_eq!(
        std::fs::read_to_string(&bad_file).unwrap(),
        "def broken :=\n"
    );
    assert!(String::from_utf8_lossy(&partial.stdout).contains("\"Error\""));

    let empty_dir = TempDir::new("empty");
    let empty_bad_width = Command::new(bin)
        .args(["source", "format-source", "--line-width", "5", "--paths"])
        .arg(empty_dir.path())
        .output()
        .unwrap();
    assert_eq!(empty_bad_width.status.code(), Some(254));

    for (w, ok) in [("19", false), ("20", true), ("300", true), ("301", false)] {
        let r = Command::new(bin)
            .args([
                "source",
                "format-source",
                "--no-cache",
                "--line-width",
                w,
                "--source",
                "def a:=1\n",
            ])
            .output()
            .unwrap();
        assert_eq!(r.status.success(), ok, "width {w}");
    }

    let cfg_dir = TempDir::new("cfg");
    let cfg_lean = cfg_dir.join("A.lean");
    std::fs::write(&cfg_lean, "def a:=1\n").unwrap();
    std::fs::write(cfg_dir.join("leanwisp.toml"), "unknown = 1\n").unwrap();
    let unk = Command::new(bin)
        .current_dir(&cfg_dir)
        .args(["source", "format-source", "--no-cache", "--paths"])
        .arg(&cfg_lean)
        .output()
        .unwrap();
    assert_eq!(unk.status.code(), Some(254));

    std::fs::write(cfg_dir.join("leanwisp.toml"), "line-width = 19\n").unwrap();
    let bad_cfg_w = Command::new(bin)
        .current_dir(&cfg_dir)
        .args(["source", "format-source", "--no-cache", "--paths"])
        .arg(&cfg_lean)
        .output()
        .unwrap();
    assert_eq!(bad_cfg_w.status.code(), Some(254));
    assert!(String::from_utf8_lossy(&bad_cfg_w.stderr).contains("leanwisp.toml"));

    let mut child = Command::new(bin)
        .args([
            "--output",
            "text",
            "source",
            "format-source",
            "--no-cache",
            "--source",
            "def a:Nat:=1\n",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let mut err_buf = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut err_buf)
        .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "status={status:?}, stderr={err_buf}");
    assert!(!err_buf.contains("panicked"), "{err_buf}");

    let mut paths_pipe = Command::new(bin)
        .args([
            "--output",
            "text",
            "source",
            "format-source",
            "--no-cache",
            "--paths",
        ])
        .arg(&ok_file)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    drop(paths_pipe.stdout.take());
    let mut paths_err = String::new();
    paths_pipe
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut paths_err)
        .unwrap();
    let paths_status = paths_pipe.wait().unwrap();
    assert!(
        paths_status.success(),
        "status={paths_status:?}, stderr={paths_err}"
    );
    assert!(!paths_err.contains("panicked"), "{paths_err}");
}

fn leanwisp(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_leanwisp"))
        .current_dir(dir)
        .env("XDG_CACHE_HOME", dir.join("xdg"))
        .args(args)
        .output()
        .unwrap()
}

fn json(output: &std::process::Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {output:?}"))
}

#[test]
fn options_that_cannot_be_combined_are_usage_errors() {
    let dir = TempDir::new("usage");
    std::fs::write(dir.join("A.lean"), "def a:Nat:=1\n").unwrap();
    for args in [
        &["source", "check-source", "--file", "A.lean", "--write"][..],
        &["source", "check-source", "--file", "A.lean", "--no-write"],
        &["source", "format-source", "--source", "def a:=1", "--write"],
        &["source", "format-source", "--stdin", "--write"],
        &["source", "format-source", "--stdin", "--file", "A.lean"],
        &[
            "source",
            "format-source",
            "--file",
            "A.lean",
            "--stdin-filename",
            "B.lean",
        ],
        &[
            "--output",
            "table",
            "source",
            "format-source",
            "--file",
            "A.lean",
            "--diff",
        ],
    ] {
        let output = leanwisp(&dir, args);
        assert_eq!(output.status.code(), Some(252), "{args:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{output:?}");
    }
    let help = leanwisp(&dir, &["source", "check-source", "--help"]);
    assert!(!String::from_utf8_lossy(&help.stdout).contains("--write"));
    assert_eq!(
        std::fs::read_to_string(dir.join("A.lean")).unwrap(),
        "def a:Nat:=1\n"
    );
}

#[test]
fn diff_and_stdin_report_the_changes() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let dir = TempDir::new("diff");
    std::fs::write(dir.join("A.lean"), "def a : Nat := 1\ndef b:Nat:=2\n").unwrap();
    std::fs::write(dir.join("B.lean"), "def c : Nat := 3\n").unwrap();
    let expected = "--- A.lean\n+++ A.lean\n@@ -1,2 +1,2 @@\n def a : Nat := 1\n-def b:Nat:=2\n+def b : Nat := 2\n";
    let text = |args: &[&str]| {
        let output = leanwisp(&dir, &[&["--output", "text", "source"], args].concat());
        (
            String::from_utf8(output.stdout).unwrap(),
            output.status.code(),
        )
    };
    let one = ["--diff", "--file", "A.lean"];
    let both = ["--diff", "--paths", "A.lean", "B.lean"];
    for (command, status) in [("check-source", Some(254)), ("format-source", Some(0))] {
        for input in [&one[..], &both] {
            assert_eq!(
                text(&[&[command], input].concat()),
                (expected.to_owned(), status)
            );
        }
    }
    let report = json(&leanwisp(
        &dir,
        &[&["source", "format-source"], &both[..]].concat(),
    ));
    assert_eq!(report["Files"][0]["Diff"], expected, "{report}");
    assert_eq!(report["Files"][1]["Diff"], "", "{report}");
    let plain = json(&leanwisp(
        &dir,
        &["source", "format-source", "--file", "A.lean"],
    ));
    assert!(plain.get("Diff").is_none(), "{plain}");

    let mut child = Command::new(env!("CARGO_BIN_EXE_leanwisp"))
        .args(["--output", "text", "source", "format-source", "--no-cache"])
        .args(["--stdin", "--stdin-filename"])
        .arg(dir.join("New.lean"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"def d:Nat:=4\n").unwrap();
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.stdout, b"def d : Nat := 4\n");
}

#[test]
fn cache_dir_and_cache_clear_touch_only_cache_entries() {
    let dir = TempDir::new("cache-clear");
    std::fs::write(dir.join("A.lean"), "def a:Nat:=1\n").unwrap();
    std::fs::create_dir_all(dir.join("own/keep+me")).unwrap();
    std::fs::write(dir.join("own/data.json"), "{}").unwrap();
    let names = || {
        let mut names: Vec<_> = std::fs::read_dir(dir.join("own"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let format = [
        "source",
        "format-source",
        "--file",
        "A.lean",
        "--cache-dir",
        "own",
    ];
    assert!(leanwisp(&dir, &format).status.success());
    assert_eq!(names().len(), 3, "{:?}", names());
    assert!(!dir.join("xdg").exists());

    let report = json(&leanwisp(&dir, &["cache", "clear", "--cache-dir", "own"]));
    assert_eq!(report["Removed"].as_array().unwrap().len(), 1, "{report}");
    assert_eq!(names(), ["data.json", "keep+me"]);
    // Clearing an empty or missing cache succeeds.
    for cache in ["own", "missing"] {
        let report = json(&leanwisp(&dir, &["cache", "clear", "--cache-dir", cache]));
        assert_eq!(report["Removed"].as_array().unwrap().len(), 0, "{report}");
    }

    // The configuration turns the cache off, and --cache turns it on again.
    std::fs::write(dir.join("leanwisp.toml"), "cache = false\n").unwrap();
    assert!(leanwisp(&dir, &format).status.success());
    assert_eq!(names().len(), 2);
    assert!(
        leanwisp(&dir, &[&format[..], &["--cache"]].concat())
            .status
            .success()
    );
    assert_eq!(names().len(), 3);
}

#[test]
fn configuration_excludes_paths_and_sets_jobs_and_timeout() {
    let dir = TempDir::new("exclude");
    for file in [
        "A.lean",
        "Generated.lean",
        "vendor/V.lean",
        "vendored/W.lean",
        "sub/X.lean",
        "sub/skip/Y.lean",
        "sub/vendor/Z.lean",
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "def a : Nat := 1\n").unwrap();
    }
    std::fs::write(
        dir.join("leanwisp.toml"),
        "exclude = [\"vendor\", \"./Generated.lean\", \"sub/X.lean\"]\njobs = 1\ntimeout = 60\n",
    )
    .unwrap();
    // The nearest configuration applies alone.
    std::fs::write(dir.join("sub/leanwisp.toml"), "exclude = [\"skip\"]\n").unwrap();
    let files = |args: &[&str]| {
        let args = [&["source", "check-source", "--no-cache", "--paths"], args].concat();
        let report = json(&leanwisp(&dir, &args));
        report["Files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["Path"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        files(&["."]),
        [
            "./A.lean",
            "./sub/X.lean",
            "./sub/vendor/Z.lean",
            "./vendored/W.lean"
        ]
    );
    // A path given on the command line is formatted.
    assert_eq!(files(&["vendor", "Generated.lean"]), ["Generated.lean"]);
    assert_eq!(files(&["vendor/V.lean"]), ["vendor/V.lean"]);

    for (text, message) in [
        ("exclude = [\"../other\"]\n", "exclude"),
        ("exclude = [\"\"]\n", "exclude"),
        ("exclude = [\"/abs\"]\n", "exclude"),
        ("timeout = 0\n", "timeout"),
        ("jobs = \"many\"\n", "jobs"),
    ] {
        std::fs::write(dir.join("leanwisp.toml"), text).unwrap();
        let output = leanwisp(&dir, &["source", "check-source", "--file", "A.lean"]);
        assert_eq!(output.status.code(), Some(254), "{text}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("leanwisp.toml") && stderr.contains(message),
            "{stderr}"
        );
    }
}

#[test]
fn fail_fast_skips_the_remaining_files_and_progress_goes_to_stderr() {
    let dir = TempDir::new("fail-fast");
    std::fs::write(dir.join("A.lean"), "def broken :=\n").unwrap();
    for name in ["B.lean", "C.lean"] {
        std::fs::write(dir.join(name), "def a:Nat:=1\n").unwrap();
    }
    let args = [
        "source",
        "format-source",
        "--no-cache",
        "--write",
        "--jobs",
        "1",
        "--paths",
        ".",
    ];
    let output = leanwisp(&dir, &[&args[..], &["--fail-fast", "--progress"]].concat());
    assert_eq!(output.status.code(), Some(254));
    let report = json(&output);
    let done = report["Files"].as_array().unwrap().len();
    assert_eq!(report["Skipped"], 3 - done, "{report}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("[1/3] "), "{stderr}");
    assert!(stderr.contains("error ./A.lean"), "{stderr}");

    let output = leanwisp(&dir, &args);
    assert_eq!(output.status.code(), Some(254));
    assert_eq!(json(&output)["Skipped"], 0);
    assert!(!String::from_utf8_lossy(&output.stderr).contains("[1/3]"));
    assert_eq!(
        std::fs::read_to_string(dir.join("C.lean")).unwrap(),
        "def a : Nat := 1\n"
    );
}

#[cfg(unix)]
#[test]
fn a_hanging_adapter_times_out_and_another_toolchain_is_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new("timeout");
    let adapter = dir.join("adapter");
    std::fs::write(&adapter, "#!/bin/sh\nread _\nsleep 60\n").unwrap();
    std::fs::set_permissions(&adapter, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("A.lean"), "def a:Nat:=1\n").unwrap();
    let run = |adapter: &std::path::Path, args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_leanwisp"))
            .current_dir(&dir)
            .env("LEANWISP_SYNTAX", adapter)
            .env_remove("LEAN_SYSROOT")
            .args(["source", "format-source", "--no-cache", "--file", "A.lean"])
            .args(args)
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let started = std::time::Instant::now();
    let (status, stderr) = run(&adapter, &["--timeout", "1"]);
    assert_eq!(status, Some(254));
    assert!(stderr.contains("within 1 s"), "{stderr}");
    assert!(started.elapsed() < std::time::Duration::from_secs(30));

    let (status, stderr) = run(&adapter, &["--timeout", "0"]);
    assert_eq!(status, Some(254));
    assert!(stderr.contains("between 1 and 3600"), "{stderr}");

    let (status, stderr) = run(&dir.join("missing"), &[]);
    assert_eq!(status, Some(254));
    assert!(stderr.contains("LEANWISP_SYNTAX"), "{stderr}");

    std::fs::write(dir.join("lakefile.toml"), "name = \"old\"\n").unwrap();
    std::fs::write(dir.join("lean-toolchain"), "leanprover/lean4:v4.20.0\n").unwrap();
    let (status, stderr) = run(&adapter, &[]);
    assert_eq!(status, Some(254));
    assert!(stderr.contains("leanprover/lean4:v4.20.0"), "{stderr}");
}

#[test]
fn package_versions_stay_synchronized() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml: toml::Value =
        toml::from_str(&std::fs::read_to_string(manifest_dir.join("Cargo.toml")).unwrap()).unwrap();
    let lakefile_toml: toml::Value = toml::from_str(
        &std::fs::read_to_string(manifest_dir.join("native/lakefile.toml")).unwrap(),
    )
    .unwrap();
    let cargo_version = cargo_toml["package"]["version"].as_str().unwrap();
    let lake_version = lakefile_toml["version"].as_str().unwrap();
    assert_eq!(cargo_version, env!("CARGO_PKG_VERSION"));
    assert_eq!(lake_version, cargo_version);
}
