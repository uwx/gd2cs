//! Rewrites valid GDScript that the grammar rejects into an equivalent it accepts.

/// Statements that the grammar does not allow on the line of a lambda header.
const BLOCKS: &[&str] = &["if", "for", "while", "match"];

pub struct Repaired {
    pub src: String,
    /// Original 0-based row of each row in `src`.
    pub rows: Vec<u32>,
}

fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

fn is_word(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphanumeric() || c == '_')
}

/// End of the string literal or comment starting at `i`, if there is one.
fn skip(src: &str, i: usize) -> Option<usize> {
    let rest = &src[i..];
    let first = rest.chars().next()?;
    if first == '#' {
        return Some(i + rest.find('\n').unwrap_or(rest.len()));
    }
    if first != '"' && first != '\'' {
        return None;
    }
    let triple = first.to_string().repeat(3);
    let quote = if rest.starts_with(&triple) { triple } else { first.to_string() };
    let mut at = quote.len();
    while at < rest.len() {
        if rest[at..].starts_with('\\') {
            at += 1 + rest[at + 1..].chars().next().map_or(0, char::len_utf8);
        } else if rest[at..].starts_with(&quote) {
            return Some(i + at + quote.len());
        } else {
            at += rest[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    Some(src.len())
}

/// Byte offset after the `:` of the lambda header whose `func` is at `i`.
fn lambda_body(src: &str, i: usize) -> Option<usize> {
    let mut depth = 0;
    let mut at = i + "func".len();
    while at < src.len() {
        if let Some(end) = skip(src, at) {
            at = end;
            continue;
        }
        let c = src[at..].chars().next()?;
        at += c.len_utf8();
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ':' if depth == 0 => return Some(at),
            '\n' if depth == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Gives own-line comments the indentation of the code that follows them.
fn align_comments(src: &str) -> String {
    let mut in_string = vec![false];
    let mut at = 0;
    while at < src.len() {
        let end = skip(src, at);
        let text = match end {
            Some(end) => &src[at..end],
            None => &src[at..at + src[at..].chars().next().map_or(1, char::len_utf8)],
        };
        in_string.extend(text.matches('\n').map(|_| end.is_some()));
        at += text.len();
    }
    let lines: Vec<&str> = src.split('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut next = "";
    for (n, line) in lines.iter().enumerate().rev() {
        let text = line.trim_start_matches([' ', '\t']);
        if in_string[n] || text.trim().is_empty() {
            out.push(line.to_string());
        } else if text.starts_with('#') {
            out.push(format!("{next}{text}"));
        } else {
            next = indent_of(line);
            out.push(line.to_string());
        }
    }
    out.reverse();
    out.join("\n")
}

pub fn repair(original: &str) -> Repaired {
    let src = align_comments(original);
    // Offsets at which a line break is inserted, with the indentation to use.
    let mut breaks: Vec<(usize, String)> = Vec::new();
    let mut at = 0;
    while at < src.len() {
        if let Some(end) = skip(&src, at) {
            at = end;
            continue;
        }
        let rest = &src[at..];
        if rest.starts_with("func")
            && !is_word(src[..at].chars().next_back())
            && !is_word(rest[4..].chars().next())
            && let Some(body) = lambda_body(&src, at)
        {
            let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
            let tail = src[body..].trim_start_matches([' ', '\t']);
            let word: String = tail.chars().take_while(|c| is_word(Some(*c))).collect();
            if BLOCKS.contains(&word.as_str()) {
                let indent = indent_of(&src[line_start..]);
                let unit = if indent.starts_with(' ') { "        " } else { "\t\t" };
                breaks.push((src.len() - tail.len(), format!("{indent}{unit}")));
            }
        }
        at += rest.chars().next().map_or(1, char::len_utf8);
    }
    let mut out = String::with_capacity(src.len());
    let mut rows = vec![0];
    let mut from = 0;
    let mut row = 0;
    for (to, indent) in breaks.into_iter().map(|(at, indent)| (at, Some(indent))).chain([(src.len(), None)]) {
        for _ in src[from..to].matches('\n') {
            row += 1;
            rows.push(row);
        }
        out.push_str(&src[from..to]);
        if let Some(indent) = indent {
            out.push('\n');
            out.push_str(&indent);
            rows.push(row);
        }
        from = to;
    }
    Repaired { src: out, rows }
}
