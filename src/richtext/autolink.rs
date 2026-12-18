//! GFM literal autolinks (`https://…`, `www.…`, e-mail addresses), ported from
//! micromark-extension-gfm-autolink-literal, which remark-gfm uses.

/// A literal autolink found in a text: char range and link destination.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub start: usize,
    pub end: usize,
    pub url: String,
}

/// Finds the literal autolinks of a text node, in order (indexes are char indexes).
pub fn find(chars: &[char]) -> Vec<Found> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let prev = if i == 0 { None } else { Some(chars[i - 1]) };
        let c = chars[i];
        let mut hit = None;
        if gfm_atext(c) && previous_email(prev) {
            hit = email(chars, i).map(|end| (end, format!("mailto:{}", collect(chars, i, end))));
        }
        if hit.is_none() && (c == 'h' || c == 'H') && !prev.is_some_and(|p| p.is_ascii_alphabetic()) {
            hit = protocol(chars, i).map(|end| (end, collect(chars, i, end)));
        }
        if hit.is_none() && (c == 'w' || c == 'W') && previous_www(prev) {
            hit = www(chars, i).map(|end| (end, format!("http://{}", collect(chars, i, end))));
        }
        match hit {
            Some((end, url)) => {
                found.push(Found { start: i, end, url });
                i = end;
            }
            None => i += 1,
        }
    }
    found
}

fn collect(chars: &[char], start: usize, end: usize) -> String {
    chars[start..end].iter().collect()
}

fn is_punctuation(c: char) -> bool {
    use std::sync::OnceLock;
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^[\p{P}\p{S}]$").expect("valid regex"));
    let mut buf = [0u8; 4];
    re.is_match(c.encode_utf8(&mut buf))
}

fn is_space(c: char) -> bool {
    c.is_whitespace()
}

fn gfm_atext(c: char) -> bool {
    matches!(c, '+' | '-' | '.' | '_') || c.is_ascii_alphanumeric()
}

fn previous_email(prev: Option<char>) -> bool {
    !prev.is_some_and(|p| p == '/' || gfm_atext(p))
}

fn previous_www(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(p) => matches!(p, '(' | '*' | '_' | '[' | ']' | '~') || is_space(p),
    }
}

fn email(chars: &[char], start: usize) -> Option<usize> {
    let mut j = start;
    while j < chars.len() && gfm_atext(chars[j]) {
        j += 1;
    }
    if chars.get(j) != Some(&'@') {
        return None;
    }
    j += 1;
    let (mut data, mut dot) = (false, false);
    loop {
        match chars.get(j) {
            Some('.') => {
                // A dot followed by an alphanumeric belongs to the domain.
                if chars.get(j + 1).is_some_and(|c| c.is_ascii_alphanumeric()) {
                    dot = true;
                    j += 1;
                } else {
                    break;
                }
            }
            Some(&c) if c == '-' || c == '_' || c.is_ascii_alphanumeric() => {
                data = true;
                j += 1;
            }
            _ => break,
        }
    }
    (data && dot && chars[j - 1].is_ascii_alphabetic()).then_some(j)
}

fn www(chars: &[char], start: usize) -> Option<usize> {
    let prefix_ok = chars.len() > start + 4
        && chars[start..start + 3].iter().all(|c| *c == 'w' || *c == 'W')
        && chars[start + 3] == '.';
    if !prefix_ok {
        return None;
    }
    domain(chars, start).map(|j| path(chars, j))
}

fn protocol(chars: &[char], start: usize) -> Option<usize> {
    let mut buffer = String::from(chars[start]);
    let mut j = start + 1;
    while j < chars.len() && chars[j].is_ascii_alphabetic() && buffer.len() < 5 {
        buffer.push(chars[j]);
        j += 1;
    }
    let lower = buffer.to_ascii_lowercase();
    if chars.get(j) != Some(&':') || (lower != "http" && lower != "https") {
        return None;
    }
    j += 1;
    if chars.get(j) != Some(&'/') || chars.get(j + 1) != Some(&'/') {
        return None;
    }
    j += 2;
    match chars.get(j) {
        None => return None,
        Some(&c) if c.is_ascii_control() || is_space(c) || is_punctuation(c) => return None,
        _ => {}
    }
    domain(chars, j).map(|j| path(chars, j))
}

fn domain(chars: &[char], mut j: usize) -> Option<usize> {
    let (mut underscore_last, mut underscore_last_last, mut seen) = (false, false, false);
    loop {
        match chars.get(j) {
            Some(&c) if c == '.' || c == '_' => {
                if trail_ok(chars, j) {
                    break;
                }
                if c == '_' {
                    underscore_last = true;
                } else {
                    underscore_last_last = underscore_last;
                    underscore_last = false;
                }
                j += 1;
            }
            None => break,
            Some(&c) if is_space(c) || (c != '-' && is_punctuation(c)) => break,
            Some(_) => {
                seen = true;
                j += 1;
            }
        }
    }
    (!(underscore_last || underscore_last_last) && seen).then_some(j)
}

fn path(chars: &[char], mut j: usize) -> usize {
    let (mut open, mut close) = (0usize, 0usize);
    loop {
        match chars.get(j) {
            None => return j,
            Some('(') => {
                open += 1;
                j += 1;
            }
            Some(')') if close < open => {
                close += 1;
                j += 1;
            }
            Some(&c)
                if matches!(
                    c,
                    '!' | '"' | '&' | '\'' | ')' | '*' | ',' | '.' | ':' | ';' | '<' | '?' | ']' | '_' | '~'
                ) =>
            {
                if trail_ok(chars, j) {
                    return j;
                }
                if c == ')' {
                    close += 1;
                }
                j += 1;
            }
            Some(&c) if is_space(c) => return j,
            Some(_) => j += 1,
        }
    }
}

/// Whether the characters from `j` are trailing punctuation that ends the link.
fn trail_ok(chars: &[char], mut j: usize) -> bool {
    loop {
        match chars.get(j) {
            Some('!' | '"' | '\'' | ')' | '*' | ',' | '.' | ':' | ';' | '?' | '_' | '~') => j += 1,
            Some('&') => {
                j += 1;
                if !chars.get(j).is_some_and(|c| c.is_ascii_alphabetic()) {
                    return false;
                }
                while chars.get(j).is_some_and(|c| c.is_ascii_alphabetic()) {
                    j += 1;
                }
                if chars.get(j) != Some(&';') {
                    return false;
                }
                j += 1;
            }
            Some(']') => {
                j += 1;
                match chars.get(j) {
                    None => return true,
                    Some(&c) if c == '(' || c == '[' || is_space(c) => return true,
                    _ => {}
                }
            }
            None => return true,
            Some(&c) if c == '<' || is_space(c) => return true,
            Some(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links(s: &str) -> Vec<(String, String)> {
        let chars: Vec<char> = s.chars().collect();
        find(&chars).into_iter().map(|f| (chars[f.start..f.end].iter().collect(), f.url)).collect()
    }

    fn one(text: &str, url: &str) -> Vec<(String, String)> {
        vec![(text.to_string(), url.to_string())]
    }

    #[test]
    fn trailing_punctuation_is_excluded() {
        assert_eq!(links("see https://example.com/a."), one("https://example.com/a", "https://example.com/a"));
        assert_eq!(links("(https://example.com/a_(b))"), one("https://example.com/a_(b)", "https://example.com/a_(b)"));
    }

    #[test]
    fn www_gets_http_prefix() {
        assert_eq!(links("go www.example.com/path,"), one("www.example.com/path", "http://www.example.com/path"));
    }

    #[test]
    fn short_http_domain_is_a_link() {
        assert_eq!(links("and http://x."), one("http://x", "http://x"));
    }

    #[test]
    fn email_gets_mailto() {
        assert_eq!(links("mail a.b@example.com."), one("a.b@example.com", "mailto:a.b@example.com"));
    }

    #[test]
    fn not_after_letters() {
        assert!(links("xhttps://example.com").is_empty());
        assert!(links("awww.example.com").is_empty());
        assert!(links("https://").is_empty());
        assert!(links("www.").is_empty());
    }

    #[test]
    fn underscore_in_last_domain_segments_is_refused() {
        assert!(links("www.exa_mple.com").is_empty());
    }
}
