//! The rules of a website for programs (robots.txt).

use reqwest::Url;

#[derive(Debug, Default, Clone)]
pub struct Rules {
    rules: Vec<(bool, String)>,
    pub delay_secs: Option<u64>,
}

impl Rules {
    /// Uses the part for this name, or the part for everyone.
    pub fn parse(text: &str, name: &str) -> Self {
        let mut ours: Option<Self> = None;
        let mut everyone = Self::default();
        let (mut is_ours, mut is_everyone, mut was_name) = (false, false, false);
        for line in text.lines().take(20_000) {
            let Some((key, value)) = line.split('#').next().unwrap_or("").split_once(':') else { continue };
            let (key, value) = (key.trim().to_lowercase(), value.trim());
            if key == "user-agent" {
                if !was_name { (is_ours, is_everyone) = (false, false); }
                was_name = true;
                if value == "*" { is_everyone = true } else if value.eq_ignore_ascii_case(name) { is_ours = true; ours.get_or_insert_default(); }
                continue;
            }
            was_name = false;
            let add = |rules: &mut Self| match key.as_str() {
                "allow" | "disallow" if !value.is_empty() => rules.rules.push((key == "allow", value.to_owned())),
                "crawl-delay" => rules.delay_secs = value.parse::<f64>().ok().map(|s| s.clamp(0.0, 60.0).ceil() as u64),
                _ => {}
            };
            if is_everyone { add(&mut everyone); }
            if is_ours { if let Some(ours) = &mut ours { add(ours); } }
        }
        ours.unwrap_or(everyone)
    }

    /// The longest rule that fits wins, and "allow" wins a tie.
    pub fn allow(&self, path: &str) -> bool {
        self.rules.iter().filter(|r| fits(&r.1, path)).max_by_key(|r| (r.1.len(), r.0)).is_none_or(|r| r.0)
    }
}

/// "*" stands for anything, and "$" for the end.
fn fits(rule: &str, path: &str) -> bool {
    let (rule, to_end) = rule.strip_suffix('$').map_or((rule, false), |r| (r, true));
    let mut parts = rule.split('*');
    let Some(mut rest) = parts.next().and_then(|first| path.strip_prefix(first)) else { return false };
    let mut parts: Vec<&str> = parts.collect();
    let last = if to_end { parts.pop() } else { None };
    for part in parts {
        let Some(at) = rest.find(part) else { return false };
        rest = &rest[at + part.len()..];
    }
    match (to_end, last) { (false, _) => true, (true, None) => rest.is_empty(), (true, Some(last)) => rest.ends_with(last) }
}

pub fn path_of(url: &Url) -> String {
    url.query().map_or_else(|| url.path().to_owned(), |q| format!("{}?{q}", url.path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_rule_wins() {
        let rules = Rules::parse("User-agent: *\nDisallow: /shop\nAllow: /shop/open", "website-reader");
        assert_eq!((rules.allow("/shop/a"), rules.allow("/shop/open/a")), (false, true));
    }

    #[test]
    fn rules_for_other_programs_do_not_count() {
        assert!(Rules::parse("User-agent: Other\nDisallow: /", "website-reader").allow("/"));
    }

    #[test]
    fn rules_for_our_name_replace_the_general_ones() {
        assert!(Rules::parse("User-agent: *\nDisallow: /\n\nUser-agent: website-reader\nDisallow: /x", "website-reader").allow("/a"));
    }

    #[test]
    fn stars_and_ends_are_understood() {
        let rules = Rules::parse("User-agent: *\nDisallow: /*.pdf$", "website-reader");
        assert_eq!((rules.allow("/a/b.pdf"), rules.allow("/a/b.pdf?x")), (false, true));
    }

    #[test]
    fn names_in_a_row_share_their_rules() {
        assert!(!Rules::parse("User-agent: Other\nUser-agent: *\nDisallow: /a", "website-reader").allow("/a"));
    }
}
