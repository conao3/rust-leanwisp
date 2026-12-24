//! Format Lean 4 sources with a layout checked by Lean's own parser.
//!
//! ```no_run
//! let mut formatter = leanwisp::Formatter::new()?;
//! let formatted = formatter.format("def x:Nat:=3\n", &leanwisp::Options::default())?;
//! assert_eq!(formatted.source, "def x : Nat := 3\n");
//! # Ok::<(), leanwisp::Error>(())
//! ```

mod adapter;
#[doc(hidden)]
pub mod cache;
mod error;
mod fallback;
mod imports;
mod layout;
#[doc(hidden)]
pub mod policy;
mod process;
mod render;
#[doc(hidden)]
pub mod schedule;
mod toolchain;
mod trivia;

#[cfg(test)]
mod tests;

/// The parts shared with the `leanwisp` executable. Not a stable interface.
#[doc(hidden)]
pub mod internal {
    pub use crate::imports::{HeaderInfo, PrefixHeader, parse_header, parse_header_prefix};
    pub use crate::process::output_within;
    pub use crate::{cache, policy, schedule};
}

pub use adapter::SyntaxAdapter;
pub use error::{Error, supported_toolchain};
pub use imports::imported_modules;

use adapter::{Adapter, Parsed, Pool};
use fallback::{Blame, Keep};
use leanfran::Nat;
use render::render_marked;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use trivia::{
    command_comments, comments, layout_blocks, restore_comments, restore_comments_shifted,
    token_positions,
};

fn nat(value: usize) -> Nat {
    Nat::from(value as u64)
}

fn index(value: Nat) -> usize {
    u64::try_from(value).expect("an index fits in 64 bits") as usize
}

/// How a command that has no canonical layout was kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeptMode {
    /// Its line breaks come from the input.
    LineBreaks,
    /// Its text comes from the input.
    Source,
}

/// A command that is not in the canonical layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub line: usize,
    pub reason: String,
    pub mode: KeptMode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Formatted {
    pub source: String,
    /// The commands that follow the layout of the input, in source order.
    pub kept: Vec<Kept>,
}

/// The settings of one call of [`Formatter::format`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The target line width.
    pub width: usize,
    /// The Lake project whose modules the source imports.
    pub project: Option<PathBuf>,
    /// The time limit of each response of the syntax adapter.
    pub timeout: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            width: policy::line_width(None, None),
            project: None,
            timeout: policy::timeout(None, None),
        }
    }
}

impl Options {
    /// Check the line width and the Lean version pinned by the project.
    pub fn validate(&self) -> Result<(), Error> {
        if !policy::valid_width(self.width) {
            return Err(Error::InvalidWidth(self.width));
        }
        toolchain::check(self.project.as_deref())
    }
}

/// Formats sources, keeping the Lean process of each project between calls.
pub struct Formatter {
    syntax: SyntaxAdapter,
    debug: bool,
    pool: Pool,
}

impl Formatter {
    /// A formatter with the adapter found by [`SyntaxAdapter::locate`].
    pub fn new() -> Result<Formatter, Error> {
        SyntaxAdapter::locate().map(Formatter::with_adapter)
    }

    pub fn with_adapter(syntax: SyntaxAdapter) -> Formatter {
        Formatter {
            syntax,
            debug: false,
            pool: Pool::default(),
        }
    }

    /// Write parse times and validation failures to standard error.
    pub fn debug(mut self, debug: bool) -> Formatter {
        self.debug = debug;
        self
    }

    pub fn format(&mut self, source: &str, options: &Options) -> Result<Formatted, Error> {
        options.validate()?;
        let project = options.project.as_deref();
        let mut adapter = self.pool.take(&self.syntax, project)?;
        adapter.debug = self.debug;
        adapter.timeout = options.timeout;
        let result = format_with(&mut adapter, source, options.width);
        self.pool.put(project, adapter);
        result
    }
}

enum Failure {
    Commands(Vec<usize>, String),
    Fatal(Error),
}

fn failure(blame: Blame, reason: &str) -> Failure {
    match blame {
        Blame::Commands(indices) => Failure::Commands(indices, reason.into()),
        Blame::File => Failure::Fatal(Error::Validation(reason.into())),
    }
}

fn error_offset(text: &str, message: &str) -> Option<usize> {
    message.split("input.lean:").skip(1).find_map(|rest| {
        let mut parts = rest.splitn(3, ':');
        let line: usize = parts.next()?.parse().ok()?;
        let column: usize = parts.next()?.parse().ok()?;
        let mut lines = text.split('\n');
        let mut start = 0usize;
        for _ in 0..line.checked_sub(1)? {
            start += lines.next()?.len() + 1;
        }
        let line_text = lines.next()?;
        Some(
            start
                + line_text
                    .chars()
                    .take(column)
                    .map(char::len_utf8)
                    .sum::<usize>(),
        )
    })
}

fn reparse(
    adapter: &mut Adapter,
    text: &str,
    starts: Option<Vec<usize>>,
    keep: &Keep,
    document: bool,
) -> Result<Parsed, Failure> {
    let message = match adapter.parse(text, keep, document) {
        Ok(parsed) => return Ok(parsed),
        Err(Error::Source(message)) => message,
        Err(error) => return Err(Failure::Fatal(error)),
    };
    let offset = error_offset(text, &message);
    adapter.trace(|| {
        let line = offset.map_or(0, |o| text[..o].matches('\n').count());
        let context: Vec<_> = text.lines().skip(line.saturating_sub(3)).take(6).collect();
        format!("reparse failed: {message}\n{}", context.join("\n"))
    });
    Err(match fallback::parse_blame(starts.as_deref(), offset) {
        Blame::Commands(indices) => {
            Failure::Commands(indices, "formatted text does not parse".into())
        }
        Blame::File => Failure::Fatal(Error::Source(message)),
    })
}

fn attempt(
    adapter: &mut Adapter,
    source: &str,
    width: usize,
    keep: &Keep,
) -> Result<(String, Parsed), Failure> {
    let original = adapter.parse(source, keep, true).map_err(Failure::Fatal)?;
    let started = std::time::Instant::now();
    let (rendered, mut marks) = render_marked(&original.document, width);
    adapter.trace(|| format!("rendered in {:.2?}", started.elapsed()));
    let rendered = layout_blocks(source, &original, rendered, &mut marks);
    let marks_rendered = marks.clone();
    let starts = Some(marks);
    let clean = match token_positions(source, &original, &rendered) {
        Some(tokens) => tokens,
        None => {
            let clean = reparse(adapter, &rendered, starts, keep, false)?;
            if let Some(blame) = fallback::syntax_verdict(
                &original.trees,
                &clean.trees,
                original.tokens.len(),
                clean.tokens.len(),
            ) {
                return Err(failure(
                    blame,
                    "formatting would change the Lean syntax tree",
                ));
            }
            clean.tokens
        }
    };
    let mut starts = marks_rendered;
    let formatted =
        restore_comments_shifted(source, &original.tokens, &rendered, &clean, &mut starts);
    let starts = Some(starts);
    let checked = reparse(adapter, &formatted, starts, keep, true)?;
    if let Some(blame) = fallback::syntax_verdict(
        &original.trees,
        &checked.trees,
        original.tokens.len(),
        checked.tokens.len(),
    ) {
        return Err(failure(
            blame,
            "formatting would change the Lean syntax tree",
        ));
    }
    if let Some(blame) = fallback::comment_verdict(
        comments(&original.trivia),
        comments(&checked.trivia),
        command_comments(source, &original),
        command_comments(&formatted, &checked),
    ) {
        return Err(match blame {
            Blame::Commands(indices) => {
                Failure::Commands(indices, "formatting would change comments".into())
            }
            Blame::File => Failure::Fatal(Error::Validation(
                "formatting would change comment contents or ordering".into(),
            )),
        });
    }
    // A formatter must settle after one pass, including its handling of comments.
    let (next, mut marks) = render_marked(&checked.document, width);
    let next = layout_blocks(&formatted, &checked, next, &mut marks);
    let starts = Some(marks);
    let next_clean = match token_positions(&formatted, &checked, &next) {
        Some(tokens) => tokens,
        None => {
            let next_clean = reparse(adapter, &next, starts, keep, false)?;
            if let Some(blame) = fallback::syntax_verdict(
                &checked.trees,
                &next_clean.trees,
                checked.tokens.len(),
                next_clean.tokens.len(),
            ) {
                return Err(failure(blame, "formatter did not reach a stable layout"));
            }
            next_clean.tokens
        }
    };
    let settled = restore_comments(&formatted, &checked.tokens, &next, &next_clean);
    let difference = (settled != formatted).then(|| {
        formatted
            .bytes()
            .zip(settled.bytes())
            .position(|(a, b)| a != b)
            .unwrap_or(formatted.len().min(settled.len()))
    });
    let starts: Vec<usize> = checked.commands.iter().map(|c| c[0]).collect();
    if let Some(blame) = fallback::stability_verdict(&starts, difference) {
        return Err(failure(blame, "formatter did not reach a stable layout"));
    }
    Ok((formatted, original))
}

fn format_with(adapter: &mut Adapter, source: &str, width: usize) -> Result<Formatted, Error> {
    // Lean's Parser.mkInputContext normalizes CRLF to LF before computing byte
    // positions, so align `source` with the parser's coordinate system up front.
    let crlf_normalized;
    let source = if source.contains("\r\n") {
        crlf_normalized = source.replace("\r\n", "\n");
        &crlf_normalized
    } else {
        source
    };
    let mut keep = Keep::default();
    let mut reasons = std::collections::HashMap::new();
    loop {
        match attempt(adapter, source, width, &keep) {
            Ok((formatted, original)) => {
                let line_of =
                    |start: usize| source[..start.min(source.len())].matches('\n').count() + 1;
                let mut kept: Vec<Kept> = original
                    .kept
                    .iter()
                    .map(|(index, start, reason)| Kept {
                        line: line_of(*start),
                        reason: reasons
                            .get(index)
                            .cloned()
                            .unwrap_or_else(|| reason.lines().next().unwrap_or("").to_owned()),
                        mode: KeptMode::Source,
                    })
                    .collect();
                for index in fallback::line_kept(&original.lines, &keep.verbatim) {
                    if let Some(range) = original.commands.get(index) {
                        kept.push(Kept {
                            line: line_of(range[0]),
                            reason: reasons.get(&index).cloned().unwrap_or_default(),
                            mode: KeptMode::LineBreaks,
                        });
                    }
                }
                kept.sort_by_key(|k| k.line);
                return Ok(Formatted {
                    source: formatted,
                    kept,
                });
            }
            Err(Failure::Commands(indices, reason)) => {
                for index in &indices {
                    adapter.trace(|| format!("command {index}: {reason}"));
                }
                let next = fallback::escalate(&keep, &indices)
                    .ok_or_else(|| Error::Validation(reason.clone()))?;
                for &index in &indices {
                    reasons.insert(index, reason.clone());
                }
                keep = next;
            }
            Err(Failure::Fatal(error)) => return Err(error),
        }
    }
}
