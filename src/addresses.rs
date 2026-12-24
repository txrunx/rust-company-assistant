//! Finds web addresses in a text.

/// Where addresses begin and end in a text.
pub fn addresses(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    for (at, _) in text.match_indices("http") {
        if !(text[at..].starts_with("https://") || text[at..].starts_with("http://")) || out.last().is_some_and(|o| at < o.end) { continue }
        let end = text[at..].find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '[' | ']' | '(' | ')')).map_or(text.len(), |e| at + e);
        out.push(at..at + text[at..end].trim_end_matches(['.', ',', ';', ':', '!', '?', '\'']).len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_end_before_the_full_stop() {
        let text = "See https://a.example/b. Bye";
        assert_eq!(&text[addresses(text)[0].clone()], "https://a.example/b");
    }
}
