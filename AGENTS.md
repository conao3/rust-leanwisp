# Leanwisp

Rust edition 2024, clap derive, serde, toml, leanfran, flake-parts and treefmt-nix.
Follow shared notes/new-project-stack.md, notes/lang/rust.md and notes/lang/lean.md.
Run `nix develop --command make check` and `nix build` before committing.

Leanwisp is a canonical formatter: the layout depends only on the syntax and the
line width, never on the input's line breaks. Its rules come from Lean's
`doc/std/style.md` and the Mathlib style guidelines; where they allow
alternatives, README.md "Layout" records the chosen one. Only the per-command
fallbacks (`line-breaks`, then `source`) may follow the input's layout.

## Lean and Rust

Deterministic rules that do not depend on I/O are Lean definitions with theorems,
embedded with `leanfran::lean!` and generated into Rust. Each file holds one block
(`pub mod model`) and the Rust functions that convert its arguments; `src/lib.rs`
and `src/main.rs` call them on the real path. Do not reimplement their logic in
Rust. A rule belongs in Lean when it is evaluated once per run, file, command,
group or line break.

- `src/fallback.rs`: the per-command validation and fallback. `escalate` moves a
  command from the canonical layout to `line-breaks` and then to `source`;
  `syntaxVerdict`, `commentVerdict`, `stabilityVerdict` and `parseBlame` decide
  whether a result is accepted and which commands a failure is blamed on (`blame`,
  `commandAt`); `lineKept` selects the commands reported as `line-breaks`.
  Theorems: a command climbs one level per escalation and no other command moves
  (`escalateOne_level`, `escalateOne_other`), a file with `count` commands is
  escalated at most `2 * count` times (`escalate_total`, `total_le`), a failure
  blamed on distinct commands that are not yet kept verbatim always gives a next
  attempt (`escalate_isSome`), `lineKept` holds exactly the applied commands that are
  not verbatim (`mem_lineKept_iff`), every blamed index names a command of the
  original (`blame_bound`, `commandAt_lt`, `commandAt_last`, `stabilityVerdict_within`,
  `parseBlame_within`, stated with the predicate `Blame.within`), a failure falls on the whole file only when the command trees
  are equal or one side has no command (`blame_file`), a verdict passes exactly
  when trees and token counts, or comments, are equal (`syntaxVerdict_none_iff`,
  `commentVerdict_none_iff`), a comment failure is blamed on the first command whose
  comments differ, or on the file when the per-command comments agree
  (`commentVerdict_blame`), a stability failure is reported exactly when the two
  renderings differ (`stabilityVerdict_isSome`), and a parse failure falls on the
  file exactly when the command starts or the error offset are missing
  (`parseBlame_file_iff`). With equal command counts the blamed commands are those
  whose trees differ (`blame_same_count`, `mem_differing`); when commands were lost
  or added, the first difference is blamed (`blame_first`), or the last common
  command when 1 side only ends earlier (`blame_shorter`). Escalations are recorded
  in the order in which they happen (`escalateOne_prefix`).
- `src/layout.rs`: the width and indentation rules of the renderer. `fits` and
  `needsContext` decide whether a group stays on one line; `softblockIndent`,
  `blockIndent` and `breakIndent` give the indentation after `by`/`do` blocks and
  forced breaks; `alignAction` places an aligned continuation. Theorems: a block
  is indented at most two columns from the start of its statement and never past
  the nesting indentation, and its indentation is one of those bounds
  (`softblockIndent_le`, `softblockIndent_attained`, `blockIndent_le`,
  `blockIndent_attained`), a group is flat exactly when it has no forced break and
  fits the room (`fits_iff`), the width after a group is measured exactly when the
  group has no line break and fits the room (`needsContext_iff`), and an aligned
  continuation is indented at the start of a line, padded up to the alignment
  column before it, and wrapped at or past it (`alignAction_indent_iff`,
  `alignAction_pad`, `alignAction_wrap_iff`).
- `src/schedule.rs`: `schedule` splits the groups of files with equal imports
  across `--paths` workers. Theorems: every file is assigned exactly once
  (`schedule_perm`), a scheduled group never mixes files of different imports
  (`schedule_within`), and splitting never lengthens the estimated run
  (`refine_makespan`). The group that is split has the largest weight among those
  with several files (`heaviest_max`, `heaviest_none_iff`), the sizes of its halves
  differ by at most the largest file (`halve_balanced`), a split that does not
  lengthen the run is taken (`refine_split`), and the groups that take longest start
  first (`order_sorted`).
- `src/policy.rs`: the accepted line width and response timeout with their defaults,
  the number of jobs and workers, the precedence of the command line over
  `leanwisp.toml` (`lineWidth`, `timeout`, `jobs`, `cached`), which directory entries
  `--paths` formats (`entry`) and which paths `exclude` skips (`excluded`), the
  toolchain pins that a release accepts (`toolchainAccepted`), how `--source` is read
  (`locate`), when `--write` and `--stdin-filename` are allowed (`writable`,
  `filenameAllowed`), when `--fail-fast` stops (`stops`), the status of a file and
  the exit status. Theorems: `default_width_is_valid`, `jobs_bounds`,
  `jobs_requested`, `jobs_configured`, `jobs_default`, `workers_bounds`,
  `default_timeout_is_valid`, `validTimeout_iff`, `timeout_flag`,
  `timeout_configured`, `cached_flag`, `cached_configured`, `cached_default`,
  `excluded_iff`, `toolchainTag_append`, `withoutV_v`, `withoutV_other`,
  `pinnedVersion_iff`, `pinnedVersion_digit`, `toolchainAccepted_iff`,
  `hidden_and_symlinks_are_skipped`, `entry_format_iff`, `entry_descend_iff`,
  `locate_stdin`, `locate_literal`, `writable_iff`, `filenameAllowed_iff`,
  `stops_fails`, `stops_iff`, `exitCode_cases`, `check_passes_iff`,
  `format_passes_iff`, `status_error_iff`, `status_formatted_iff`,
  `status_changed_iff`.
- `src/cache.rs`: the fields of a cache key and their FNV-1a hash (`fields`,
  `key`). Theorem: the fields determine the build, the adapter, the width, the
  source and every import with its `.olean` stamp (`fields_injective`), and the width
  is serialized in 8 bytes (`fields_width`).
  `fields_injective` guarantees injectivity of the serialized field sequence
  before hashing, whereas collision resistance of the 64-bit FNV-1a hash is
  outside its scope (Rust verifies input length and SHA-256 digests on cache
  hits).

A theorem counts when it rules out a broken implementation. `audit/` is a Lake
package that runs [leanassay](https://github.com/conao3/lean-leanassay) on the
generated functions Rust calls: `#assay` breaks each function in small ways and
runs the theorems about it on the broken versions. `make audit`
(`lake -d audit build --wfail`) runs on the developer's machine after a change to a
generated function or a theorem. It fails when a function has no theorem, when no broken version of it is refuted,
when a broken version satisfies every theorem but changes the output (a hole), or
when no input satisfies a theorem's hypotheses. `audit/Audit/` has a file per block
and, for speed, separate files for the helper functions inside the blocks
(`FallbackHelpers`, `ScheduleHelpers`) and for parts of the policy (`Limits`,
`Paths`, `Toolchain`), which Lake builds in parallel. Every generated function
that Rust calls is covered except `key`, whose theorems are those of `fields` and
`importsFields`, and `measure`, which only the unit tests call. A helper function is listed separately when a theorem states its
result; the others are run by the functions that call them. The numeric policies
use `assay.maxSize` of at least 500, so that random inputs pass their bounds.
`using` names the theorems that specify a function: leanassay warns about a theorem
that refutes no broken version, and the audit treats warnings as errors.
The audit covers 54 functions: 352 broken versions, 319 refuted, 14 with the same
output on every input tried, 19 that do not typecheck (snapshot figures; the output
of `make audit` is authoritative).
A function added to a block gets a theorem and an `#assay` line in the same change.
The constants `defaultWidth`, `usageStatus`, `failureStatus`, `minWidth`,
`maxWidth`, `minTimeout`, `maxTimeout` and `defaultTimeout` are outside the audit: a
theorem about 1 of them alone would repeat its value.

Two Lean definitions specify code that runs in Rust. `measure` in `src/layout.rs`
is the width measurement of a document (theorems: `measure_append_assoc`,
`measure_nil_append`, `measure_group`, `measure_hard_line`, `measure_finish_line`),
and `validRanges` in `src/fallback.rs` is the acceptance of the adapter's token
ranges (`validRanges_sound`, `validRanges_complete`: exactly those in order, without
overlap and inside the source). The unit tests in `src/tests.rs` compare the Rust `measure` and `valid_ranges` with them
on generated inputs and on the documents of the fixtures.

The other modules are Rust: `src/lib.rs` (the public `Formatter` and the
per-command fallback loop), `src/adapter.rs` (finding, starting and calling the Lean
adapter, the process pool), `src/process.rs` (process groups and time limits),
`src/render.rs` (the document renderer), `src/trivia.rs` (whitespace and comments),
`src/imports.rs` (import headers), `src/toolchain.rs` (the `lean-toolchain` check),
`src/error.rs` (`Error`) and `src/main.rs` (the command line). The documented items
of the crate are its stable API; `internal`, `cache`, `policy` and `schedule` are
`#[doc(hidden)]` and exist for the binary and the tests.

Rust owns the command line, configuration and source files, the cache directory,
the adapter process, grouping files by their imports, and every walk over
document nodes, tokens or source text. These stay in Rust for the measured cost of
crossing into generated code per node or token (release build, `native/Format.lean`:
746 lines, 32,885 document nodes, 6,729 tokens, 71 commands):

| Rust code | Measured |
|---|---|
| `measure`, `measure_groups`, the walk of `regroup` | rendering with `measure` called in Lean per item takes 201 ms; in Rust the whole render takes 3.4 ms |
| `render_marked`, `attach_block_introducers` | handing the document to Lean once takes 3.8 ms (1.6 ms to build the tree, 2.2 ms to convert and release it), more than the whole Rust render |
| `valid_ranges` | 985 µs in Lean for 6,729 ranges on every parse; 6.7 µs in Rust |
| `comments`, `skip_trivia`, `token_positions`, `layout_blocks`, `restore_comments` | one string passed to a generated function and back costs 113 ns, 0.76 ms for one pass over the token gaps; `token_positions` takes 131 µs and `restore_comments` 183 µs in Rust |

`imported_modules` reads the imports of a file's header. The list selects the
`.olean` stamps of the cache key and the groups of `schedule`. It stays in Rust
(0.25 µs per file): its specification is Lean's header grammar, which the adapter
applies when it parses the file, and a Lean definition of the scanner would carry
no theorem about that grammar. `error_offset` converts the line and column of an
adapter error message into a byte offset of the rendered text. Everything the
renderer and the text passes produce is validated on every run: the adapter parses
the result again, and the verdicts of `src/fallback.rs` accept or reject it.

A rule called per group or per line break costs 6 to 19 ns per call (5,495 groups
and 3,426 line breaks in the file above). `syntaxVerdict` takes 28 µs,
`commentVerdict` 112 µs, and `key` 90 µs for a 35 KB source (82 µs for the same
hash in Rust). `schedule` takes 2.6 to 14 ms for 7,000 files.

The Lean adapter (`native/Format.lean`, a native Lean 4.35.0 program) loads parser
and formatter extensions and returns syntax fingerprints, token and command
ranges, and formatting documents. It marks tokens (declaration `:=`, attribute
`]`, `where`, `first` alternatives) and rewrites Lean's forced breaks into the
documented layout: `attrline`, `softblock`/`block` after `by` and `do`, and
`command` markers that map validation failures to commands.

Retain literal and comment contents. Validate syntax-tree equality, comments and
idempotence per command. Each layout rule has a golden test, and inputs that
differ only in line breaks must format identically. Acceptance on the Mathlib
sample is compilation, idempotence and no increase in Mathlib's style linter
warnings; the number of changed lines is reported, not a goal.

A result is accepted from 1 Lean version only: `src/toolchain.rs` compares the
project's `lean-toolchain` with the repository's own file, and an update of Lean
changes `lean-toolchain`, `flake.lock` and the tests together. Every wait for the adapter goes through the time limit of
`src/process.rs`. The adapter's location never comes from the formatted project.

Mathlib regressions include comment placement and module docs, following-context
width checks, align measurement, semicolon proofs, pattern-let failure
continuations, original token spellings, `elab` syntax, untagged literal tokens
and notation referencing unelaborated local declarations. Keep the read-only
`tools/check-mathlib.py` sample and `docs/mathlib-evaluation.md` evidence
consistent. The optional Mathlib check requires existing Lean 4.35.0 build
artifacts; it does not belong in the default `make check`.
`.github/workflows/mathlib.yml` runs it weekly at the pinned commit against
`docs/mathlib-results.json`. `.github/workflows/actions.lock` pins the actions of
every workflow; regenerate it with `gh actions-lock` after changing one.

## Generation and verification

Leankeel checks `.leanfran/rust/workspace/LeanRustGen/Embed` and `tests/fixtures` against `leankeel.toml` in
`make check`. Keep all six rules at `deny` for the proofs. `make audit` pins leanassay
to `da091b2d76c449ecb2894de1e7f9650c5a2edb0f` and treats warnings as errors.
Only `native/Format.lean` uses `native/leankeel.toml`: loading the parser environment
requires unsafe declarations and `lcProof`. Neither exception applies to proofs.

- `nix develop --command make generate` runs `leanfran --lang rust sync` after a
  `lean!` block changed. It writes the Lean source to the disposable Lake package
  `.leanfran/rust/workspace` (ignored by Git), checks the theorems, and writes the
  Rust to `.leanfran/rust/cache/` and the block list to `leanfran.manifest.json`.
  Commit both together with the block.
- The build script (`build.rs`) copies the generated Rust from the cache without
  Lean and fails when a block is out of date. It computes `LEANWISP_BUILD_ID` by
  hashing `src/**/*.rs`, `native/Format.lean`, `Cargo.lock`, `flake.lock` and
  `lean-toolchain` so result-cache keys and versioned cache subdirectories
  automatically invalidate across builds.
- `nix develop --command make check`: `make generate`, `nix fmt -- --ci`, Clippy,
  `lake -d .leanfran/rust/workspace build --wfail` (the theorems; a warning or a
  `sorry` fails), Leankeel, the comparison of the committed generated files with what
  `make generate` wrote, and `cargo test` (the comparisons with the Lean definitions,
  100,000-element inputs to the generated functions on a worker's stack, and the
  formatter tests of `tests/format.rs`, which run the adapter).
- `nix develop --command make audit`: the audit of the theorems with leanassay; Lake
  fetches leanassay and plausible at the revisions of `audit/lake-manifest.json`.
- `nix build`: the package with the adapter; its check phase runs the same tests.
  `result/bin/leanwisp source format-source --file <file>` exercises the installed
  binary.
- A change that must not alter the output is compared with the previous binary on
  Lean's own sources: format a copy of `$LEAN_SYSROOT/src/lean` directories with
  both binaries (`format-source --paths <copy> --write --no-cache`) at two widths
  and compare the files, the JSON reports and the standard error.

## Release

Maintainers can publish a patch release from `master` with the following command.
Use `minor` or `major` for a larger version bump.

```sh
gh workflow run release.yml --repo conao3/rust-leanwisp --ref master -f version_bump=patch
```

An incompatible change to the library API or the command line needs at least
`minor` before 1.0.
