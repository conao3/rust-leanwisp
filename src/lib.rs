pub mod cache;
pub mod fallback;
pub mod layout;
pub mod policy;
pub mod schedule;

use fallback::{Blame, Keep};
use leanfran::Nat;
use serde::Deserialize;
use serde_json::Value;
use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Parsed {
    trees: Vec<String>,
    document: Value,
    trivia: Vec<String>,
    tokens: Vec<[usize; 2]>,
    blocks: Vec<[usize; 2]>,
    commands: Vec<[usize; 2]>,
    kept: Vec<(usize, usize, String)>,
    lines: Vec<usize>,
}

fn block_comment_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut depth = 1;
    let mut i = start + 2;
    while i + 1 < bytes.len() {
        match &bytes[i..i + 2] {
            b"/-" => {
                depth += 1;
                i += 2;
            }
            b"-/" => {
                depth -= 1;
                i += 2;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

fn comment_ranges(text: &str) -> impl Iterator<Item = std::ops::Range<usize>> {
    let bytes = text.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i + 1 < bytes.len() {
            let start = i;
            match &bytes[i..i + 2] {
                b"--" => {
                    i += 2;
                    while i < bytes.len() && bytes[i] != b'\n' {
                        i += 1;
                    }
                    return Some(start..text[start..i].trim_end_matches('\r').len() + start);
                }
                b"/-" => {
                    i = block_comment_end(bytes, start).unwrap_or(bytes.len());
                    return Some(start..i);
                }
                _ => i += 1,
            }
        }
        None
    })
}

fn comments(trivia: &[String]) -> Vec<String> {
    trivia
        .iter()
        .flat_map(|text| comment_ranges(text).map(|span| text[span].to_owned()))
        .collect()
}

const BUNDLED_ADAPTER_SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/native/Format.lean");

fn resolve_adapter_command(
    configured: Option<std::ffi::OsString>,
    fallback_source: &std::path::Path,
) -> Result<Command, String> {
    if let Some(binary) = configured.filter(|v| !v.is_empty()) {
        return Ok(Command::new(binary));
    }
    if !fallback_source.is_file() {
        return Err(format!(
            "Lean syntax adapter not found (missing {}); build it with `lake -d native build` and set LEANWISP_SYNTAX to `native/.lake/build/bin/leanwisp-syntax`, or install leanwisp with Nix",
            fallback_source.display()
        ));
    }
    let mut cmd = Command::new("lean");
    cmd.arg("--run").arg(fallback_source);
    Ok(cmd)
}

struct Adapter {
    session: u64,
    synchronized: bool,
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: std::io::BufReader<std::process::ChildStdout>,
}

impl Adapter {
    fn start(project: Option<&std::path::Path>) -> Result<Adapter, String> {
        let mut command = resolve_adapter_command(
            std::env::var_os("LEANWISP_SYNTAX"),
            std::path::Path::new(BUNDLED_ADAPTER_SOURCE),
        )?;
        if let Some(dir) = project {
            let program = command.get_program().to_owned();
            let args: Vec<_> = command.get_args().map(|s| s.to_owned()).collect();
            let mut lake = Command::new("lake");
            lake.arg("env").arg(program).args(args).current_dir(dir);
            command = lake;
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Put the adapter (and any `lake env` child) in its own process group so
            // Drop terminates the full subtree. Note: PR_SET_PDEATHSIG on Linux fires
            // when the spawning thread exits, so each worker thread owns its own Pool.
            #[cfg(target_os = "linux")]
            let parent_pid = unsafe { libc::getpid() };
            unsafe {
                command.pre_exec(move || {
                    if libc::setpgid(0, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    #[cfg(target_os = "linux")]
                    {
                        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        if libc::getppid() != parent_pid {
                            libc::raise(libc::SIGKILL);
                        }
                    }
                    Ok(())
                });
            }
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Lake and Lean write startup errors to stderr, not the JSON stream.
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start Lean parser: {e}"))?;
        let stdin = child.stdin.take().ok_or("missing parser stdin")?;
        let stdout = std::io::BufReader::new(child.stdout.take().ok_or("missing parser stdout")?);
        Ok(Adapter {
            session: 0,
            synchronized: true,
            child,
            stdin,
            stdout,
        })
    }

    fn parse(&mut self, source: &str, keep: &Keep, document: bool) -> Result<Parsed, String> {
        use std::io::BufRead;
        let started = std::time::Instant::now();
        let request = serde_json::json!({
            "source": source,
            "verbatim": keep.verbatim,
            "lines": keep.lines,
            "document": document,
            "session": self.session,
        });
        self.synchronized = false;
        writeln!(self.stdin, "{request}").map_err(|e| format!("Lean parser stopped: {e}"))?;
        self.stdin.flush().map_err(|e| e.to_string())?;
        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .map_err(|e| e.to_string())?;
        if read == 0 {
            return Err("Lean parser exited".into());
        }
        let complete_line = line.ends_with('\n');
        let mut de = serde_json::Deserializer::from_str(&line);
        de.disable_recursion_limit();
        let response =
            Value::deserialize(&mut de).map_err(|e| format!("invalid parser response: {e}"))?;
        de.end()
            .map_err(|e| format!("invalid parser response: {e}"))?;
        if let Some(error) = response.get("Error").and_then(Value::as_str) {
            self.synchronized = complete_line;
            return Err(error.to_owned());
        }
        let mut parsed: Parsed = serde_json::from_value(response)
            .map_err(|e| format!("invalid parser response: {e}"))?;
        for (name, ranges) in [("token", &parsed.tokens), ("command", &parsed.commands)] {
            if !valid_ranges(source.len(), ranges)
                || ranges
                    .iter()
                    .flatten()
                    .any(|&offset| !source.is_char_boundary(offset))
            {
                return Err(format!(
                    "unsupported overlapping or invalid syntax {name} ranges"
                ));
            }
        }
        if parsed
            .kept
            .iter()
            .any(|(_, start, _)| !source.is_char_boundary(*start))
        {
            return Err("invalid parser response: invalid kept command offset".into());
        }
        self.synchronized = complete_line;
        attach_block_introducers(&mut parsed.document);
        trace(|| format!("parsed {} bytes in {:.2?}", source.len(), started.elapsed()));
        Ok(parsed)
    }
}

fn valid_ranges(length: usize, ranges: &[[usize; 2]]) -> bool {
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
        #[cfg(unix)]
        if let Ok(pid) = libc::pid_t::try_from(self.child.id())
            && pid > 0
        {
            unsafe {
                let _ = libc::kill(-pid, libc::SIGKILL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn leaf_text(v: &Value) -> &str {
    if tag(v) == "text" {
        v[1].as_str().unwrap_or("")
    } else {
        ""
    }
}

// Keep `:= by`, `:= do` and `:= Id.run do` together in the document, so their
// space is included in width decisions instead of attaching them after the line
// has been rendered.
fn attach_block_introducers(doc: &mut Value) {
    let mut leaves: Vec<&mut Value> = Vec::new();
    let mut stack = vec![doc];
    while let Some(node) = stack.pop() {
        match tag(node) {
            "append" => {
                if let Some(arr) = node.as_array_mut()
                    && let [_, left, right, ..] = arr.as_mut_slice()
                {
                    stack.push(right);
                    stack.push(left);
                }
            }
            "nest" => {
                if let Some(arr) = node.as_array_mut()
                    && let [_, _, child, ..] = arr.as_mut_slice()
                {
                    stack.push(child);
                }
            }
            "group" => {
                if let Some(arr) = node.as_array_mut()
                    && let [_, child, ..] = arr.as_mut_slice()
                {
                    stack.push(child);
                }
            }
            "text" | "line" | "align" | "break" | "block" | "softblock" | "attrline" => {
                leaves.push(node);
            }
            _ => {}
        }
    }
    let mut previous: Option<usize> = None;
    let mut i = 0;
    while i < leaves.len() {
        let text = leaf_text(leaves[i]);
        if text.trim().is_empty() {
            i += 1;
            continue;
        }
        if text == "Id.run"
            && let Some(j) = previous
            && leaf_text(leaves[j]).trim() == ":="
            && let Some(offset) = leaves[i + 1..]
                .iter()
                .position(|v| !leaf_text(v).trim().is_empty())
            && leaf_text(leaves[i + 1 + offset]).trim() == "do"
        {
            let k = i + 1 + offset;
            let prev_trimmed = leaf_text(leaves[j]).trim_end().to_owned();
            *leaves[j] = serde_json::json!(["text", prev_trimmed]);
            for gap in &mut leaves[j + 1..k] {
                **gap = serde_json::json!(["nil"]);
            }
            *leaves[k] = serde_json::json!(["text", " Id.run do"]);
            previous = Some(k);
            i = k + 1;
            continue;
        }
        if matches!(text, "by" | "do")
            && let Some(j) = previous
            && leaf_text(leaves[j]).trim() == ":="
        {
            let prev_trimmed = leaf_text(leaves[j]).trim_end().to_owned();
            let attached = format!(" {text}");
            *leaves[j] = serde_json::json!(["text", prev_trimmed]);
            for gap in &mut leaves[j + 1..i] {
                **gap = serde_json::json!(["nil"]);
            }
            *leaves[i] = serde_json::json!(["text", attached]);
        }
        previous = Some(i);
        i += 1;
    }
}

fn push_newline(out: &mut String) {
    out.truncate(out.trim_end_matches(' ').len());
    out.push('\n');
}

#[derive(Clone, Copy)]
struct Item<'a> {
    indent: i64,
    doc: &'a Value,
}
#[derive(Clone)]
struct Group<'a> {
    flat: Option<bool>,
    fill: bool,
    items: Vec<Item<'a>>,
}
#[derive(Default)]
struct Space {
    line: bool,
    hard: bool,
    end: bool,
    size: usize,
}
fn tag(doc: &Value) -> &str {
    doc[0].as_str().unwrap_or("nil")
}
fn measure(doc: &Value, flat: bool, margin: i64, mut width: usize) -> Space {
    let mut stack = vec![(doc, flat, margin)];
    let mut total = 0;
    while let Some((node, flat, margin)) = stack.pop() {
        let r = match tag(node) {
            "append" => {
                stack.push((&node[2], flat, margin));
                stack.push((&node[1], flat, margin));
                continue;
            }
            "nest" => {
                stack.push((&node[2], flat, margin - node[1].as_i64().unwrap_or(0)));
                continue;
            }
            "group" => {
                stack.push((&node[1], true, margin));
                continue;
            }
            "text" => {
                let s = node[1].as_str().unwrap_or("");
                let line = s.contains('\n');
                Space {
                    line,
                    hard: flat && line,
                    size: s.split('\n').next().unwrap_or("").chars().count(),
                    ..Space::default()
                }
            }
            "command" => Space {
                line: true,
                end: true,
                ..Space::default()
            },
            "line" | "softblock" | "attrline" => Space {
                line: !flat,
                size: usize::from(flat),
                ..Space::default()
            },
            "break" | "block" => Space {
                line: true,
                hard: flat && tag(node) == "break",
                ..Space::default()
            },
            "align" if !flat || node[1].as_bool().unwrap_or(false) => {
                if (width as i64) > margin {
                    Space {
                        size: (width as i64 - margin) as usize,
                        ..Space::default()
                    }
                } else {
                    Space {
                        line: true,
                        ..Space::default()
                    }
                }
            }
            _ => Space::default(),
        };
        total += r.size;
        if r.line || r.size > width {
            return Space { size: total, ..r };
        }
        width -= r.size;
    }
    Space {
        size: total,
        ..Space::default()
    }
}
fn measure_groups(groups: &[Group<'_>], col: usize, mut width: usize) -> Space {
    let origin = width as i64 + col as i64;
    let mut total = 0;
    for g in groups.iter().rev() {
        for i in g.items.iter().rev() {
            let r = measure(
                i.doc,
                g.flat == Some(true) && !g.fill,
                origin - i.indent,
                width,
            );
            total += r.size;
            if r.line || r.size > width {
                return Space { size: total, ..r };
            }
            width -= r.size;
        }
    }
    Space {
        size: total,
        ..Space::default()
    }
}
fn group_fits(
    g: &Group<'_>,
    trial_flat: bool,
    groups: &[Group<'_>],
    col: usize,
    width: usize,
) -> bool {
    let w = width.saturating_sub(col);
    let origin = w as i64 + col as i64;
    let mut rem = w;
    let mut r = Space::default();
    for i in g.items.iter().rev() {
        let step = measure(i.doc, trial_flat && !g.fill, origin - i.indent, rem);
        r.size += step.size;
        if step.line || step.size > rem {
            r = Space {
                size: r.size,
                ..step
            };
            break;
        }
        rem -= step.size;
    }
    let following = if layout::needs_context(r.line, r.size, w) {
        measure_groups(groups, col, w - r.size).size
    } else {
        0
    };
    layout::fits(r.hard, r.size + following, w)
}

fn regroup<'a>(mut g: Group<'a>, groups: &mut Vec<Group<'a>>, col: usize, width: usize) {
    g.flat = Some(group_fits(&g, !g.fill, groups, col, width));
    groups.push(g);
}
/// Render Lean's all-or-none and fill groups, measuring their remaining context.
/// Literal text is kept byte-for-byte, including multiline strings and comments.
pub fn render(doc: &Value, width: usize) -> String {
    render_marked(doc, width).0
}

fn render_marked(doc: &Value, width: usize) -> (String, Vec<usize>) {
    let mut groups = vec![Group {
        flat: None,
        fill: false,
        items: vec![Item { indent: 0, doc }],
    }];
    let mut out = String::new();
    let mut col = 0;
    let mut pending = 0;
    let mut explicit = false;
    let mut marks = Vec::new();
    let mut braces: Vec<usize> = Vec::new();
    while let Some(mut g) = groups.pop() {
        let Some(i) = g.items.pop() else { continue };
        let d = i.doc;
        match tag(d) {
            "append" => {
                g.items.push(Item { doc: &d[2], ..i });
                g.items.push(Item { doc: &d[1], ..i });
            }
            "nest" => g.items.push(Item {
                indent: i.indent + d[1].as_i64().unwrap_or(0),
                doc: &d[2],
            }),
            "group" if g.flat != Some(true) || g.fill => {
                let child = Group {
                    flat: Some(false),
                    fill: d[2].as_bool().unwrap_or(false),
                    items: vec![Item { doc: &d[1], ..i }],
                };
                groups.push(g);
                regroup(child, &mut groups, col.max(pending), width);
                continue;
            }
            "group" => g.items.push(Item { doc: &d[1], ..i }),
            "fieldcolumn" => {
                if let Some(brace) = braces.last_mut() {
                    *brace = (*brace).max(col);
                }
            }
            "text" => {
                let s = d[1].as_str().unwrap_or("");
                if s.chars().all(char::is_whitespace) && s.contains('\n') {
                    out.truncate(out.trim_end_matches(' ').len());
                    out.push_str(s.trim_end_matches([' ', '\t']));
                    col = 0;
                    pending = i.indent.max(0) as usize;
                    explicit = false;
                    if g.flat.is_some() {
                        regroup(g, &mut groups, pending, width);
                        continue;
                    }
                } else if !s.is_empty() {
                    if s.trim() == "}" {
                        braces.pop();
                    }
                    if col == 0 && s.trim() != "}" && !explicit {
                        pending = pending.max(braces.last().copied().unwrap_or(0));
                    }
                    if pending > 0 && !s.starts_with('\n') {
                        out.extend(std::iter::repeat_n(' ', pending));
                        col = pending;
                    }
                    pending = 0;
                    explicit = false;
                    out.push_str(s);
                    col = s
                        .rsplit_once('\n')
                        .map_or(col + s.chars().count(), |(_, tail)| tail.chars().count());
                    if s.trim() == "{" {
                        braces.push(col + 1);
                    }
                    if s.contains('\n') && g.flat.is_some() {
                        regroup(g, &mut groups, col, width);
                        continue;
                    }
                }
            }
            "line" | "softblock" | "attrline" => {
                let mut flat = g.flat == Some(true);
                if tag(d) == "attrline" {
                    let rest = std::iter::once(&g).chain(groups.iter().rev());
                    let mut room = width as i64 - col.max(pending) as i64 - 1;
                    flat = true;
                    'measure: for group in rest {
                        for item in group.items.iter().rev() {
                            let r = measure(item.doc, true, i64::MAX / 4, room.max(0) as usize);
                            room -= r.size as i64;
                            if r.hard || room < 0 || (r.line && !r.end) {
                                flat = false;
                                break 'measure;
                            }
                            if r.line {
                                break 'measure;
                            }
                        }
                    }
                }
                if g.fill && flat {
                    flat = group_fits(
                        &g,
                        !g.fill,
                        &groups,
                        col.max(pending),
                        width.saturating_sub(1),
                    );
                    if flat {
                        g.flat = Some(true);
                    }
                }
                if flat {
                    if pending > 0 {
                        out.extend(std::iter::repeat_n(' ', pending));
                        col = pending;
                        pending = 0;
                    }
                    out.push(' ');
                    col += 1;
                } else {
                    push_newline(&mut out);
                    col = 0;
                    let base = out
                        .rsplit('\n')
                        .nth(1)
                        .map_or(0, |l| l.len() - l.trim_start_matches(' ').len());
                    pending = if tag(d) == "softblock" {
                        layout::softblock_indent(i.indent, base)
                    } else {
                        i.indent.max(0) as usize
                    };
                    explicit = false;
                    if g.fill {
                        regroup(g, &mut groups, pending, width);
                        continue;
                    }
                }
            }
            "command" => marks.push(out.len()),
            "break" | "block" => {
                let line = out.rsplit('\n').next().unwrap_or("");
                let base = if col == 0 {
                    pending
                } else {
                    line.len() - line.trim_start_matches(' ').len()
                };
                push_newline(&mut out);
                col = 0;
                let delta = d[1].as_i64().unwrap_or(0);
                let desired = if tag(d) == "block" {
                    layout::block_indent(i.indent, base, delta)
                } else {
                    layout::break_indent(base, delta)
                };
                explicit = true;
                pending = desired;
                let offset = desired as i64 - i.indent.max(0);
                for item in &mut g.items {
                    item.indent += offset;
                }
                if g.flat.is_some() {
                    regroup(g, &mut groups, pending, width);
                    continue;
                }
            }
            "align" if g.flat != Some(true) || d[1].as_bool().unwrap_or(false) => {
                match layout::align_action(col, i.indent) {
                    layout::Align::Indent => {
                        if !explicit {
                            pending = i.indent.max(0) as usize;
                        }
                    }
                    layout::Align::Pad(spaces) => {
                        out.extend(std::iter::repeat_n(' ', spaces));
                        col += spaces;
                    }
                    layout::Align::Wrap => {
                        push_newline(&mut out);
                        col = 0;
                        pending = i.indent.max(0) as usize;
                        explicit = false;
                    }
                }
            }
            _ => {}
        }
        groups.push(g);
    }
    let lead = out.len() - out.trim_start_matches([' ', '\n', '\r', '\t']).len();
    let marks = marks
        .into_iter()
        .map(|m: usize| m.saturating_sub(lead))
        .collect();
    (
        out.trim_matches([' ', '\n', '\r', '\t']).to_owned() + "\n",
        marks,
    )
}

// A semicolon-separated tactic sequence cannot partly wrap while its first
// tactic remains on the `by` line. Use parser ranges to move the whole sequence.
fn skip_trivia(text: &str, mut i: usize) -> usize {
    let bytes = text.as_bytes();
    loop {
        while i < bytes.len() && (bytes[i] as char).is_ascii_whitespace() {
            i += 1;
        }
        if bytes[i..].starts_with(b"--") {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i..].starts_with(b"/-")
            && !bytes[i..].starts_with(b"/--")
            && !bytes[i..].starts_with(b"/-!")
        {
            i = block_comment_end(bytes, i).unwrap_or(bytes.len());
        } else {
            return i;
        }
    }
}

fn token_positions(source: &str, parsed: &Parsed, rendered: &str) -> Option<Vec<[usize; 2]>> {
    let mut positions = Vec::new();
    let mut cursor = 0;
    for token in &parsed.tokens {
        let text = source.get(token[0]..token[1])?;
        if !rendered.get(cursor..)?.starts_with(text) {
            cursor = skip_trivia(rendered, cursor);
        }
        if !rendered.get(cursor..)?.starts_with(text) {
            return None;
        }
        positions.push([cursor, cursor + text.len()]);
        cursor += text.len();
    }
    Some(positions)
}

fn layout_blocks(source: &str, parsed: &Parsed, rendered: String, marks: &mut [usize]) -> String {
    let Some(positions) = token_positions(source, parsed, &rendered) else {
        return rendered;
    };
    let excluded: Vec<[usize; 2]> = parsed
        .kept
        .iter()
        .map(|(index, _, _)| *index)
        .chain(parsed.lines.iter().copied())
        .filter_map(|index| parsed.commands.get(index).copied())
        .collect();
    let mut edits = Vec::new();
    for block in &parsed.blocks {
        if excluded
            .iter()
            .any(|cmd| block[0] < cmd[1] && cmd[0] < block[1])
        {
            continue;
        }
        let Ok(first) = parsed.tokens.binary_search_by_key(&block[0], |t| t[0]) else {
            continue;
        };
        let Ok(last) = parsed.tokens.binary_search_by_key(&block[1], |t| t[1]) else {
            continue;
        };
        if first >= last {
            continue;
        }
        let start = positions[first][1];
        let stop = positions[last][1];
        let body = &rendered[start..stop];
        if let Some((head, tail)) = body.split_once('\n') {
            if head.trim().is_empty() {
                continue;
            }
            let indent = tail
                .lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.chars().take_while(|c| c.is_whitespace()).count())
                .min()
                .unwrap_or(2);
            edits.push((
                start,
                positions[first + 1][0],
                format!("\n{}", " ".repeat(indent)),
            ));
        }
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    edits.dedup_by_key(|e| e.0);
    for offset in marks.iter_mut() {
        let original_offset = *offset;
        for (start, end, text) in &edits {
            if *end <= original_offset {
                *offset = (*offset + text.len()).saturating_sub(end - start);
            }
        }
    }
    let mut result = rendered;
    for (start, end, text) in edits {
        result.replace_range(start..end, &text);
    }
    result
}

// Comments belong to gaps between source tokens, not formatter nesting groups.
// Preserve comment-bearing gaps, adjusting only indentation of the next token.
fn restore_comments(
    source: &str,
    original: &[[usize; 2]],
    rendered: &str,
    clean: &[[usize; 2]],
) -> String {
    restore_comments_shifted(source, original, rendered, clean, &mut [])
}

fn normalize_comment_gap(gap: &str) -> String {
    let mut out = String::with_capacity(gap.len());
    let mut cursor = 0;
    for span in comment_ranges(gap) {
        out.push_str(&gap[cursor..span.start].replace("\r\n", "\n"));
        out.push_str(&gap[span.clone()]);
        cursor = span.end;
    }
    out.push_str(&gap[cursor..].replace("\r\n", "\n"));
    out
}

fn restore_comments_shifted(
    source: &str,
    original: &[[usize; 2]],
    rendered: &str,
    clean: &[[usize; 2]],
    offsets: &mut [usize],
) -> String {
    let mut edits = Vec::new();
    let mut old_end = 0;
    let mut new_end = 0;
    for (old, new) in original.iter().zip(clean) {
        let raw_gap = &source[old_end..old[0]];
        if comment_ranges(raw_gap).next().is_some() {
            let normalized = normalize_comment_gap(raw_gap);
            let gap = if let Some((body, _)) = normalized.rsplit_once('\n') {
                let line = rendered[..new[0]].rsplit('\n').next().unwrap_or("");
                let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                format!("{body}\n{indent}")
            } else {
                normalized
            };
            edits.push((new_end, new[0], gap));
        }
        old_end = old[1];
        new_end = new[1];
    }
    let gap = normalize_comment_gap(&source[old_end..]);
    let trailing_comment = comment_ranges(&gap).last();
    if let Some(comment) = &trailing_comment {
        // Keep whitespace inside the last comment, but not blank lines after it.
        edits.push((new_end, rendered.len(), gap[..comment.end].to_owned()));
    }
    for offset in offsets.iter_mut() {
        let original_offset = *offset;
        for (start, end, gap) in &edits {
            if *end <= original_offset {
                *offset = (*offset + gap.len()).saturating_sub(end - start);
            }
        }
    }
    let mut result = rendered.to_owned();
    for (start, end, gap) in edits.into_iter().rev() {
        result.replace_range(start..end, &gap);
    }
    if trailing_comment.is_none() {
        result.truncate(result.trim_end_matches([' ', '\n', '\r', '\t']).len());
    }
    result.push('\n');
    result
}

pub static DEBUG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn trace(message: impl FnOnce() -> String) {
    if DEBUG.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("leanwisp: {}", message());
    }
}

fn nat(value: usize) -> Nat {
    Nat::from(value as u64)
}

fn index(value: Nat) -> usize {
    u64::try_from(value).expect("an index fits in 64 bits") as usize
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
pub struct Kept {
    pub line: usize,
    pub reason: String,
    pub verbatim: bool,
}

#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub struct Formatted {
    pub source: String,
    pub kept: Vec<Kept>,
}

enum Failure {
    Commands(Vec<usize>, String),
    Fatal(String),
}

fn failure(blame: Blame, reason: &str) -> Failure {
    match blame {
        Blame::Commands(indices) => Failure::Commands(indices, reason.into()),
        Blame::File => Failure::Fatal(format!("{reason}; input unchanged")),
    }
}

#[doc(hidden)]
pub fn error_offset(text: &str, message: &str) -> Option<usize> {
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
    adapter.parse(text, keep, document).map_err(|message| {
        trace(|| {
            let line = error_offset(text, &message).map_or(0, |o| text[..o].matches('\n').count());
            let context: Vec<_> = text.lines().skip(line.saturating_sub(3)).take(6).collect();
            format!("reparse failed: {message}\n{}", context.join("\n"))
        });
        match fallback::parse_blame(starts.as_deref(), error_offset(text, &message)) {
            Blame::Commands(indices) => {
                Failure::Commands(indices, "formatted text does not parse".into())
            }
            Blame::File => Failure::Fatal(message),
        }
    })
}

fn command_comments(text: &str, parsed: &Parsed) -> Vec<Vec<String>> {
    let mut by_command = vec![Vec::new(); parsed.commands.len()];
    if by_command.is_empty() {
        return by_command;
    }
    let mut push_gap = |gap_start: usize, gap_end: usize| {
        if gap_start >= gap_end {
            return;
        }
        let gap = &text[gap_start..gap_end];
        for span in comment_ranges(gap) {
            let pos = gap_start + span.start;
            let index = parsed
                .commands
                .partition_point(|c| c[0] <= pos)
                .saturating_sub(1);
            by_command[index].push(gap[span].to_owned());
        }
    };
    let mut old_end = 0;
    for token in &parsed.tokens {
        push_gap(old_end, token[0]);
        old_end = token[1];
    }
    push_gap(old_end, text.len());
    by_command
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
    trace(|| format!("rendered in {:.2?}", started.elapsed()));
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
            Blame::File => Failure::Fatal(
                "formatting would change comment contents or ordering; input unchanged".into(),
            ),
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

pub fn format_source(source: &str, width: usize) -> Result<String, String> {
    format_source_in(source, width, None)
}

pub fn format_source_in(
    source: &str,
    width: usize,
    project: Option<&std::path::Path>,
) -> Result<String, String> {
    let result = format_document(source, width, project)?;
    match result.kept.first() {
        None => Ok(result.source),
        Some(kept) => Err(format!(
            "line {}: {}; input unchanged",
            kept.line, kept.reason
        )),
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImportSpec {
    pub module: String,
    pub is_public: bool,
    pub is_meta: bool,
    pub import_all: bool,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeaderInfo {
    pub is_module: bool,
    pub prelude: bool,
    pub imports: Vec<ImportSpec>,
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrefixHeader {
    Parsed(HeaderInfo),
    Unsupported,
    Incomplete,
}

#[doc(hidden)]
pub fn parse_header_prefix(source: &str, is_truncated: bool) -> PrefixHeader {
    fn trivia(mut text: &str, is_truncated: bool) -> Result<&str, PrefixHeader> {
        loop {
            text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
            if text.starts_with("--") {
                match text.split_once('\n') {
                    Some((_, rest)) => text = rest,
                    None => return Ok(""),
                }
            } else if text.starts_with("/-") && !text.starts_with("/--") && !text.starts_with("/-!")
            {
                let Some(end) = block_comment_end(text.as_bytes(), 0) else {
                    return Err(if is_truncated {
                        PrefixHeader::Incomplete
                    } else {
                        PrefixHeader::Unsupported
                    });
                };
                text = &text[end..];
            } else {
                return Ok(text);
            }
        }
    }

    fn ident_rest(c: u8) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\'' | b'!' | b'?' | b'.')
    }

    fn keyword<'a>(text: &'a str, word: &str) -> Option<&'a str> {
        let rest = text.strip_prefix(word)?;
        (!rest.bytes().next().is_some_and(ident_rest)).then_some(rest)
    }

    // Match the header's token sequence, not physical lines. When an import
    // uses a name this fast path cannot map to a file (e.g. an escaped
    // identifier), let Lean parse it and don't use the result cache.
    let mut rest = match trivia(source, is_truncated) {
        Ok(s) => s,
        Err(out) => return out,
    };
    let mut is_module = false;
    if let Some(tail) = keyword(rest, "module") {
        if is_truncated && tail.is_empty() {
            return PrefixHeader::Incomplete;
        }
        is_module = true;
        rest = match trivia(tail, is_truncated) {
            Ok(s) => s,
            Err(out) => return out,
        };
    }
    let mut prelude = false;
    if let Some(tail) = keyword(rest, "prelude") {
        if is_truncated && tail.is_empty() {
            return PrefixHeader::Incomplete;
        }
        prelude = true;
        rest = match trivia(tail, is_truncated) {
            Ok(s) => s,
            Err(out) => return out,
        };
    }
    let mut imports = Vec::new();
    loop {
        let mut head = rest;
        let mut is_public = false;
        let mut is_meta = false;
        if let Some(tail) = keyword(head, "public") {
            if is_truncated && tail.is_empty() {
                return PrefixHeader::Incomplete;
            }
            is_public = true;
            head = match trivia(tail, is_truncated) {
                Ok(s) => s,
                Err(out) => return out,
            };
        }
        if let Some(tail) = keyword(head, "meta") {
            if is_truncated && tail.is_empty() {
                return PrefixHeader::Incomplete;
            }
            is_meta = true;
            head = match trivia(tail, is_truncated) {
                Ok(s) => s,
                Err(out) => return out,
            };
        }
        let Some(tail) = keyword(head, "import") else {
            if is_truncated
                && (head.is_empty()
                    || ["module", "prelude", "public", "meta", "import"]
                        .iter()
                        .any(|kw| kw.starts_with(head)))
            {
                return PrefixHeader::Incomplete;
            }
            return PrefixHeader::Parsed(HeaderInfo {
                is_module,
                prelude,
                imports,
            });
        };
        if is_truncated && tail.is_empty() {
            return PrefixHeader::Incomplete;
        }
        head = match trivia(tail, is_truncated) {
            Ok(s) => s,
            Err(out) => return out,
        };
        let mut import_all = false;
        if let Some(tail) = keyword(head, "all") {
            if is_truncated && tail.is_empty() {
                return PrefixHeader::Incomplete;
            }
            import_all = true;
            head = match trivia(tail, is_truncated) {
                Ok(s) => s,
                Err(out) => return out,
            };
        }
        let len = head.bytes().take_while(|&c| ident_rest(c)).count();
        let (name, tail) = head.split_at(len);
        if is_truncated && tail.is_empty() {
            return PrefixHeader::Incomplete;
        }
        if !name.split('.').all(|part| {
            part.bytes()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        }) || !(tail.is_empty()
            || tail.starts_with("--")
            || tail.starts_with("/-")
            || tail.as_bytes()[0].is_ascii_whitespace())
        {
            return PrefixHeader::Unsupported;
        }
        imports.push(ImportSpec {
            module: name.to_owned(),
            is_public,
            is_meta,
            import_all,
        });
        rest = match trivia(tail, is_truncated) {
            Ok(s) => s,
            Err(out) => return out,
        };
    }
}

#[doc(hidden)]
pub fn parse_header(source: &str) -> Option<HeaderInfo> {
    match parse_header_prefix(source, false) {
        PrefixHeader::Parsed(header) => Some(header),
        PrefixHeader::Unsupported | PrefixHeader::Incomplete => None,
    }
}

pub fn imported_modules(source: &str) -> Option<Vec<String>> {
    parse_header(source).map(|header| header.imports.into_iter().map(|i| i.module).collect())
}

const POOL_CAPACITY: usize = 4;

#[derive(Default)]
pub struct Pool {
    adapters: Vec<(Option<std::path::PathBuf>, Adapter)>,
    session: u64,
}

impl Pool {
    fn take(&mut self, project: Option<&std::path::Path>) -> Result<Adapter, String> {
        self.session += 1;
        let found = self
            .adapters
            .iter()
            .position(|(key, _)| key.as_deref() == project);
        let mut adapter = match found {
            Some(i) => self.adapters.remove(i).1,
            None => Adapter::start(project)?,
        };
        adapter.session = self.session;
        Ok(adapter)
    }

    fn put(&mut self, project: Option<&std::path::Path>, mut adapter: Adapter) {
        if adapter.synchronized && matches!(adapter.child.try_wait(), Ok(None)) {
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

pub fn format_document(
    source: &str,
    width: usize,
    project: Option<&std::path::Path>,
) -> Result<Formatted, String> {
    format_document_with(&mut Pool::default(), source, width, project)
}

pub fn format_document_with(
    pool: &mut Pool,
    source: &str,
    width: usize,
    project: Option<&std::path::Path>,
) -> Result<Formatted, String> {
    if !policy::valid_width(width) {
        return Err(format!(
            "line width must be between {} and {}",
            policy::min_width(),
            policy::max_width()
        ));
    }
    let mut adapter = pool.take(project)?;
    let result = format_with(&mut adapter, source, width);
    pool.put(project, adapter);
    result
}

fn format_with(adapter: &mut Adapter, source: &str, width: usize) -> Result<Formatted, String> {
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
                        verbatim: true,
                    })
                    .collect();
                for index in fallback::line_kept(&original.lines, &keep.verbatim) {
                    if let Some(range) = original.commands.get(index) {
                        kept.push(Kept {
                            line: line_of(range[0]),
                            reason: reasons.get(&index).cloned().unwrap_or_default(),
                            verbatim: false,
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
                    trace(|| format!("command {index}: {reason}"));
                }
                let next = fallback::escalate(&keep, &indices)
                    .ok_or_else(|| format!("{reason}; input unchanged"))?;
                for &index in &indices {
                    reasons.insert(index, reason.clone());
                }
                keep = next;
            }
            Err(Failure::Fatal(message)) => return Err(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            let comments: Vec<Vec<String>> =
                (0..100_000).map(|i| vec![format!("-- {i}")]).collect();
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
        let mut adapter = Adapter::start(None).unwrap();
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
                    for (margin, width) in [(0, 0), (0, 40), (20, 40), (0, 100), (i64::MAX / 4, 99)]
                    {
                        agrees(doc, flat, margin, width);
                    }
                }
            }
        }
    }

    fn mock_adapter(script: &str) -> Adapter {
        let mut child = Command::new("sh")
            .args(["-c", script])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = std::io::BufReader::new(child.stdout.take().unwrap());
        Adapter {
            session: 0,
            synchronized: true,
            child,
            stdin,
            stdout,
        }
    }

    #[test]
    fn pool_discards_desynchronized_adapters_bounds_lru_and_explains_missing_fallback() {
        let missing = std::path::Path::new("/nonexistent/leanwisp/native/Format.lean");
        for configured in [None, Some(std::ffi::OsString::new())] {
            let err = resolve_adapter_command(configured, missing).unwrap_err();
            assert!(err.contains("LEANWISP_SYNTAX"), "{err}");
            assert!(err.contains("lake -d native build"), "{err}");
            assert!(err.contains("Nix"), "{err}");
        }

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
        assert!(result.kept[0].verbatim);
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
}
