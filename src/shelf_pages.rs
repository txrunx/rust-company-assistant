//! The parts of a page that show a shelf of documents and take new ones.

use crate::clock::time;
use crate::error::{AppError, Result};
use crate::shelf::{Doc, Kind, Passage, Shelf};
use crate::ui::{badge, error_text, field, select, textarea};
use crate::App;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::http::StatusCode;
use maud::{html, Markup};
use std::sync::Arc;

/// Files that are sent at once. Their routes need a `DefaultBodyLimit` of this size.
pub const MOST_SENT: usize = 60 * 1024 * 1024;

/// `(which form, what was typed, message)`
pub type Wrong<'a> = (&'a str, &'a str, &'a str);

/// `here` is the address of the owner. Documents are at `{here}/documents/{id}`.
pub fn table(app: &App, here: &str, docs: &[Doc], can_change: bool) -> Markup {
    html! { div class="card scroll" { table {
        thead { tr { th { "Document" } th { "State" } th class="num" { "Pages" } th class="num" { "Passages" } th { "Read" } @if can_change { th {} } } }
        tbody { @for d in docs { tr {
            td { a href={ (here) "/documents/" (d.id) } { (d.name) } p class="muted small" { @match d.kind { Kind::File => "File", Kind::Text => "Text", Kind::Website => { "Website, read again every week" } } } @if !d.problem.is_empty() { p class="error" { (d.problem) } } }
            td { @if d.is_reading { (badge("retry", "…", "Reading")) } @else if d.passages == 0 { (badge("down", "✕", "Not read")) } @else if !d.problem.is_empty() { (badge("retry", "!", "Old version")) } @else { (badge("up", "✓", "Known")) } }
            td class="num" { @if d.pages > 0 { (d.pages) } @else { "–" } } td class="num" { (d.passages) }
            td { @if d.read > 0 { (time(&app.config, d.read)) } @else { "–" } }
            @if can_change { td { form method="post" action={ (here) "/documents/" (d.id) } class="row" { @if d.kind == Kind::Website && !d.is_reading { button class="link" name="what" value="again" { "Read again" } } button class="link" name="what" value="delete" { "Remove" } } } }
        } } }
    } } }
}

/// Forms that post to `{here}/files`, `{here}/website` and `{here}/text`.
pub fn forms(here: &str, wrong: Wrong) -> Markup {
    let error = |form: &str| error_text(if wrong.0 == form { wrong.2 } else { "" });
    let typed = |form: &str| if wrong.0 == form { wrong.1 } else { "" };
    html! {
        div class="pair" {
            form method="post" action={ (here) "/files" } enctype="multipart/form-data" class="card" { h2 { "Add files" }
                label { "Files" span class="muted small" { "PDF, Word, PowerPoint, Excel, web pages or text. A file with the same name replaces the old one." } input type="file" name="files" multiple required accept=(crate::document::FILES); }
                (error("files")) button class="btn" { "Add" } }
            form method="post" action={ (here) "/website" } class="card" { h2 { "Add a website" }
                (field("Address", "url", typed("website")))
                (select("How much", "pages", &[("20", "Up to 20 pages"), ("1", "Only this page"), ("100", "Up to 100 pages")], "20"))
                (error("website")) button class="btn" { "Read it" } }
        }
        form method="post" action={ (here) "/text" } class="card" { h2 { "Add a text" }
            (field("Name", "name", "").hint("Like \"Opening hours\"."))
            (textarea("Text", "text", typed("text"), "In your own words, or copied from somewhere."))
            (error("text")) button class="btn" { "Add" } }
    }
}

/// One document as it was understood.
pub fn passages(doc: &Doc, all: &[Passage]) -> Markup {
    html! { div class="card" { h2 { (doc.name) }
        p class="muted small" { (all.len()) " passages, as the AI reads them." @if all.len() > 200 { " The first 200 are shown." } }
        @for p in all.iter().take(200) { article class="post-card" { p class="muted small" { @if p.url.is_empty() { (p.place) } @else { a href=(p.url) rel="noreferrer" { (p.name) } } } p class="page-text" { (p.text) } } }
    } }
}

fn upload_error(e: MultipartError) -> AppError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE { AppError::invalid(format!("Together the files are larger than {} MB. Add fewer at once", MOST_SENT / 1024 / 1024)) } else { AppError::invalid("The upload was interrupted. Please try again") }
}

pub async fn take_files(app: &App, shelf: &Arc<Shelf>, owner: u64, mut form: Multipart) -> Result<()> {
    let mut n = 0;
    while let Some(part) = form.next_field().await.map_err(upload_error)? {
        let name = part.file_name().unwrap_or("").to_owned();
        let bytes = part.bytes().await.map_err(upload_error)?;
        if name.is_empty() || bytes.is_empty() { continue }
        shelf.add_file(app, owner, &name, bytes.to_vec())?;
        n += 1;
    }
    if n == 0 { Err(AppError::invalid("Choose at least one file")) } else { Ok(()) }
}

/// The sources below an answer. The numbers in the text count them.
pub fn sources(all: &[Passage]) -> Markup {
    html! { @if !all.is_empty() { details class="sources" { summary { @if all.len() == 1 { "1 source" } @else { (all.len()) " sources" } }
        ol { @for s in all { li {
            @if s.url.is_empty() { b { (s.name) } } @else { a href=(s.url) target="_blank" rel="noopener noreferrer" { (s.name) } } @if !s.place.is_empty() { ", " (s.place) }
            div class="muted small quote" { (s.text) }
        } } }
    } } }
}
