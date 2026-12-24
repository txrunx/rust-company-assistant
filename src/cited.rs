//! Answers that name their sources with numbers, like [2].

use crate::shelf::Passage;

/// Writes passages down for the AI. Each keeps its number when it is found again.
pub fn listed(found: &mut Vec<Passage>, passages: Vec<Passage>) -> String {
    let mut out = String::new();
    for passage in passages {
        let n = found.iter().position(|p| *p == passage).unwrap_or_else(|| { found.push(passage.clone()); found.len() - 1 });
        let from: Vec<&str> = [&passage.name, &passage.place, &passage.url].into_iter().map(String::as_str).filter(|t| !t.is_empty()).collect();
        out += &format!("[{}] {}\n{}\n\n", n + 1, from.join(", "), passage.text);
    }
    out
}

/// The numbers in "[2]" or "[1, 3]", with the place of the brackets.
fn numbers(text: &str) -> Vec<(std::ops::Range<usize>, Vec<usize>)> {
    text.match_indices('[').filter_map(|(at, _)| {
        let end = at + text[at..].find(']')?;
        let all: Option<Vec<usize>> = text[at + 1..end].split(',').map(|n| n.trim().parse().ok()).collect();
        Some((at..end + 1, all?))
    }).collect()
}

pub fn without_numbers(text: &str) -> String {
    let (mut out, mut last) = (String::new(), 0);
    for (range, _) in numbers(text) { out += text[last..range.start].trim_end_matches(' '); last = range.end; }
    out + &text[last..]
}

/// Counts the used passages from 1, and leaves out numbers that don't exist.
pub fn with_sources(text: &str, found: &[Passage]) -> (String, Vec<Passage>) {
    let (mut out, mut last, mut used) = (String::new(), 0, Vec::<usize>::new());
    for (range, all) in numbers(text) {
        out += &text[last..range.start];
        last = range.end;
        for n in all.into_iter().filter(|n| (1..=found.len()).contains(n)) {
            let at = used.iter().position(|u| *u == n).unwrap_or_else(|| { used.push(n); used.len() - 1 });
            out += &format!("[{}]", at + 1);
        }
    }
    (out + &text[last..], used.into_iter().map(|n| found[n - 1].clone()).collect())
}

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

    fn found(names: &[&str]) -> Vec<Passage> { names.iter().map(|n| Passage { name: n.to_string(), ..Passage::default() }).collect() }

    #[test]
    fn used_passages_are_counted_from_one() {
        let (text, sources) = with_sources("Yes [3]. No [1, 3].", &found(&["a", "b", "c"]));
        assert_eq!((text.as_str(), sources), ("Yes [1]. No [2][1].", found(&["c", "a"])));
    }

    #[test]
    fn numbers_that_do_not_exist_are_left_out() {
        assert_eq!(with_sources("Yes [9].", &found(&["a"])).0, "Yes .");
    }

    #[test]
    fn other_brackets_stay() {
        assert_eq!(with_sources("Press [Start]", &found(&["a"])).0, "Press [Start]");
    }

    #[test]
    fn old_numbers_are_taken_out() {
        assert_eq!(without_numbers("Yes [1]. No [2, 3]"), "Yes. No");
    }

    #[test]
    fn addresses_end_before_the_full_stop() {
        let text = "See https://a.example/b. Bye";
        assert_eq!(&text[addresses(text)[0].clone()], "https://a.example/b");
    }
}
