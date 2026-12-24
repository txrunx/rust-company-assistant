//! Assistants that answer questions from a company's own documents.

mod learn;
mod pages;
mod public;
mod talk;
#[cfg(test)]
mod tests;
mod tools;

pub use learn::run_learner;
pub use pages::MENU;

use crate::ai::Ai;
use crate::auth::{random_token, token_key, Role, User};
use crate::config::Config;
use crate::date::Date;
use crate::db::{require, Reader, Writer};
use crate::error::{AppError, Result};
use crate::input::{check_url, required, text};
use crate::jobs::Jobs;
use crate::public_web::{literal_is_private, public_builder, public_client};
use crate::web::{builder, open_client};
use crate::{alerts, now_ms, App};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use learn::{Doc, Kind, Passage};
use redb::{ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use talk::{Author, Message, Talk};
use tools::Tool;

const BOTS: &str = "bots";
const DOCS: &str = "bots_docs";
const TALKS: &str = "bots_talks";
const MISSING: &str = "bots_missing";
const TOOLS: &str = "bots_tools";
const USES: &str = "bots_uses";
/// The part of the public address, or the key of a program -> assistant
const CODES: TableDefinition<&str, u64> = TableDefinition::new("bots_codes");
/// The secret in a visitor's address -> conversation
const TOKENS: TableDefinition<&str, u64> = TableDefinition::new("bots_tokens");
type Rows = TableDefinition<'static, (u64, u64), &'static [u8]>;
/// (conversation, message) -> JSON
const MESSAGES: Rows = TableDefinition::new("bots_messages");
/// (assistant, document, number) -> JSON
const PASSAGES: TableDefinition<(u64, u64, u32), &[u8]> = TableDefinition::new("bots_passages");

const DAY: u64 = 86_400_000;
const LONGEST: usize = 2000;
/// Files that are sent at once.
const MOST_SENT: usize = 60 * 1024 * 1024;
/// More new conversations than this in one hour is not real people.
const MOST_PER_HOUR: u32 = 200;

pub struct Engine {
    ai: Ai,
    /// Reads websites.
    reader: reqwest::Client,
    /// For tools. It never follows to other addresses, since those would get the secret too.
    caller: reqwest::Client,
    answers: Arc<Jobs>,
    lessons: Arc<Jobs>,
    /// The current hour and how many conversations began in it.
    started: Mutex<(u64, u32)>,
}

impl Engine {
    pub fn new(config: &Config) -> std::result::Result<Self, String> {
        let is_open = config.bots.allow_private_addresses;
        let caller = if is_open { builder() } else { public_builder() }.redirect(reqwest::redirect::Policy::none()).build().map_err(|e| e.to_string())?;
        Ok(Self { ai: Ai::new(&config.ai), reader: if is_open { open_client() } else { public_client() }?, caller, answers: Jobs::new(6), lessons: Jobs::new(2), started: Mutex::default() })
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub name: String,
    /// Shown before the first question.
    #[serde(default)]
    pub greeting: String,
    /// What it should do and how it should sound.
    #[serde(default)]
    pub job: String,
    /// Questions to click, one per line.
    #[serde(default)]
    pub examples: String,
    /// Everyone with the link can ask. Without this, only people who are signed in.
    #[serde(default)]
    pub open: bool,
    /// It may also say what it knows by itself, not only what the documents say.
    #[serde(default)]
    pub knows_more: bool,
    /// It takes messages for the team.
    #[serde(default)]
    pub takes_messages: bool,
    #[serde(default = "most_per_day")]
    pub most_per_day: u32,
    /// US dollars.
    #[serde(default = "most_per_month")]
    pub most_per_month: f64,
}

fn most_per_day() -> u32 { 200 }
fn most_per_month() -> f64 { 20.0 }

impl Settings {
    fn cleaned(self) -> Result<Self> {
        let examples: Vec<String> = self.examples.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect();
        if examples.len() > 6 || examples.iter().any(|e| e.chars().count() > 120) { return Err(AppError::invalid("Enter up to 6 example questions of at most 120 letters")) }
        if !(1..=100_000).contains(&self.most_per_day) { return Err(AppError::invalid("Questions per day must be between 1 and 100000")) }
        if !(0.01..=100_000.0).contains(&self.most_per_month) { return Err(AppError::invalid("The highest cost per month must be more than 0")) }
        Ok(Self { name: required(&self.name, "Name", 80)?, greeting: text(&self.greeting, "Greeting", 500)?, job: text(&self.job, "What it should do", 8000)?, examples: examples.join("\n"), ..self })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bot {
    pub id: u64,
    pub code: String,
    pub settings: Settings,
    /// The hash of the key for programs.
    #[serde(default)]
    pub key: Option<String>,
}

/// A question that the documents don't answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Missing { pub id: u64, pub bot: u64, pub talk: u64, pub question: String, pub at: u64 }

/// How much it was used.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Uses {
    pub day: String, pub today: u32, pub month: String, pub answers: u32, pub cost: f64,
    /// The team knows that the money is used up.
    pub is_told: bool,
}

impl Uses {
    fn now(self, today: &str) -> Self {
        let month = &today[..7];
        let used = if self.month == month { self } else { Self { month: month.to_owned(), ..Self::default() } };
        if used.day == today { used } else { Self { day: today.to_owned(), today: 0, ..used } }
    }
}

fn uses(app: &App, r: &Reader, bot: u64) -> Result<Uses> {
    Ok(r.get::<Uses>(USES, bot)?.unwrap_or_default().now(&Date::today(&app.config).iso()))
}

fn change_uses(app: &App, w: &Writer, bot: u64, change: impl FnOnce(&mut Uses)) -> Result<()> {
    let mut used = w.get::<Uses>(USES, bot)?.unwrap_or_default().now(&Date::today(&app.config).iso());
    change(&mut used);
    w.put(USES, bot, &used)
}

pub fn create_tables(w: &Writer) -> Result<()> {
    w.0.open_table(CODES)?;
    w.0.open_table(TOKENS)?;
    w.0.open_table(MESSAGES)?;
    w.0.open_table(PASSAGES)?;
    Ok(())
}

fn load(app: &App, id: u64) -> Result<Bot> { app.db.read(|r| require(r.get(BOTS, id)?, "Assistant")) }

fn by_code(app: &App, code: &str) -> Result<Option<Bot>> {
    app.db.read(|r| { let id = r.0.open_table(CODES)?.get(code)?.map(|v| v.value()); id.map_or(Ok(None), |id| r.get(BOTS, id)) })
}

fn save(app: &App, id: Option<u64>, settings: Settings) -> Result<Bot> {
    let settings = settings.cleaned()?;
    let code = random_token()?[..12].to_owned();
    app.db.write(|w| {
        let bot = match id {
            Some(id) => Bot { settings, ..require(w.get::<Bot>(BOTS, id)?, "Assistant")? },
            None => Bot { id: w.next_id(BOTS)?, code, settings, key: None },
        };
        w.0.open_table(CODES)?.insert(bot.code.as_str(), bot.id)?;
        w.put(BOTS, bot.id, &bot)?;
        Ok(bot)
    })
}

fn remove(app: &App, id: u64) -> Result<()> {
    app.db.write(|w| {
        let bot: Bot = require(w.get(BOTS, id)?, "Assistant")?;
        for talk in w.list::<Talk>(TALKS)?.iter().filter(|t| t.bot == id) { talk::erase(w, talk)?; }
        for doc in w.list::<Doc>(DOCS)?.iter().filter(|d| d.bot == id) { w.delete(DOCS, doc.id)?; }
        for one in w.list::<Missing>(MISSING)?.iter().filter(|m| m.bot == id) { w.delete(MISSING, one.id)?; }
        for tool in w.list::<Tool>(TOOLS)?.iter().filter(|t| t.bot == id) { w.delete(TOOLS, tool.id)?; }
        w.0.open_table(PASSAGES)?.retain_in((id, 0, 0)..(id + 1, 0, 0), |_, _| false)?;
        let mut codes = w.0.open_table(CODES)?;
        codes.remove(bot.code.as_str())?;
        if let Some(key) = &bot.key { codes.remove(key.as_str())?; }
        w.delete(USES, id)?;
        w.delete(BOTS, id)?;
        Ok(())
    })
}

/// A new key for programs. The old one stops working.
fn new_key(app: &App, id: u64) -> Result<String> {
    let key = random_token()?;
    app.db.write(|w| {
        let mut bot: Bot = require(w.get(BOTS, id)?, "Assistant")?;
        let mut codes = w.0.open_table(CODES)?;
        if let Some(old) = bot.key.replace(token_key(&key)) { codes.remove(old.as_str())?; }
        codes.insert(token_key(&key).as_str(), id)?;
        w.put(BOTS, id, &bot)
    })?;
    Ok(key)
}

/// Turns the answer of a person into something the assistant knows from now on.
fn answer_missing(app: &App, id: u64, answer: &str) -> Result<u64> {
    let answer = required(answer, "The answer", 8000)?;
    let one: Missing = app.db.read(|r| require(r.get(MISSING, id)?, "Question"))?;
    learn::add_text(app, one.bot, &one.question.chars().take(100).collect::<String>(), &format!("{}\n{answer}", one.question))?;
    app.db.write(|w| w.delete(MISSING, id))?;
    Ok(one.bot)
}

/// Old conversations are forgotten.
pub fn forget_old(app: &App) -> Result<()> {
    let before = now_ms().saturating_sub(app.config.bots.keep_days * DAY);
    app.db.write(|w| {
        for talk in w.list::<Talk>(TALKS)?.iter().filter(|t| t.updated < before) { talk::erase(w, talk)?; }
        Ok(())
    })
}

// ---- API ----

async fn list(State(app): State<App>, user: User) -> Result<Json<Vec<Value>>> {
    user.need(Role::Editor)?;
    app.db.read(|r| r.list::<Bot>(BOTS)?.into_iter().map(|b| Ok(json!({ "id": b.id, "settings": b.settings, "uses": uses(&app, r, b.id)? }))).collect()).map(Json)
}

async fn create(State(app): State<App>, user: User, Json(new): Json<Settings>) -> Result<Json<Value>> {
    user.need(Role::Editor)?;
    save(&app, None, new).map(|b| Json(json!({ "id": b.id, "code": b.code, "settings": b.settings })))
}

async fn show(State(app): State<App>, user: User, Path(id): Path<u64>) -> Result<Json<Value>> {
    user.need(Role::Editor)?;
    let bot = load(&app, id)?;
    app.db.read(|r| Ok(Json(json!({
        "settings": bot.settings, "code": bot.code, "uses": uses(&app, r, id)?,
        "documents": r.list::<Doc>(DOCS)?.into_iter().filter(|d| d.bot == id).collect::<Vec<_>>(),
        "missing": r.list::<Missing>(MISSING)?.into_iter().filter(|m| m.bot == id).collect::<Vec<_>>(),
        "talks": r.list::<Talk>(TALKS)?.into_iter().filter(|t| t.bot == id).map(|t| json!({ "id": t.id, "first": t.first, "updated": t.updated, "contact": t.contact })).collect::<Vec<_>>(),
    }))))
}

async fn update(State(app): State<App>, user: User, Path(id): Path<u64>, Json(new): Json<Settings>) -> Result<Json<Value>> {
    user.need(Role::Editor)?;
    save(&app, Some(id), new).map(|b| Json(json!({ "id": b.id, "settings": b.settings })))
}

async fn delete(State(app): State<App>, user: User, Path(id): Path<u64>) -> Result<Json<Value>> {
    user.need(Role::Editor)?;
    remove(&app, id)?;
    Ok(Json(json!({ "deleted": id })))
}

#[derive(Deserialize)]
struct NewText { name: String, text: String }

async fn new_text(State(app): State<App>, user: User, Path(id): Path<u64>, Json(new): Json<NewText>) -> Result<Json<Doc>> {
    user.need(Role::Editor)?;
    load(&app, id)?;
    learn::add_text(&app, id, &new.name, &new.text).map(Json)
}

async fn delete_doc(State(app): State<App>, user: User, Path((id, doc)): Path<(u64, u64)>) -> Result<Json<Value>> {
    user.need(Role::Editor)?;
    learn::remove(&app, id, doc)?;
    Ok(Json(json!({ "deleted": doc })))
}

#[derive(Deserialize)]
struct Asked { question: String, #[serde(default)] conversation: String }

/// For programs: waits for the answer.
async fn ask(State(app): State<App>, headers: axum::http::HeaderMap, Json(asked): Json<Asked>) -> Result<Json<Value>> {
    let given = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    let bot = by_code(&app, &token_key(given))?.filter(|b| !given.is_empty() && b.key.as_deref() == Some(&token_key(given))).ok_or_else(|| AppError::new(StatusCode::UNAUTHORIZED, "The key is missing or wrong"))?;
    let talk = if asked.conversation.is_empty() { talk::start(&app, &bot, "Program")? } else { talk::by_token(&app, &bot, &asked.conversation)? };
    let work = talk::ask(&app, &bot, &talk, &asked.question)?;
    work.await.map_err(AppError::internal)?;
    let last = require(app.db.read(|r| talk::messages(r, talk.id))?.pop(), "Answer")?;
    Ok(Json(json!({ "conversation": talk.token, "answer": last.text, "sources": last.sources, "failed": last.failed, "not_in_documents": last.missing })))
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/api/bots", get(list).post(create))
        .route("/api/bots/{id}", get(show).put(update).delete(delete))
        .route("/api/bots/{id}/texts", post(new_text))
        .route("/api/bots/{id}/documents/{doc}", axum::routing::delete(delete_doc))
        .route("/api/ask", post(ask))
        .merge(pages::routes())
        .layer(DefaultBodyLimit::max(MOST_SENT))
        .merge(public::routes())
}
