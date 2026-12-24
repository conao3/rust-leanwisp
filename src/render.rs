//! The Oppen-style renderer of the adapter's formatting documents.

use crate::layout;
use serde_json::Value;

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
pub(crate) fn attach_block_introducers(doc: &mut Value) {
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
pub(crate) struct Space {
    pub(crate) line: bool,
    pub(crate) hard: bool,
    pub(crate) end: bool,
    pub(crate) size: usize,
}
pub(crate) fn tag(doc: &Value) -> &str {
    doc[0].as_str().unwrap_or("nil")
}
pub(crate) fn measure(doc: &Value, flat: bool, margin: i64, mut width: usize) -> Space {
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
pub(crate) fn render_marked(doc: &Value, width: usize) -> (String, Vec<usize>) {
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
