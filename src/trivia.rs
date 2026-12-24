use crate::adapter::Parsed;

pub(crate) fn block_comment_end(bytes: &[u8], start: usize) -> Option<usize> {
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

pub(crate) fn comments(trivia: &[String]) -> Vec<String> {
    trivia
        .iter()
        .flat_map(|text| comment_ranges(text).map(|span| text[span].to_owned()))
        .collect()
}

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

pub(crate) fn token_positions(
    source: &str,
    parsed: &Parsed,
    rendered: &str,
) -> Option<Vec<[usize; 2]>> {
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

pub(crate) fn layout_blocks(
    source: &str,
    parsed: &Parsed,
    rendered: String,
    marks: &mut [usize],
) -> String {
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
pub(crate) fn restore_comments(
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

pub(crate) fn restore_comments_shifted(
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

pub(crate) fn command_comments(text: &str, parsed: &Parsed) -> Vec<Vec<String>> {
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
