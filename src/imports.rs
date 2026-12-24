//! The imports in the header of a Lean file.

use crate::trivia::block_comment_end;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct ImportSpec {
    pub module: String,
    pub is_public: bool,
    pub is_meta: bool,
    pub import_all: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct HeaderInfo {
    pub is_module: bool,
    pub prelude: bool,
    pub imports: Vec<ImportSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrefixHeader {
    Parsed(HeaderInfo),
    Unsupported,
    Incomplete,
}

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

pub fn parse_header(source: &str) -> Option<HeaderInfo> {
    match parse_header_prefix(source, false) {
        PrefixHeader::Parsed(header) => Some(header),
        PrefixHeader::Unsupported | PrefixHeader::Incomplete => None,
    }
}

pub fn imported_modules(source: &str) -> Option<Vec<String>> {
    parse_header(source).map(|header| header.imports.into_iter().map(|i| i.module).collect())
}
