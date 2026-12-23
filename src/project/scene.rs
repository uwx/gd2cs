//! `.tscn` / `.tres` / `project.godot` text format.

#[derive(Debug, Default)]
pub struct Section {
    pub kind: String,
    pub line: usize,
    /// Header attributes, values kept as written.
    pub attrs: Vec<(String, String)>,
    /// (line, key, value)
    pub props: Vec<(usize, String, String)>,
}

impl Section {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| unquote(v))
    }

    /// An attribute whose value is not a string.
    pub fn attr_raw(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn prop(&self, name: &str) -> Option<&str> {
        self.props.iter().find(|(_, k, _)| k == name).map(|(_, _, v)| v.as_str())
    }
}

pub fn unquote(v: &str) -> &str {
    let v = v.strip_prefix('&').unwrap_or(v);
    v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(v)
}

/// The id of `ExtResource("id")`.
pub fn ext_id(v: &str) -> Option<&str> {
    v.trim().strip_prefix("ExtResource(")?.strip_suffix(')').map(|s| unquote(s.trim()))
}

/// Bracket depth and string state after consuming `s`.
fn scan(s: &str, depth: &mut i32, in_str: &mut bool) {
    let mut escaped = false;
    for c in s.chars() {
        if *in_str {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => *in_str = false,
                _ => {}
            }
        } else {
            match c {
                '"' => *in_str = true,
                '[' | '{' | '(' => *depth += 1,
                ']' | '}' | ')' => *depth -= 1,
                _ => {}
            }
        }
    }
}

fn attributes(header: &str) -> (String, Vec<(String, String)>) {
    let (kind, mut rest) = header.split_once(' ').unwrap_or((header, ""));
    let mut attrs = Vec::new();
    while let Some((key, tail)) = rest.split_once('=') {
        let (mut depth, mut in_str, mut escaped) = (0, false, false);
        let mut end = tail.len();
        for (i, c) in tail.char_indices() {
            if in_str {
                match c {
                    _ if escaped => escaped = false,
                    '\\' => escaped = true,
                    '"' => in_str = false,
                    _ => {}
                }
                continue;
            }
            match c {
                '"' => in_str = true,
                '[' | '(' | '{' => depth += 1,
                ']' | ')' | '}' => depth -= 1,
                ' ' if depth == 0 => {
                    end = i;
                    break;
                }
                _ => {}
            }
        }
        attrs.push((key.trim().to_string(), tail[..end].to_string()));
        rest = &tail[end..];
    }
    (kind.to_string(), attrs)
}

pub fn parse(text: &str) -> Vec<Section> {
    let mut out: Vec<Section> = vec![Section::default()];
    let mut lines = text.lines().enumerate();
    while let Some((n, line)) = lines.next() {
        if let Some(h) = line.strip_prefix('[').and_then(|l| l.trim_end().strip_suffix(']')) {
            let (kind, attrs) = attributes(h);
            out.push(Section { kind, line: n, attrs, props: Vec::new() });
            continue;
        }
        if line.starts_with(';') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else { continue };
        let mut value = value.trim().to_string();
        let (mut depth, mut in_str) = (0, false);
        scan(&value, &mut depth, &mut in_str);
        while depth > 0 || in_str {
            let Some((_, next)) = lines.next() else { break };
            value.push('\n');
            value.push_str(next);
            scan(next, &mut depth, &mut in_str);
        }
        if let Some(s) = out.last_mut() {
            s.props.push((n, key.trim().to_string(), value));
        }
    }
    out
}
