//! The chat that visitors see. Each conversation has its own secret address.

use super::*;
use crate::ui::{bare, brand, error_text, framed, PageResult};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::Form;
use maud::{html, Markup};

/// A text with addresses to click, but only those that come from the documents.
fn with_links(m: &Message) -> Markup {
    let mut last = 0;
    html! {
        @for range in talk::addresses(&m.text).into_iter().filter(|r| m.links.contains(&m.text[r.clone()].to_owned())) {
            (m.text[last..range.start]) a href=(m.text[range.clone()]) target="_blank" rel="noopener noreferrer" { (m.text[range.clone()]) }
            @let _ = last = range.end;
        }
        (m.text[last..])
    }
}

/// The part that loads again by itself while an answer is written.
pub fn log(app: &App, bot: &Bot, talk: Option<&Talk>, messages: &[Message], here: &str, for_team: bool) -> Markup {
    let is_answering = talk.is_some_and(|t| t.is_answering);
    let greeting = if bot.settings.greeting.is_empty() { "Hello! What would you like to know?" } else { &bot.settings.greeting };
    bare(app, "Messages", is_answering.then_some(2), html! { div class="log" tabindex="0" { div class="talk" role="log" {
        p { (greeting) }
        @for m in messages {
            @if m.from == Author::Visitor { p class="mine" { (m.text) } } @else {
                p { (with_links(m)) }
                @if !m.sources.is_empty() { details class="sources" { summary { @if m.sources.len() == 1 { "1 source" } @else { (m.sources.len()) " sources" } }
                    ol { @for s in &m.sources { li {
                        @if s.url.is_empty() { b { (s.name) } } @else { a href=(s.url) target="_blank" rel="noopener noreferrer" { (s.name) } } @if !s.place.is_empty() { ", " (s.place) }
                        div class="muted small quote" { (s.text) }
                    } } }
                } }
                @if for_team && !m.steps.is_empty() { p class="note" { (m.steps.join(". ")) "." } }
                @if m.failed {} @else if let Some(helpful) = m.helpful { p class="by" { (if helpful { "Helpful" } else { "Not helpful" }) } }
                @else if !for_team { form method="post" action={ (here) "/vote" } class="by votes" { input type="hidden" name="id" value=(m.id); "Did this help? " button class="link" name="helpful" value="true" { "Yes" } " " button class="link" name="helpful" value="false" { "No" } } }
            }
        }
        @if is_answering { p class="muted" { "Looking for the answer…" } }
    } } })
}

fn chat(app: &App, bot: &Bot, talk: Option<&Talk>, typed: &str, error: &str) -> Markup {
    let start = format!("/ask/{}", bot.code);
    let here = talk.map_or_else(|| start.clone(), |t| format!("{start}/{}", t.token));
    bare(app, &bot.settings.name, None, html! { div class="chat" {
        (brand(app))
        @if talk.is_some() { iframe class="messages" src={ (here) "/messages" } title="Messages" {} }
        @else {
            div class="talk" { p { (if bot.settings.greeting.is_empty() { "Hello! What would you like to know?" } else { &bot.settings.greeting }) } }
            @if !bot.settings.examples.is_empty() { form method="post" action=(here) class="options below" { @for example in bot.settings.examples.lines() { button class="btn" name="text" value=(example) { (example) } } } }
        }
        form method="post" action=(here) {
            label { span class="unseen" { "Your question" } textarea name="text" maxlength=(LONGEST) required autofocus placeholder="Write a question" { (typed) } }
            // People don't see this one. Programs that fill in everything do.
            div class="unseen" aria-hidden="true" { input name="website" tabindex="-1" autocomplete="off"; }
            (error_text(error))
            div class="row" { button class="btn primary" { "Send" } @if talk.is_some() { a href=(start) { "New conversation" } } }
        }
        br; p class="muted small" { "This is an AI and can be wrong. Check important things in the sources. The conversation is saved for " (app.config.bots.keep_days) " days, so don't enter anything secret." }
    } })
}

fn not_open(app: &App) -> Response {
    let body = html! { div class="chat" { (brand(app)) div class="card" { h1 { "This assistant isn't open" } br; p { "Please contact us another way." } } } };
    framed(app, StatusCode::NOT_FOUND, bare(app, "Not open", None, body))
}

fn go_to(address: &str) -> Response { (StatusCode::SEE_OTHER, [(header::LOCATION, address)]).into_response() }

#[derive(Deserialize)]
struct Question { text: String, #[serde(default)] website: String }

async fn first(State(app): State<App>, Path(code): Path<String>) -> PageResult<Response> {
    Ok(match by_code(&app, &code)?.filter(|b| b.settings.open && b.code == code) { Some(bot) => framed(&app, StatusCode::OK, chat(&app, &bot, None, "", "")), None => not_open(&app) })
}

async fn first_send(State(app): State<App>, Path(code): Path<String>, Form(form): Form<Question>) -> PageResult<Response> {
    let Some(bot) = by_code(&app, &code)?.filter(|b| b.settings.open && b.code == code) else { return Ok(not_open(&app)) };
    if !form.website.is_empty() { return Ok(go_to(&format!("/ask/{code}"))) }
    let begun = required(&form.text, "Your question", LONGEST).and_then(|_| talk::start(&app, &bot, "Visitor")).and_then(|t| match talk::ask(&app, &bot, &t, &form.text) {
        Ok(_) => Ok(t),
        // Nothing was said, so nothing stays.
        Err(e) => { app.db.write(|w| talk::erase(w, &t))?; Err(e) }
    });
    match begun {
        Ok(talk) => Ok(go_to(&format!("/ask/{code}/{}", talk.token))),
        Err(e) if e.status == StatusCode::UNPROCESSABLE_ENTITY => Ok(framed(&app, e.status, chat(&app, &bot, None, &form.text, &e.message))),
        Err(e) => Err(e.into()),
    }
}

/// A conversation goes on even when the assistant isn't open, since the team tries it that way.
fn open(app: &App, code: &str, token: &str) -> Result<(Bot, Talk)> {
    let bot = require(by_code(app, code)?.filter(|b| b.code == code), "Conversation")?;
    let talk = talk::by_token(app, &bot, token)?;
    Ok((bot, talk))
}

async fn show(State(app): State<App>, Path((code, token)): Path<(String, String)>) -> PageResult<Response> {
    let (bot, talk) = open(&app, &code, &token)?;
    Ok(framed(&app, StatusCode::OK, chat(&app, &bot, Some(&talk), "", "")))
}

async fn show_messages(State(app): State<App>, Path((code, token)): Path<(String, String)>) -> PageResult<Response> {
    let (bot, talk) = open(&app, &code, &token)?;
    let messages = app.db.read(|r| talk::messages(r, talk.id))?;
    Ok(framed(&app, StatusCode::OK, log(&app, &bot, Some(&talk), &messages, &format!("/ask/{code}/{token}"), false)))
}

async fn send(State(app): State<App>, Path((code, token)): Path<(String, String)>, Form(form): Form<Question>) -> PageResult<Response> {
    let (bot, talk) = open(&app, &code, &token)?;
    if !form.website.is_empty() { return Ok(go_to(&format!("/ask/{code}/{token}"))) }
    match talk::ask(&app, &bot, &talk, &form.text) {
        Ok(_) => Ok(go_to(&format!("/ask/{code}/{token}"))),
        Err(e) if e.status == StatusCode::UNPROCESSABLE_ENTITY => Ok(framed(&app, e.status, chat(&app, &bot, Some(&talk), &form.text, &e.message))),
        Err(e) => Err(e.into()),
    }
}

#[derive(Deserialize)]
struct Vote { id: u64, helpful: bool }

async fn vote(State(app): State<App>, Path((code, token)): Path<(String, String)>, Form(form): Form<Vote>) -> PageResult<Response> {
    let (_, talk) = open(&app, &code, &token)?;
    talk::vote(&app, &talk, form.id, form.helpful)?;
    Ok(go_to(&format!("/ask/{code}/{token}/messages")))
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/ask/{code}", get(first).post(first_send))
        .route("/ask/{code}/{token}", get(show).post(send))
        .route("/ask/{code}/{token}/messages", get(show_messages))
        .route("/ask/{code}/{token}/vote", post(vote))
}
