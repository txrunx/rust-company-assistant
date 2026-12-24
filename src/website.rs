//! What reading whole websites needs: their lists of pages, addresses and links.

use ego_tree::iter::Edge;
use reqwest::Url;
use scraper::{node::Element, ElementRef, Html, Node, Selector};

/// Real pages stay far below this; deeper ones are made to waste time.
const MAX_DEPTH: usize = 2000;

/// The same page under the same name: without the part after # and the marks of advertising.
pub fn plain(mut url: Url) -> Url {
    url.set_fragment(None);
    let is_mark = |k: &str| k.starts_with("utm_") || matches!(k, "fbclid" | "gclid" | "msclkid" | "mc_cid" | "mc_eid");
    if url.query_pairs().any(|(k, _)| is_mark(&k)) {
        let rest: Vec<(String, String)> = url.query_pairs().filter(|(k, _)| !is_mark(k)).map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        url.set_query(None);
        if !rest.is_empty() { url.query_pairs_mut().extend_pairs(rest); }
    }
    url
}

pub fn host_of(url: &Url) -> (String, Option<u16>) {
    (url.host_str().unwrap_or("").trim_start_matches("www.").to_owned(), url.port_or_known_default().filter(|p| *p != 80 && *p != 443))
}

pub fn is_file(url: &Url) -> bool {
    const FILES: [&str; 28] = ["jpg", "jpeg", "png", "gif", "webp", "svg", "ico", "pdf", "zip", "gz", "rar", "7z", "mp3", "mp4", "mov", "avi", "webm", "css", "js", "json", "xml", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "exe"];
    url.path().rsplit('/').next().and_then(|n| n.rsplit_once('.')).is_some_and(|(_, end)| FILES.contains(&end.to_lowercase().as_str()))
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn parse(html: &str) -> Result<Html, String> {
    let document = Html::parse_document(html);
    let mut depth = 0usize;
    for edge in document.tree.root().traverse() {
        match edge { Edge::Open(_) => depth += 1, Edge::Close(_) => depth -= 1 }
        if depth > MAX_DEPTH { return Err("The page is nested too deeply to read".into()) }
    }
    Ok(document)
}

/// Addresses in a page can be short, like "../shoes".
pub fn base(document: &Html, url: &Url) -> Url {
    Selector::parse("base[href]").ok().and_then(|s| document.select(&s).next()).and_then(|b| url.join(b.attr("href")?).ok()).unwrap_or_else(|| url.clone())
}

pub fn links(document: &Html, url: &Url) -> Vec<Url> {
    let base = base(document, url);
    let Ok(all) = Selector::parse("a[href]") else { return vec![] };
    document.select(&all).filter_map(|a| base.join(a.attr("href")?.trim()).ok()).filter(|u| matches!(u.scheme(), "http" | "https")).collect()
}

/// The text of an element with spaces between its parts, without scripts.
pub fn shown_text(element: ElementRef<'_>) -> String {
    let mut out = String::new();
    let mut hidden = 0usize;
    for edge in element.traverse() {
        match edge {
            Edge::Open(n) => match n.value() {
                Node::Element(e) if is_never_text(e) => hidden += 1,
                Node::Text(t) if hidden == 0 => out.push_str(t),
                Node::Element(e) if is_block(e.name()) => out.push(' '),
                _ => {}
            },
            Edge::Close(n) => if n.value().as_element().is_some_and(is_never_text) { hidden -= 1 },
        }
    }
    out
}

pub fn is_never_text(e: &Element) -> bool {
    matches!(e.name(), "script" | "style" | "noscript" | "template" | "head" | "svg" | "iframe" | "select" | "button" | "input" | "textarea" | "canvas" | "object" | "video" | "audio")
        || e.attr("hidden").is_some() || e.attr("aria-hidden") == Some("true")
        || e.attr("style").is_some_and(|s| s.replace(' ', "").to_lowercase().contains("display:none"))
}

pub fn is_block(name: &str) -> bool {
    matches!(name, "address" | "article" | "aside" | "blockquote" | "br" | "dd" | "details" | "div" | "dl" | "dt" | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3"
        | "h4" | "h5" | "h6" | "header" | "hr" | "li" | "main" | "nav" | "ol" | "p" | "pre" | "section" | "summary" | "table" | "td" | "th" | "tr" | "ul")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_nesting_is_refused() {
        assert!(parse(&"<div>".repeat(5000)).is_err());
    }
}
