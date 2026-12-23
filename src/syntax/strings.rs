//! GDScript string literal decoding and C# literal encoding.

/// Decodes a literal including its prefix and quotes.
pub fn decode(src: &str) -> String {
    let raw = src.starts_with('r');
    let body = src.trim_start_matches(['r', '&', '^']);
    let q = if body.starts_with("\"\"\"") || body.starts_with("'''") { 3 } else { 1 };
    let inner = body.get(q..body.len().saturating_sub(q)).unwrap_or("").replace("\r\n", "\n");
    if raw {
        return inner;
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars().peekable();
    let hex = |chars: &mut std::iter::Peekable<std::str::Chars>, n: usize, radix: u32| {
        let mut v = 0u32;
        for _ in 0..n {
            match chars.peek().and_then(|c| c.to_digit(radix)) {
                Some(d) => {
                    v = v * radix + d;
                    chars.next();
                }
                None => break,
            }
        }
        v
    };
    let mut high: Option<u32> = None;
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(e) = chars.next() else { break };
        let code = match e {
            'n' => '\n' as u32,
            't' => '\t' as u32,
            'r' => '\r' as u32,
            'a' => 7,
            'b' => 8,
            'f' => 12,
            'v' => 11,
            'u' => hex(&mut chars, 4, 16),
            'U' => hex(&mut chars, 6, 16),
            'x' => hex(&mut chars, 2, 16),
            'o' => hex(&mut chars, 3, 8),
            '\n' => continue,
            other => other as u32,
        };
        // UTF-16 surrogate pairs written as two `\u` escapes.
        match (high.take(), code) {
            (_, 0xD800..=0xDBFF) => high = Some(code),
            (Some(h), 0xDC00..=0xDFFF) => {
                out.extend(char::from_u32(0x10000 + ((h - 0xD800) << 10) + (code - 0xDC00)));
            }
            _ => out.extend(char::from_u32(code)),
        }
    }
    out
}

/// Encodes `s` as a C# regular string literal.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
