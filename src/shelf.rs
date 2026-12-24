//! A shelf of documents: files, websites and texts, cut into passages that can be searched.
//! Each document has an owner, like an assistant or a notebook, and is only found there.

use crate::db::{require, Reader, Writer};
use crate::error::{AppError, Result};
use crate::input::{check_url, required};
use crate::jobs::Jobs;
use crate::markdown::title_and_text;
use crate::passages::{best, cut};
use crate::public_web::{literal_is_private, public_client};
use crate::web::{decode, explain, open_client, read_body};
use crate::robots::{path_of, Rules};
use crate::website::{base, host_of, is_file, links, parse, plain};
use crate::{now_ms, App};
use redb::{ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

const DAY: u64 = 86_400_000;
/// (owner, document, number) -> JSON
pub type Rows = TableDefinition<'static, (u64, u64, u32), &'static [u8]>;

/// What one owner can have. More makes the search slow and the answers worse.
const MOST_PASSAGES: usize = 6000;
const MOST_LETTERS: usize = 8_000_000;
const MOST_BODY: usize = 5 * 1024 * 1024;
const PAUSE: Duration = Duration::from_millis(700);
const LIMIT: Duration = Duration::from_secs(30);
/// Websites are read again after this.
const FRESH: u64 = 7 * DAY;
const NAME: &str = "document-shelf";

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind { #[default] File, Website, Text }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Doc {
    pub id: u64,
    pub owner: u64,
    pub name: String,
    pub kind: Kind,
    /// Where a website begins, and how many of its pages are read.
    pub url: String,
    pub most_pages: u32,
    pub pages: u32,
    pub passages: u32,
    pub letters: u64,
    pub read: u64,
    pub is_reading: bool,
    pub problem: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Passage {
    /// Name of the document.
    pub name: String,
    /// Like "page 3", or empty.
    pub place: String,
    pub url: String,
    pub text: String,
}

pub struct Shelf {
    /// Names of the tables.
    docs: &'static str,
    passages: Rows,
    reader: reqwest::Client,
    /// Websites inside the server's own network may be read.
    is_open: bool,
    jobs: Arc<Jobs>,
}

impl Shelf {
    pub fn new(docs: &'static str, passages: Rows, is_open: bool) -> std::result::Result<Arc<Self>, String> {
        Ok(Arc::new(Self { docs, passages, reader: if is_open { open_client() } else { public_client() }?, is_open, jobs: Jobs::new(2) }))
    }

    /// All documents of an owner.
    pub fn docs(&self, r: &Reader, owner: u64) -> Result<Vec<Doc>> {
        Ok(r.list::<Doc>(self.docs)?.into_iter().filter(|d| d.owner == owner).collect())
    }

    pub fn doc(&self, r: &Reader, owner: u64, id: u64) -> Result<Doc> {
        require(r.get::<Doc>(self.docs, id)?.filter(|d| d.owner == owner), "Document")
    }

    /// Forgets everything of an owner.
    pub fn clear(&self, w: &Writer, owner: u64) -> Result<()> {
        for doc in w.list::<Doc>(self.docs)?.iter().filter(|d| d.owner == owner) { w.delete(self.docs, doc.id)?; }
        w.0.open_table(self.passages)?.retain_in((owner, 0, 0)..(owner + 1, 0, 0), |_, _| false)?;
        Ok(())
    }

    fn passages_of(&self, r: &Reader, owner: u64) -> Result<Vec<Passage>> {
        r.0.open_table(self.passages)?.range((owner, 0, 0)..(owner + 1, 0, 0))?.map(|row| Ok(serde_json::from_slice(row?.1.value())?)).collect()
    }

    /// The text of one document, as it was understood.
    pub fn text_of(&self, r: &Reader, doc: &Doc) -> Result<Vec<Passage>> {
        r.0.open_table(self.passages)?.range((doc.owner, doc.id, 0)..(doc.owner, doc.id + 1, 0))?.map(|row| Ok(serde_json::from_slice(row?.1.value())?)).collect()
    }

    /// The passages that fit the words best.
    pub async fn find(self: &Arc<Self>, app: &App, owner: u64, words: &str, most: usize) -> Result<Vec<Passage>> {
        let (shelf, app, words) = (self.clone(), app.clone(), words.to_owned());
        tokio::task::spawn_blocking(move || {
            let mut all = app.db.read(|r| shelf.passages_of(r, owner))?;
            // The name of a document often says what its text doesn't.
            let texts: Vec<String> = all.iter().map(|p| format!("{} {}", p.name, p.text)).collect();
            Ok(best(&texts, &words, most).into_iter().map(|i| std::mem::take(&mut all[i])).collect())
        }).await.map_err(AppError::internal)?
    }

    /// Replaces what is known from a document.
    fn store(&self, app: &App, doc: &Doc, passages: &[Passage]) -> Result<()> {
        app.db.write(|w| {
            // It may have been deleted while it was read.
            if w.get::<Doc>(self.docs, doc.id)?.is_none() { return Ok(()) }
            let mut table = w.0.open_table(self.passages)?;
            table.retain_in((doc.owner, doc.id, 0)..(doc.owner, doc.id + 1, 0), |_, _| false)?;
            if table.range((doc.owner, 0, 0)..(doc.owner + 1, 0, 0))?.count() + passages.len() > MOST_PASSAGES { return Err(AppError::invalid("There are too many documents here. Remove others, or put this one somewhere else")) }
            for (n, passage) in (0u32..).zip(passages) { table.insert((doc.owner, doc.id, n), serde_json::to_vec(passage)?.as_slice())?; }
            drop(table);
            w.put(self.docs, doc.id, &Doc { passages: passages.len() as u32, letters: passages.iter().map(|p| p.text.chars().count() as u64).sum(), read: now_ms(), is_reading: false, problem: String::new(), ..doc.clone() })
        })
    }

    fn add(&self, app: &App, doc: Doc) -> Result<Doc> {
        app.db.write(|w| {
            let doc = Doc { id: w.next_id(self.docs)?, ..doc };
            w.put(self.docs, doc.id, &doc)?;
            Ok(doc)
        })
    }

    fn fail(&self, app: &App, doc: &Doc, why: &str) {
        let saved = app.db.write(|w| match w.get::<Doc>(self.docs, doc.id)? { Some(doc) => w.put(self.docs, doc.id, &Doc { is_reading: false, read: now_ms(), problem: why.to_owned(), ..doc }), None => Ok(()) });
        if let Err(e) = saved { eprintln!("a document could not be saved: {}", e.message); }
    }

    pub fn add_text(&self, app: &App, owner: u64, name: &str, body: &str) -> Result<Doc> {
        let (name, body) = (required(name, "Name", 200)?, required(body, "Text", 200_000)?);
        let doc = self.add(app, Doc { owner, name, kind: Kind::Text, ..Doc::default() })?;
        if let Err(e) = self.store(app, &doc, &passages(&doc.name, "", "", &body)) { app.db.write(|w| w.delete(self.docs, doc.id))?; return Err(e) }
        app.db.read(|r| require(r.get(self.docs, doc.id)?, "Document"))
    }

    /// Reads a file in the background. A file with the same name replaces the old one.
    pub fn add_file(self: &Arc<Self>, app: &App, owner: u64, name: &str, bytes: Vec<u8>) -> Result<Doc> {
        let name = required(name.rsplit(['/', '\\']).next().unwrap_or(""), "The name of the file", 200)?;
        let old = app.db.read(|r| r.list::<Doc>(self.docs))?.into_iter().find(|d| d.owner == owner && d.kind == Kind::File && d.name == name);
        let doc = match old {
            Some(old) => { let doc = Doc { is_reading: true, ..old }; app.db.write(|w| w.put(self.docs, doc.id, &doc))?; doc }
            None => self.add(app, Doc { owner, name, kind: Kind::File, is_reading: true, ..Doc::default() })?,
        };
        let (own, shelf, app) = (doc.clone(), self.clone(), app.clone());
        tokio::spawn(async move {
            let Some(claim) = shelf.jobs.claim(doc.id) else { return shelf.fail(&app, &doc, "It was sent twice. Add it again") };
            let Ok(_turn) = claim.turn().await else { return };
            let name = doc.name.clone();
            let read = tokio::task::spawn_blocking(move || crate::document::read(&name, &bytes)).await.unwrap_or_else(|_| Err("This file is damaged".into()));
            let done = read.and_then(|parts| {
                if parts.iter().map(|p| p.text.len()).sum::<usize>() > MOST_LETTERS { return Err("This file has too much text for one place".into()) }
                let doc = Doc { pages: parts.len() as u32, ..doc.clone() };
                shelf.store(&app, &doc, &parts.iter().flat_map(|p| passages(&doc.name, &p.place, "", &p.text)).collect::<Vec<_>>()).map_err(|e| e.message)
            });
            if let Err(why) = done { shelf.fail(&app, &doc, &why); }
        });
        Ok(own)
    }

    pub fn add_website(self: &Arc<Self>, app: &App, owner: u64, url: &str, most_pages: u32) -> Result<Doc> {
        let url = url.trim();
        let url = if url.contains("://") { url.to_owned() } else { format!("https://{url}") };
        check_url(&url)?;
        let at = url::Url::parse(&url).map_err(AppError::internal)?;
        if ![1, 20, 100].contains(&most_pages) { return Err(AppError::invalid("Choose how many pages to read")) }
        if !self.is_open && literal_is_private(&at) { return Err(AppError::invalid("Private network addresses are not allowed")) }
        let doc = self.add(app, Doc { owner, name: host_of(&at).0, kind: Kind::Website, url, most_pages, is_reading: true, ..Doc::default() })?;
        self.begin(app, doc.clone());
        Ok(doc)
    }

    pub fn begin(self: &Arc<Self>, app: &App, doc: Doc) {
        let Some(claim) = self.jobs.claim(doc.id) else { return };
        let (shelf, app) = (self.clone(), app.clone());
        tokio::spawn(async move {
            let started = app.db.write(|w| if w.get::<Doc>(shelf.docs, doc.id)?.is_some() { w.put(shelf.docs, doc.id, &Doc { is_reading: true, ..doc.clone() }) } else { Ok(()) });
            if started.is_err() { return }
            let Ok(_turn) = claim.turn().await else { return };
            let done = match shelf.website(&doc).await { Ok((pages, all)) => shelf.store(&app, &Doc { pages, ..doc.clone() }, &all).map_err(|e| e.message), Err(why) => Err(why) };
            if let Err(why) = done { shelf.fail(&app, &doc, &why); }
        });
    }

    async fn get_text(&self, url: &url::Url) -> std::result::Result<(url::Url, String, String), String> {
        if !self.is_open && literal_is_private(url) { return Err("Private network addresses are not allowed".into()) }
        let load = async {
            let mut response = self.reader.get(url.clone()).header("user-agent", format!("{NAME}/{}", env!("CARGO_PKG_VERSION"))).send().await.map_err(|e| explain(&e))?;
            if !response.status().is_success() { return Err(format!("It answered {}", response.status().as_u16())) }
            let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
            let is_html = kind.is_empty() || kind.contains("html");
            if !is_html && !kind.starts_with("text/") { return Err("This is not a web page".into()) }
            let at = response.url().clone();
            let body = read_body(&mut response, MOST_BODY).await?;
            Ok((at, kind.clone(), decode(&body, &kind, is_html)))
        };
        tokio::time::timeout(LIMIT, load).await.unwrap_or_else(|_| Err("It didn't answer in time".into()))
    }

    /// Reads a page and, if wanted, the pages of the same website that it leads to.
    async fn website(&self, doc: &Doc) -> std::result::Result<(u32, Vec<Passage>), String> {
        let start = url::Url::parse(&doc.url).map_err(|_| "The address is not valid")?;
        let robots = start.join("/robots.txt").map_err(|_| "The address is not valid")?;
        let rules = self.get_text(&robots).await.map(|r| Rules::parse(&r.2, NAME)).unwrap_or_default();
        if !rules.allow(&path_of(&start)) { return Err("The website doesn't allow programs to read this page (robots.txt)".into()) }
        let mut waiting = VecDeque::from([start.clone()]);
        let mut seen: HashSet<String> = HashSet::from([plain(start.clone()).to_string()]);
        let (mut all, mut pages, mut letters, mut host) = (Vec::new(), 0, 0, host_of(&start));
        while let Some(url) = waiting.pop_front().filter(|_| pages < doc.most_pages) {
            if pages > 0 { tokio::time::sleep(PAUSE.max(Duration::from_secs(rules.delay_secs.unwrap_or(0).min(10)))).await; }
            let (at, kind, body) = match self.get_text(&url).await { Ok(page) => page, Err(e) if pages == 0 => return Err(e), Err(_) => continue };
            if pages == 0 { host = host_of(&at); } else if host_of(&at) != host { continue }
            let read = tokio::task::spawn_blocking(move || {
                if kind.starts_with("text/plain") { return Ok((String::new(), body, Vec::new(), at)) }
                let document = parse(&body)?;
                let (title, text) = title_and_text(&document, &base(&document, &at));
                let next = links(&document, &at);
                Ok::<_, String>((title, text, next, at))
            }).await.map_err(|_| "The page could not be read")?;
            let (title, text, next, at) = match read { Ok(read) => read, Err(e) if pages == 0 => return Err(e), Err(_) => continue };
            pages += 1;
            letters += text.len();
            if letters > MOST_LETTERS { return Err("This website has too much text for one place. Read fewer pages".into()) }
            let name = if title.is_empty() { doc.name.clone() } else { title.chars().take(200).collect() };
            all.extend(passages(&name, "", at.as_str(), &text));
            for link in next.into_iter().map(plain).filter(|l| host_of(l) == host && !is_file(l) && rules.allow(&path_of(l))) {
                if seen.len() < 2000 && seen.insert(link.to_string()) { waiting.push_back(link); }
            }
        }
        // Every page repeats parts of the others, like the address at the end.
        let mut known = HashSet::new();
        all.retain(|p| known.insert(p.text.clone()));
        if all.is_empty() { return Err("There is no text on this page. Pages that are built with JavaScript can't be read".into()) }
        Ok((pages, all))
    }

    pub fn remove(&self, app: &App, owner: u64, id: u64) -> Result<()> {
        app.db.write(|w| {
            let doc: Doc = require(w.get::<Doc>(self.docs, id)?.filter(|d| d.owner == owner), "Document")?;
            w.0.open_table(self.passages)?.retain_in((owner, doc.id, 0)..(owner, doc.id + 1, 0), |_, _| false)?;
            w.delete(self.docs, id)?;
            Ok(())
        })
    }

    /// Websites that were read long ago.
    fn read_due(self: &Arc<Self>, app: &App) -> Result<()> {
        for doc in app.db.read(|r| r.list::<Doc>(self.docs))? {
            if doc.kind == Kind::Website && !doc.is_reading && doc.read + FRESH < now_ms() { self.begin(app, doc); }
        }
        Ok(())
    }

    fn after_restart(self: &Arc<Self>, app: &App) -> Result<()> {
        for doc in app.db.read(|r| r.list::<Doc>(self.docs))?.into_iter().filter(|d| d.is_reading) {
            if doc.kind == Kind::Website { self.begin(app, doc); } else { self.fail(app, &doc, "The program was stopped while it read this. Add the file again"); }
        }
        Ok(())
    }

    /// Finishes what was begun, and reads websites again from time to time.
    pub async fn run(self: Arc<Self>, app: App) {
        if let Err(e) = self.after_restart(&app) { eprintln!("documents could not be tidied: {}", e.message); }
        loop {
            if let Err(e) = self.read_due(&app) { eprintln!("websites could not be read again: {}", e.message); }
            tokio::time::sleep(Duration::from_secs(600)).await;
        }
    }
}

fn passages(name: &str, place: &str, url: &str, text: &str) -> Vec<Passage> {
    cut(text).into_iter().map(|text| Passage { name: name.to_owned(), place: place.to_owned(), url: url.to_owned(), text }).collect()
}
