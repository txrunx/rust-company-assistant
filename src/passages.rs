//! Cuts long texts into passages, and finds those that fit a question best.

use crate::words::fold;
use std::collections::HashMap;

/// Letters in a passage. Long enough to be understood alone, short enough to be about one thing.
const LONG: usize = 1200;

/// Cuts at headings, paragraphs and sentences. Each passage begins with the heading it stands under.
pub fn cut(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let (mut heading, mut now) = (String::new(), String::new());
    let mut close = |heading: &str, now: &mut String| {
        let body = now.trim();
        if body.chars().any(char::is_alphanumeric) { out.push(if heading.is_empty() { body.to_owned() } else { format!("{heading}\n{body}") }); }
        now.clear();
    };
    for line in text.lines().map(str::trim) {
        if line.starts_with('#') && line.trim_start_matches('#').starts_with(' ') {
            close(&heading, &mut now);
            heading = line.trim_start_matches('#').trim().chars().take(200).collect();
            continue;
        }
        for piece in pieces(line) {
            if !now.is_empty() && now.chars().count() + piece.chars().count() > LONG { close(&heading, &mut now); }
            now += piece;
        }
        // An empty line after enough text is a good place to stop.
        if line.is_empty() && now.chars().count() > LONG / 2 { close(&heading, &mut now); }
        now.push('\n');
    }
    close(&heading, &mut now);
    out
}

/// A line in parts that are never too long: sentences if possible.
fn pieces(line: &str) -> Vec<&str> {
    if line.chars().count() <= LONG { return vec![line] }
    let mut out = Vec::new();
    for sentence in line.split_inclusive(". ") {
        let mut rest = sentence;
        while let Some((at, _)) = rest.char_indices().nth(LONG) {
            let at = rest[..at].rfind(' ').map_or(at, |i| i + 1);
            out.push(&rest[..at]);
            rest = &rest[at..];
        }
        out.push(rest);
    }
    out
}

/// The words that are compared. Languages without spaces are compared in pairs of letters.
fn terms(text: &str) -> Vec<String> {
    let folded = fold(text);
    let mut out = Vec::new();
    for word in folded.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        let letters: Vec<char> = word.chars().collect();
        if letters.iter().any(|c| *c >= '\u{0E00}') && letters.len() > 2 { out.extend(letters.windows(2).map(|w| w.iter().collect::<String>())); } else { out.push(word.to_owned()); }
    }
    out
}

/// 1 for the same word, less for another form of it, like "repair" and "repaired".
fn alike(a: &str, b: &str) -> f64 {
    if a == b { return 1.0 }
    let same = a.chars().zip(b.chars()).take_while(|(a, b)| a == b).count();
    let longest = a.chars().count().max(b.chars().count());
    if same >= 4 && same + 3 >= longest { 0.7 } else { 0.0 }
}

/// The numbers of the best texts, the best one first. Texts without any of the words are left out.
pub fn best<T: AsRef<str>>(texts: &[T], question: &str, most: usize) -> Vec<usize> {
    let mut asked = terms(question);
    asked.sort_unstable();
    asked.dedup();
    let mut known: HashMap<String, Vec<f64>> = HashMap::new();
    let mut lengths = Vec::with_capacity(texts.len());
    // For each text, how often each word of the question is in it.
    let counts: Vec<Vec<f64>> = texts.iter().map(|text| {
        let words = terms(text.as_ref());
        lengths.push(words.len() as f64);
        let mut count = vec![0.0; asked.len()];
        for word in words {
            let fits = known.entry(word).or_insert_with_key(|word| asked.iter().map(|q| alike(q, word)).collect());
            for (n, fit) in count.iter_mut().zip(fits) { *n += *fit; }
        }
        count
    }).collect();
    let all = texts.len() as f64;
    let usual = lengths.iter().sum::<f64>() / all.max(1.0);
    // Rare words say more than common ones (BM25).
    let worth: Vec<f64> = (0..asked.len()).map(|q| { let has = counts.iter().filter(|c| c[q] > 0.0).count() as f64; (1.0 + (all - has + 0.5) / (has + 0.5)).ln() }).collect();
    let mut scores: Vec<(usize, f64)> = counts.iter().zip(&lengths).enumerate().map(|(i, (count, length))| {
        (i, count.iter().zip(&worth).map(|(n, worth)| worth * n * 2.2 / (n + 1.2 * (0.25 + 0.75 * length / usual.max(1.0)))).sum())
    }).filter(|s: &(usize, f64)| s.1 > 0.0).collect();
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    scores.into_iter().take(most).map(|s| s.0).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passages_begin_with_their_heading() {
        assert_eq!(cut("# Prices\nWash: 12\n# Hours\nAll day"), ["Prices\nWash: 12", "Hours\nAll day"]);
    }

    #[test]
    fn long_lines_are_cut_between_words() {
        let all = cut(&"word ".repeat(1000));
        assert!(all.len() == 5 && all.iter().all(|p| p.starts_with("word") && p.ends_with("word")));
    }

    #[test]
    fn letters_without_spaces_are_cut_too() {
        assert_eq!(cut(&"é".repeat(3000)).len(), 3);
    }

    #[test]
    fn the_passage_with_the_rare_word_wins() {
        assert_eq!(best(&["the shop is open", "the shop has a warranty of two years", "the shop"], "Is there a warranty at the shop?", 1), [1]);
    }

    #[test]
    fn other_forms_of_a_word_count() {
        assert_eq!(best(&["We sell tea", "Bikes are repaired here"], "repair", 5), [1]);
    }

    #[test]
    fn accents_do_not_matter() {
        assert_eq!(best(&["Öffnungszeiten: 9 bis 17"], "offnungszeiten", 5), [0]);
    }

    #[test]
    fn languages_without_spaces_are_found() {
        assert_eq!(best(&["東京の営業時間は九時です", "返品はできません"], "営業時間", 5), [0]);
    }

    #[test]
    fn nothing_fitting_gives_nothing() {
        assert!(best(&["We sell tea"], "warranty", 5).is_empty());
    }
}
