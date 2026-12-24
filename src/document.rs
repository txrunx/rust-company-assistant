//! Reads the words of files: PDF, Word, PowerPoint, Excel, web pages and plain text.

use crate::markdown::title_and_text;
use crate::web::decode;
use calamine::{open_workbook_auto_from_rs, Data, Reader as _};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::io::{Cursor, Read};
use zip::ZipArchive;

/// What the file input of a form accepts.
pub const FILES: &str = ".pdf,.docx,.pptx,.xlsx,.xls,.ods,.csv,.html,.htm,.txt,.md";
const MOST_UNPACKED: u64 = 100_000_000;
const MOST_CELLS: usize = 1_000_000;

/// A page, a slide, a sheet, or everything when a file has no such parts.
#[derive(Debug, PartialEq)]
pub struct Part {
    /// Like "page 3", or empty.
    pub place: String,
    pub text: String,
}

type Parts = Result<Vec<Part>, String>;

/// Reading a large file takes seconds, so don't call it where others wait.
pub fn read(name: &str, bytes: &[u8]) -> Parts {
    let end = name.rsplit_once('.').map_or(String::new(), |(_, end)| end.to_lowercase());
    // Some files crash the readers.
    let parts = std::panic::catch_unwind(|| match end.as_str() {
        "pdf" => pdf(bytes),
        "docx" => docx(bytes),
        "pptx" => pptx(bytes),
        "xlsx" | "xls" | "ods" => sheets(bytes),
        "html" | "htm" => html(bytes),
        "txt" | "md" | "csv" => text(bytes),
        "doc" | "ppt" => Err("This is an old Office file. Save it as .docx, .pptx or PDF first".into()),
        _ => Err("This kind of file can't be read. PDF, Word, PowerPoint, Excel, web pages and text can".into()),
    }).unwrap_or_else(|_| Err("This file is damaged".into()))?;
    let parts: Vec<Part> = parts.into_iter().filter(|p| p.text.chars().any(char::is_alphanumeric)).collect();
    if parts.is_empty() { return Err("There are no words in this file. A scan has to be turned into text first".into()) }
    Ok(parts)
}

fn pdf(bytes: &[u8]) -> Parts {
    let pages = pdf_extract::extract_text_from_mem_by_pages(bytes).map_err(|e| {
        if e.to_string().to_lowercase().contains("crypt") { "This PDF is locked with a password. Save it without one first" } else { "This PDF can't be read. It may be damaged" }
    })?;
    Ok(pages.into_iter().enumerate().map(|(n, text)| Part { place: format!("page {}", n + 1), text }).collect())
}

fn text(bytes: &[u8]) -> Parts {
    let text = decode(bytes, "", false);
    if text.contains('\0') { return Err("This is not a text file".into()) }
    Ok(vec![Part { place: String::new(), text }])
}

fn html(bytes: &[u8]) -> Parts {
    let document = crate::website::parse(&decode(bytes, "", true))?;
    let base = reqwest::Url::parse("https://example.com/").map_err(|e| e.to_string())?;
    let (title, text) = title_and_text(&document, &base);
    Ok(vec![Part { place: String::new(), text: format!("{title}\n\n{text}") }])
}

fn unpack(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, String> {
    ZipArchive::new(Cursor::new(bytes)).map_err(|_| "This file is damaged, or it has a password".into())
}

fn entry(zip: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<String, String> {
    let file = zip.by_name(name).map_err(|_| "This file has no text where it should be")?;
    let mut out = String::new();
    // The size a file claims can be a lie.
    let size = file.take(MOST_UNPACKED).read_to_string(&mut out).map_err(|_| "This file is damaged")?;
    if size as u64 == MOST_UNPACKED { return Err("This file is too large".into()) }
    Ok(out)
}

/// The text of Word and PowerPoint: paragraphs as lines, headings with #, and tables with |.
fn office(xml: &str) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    let (mut out, mut line) = (String::new(), String::new());
    let (mut is_text, mut level, mut cells) = (false, 0, 0);
    loop {
        match reader.read_event().map_err(|_| "This file is damaged")? {
            Event::Start(tag) | Event::Empty(tag) => match tag.local_name().as_ref() {
                "t" => is_text = true,
                "tab" => line.push(' '),
                "br" | "cr" => line.push('\n'),
                "pStyle" => {
                    let style = tag.try_get_attribute("w:val").ok().flatten().map(|v| v.value.to_lowercase()).unwrap_or_default();
                    level = if style == "title" { 1 } else { style.strip_prefix("heading").and_then(|n| n.parse::<usize>().ok()).unwrap_or(0).min(6) };
                }
                "tr" => cells = 0,
                "tc" => { if cells > 0 { line.push_str(" | "); } cells += 1; }
                _ => {}
            },
            Event::Text(t) if is_text => line += &t,
            Event::GeneralRef(r) if is_text => match r.resolve_char_ref() {
                Ok(Some(c)) => line.push(c),
                _ => line += match &*r { "amp" => "&", "lt" => "<", "gt" => ">", "quot" => "\"", "apos" => "'", _ => " " },
            },
            Event::End(tag) => match tag.local_name().as_ref() {
                "t" => is_text = false,
                // Paragraphs in a table stay in its line.
                "p" if cells > 0 => line.push(' '),
                "p" | "tr" => {
                    let text = line.split('\n').map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n");
                    if level > 0 && !text.is_empty() { out += &format!("\n{} ", "#".repeat(level)); }
                    out += &text;
                    out.push('\n');
                    line.clear();
                    (level, cells) = (0, 0);
                }
                _ => {}
            },
            Event::Eof => return Ok(out),
            _ => {}
        }
    }
}

fn docx(bytes: &[u8]) -> Parts {
    Ok(vec![Part { place: String::new(), text: office(&entry(&mut unpack(bytes)?, "word/document.xml")?)? }])
}

fn pptx(bytes: &[u8]) -> Parts {
    let mut zip = unpack(bytes)?;
    let mut slides: Vec<usize> = zip.file_names().filter_map(|n| n.ok()?.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?.parse().ok()).collect();
    slides.sort_unstable();
    slides.into_iter().map(|n| Ok(Part { place: format!("slide {n}"), text: office(&entry(&mut zip, &format!("ppt/slides/slide{n}.xml"))?)? })).collect()
}

fn cell(cell: &Data) -> String {
    match cell {
        Data::DateTime(time) if !time.is_duration() => {
            let (year, month, day, hour, minute, ..) = time.to_ymd_hms_milli();
            if time.as_f64() < 1.0 { format!("{hour:02}:{minute:02}") } else { format!("{year:04}-{month:02}-{day:02}") }
        }
        other => other.to_string().split_whitespace().collect::<Vec<_>>().join(" "),
    }
}

/// Each row says what its columns are called, so it can be understood without the rest.
fn sheets(bytes: &[u8]) -> Parts {
    if let Ok(mut zip) = unpack(bytes) {
        let size = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).fold(0, u64::saturating_add);
        if size > MOST_UNPACKED { return Err("This file is too large".into()) }
    }
    let mut book = open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| "This Excel file can't be opened. It may be damaged or have a password")?;
    let mut parts = Vec::new();
    for name in book.sheet_names() {
        let Ok(range) = book.worksheet_range(&name) else { continue };
        let (height, width) = range.get_size();
        if height.saturating_mul(width) > MOST_CELLS { return Err("This table is too large".into()) }
        let mut rows = range.rows().map(|row| row.iter().map(cell).collect::<Vec<_>>());
        // Titles above the table have one cell, the names of the columns have more.
        let (mut text, mut names) = (String::new(), Vec::new());
        for row in rows.by_ref() {
            if row.iter().filter(|c| !c.is_empty()).count() > 1 { names = row; break }
            text += &format!("{}\n", row.concat());
        }
        if !names.is_empty() { text += &format!("{}\n", names.join(" | ")); }
        for row in rows {
            let line: Vec<String> = row.iter().zip(&names).filter(|(value, _)| !value.is_empty()).map(|(value, name)| if name.is_empty() { value.clone() } else { format!("{name}: {value}") }).collect();
            if !line.is_empty() { text += &format!("{}\n", line.join("; ")); }
        }
        parts.push(Part { place: format!("sheet {name}"), text });
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn packed(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn word(body: &str) -> String {
        read("a.docx", &packed(&[("word/document.xml", &format!("<w:document><w:body>{body}</w:body></w:document>"))])).unwrap()[0].text.trim().to_owned()
    }

    #[test]
    fn paragraphs_of_word_are_lines() {
        assert_eq!(word("<w:p><w:r><w:t>Fish &amp; </w:t></w:r><w:r><w:t>chips</w:t></w:r></w:p><w:p><w:r><w:t>Tea</w:t></w:r></w:p>"), "Fish & chips\nTea");
    }

    #[test]
    fn headings_of_word_are_marked() {
        assert_eq!(word("<w:p><w:pPr><w:pStyle w:val=\"Heading2\"/></w:pPr><w:r><w:t>Prices</w:t></w:r></w:p>"), "## Prices");
    }

    #[test]
    fn rows_of_a_word_table_stay_together() {
        let cell = |t: &str| format!("<w:tc><w:p><w:r><w:t>{t}</w:t></w:r></w:p></w:tc>");
        assert_eq!(word(&format!("<w:tbl><w:tr>{}{}</w:tr></w:tbl>", cell("Wash"), cell("12"))), "Wash | 12");
    }

    #[test]
    fn slides_come_in_order() {
        let slide = |t: &str| format!("<p:sld><a:p><a:r><a:t>{t}</a:t></a:r></a:p></p:sld>");
        let parts = read("a.pptx", &packed(&[("ppt/slides/slide10.xml", &slide("Ten")), ("ppt/slides/slide2.xml", &slide("Two"))])).unwrap();
        assert_eq!(parts[0], Part { place: "slide 2".into(), text: "Two\n".into() });
    }

    #[test]
    fn a_picture_is_refused() {
        assert!(read("a.png", b"x").unwrap_err().starts_with("This kind of file"));
    }

    #[test]
    fn damaged_files_are_refused() {
        assert!(["a.pdf", "a.docx", "a.xlsx"].iter().all(|n| read(n, b"nonsense").is_err()));
    }

    #[test]
    fn files_without_words_are_refused() {
        assert!(read("a.txt", b" \n ").unwrap_err().starts_with("There are no words"));
    }
}
