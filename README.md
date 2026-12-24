<p align="center">
  <img src="docs/assets/banner.png" alt="leanwisp: a parser-aware Lean 4 source formatter" width="880">
</p>

<p align="center"><strong>A parser-aware Lean 4 source formatter with a Rust layout engine</strong></p>

<p align="center">
  <a href="https://github.com/conao3/rust-leanwisp/actions/workflows/ci.yml"><img src="https://github.com/conao3/rust-leanwisp/actions/workflows/ci.yml/badge.svg?branch=master" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/rust-leanwisp" alt="License: Apache-2.0"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-edition%202024-orange" alt="Rust edition 2024"></a>
  <a href="lean-toolchain"><img src="https://img.shields.io/badge/Lean-v4.35.0-blue" alt="Lean v4.35.0"></a>
  <a href="https://github.com/conao3/rust-leanwisp/stargazers"><img src="https://img.shields.io/github/stars/conao3/rust-leanwisp?style=flat" alt="GitHub stars"></a>
</p>

<p align="center">
  <a href="#usage">Usage</a> |
  <a href="#installation">Installation</a> |
  <a href="#layout">Layout</a> |
  <a href="#commands-leanwisp-cant-format">Fallbacks</a> |
  <a href="#projects-and-configuration">Configuration</a> |
  <a href="#security">Security</a> |
  <a href="#speed">Speed</a> |
  <a href="#cli">CLI</a> |
  <a href="#library">Library</a> |
  <a href="#implementation">Implementation</a> |
  <a href="#development">Development</a> |
  <a href="docs/mathlib-evaluation.md">Mathlib evaluation</a>
</p>

# leanwisp

Lean 4 code written by different people, editors and tools differs in spacing,
indentation and line breaks, and those differences end up in reviews. leanwisp
formats Lean 4 source into 1 canonical layout, and accepts a result only after
Lean's own parser has read the same syntax tree and comments from it.

```sh
nix run github:conao3/rust-leanwisp -- source format-source --file Example.lean --write
```

Before:

```lean
def double(n:Nat):Nat:=n+n
theorem double_eq (n:Nat):double n=n+n:=by
     unfold double
     rfl
```

After:

```lean
def double (n : Nat) : Nat := n + n
theorem double_eq (n : Nat) : double n = n + n := by
  unfold double
  rfl
```

It supports Lean 4.35.0, standard library and Lake dependency imports (Mathlib
included), and local notation, macro and elab declarations.

The name pairs `Lean` with `wisp`, a small guiding light (a sibling of [Leansail](https://github.com/conao3/rust-leansail), [Leankeel](https://github.com/conao3/rust-leankeel) and [Leanwake](https://github.com/conao3/rust-leanwake)), keeping source formatting quiet and unobtrusive.

## Usage

```sh
# Check without writing (254 means formatting changes are needed).
leanwisp source check-source --file Example.lean
# Show the changes as a unified diff.
leanwisp --output text source check-source --paths src --diff
# Format every .lean file under directories, 4 files at a time.
leanwisp source format-source --paths src tests --write --jobs 4
# An editor filter: use the buffer's location to resolve imports and configuration.
leanwisp --output text source format-source --stdin --stdin-filename src/Example.lean
# Choose the target line width (default 100, supported range 20 to 300).
leanwisp source format-source --file Example.lean --line-width 80
# Delete the cached results.
leanwisp cache clear
```

leanwisp runs code of the project it formats. Read [Security](#security) before
using it on sources you don't trust.

## Installation

The Nix package bundles the compiled native Lean adapter and the Lean 4.35.0
toolchain:

```sh
nix profile install github:conao3/rust-leanwisp
```

You can also install the Rust CLI from crates.io with Cargo:

```sh
cargo install leanwisp
```

When installed with Cargo, build the native Lean adapter from a matching checkout
(or the unpacked crate source, which includes `native/`) with Lean and Lake 4.35.0
on your `PATH`, and put the executable `leanwisp-syntax` on your `PATH`:

```sh
lake -d native build
install -m 755 native/.lake/build/bin/leanwisp-syntax ~/.cargo/bin/
```

leanwisp uses the first adapter it finds:

1. the executable named by `LEANWISP_SYNTAX`; a path is relative to the current
   directory, and a bare name is looked up on `PATH`
2. `leanwisp-syntax` in an absolute directory on `PATH`
3. `../libexec/leanwisp-syntax` next to the `leanwisp` executable

If `LEANWISP_SYNTAX` names a missing file, or no adapter is found, leanwisp stops
with an error. Debug builds of leanwisp also run `native/Format.lean` of their own
checkout with `lean --run`.

## Layout

The output depends only on the syntax and the line width, not on how the input
was broken into lines. The rules follow Lean's
[standard library style](https://github.com/leanprover/lean4/blob/master/doc/std/style.md)
and the [Mathlib style guidelines](https://mathlib.org/contribute/style.html).
Where both allow alternatives, leanwisp picks one:

- Spacing around tokens, binders, operators and `:`/`:=` is normalized
  (`(3: Nat)+4` becomes `(3 : Nat) + 4`).
- Lines are filled up to `--line-width` (default 100). A function application
  wraps at argument boundaries, an infix operator stays at the end of the line,
  and continuation lines are indented.
- Declarations are flush-left. A header that doesn't fit continues on lines
  indented 4 columns, with `:` at the end of a line. A body that fits stays on
  the `:=` line; otherwise it starts on the next line, indented 2 columns.
- Attributes stay on the declaration line when the whole declaration fits on 1
  line, and go on their own line otherwise.
- `by`, `do` and `Id.run do` end the line, and their block is indented 2
  columns from the start of the declaration or statement. A tactic block that
  fits stays on 1 line (`:= by simp`, `first | a | b`, `t <;> u`).
- `instance ... where` keeps `where` on the declaration line and puts each field
  on its own line, indented 2 columns. Inductive constructors, match arms,
  bullets and `if`/`else if`/`else` chains use the indentation of the guides.
- Between commands, 0 or 1 blank line is kept; 2 or more become 1.
  Blank lines inside a declaration are removed. Files end with 1 newline.
- Comments, string and character literals, identifiers and operator spellings
  (`>=`, `Prop.exists`) are kept as written.

Every freshly formatted result is parsed again: the syntax tree, comment
contents and order must match the input, and a second pass must produce the same
text.

## Commands leanwisp can't format

Validation is per command. When a command can't be laid out safely, leanwisp
first keeps its line breaks from the source and only normalizes spacing and
indentation within lines (`line-breaks`). If that still fails, or if Lean has no
formatter for the command's syntax, the command keeps its source text
(`source`). These fallbacks are the only cases in which the output follows the
input's line breaks. The rest of the file is formatted. Each such command is
listed:

```text
Example.lean:12: kept source: Unknown constant `term.pseudo.antiquot`
```

and in JSON as `Kept: [{"Line": 12, "Kept": "source", "Reason": "..."}]`.
`--debug` prints each validation failure that moved a command to a fallback.
Invalid Lean syntax and missing imports are errors for the whole file, and the
input isn't written.

Commands between `-- leanwisp: off` and `-- leanwisp: on` lines keep their source
text.

## Projects and configuration

Lake projects are discovered upward from the input path: `--file`, an input
selected by `--paths`, or a `file://PATH` passed to `--source`. For stdin and
literal source, discovery starts in the current directory by default. Pass
`--stdin-filename PATH` with `--stdin` to use the buffer's
directory instead, even if the file or its directory does not exist yet. The
filename is used only for discovery and diagnostics; it is never read or
written. `--project-dir PATH` selects the Lake project explicitly. Build its imported modules
first with `lake build`; leanwisp runs its syntax adapter in `lake env` so local
and dependency modules, including Mathlib, use the project's search path.

Each leanwisp release supports 1 Lean version, `v4.35.0`. If the nearest
`lean-toolchain` at or above the input's Lake project pins another version, leanwisp
stops with an error before it starts Lean. An input outside a Lake project isn't
checked. Names that don't say a version, such as
`stable` or a linked toolchain, are accepted. Setting `LEAN_SYSROOT` selects the
toolchain explicitly and skips the check.

A `leanwisp.toml` found upward from the input configures the project. The nearest
file applies alone, a command-line option overrides it, and an unknown key is an
error:

```toml
line-width = 100       # 20 to 300
timeout = 120          # seconds, 1 to 3600
cache = true           # false disables the result cache
jobs = 8               # files formatted in parallel, 1 to 64
exclude = ["vendor", "src/Generated.lean"]
```

`exclude` lists files and directories relative to `leanwisp.toml`, without `..`
or wildcards. The directories searched by `--paths` skip them; a path named on the
command line is formatted even if it is excluded. `jobs` is read from the
`leanwisp.toml` found upward from the current directory, since it applies to the
whole run.

`timeout` (`--timeout`) limits each response of the Lean process, including the
start of the process and the loading of imports for the first one. A syntax
extension that doesn't terminate then ends in an error for its file instead of
blocking an editor, the process and its children are killed, and the input isn't
written.

`--paths` takes files and directories. Directories are searched for `.lean`
files, skipping names starting with `.` (such as `.lake`), symlinks and special
files. Explicit symlink and special-file inputs are rejected. Overlapping paths
are processed once, under their first spelling. Files are formatted in parallel,
1 per CPU unless `--jobs N` or `jobs` is given. `--progress` reports each finished
file on standard error. `--fail-fast` starts no further file after one that makes
the run fail: an error, or under `check-source` a file that needs formatting. Files
already being formatted are finished, and the rest are counted as skipped.

## Security

Formatting a file requires the same trust as building it with `lake build`.
leanwisp runs these with your permissions:

- `lake env` in the project, which evaluates `lakefile.lean`
- the `initialize` blocks of every imported module, since Lean's parser
  extensions are loaded with `enableInitializersExecution`
- the elaboration of commands in the file that change the parser or the scope,
  such as `syntax`, `macro` and `elab`, and the extensions they define

`#eval` commands and ordinary declarations aren't elaborated. leanwisp has no mode
that skips the extensions: without them, Lean can't parse a file that uses
imported notation. Format untrusted sources, such as the pull requests of a public
repository, in a sandbox or a CI job without secrets and with read-only
permissions.

The adapter is an executable. leanwisp never takes its location from the project:
`leanwisp.toml` can't set it, and relative entries of `PATH` are skipped.

## Speed

Each `--paths` worker (`--jobs`, default: the number of CPUs) keeps 1 Lean
process for all of its files. The process reads each imported module's `.olean`
files once and builds every file's environment from that data with Lean's own
import rules, so a file sees exactly the modules it imports. A file's
environment serves every validation parse of that file and the following files
with the same imports. Files that share imports go to the same worker, and a
large group of them is split across workers whenever that shortens the run.

The process keeps the parse of each command, so a reparse after a fallback only
parses the text after the first change, and command layouts are reused across
files when the preceding syntax-changing commands are unchanged. Commands are
formatted in parallel, and parses whose layout isn't needed skip formatting.
Comment restoration and the idempotence check align tokens instead of
reparsing. Results are cached in `$XDG_CACHE_HOME/leanwisp/<version>+<build-id>`
when `$XDG_CACHE_HOME` is non-empty and absolute (otherwise
`~/.cache/leanwisp/<version>+<build-id>`). Each cache key hashes the `leanwisp`
version and build ID, the path, size and modification time of the resolved
adapter, the target line width, the
source text, and the artifacts for direct imports, including implicit `Init`
unless the header specifies `prelude`, across `.olean`, `.olean.private`,
`.olean.server`, `.ir` and `.ir.sig`. On a cache hit, `leanwisp` verifies the
entry schema version, input byte length, and SHA-256 digests of the input and
stored output before reusing the previously validated result, and storing a new
entry removes stale build-ID subdirectories. `--cache-dir DIR` stores the results
in `DIR` instead, and `leanwisp cache clear` deletes the cached results of every
version; both leave files that leanwisp didn't create alone. Rebuild importers
after changing transitive dependencies, or pass `--no-cache` to force a fresh
parse. `--debug` prints parse and render times.

On the 31-file Mathlib sample in [docs/mathlib-evaluation.md](docs/mathlib-evaluation.md)
(6 CPUs, `check-source --paths`, both measured back to back on the same busy
machine):

| | Uncached | Cached |
|---|---:|---:|
| leanwisp | 6.9 s | 0.09 s |
| [lean-fmt](https://github.com/jcreinhold/lean-fmt) `57c2390` (`format --check`) | 33.3 s | 26.6 s |

## CLI

CLI inputs are named parameters. `--source` accepts literal text or `file://`
contents; `--stdin` is short for `--source file:///dev/stdin`; `--file` reads a
UTF-8 file; `--paths` takes a list. JSON output is the default: `Changed`, `Source`
and `Kept` for 1 input, and `Files` with `Path`, `Changed`, `Kept` and `Error` and
the number of `Skipped` files for `--paths`. Global `--output text` emits the
formatted source for 1 input, or 1 tab-separated `status\tkept\tpath` line per
file for `--paths` (`status` is `formatted`, `changed`, `unchanged` or `error`).
Global `--output table` emits a tab-separated table with header `Changed\tKept`
for 1 input and `Status\tKept\tPath` for `--paths`. `--diff` adds a unified diff as
`Diff` to JSON output and replaces text output with the diffs; it can't be used
with `--output table`. `cache clear` reports the cache `Path` and the `Removed`
entries.

Only `format-source` has `--write`. Boolean flags come in overridable pairs:
`--write` / `--no-write`, `--diff` / `--no-diff`, `--fail-fast` /
`--no-fail-fast`, `--progress` / `--no-progress`, `--cache` / `--no-cache` and
global `--debug` / `--no-debug`. `--line-width` accepts `20..=300`, `--timeout`
accepts `1..=3600`, and `--jobs` is clamped to `1..=64`. `help` and `--help` work at
every level: `leanwisp help`, `leanwisp source help`,
`leanwisp source format-source help`.

Exit codes: 0 success, 252 usage errors (unknown options and options that can't be
combined, such as `--write` with `--source`), 254 input/formatting/check errors
(including values out of range and files that need formatting under
`check-source`). Only `--write` writes: it writes to a temporary file in the
target's directory, copies permissions, syncs, verifies that the file identity and
contents did not change during formatting, and renames atomically (creating a new
inode, so existing hard links keep the old file). Symlink inputs are rejected.

## Library

The crate also exposes the formatter. A `Formatter` keeps the Lean process of each
project between calls:

```rust
let mut formatter = leanwisp::Formatter::new()?;
let options = leanwisp::Options { width: 80, ..Default::default() };
let formatted = formatter.format("def x:Nat:=3\n", &options)?;
for kept in &formatted.kept {
    eprintln!("line {}: {:?}: {}", kept.line, kept.mode, kept.reason);
}
```

`Options` holds the line width, the Lake project and the response time limit.
Commands without a canonical layout are listed in `kept` and aren't an error.
`Error` tells a rejected source (`Source`) from a time limit (`Timeout`), another
Lean version (`Toolchain`), a missing adapter (`AdapterNotFound`,
`AdapterMissing`) and a failed validation (`Validation`). Modules that are hidden
from the documentation aren't a stable interface.

## Implementation

The Rust implementation owns command parsing, project discovery, document
rendering and file handling. The rules that decide a result are Lean definitions
with proved properties, generated into Rust with
[leanfran](https://github.com/conao3/lean-leanfran): which validation failures
send a command to which fallback, the width and indentation rules, the assignment
of `--paths` files to workers, the cache key, the accepted Lean versions, and the
limits, precedence and exit statuses of the command line. AGENTS.md lists the definitions, their theorems and the
measured reasons for the code that stays in Rust. A bundled, natively compiled
Lean adapter (`native/Format.lean`) uses the real parser and formatter extensions
to produce syntax fingerprints, comment trivia, token ranges and a formatting
document marked with the source's line-break decisions.
Imported modules are loaded; commands that change the parser or scope are
elaborated so later commands can use their syntax. Ordinary declarations and
`#eval` commands aren't elaborated.

Limitations: syntax extensions need a corresponding Lean formatter, otherwise the
command keeps its source text. A syntax tree comparison doesn't prove
elaborated theorem equivalence for macros that inspect source positions. Line
endings outside literals/comments are normalized to LF. Windows isn't
supported; CI tests x86_64 Linux and Apple silicon macOS.

## Development

CI runs `make check` and `nix build` on Linux and macOS. After Lake builds the proofs with `--wfail`,
[Leankeel](https://github.com/conao3/rust-leankeel) checks the generated proofs and `tests/fixtures`
using [leankeel.toml](leankeel.toml). It rejects `sorry`, custom axioms, dependencies on
nonstandard axioms, unsafe declarations, external declarations and `implemented_by`.

Only the syntax adapter, `native/Format.lean`, uses [its own policy](native/leankeel.toml).
It allows unsafe declarations and Lean's `lcProof` for loading modules. Other nonstandard
axioms remain forbidden.

```sh
nix develop --command make check  # rustfmt/nixfmt/ruff, clippy, Lean theorems, generated code, all tests
nix develop --command make audit  # leanassay on the theorems
nix build                       # packaged application and integration tests
nix run . -- --version
```

Enable the optional pre-commit hook with `git config core.hooksPath .githooks`.
`.leanfran/rust/cache/` and `leanfran.manifest.json` are generated from the `lean!`
blocks under `src/`: run `make generate` in the dev shell after changing a block.
`cargo build` then needs no Lean, and stops when a block is out of date. `make
check` fails when the committed files differ. `audit/` runs
[leanassay](https://github.com/conao3/lean-leanassay) on the generated functions:
`make audit` fails when a broken version of one of them satisfies every theorem
about it. Run it after changing one of these functions or its theorems.
Tests include golden layouts for each rule above, narrow and wide widths,
literal and comment preservation, per-command fallbacks and opt-out markers,
150 declarations, Lake-local notation, CLI write/check/`--paths` behavior,
`leanwisp.toml`, compilation of formatted Lean, and formatting the adapter's own
source.

Mathlib compatibility is tracked with a read-only, repeatable sample check in
[docs/mathlib-evaluation.md](docs/mathlib-evaluation.md). It records compilation,
idempotence, Mathlib's style linter warnings before and after formatting, changed
lines, kept commands and source hashes. A weekly CI job repeats it. The check also
records formatting time;
on the sample, formatting takes less time than compiling.
`tools/check-mathlib.py --help` describes the check inputs.

Apache-2.0. leanwisp uses the Lean parser/formatter APIs pinned by `flake.lock`.

## Release

Maintainers can publish a patch release from `master` with the following command.
Use `minor` or `major` for a larger version bump.

```sh
gh workflow run release.yml --repo conao3/rust-leanwisp --ref master -f version_bump=patch
```
