//! The web pages of the assistants.

use super::*;
use crate::clock::time;
use crate::ui::{badge, checkbox, confirm, error_text, field, heading, select, site as address_of, textarea, Page, PageResult, Visitor};
use axum::extract::multipart::MultipartError;
use axum::extract::Multipart;
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Form;
use maud::{html, Markup};

pub const MENU: (&str, &str, Role) = ("/bots", "Assistants", Role::Viewer);

fn page(title: &str, refresh: bool) -> Page<'_> { Page { title, current: MENU.0, refresh_secs: refresh.then_some(3) } }
fn go(to: impl AsRef<str>) -> Response { Redirect::to(to.as_ref()).into_response() }
fn count(n: usize, one: &str, many: &str) -> String { if n == 1 { format!("1 {one}") } else { format!("{n} {many}") } }

async fn list_page(State(app): State<App>, Visitor(user): Visitor) -> PageResult {
    let is_editor = user.need(Role::Editor).is_ok();
    let all: Vec<(Bot, Uses, usize)> = app.db.read(|r| {
        let missing: Vec<Missing> = r.list(MISSING)?;
        r.list::<Bot>(BOTS)?.into_iter().map(|b| Ok((uses(&app, r, b.id)?, missing.iter().filter(|m| m.bot == b.id).count(), b))).map(|x: Result<_>| x.map(|(u, m, b)| (b, u, m))).collect()
    })?;
    Ok(page("Assistants", false).show(&app, &user, html! {
        (heading("Assistants", "They answer questions from your own documents", html! { @if is_editor { a class="btn primary" href="/bots/new" { "New assistant" } } }))
        @if all.is_empty() { div class="card empty" { h2 { "No assistants yet" } p class="muted" { "Give one your price list, your rules and your website. It answers questions from them and shows where it found the answer." } } }
        @else { div class="card scroll" { table {
            thead { tr { th { "Assistant" } th { "Who can ask" } @if is_editor { th class="num" { "Answers this month" } th class="num" { "Cost" } th class="num" { "Not answered" } } } }
            tbody { @for (bot, used, missing) in &all { tr {
                td { a href={ "/bots/" (bot.id) } { (bot.settings.name) } }
                td { (if bot.settings.open { "Everyone with the link" } else { "Your team" }) }
                @if is_editor { td class="num" { (used.answers) } td class="num" { "$" (format!("{:.2}", used.cost)) } td class="num" { @if *missing > 0 { a href={ "/bots/" (bot.id) "/missing" } { (missing) } } @else { "0" } } }
            } } }
        } } }
    }))
}

// ---- Settings ----

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct SettingsForm { name: String, greeting: String, job: String, examples: String, open: Option<String>, knows_more: Option<String>, takes_messages: Option<String>, most_per_day: String, most_per_month: String }

impl SettingsForm {
    fn of(s: &Settings) -> Self {
        let on = |yes: bool| yes.then(|| "on".to_owned());
        Self { name: s.name.clone(), greeting: s.greeting.clone(), job: s.job.clone(), examples: s.examples.clone(), open: on(s.open), knows_more: on(s.knows_more), takes_messages: on(s.takes_messages), most_per_day: s.most_per_day.to_string(), most_per_month: s.most_per_month.to_string() }
    }

    fn settings(&self) -> Result<Settings> {
        let wrong = |what: &str| AppError::invalid(format!("Enter a number for \"{what}\""));
        Ok(Settings {
            name: self.name.clone(), greeting: self.greeting.clone(), job: self.job.clone(), examples: self.examples.clone(), open: self.open.is_some(), knows_more: self.knows_more.is_some(), takes_messages: self.takes_messages.is_some(),
            most_per_day: self.most_per_day.trim().parse().map_err(|_| wrong("Questions per day"))?, most_per_month: self.most_per_month.trim().replace(',', ".").parse().map_err(|_| wrong("Highest cost per month"))?,
        })
    }
}

fn settings_view(app: &App, user: &User, form: &SettingsForm, id: Option<u64>, error: &str) -> Markup {
    let title = if id.is_some() { "Settings" } else { "New assistant" };
    page(title, false).show(app, user, html! {
        (heading(title, "", html! { @if let Some(id) = id { a class="btn danger" href={ "/bots/" (id) "/delete" } { "Delete" } } }))
        form method="post" class="card narrow" {
            (field("Name", "name", &form.name).hint("Visitors see it, like \"Harbour Cycles help\"."))
            (textarea("Greeting", "greeting", &form.greeting, "The first thing visitors read (optional)."))
            (textarea("What it should do", "job", &form.job, "How it should sound, what matters to you, and what it should never say (optional). Facts belong into the documents."))
            (textarea("Example questions", "examples", &form.examples, "Visitors can click them. One per line, up to 6 (optional)."))
            (checkbox("Everyone with the link can ask. Without this, only your team can", "open", form.open.is_some()))
            (checkbox("Take messages for the team, with a name and a way to answer", "takes_messages", form.takes_messages.is_some()))
            (checkbox("Also answer general questions that have nothing to do with the documents", "knows_more", form.knows_more.is_some()))
            (field("Questions per day", "most_per_day", &form.most_per_day).hint("All people together. After that, it asks them to come back tomorrow."))
            (field("Highest cost per month, in US dollars", "most_per_month", &form.most_per_month).hint("It stops answering after that, and you get an alert."))
            (error_text(error))
            div class="row" { button class="btn primary" { (if id.is_some() { "Save" } else { "Create" }) } a class="btn" href=(id.map_or("/bots".into(), |id| format!("/bots/{id}"))) { "Cancel" } }
        }
    })
}

async fn new_page(State(app): State<App>, Visitor(user): Visitor) -> PageResult {
    user.need(Role::Editor)?;
    Ok(settings_view(&app, &user, &SettingsForm { most_per_day: most_per_day().to_string(), most_per_month: most_per_month().to_string(), ..Default::default() }, None, ""))
}

async fn new_form(State(app): State<App>, Visitor(user): Visitor, Form(form): Form<SettingsForm>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    match form.settings().and_then(|s| save(&app, None, s)) { Ok(bot) => Ok(go(format!("/bots/{}", bot.id))), Err(e) => Ok((e.status, settings_view(&app, &user, &form, None, &e.message)).into_response()) }
}

async fn edit_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult {
    user.need(Role::Editor)?;
    Ok(settings_view(&app, &user, &SettingsForm::of(&load(&app, id)?.settings), Some(id), ""))
}

async fn edit_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, Form(form): Form<SettingsForm>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    match form.settings().and_then(|s| save(&app, Some(id), s)) { Ok(_) => Ok(go(format!("/bots/{id}"))), Err(e) => Ok((e.status, settings_view(&app, &user, &form, Some(id), &e.message)).into_response()) }
}

async fn delete_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult {
    user.need(Role::Editor)?;
    let bot = load(&app, id)?;
    Ok(page("Delete assistant", false).show(&app, &user, confirm("Delete assistant", &format!("\"{}\", what it knows and all its conversations will be deleted. Its link stops working.", bot.settings.name), "Delete", &format!("/bots/{id}"))))
}

async fn delete_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    remove(&app, id)?;
    Ok(go("/bots"))
}

// ---- One assistant ----

/// The head and the tabs that all its pages share.
fn show(app: &App, user: &User, bot: &Bot, tab: &str, refresh: bool, body: Markup) -> Result<Markup> {
    let is_editor = user.need(Role::Editor).is_ok();
    let here = format!("/bots/{}", bot.id);
    let missing = app.db.read(|r| Ok(r.list::<Missing>(MISSING)?.iter().filter(|m| m.bot == bot.id).count()))?;
    let tabs = [("", "What it knows".to_owned()), ("/talks", "Conversations".into()), ("/missing", format!("Not answered ({missing})")), ("/tools", "Tools".into()), ("/share", "Link and website".into())];
    Ok(page(&bot.settings.name, refresh).show(app, user, html! {
        (heading(&bot.settings.name, if bot.settings.open { "Everyone with the link can ask" } else { "Only your team can ask" }, html! { @if is_editor { a class="btn" href={ (here) "/edit" } { "Settings" } } }))
        @if is_editor { div class="tabs below" { @for (path, label) in &tabs { a href={ (here) (path) } aria-current=[(*path == tab).then_some("page")] { (label) } } } }
        (body)
    }))
}

fn doc_table(app: &App, id: u64, docs: &[Doc]) -> Markup {
    html! { div class="card scroll" { table {
        thead { tr { th { "Document" } th { "State" } th class="num" { "Pages" } th class="num" { "Passages" } th { "Read" } th {} } }
        tbody { @for d in docs { tr {
            td { a href={ "/bots/" (id) "/documents/" (d.id) } { (d.name) } p class="muted small" { @match d.kind { Kind::File => "File", Kind::Text => "Text", Kind::Website => { "Website, read again every week" } } } @if !d.problem.is_empty() { p class="error" { (d.problem) } } }
            td { @if d.is_reading { (badge("retry", "…", "Reading")) } @else if d.passages == 0 { (badge("down", "✕", "Not read")) } @else if !d.problem.is_empty() { (badge("retry", "!", "Old version")) } @else { (badge("up", "✓", "Known")) } }
            td class="num" { @if d.pages > 0 { (d.pages) } @else { "–" } } td class="num" { (d.passages) }
            td { @if d.read > 0 { (time(&app.config, d.read)) } @else { "–" } }
            td { form method="post" action={ "/bots/" (id) "/documents/" (d.id) } class="row" { @if d.kind == Kind::Website && !d.is_reading { button class="link" name="what" value="again" { "Read again" } } button class="link" name="what" value="delete" { "Remove" } } }
        } } }
    } } }
}

/// `(which form, what was typed, message)`
type Wrong<'a> = (&'a str, &'a str, &'a str);

fn bot_view(app: &App, user: &User, id: u64, wrong: Wrong) -> Result<Markup> {
    let bot = load(app, id)?;
    let docs: Vec<Doc> = app.db.read(|r| r.list::<Doc>(DOCS))?.into_iter().filter(|d| d.bot == id).collect();
    let is_editor = user.need(Role::Editor).is_ok();
    let error = |form: &str| error_text(if wrong.0 == form { wrong.2 } else { "" });
    let typed = |form: &str| if wrong.0 == form { wrong.1 } else { "" };
    let here = format!("/bots/{id}");
    show(app, user, &bot, "", docs.iter().any(|d| d.is_reading), html! {
        form method="post" action={ (here) "/try" } class="card" { h2 { "Ask it" }
            label { span class="unseen" { "Your question" } input name="text" value=(typed("try")) maxlength=(LONGEST) required placeholder="Write a question"; }
            (error("try")) button class="btn primary" { "Ask" }
        }
        @if is_editor {
            @if docs.is_empty() { div class="card empty" { h2 { "It doesn't know anything yet" } p class="muted" { "Add a file, your website or a text." } } } @else { (doc_table(app, id, &docs)) }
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
                (textarea("Text", "text", typed("text"), "What it should know, in your own words."))
                (error("text")) button class="btn" { "Add" } }
        }
    })
}

async fn bot_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult { Ok(bot_view(&app, &user, id, ("", "", ""))?) }

/// Goes back to the page, or shows it again with what went wrong.
fn done(app: &App, user: &User, id: u64, form: &str, typed: &str, result: Result<()>) -> PageResult<Response> {
    match result { Ok(()) => Ok(go(format!("/bots/{id}"))), Err(e) => Ok((e.status, bot_view(app, user, id, (form, typed, &e.message))?).into_response()) }
}

#[derive(Deserialize)]
struct TryForm { text: String }

async fn try_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, Form(form): Form<TryForm>) -> PageResult<Response> {
    let bot = load(&app, id)?;
    let begun = required(&form.text, "Your question", LONGEST).and_then(|_| talk::start(&app, &bot, &user.name)).and_then(|t| talk::ask(&app, &bot, &t, &form.text).map(|_| t));
    match begun { Ok(talk) => Ok(go(format!("/ask/{}/{}", bot.code, talk.token))), Err(e) => done(&app, &user, id, "try", &form.text, Err(e)) }
}

fn upload_error(e: MultipartError) -> AppError {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE { AppError::invalid(format!("Together the files are larger than {} MB. Add fewer at once", MOST_SENT / 1024 / 1024)) } else { AppError::invalid("The upload was interrupted. Please try again") }
}

async fn files_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, mut form: Multipart) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let read = async {
        let mut n = 0;
        while let Some(part) = form.next_field().await.map_err(upload_error)? {
            let name = part.file_name().unwrap_or("").to_owned();
            let bytes = part.bytes().await.map_err(upload_error)?;
            if name.is_empty() || bytes.is_empty() { continue }
            learn::add_file(&app, id, &name, bytes.to_vec())?;
            n += 1;
        }
        if n == 0 { Err(AppError::invalid("Choose at least one file")) } else { Ok(()) }
    }.await;
    done(&app, &user, id, "files", "", read)
}

#[derive(Deserialize)]
struct WebsiteForm { url: String, pages: u32 }

async fn website_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, Form(form): Form<WebsiteForm>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let read = learn::add_website(&app, id, &form.url, form.pages).map(|_| ());
    done(&app, &user, id, "website", &form.url, read)
}

async fn text_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, Form(form): Form<NewText>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let added = learn::add_text(&app, id, &form.name, &form.text).map(|_| ());
    done(&app, &user, id, "text", &form.text, added)
}

fn doc_of(app: &App, id: u64, doc: u64) -> Result<Doc> { app.db.read(|r| require(r.get::<Doc>(DOCS, doc)?.filter(|d| d.bot == id), "Document")) }

async fn doc_page(State(app): State<App>, Visitor(user): Visitor, Path((id, doc)): Path<(u64, u64)>) -> PageResult {
    user.need(Role::Editor)?;
    let (bot, doc) = (load(&app, id)?, doc_of(&app, id, doc)?);
    let all = app.db.read(|r| learn::text_of(r, &doc))?;
    Ok(show(&app, &user, &bot, "", doc.is_reading, html! { div class="card" { h2 { (doc.name) }
        p class="muted small" { (count(all.len(), "passage", "passages")) ", as the assistant reads them." @if all.len() > 200 { " The first 200 are shown." } }
        @for p in all.iter().take(200) { article class="post-card" { p class="muted small" { @if p.url.is_empty() { (p.place) } @else { a href=(p.url) rel="noreferrer" { (p.name) } } } p class="page-text" { (p.text) } } }
    } })?)
}

#[derive(Deserialize)]
struct DocForm { what: String }

async fn doc_form(State(app): State<App>, Visitor(user): Visitor, Path((id, doc)): Path<(u64, u64)>, Form(form): Form<DocForm>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    if form.what == "again" { let doc = doc_of(&app, id, doc)?; if doc.kind == Kind::Website { learn::begin(&app, doc); } } else { learn::remove(&app, id, doc)?; }
    Ok(go(format!("/bots/{id}")))
}

// ---- Conversations ----

async fn talks_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult {
    user.need(Role::Editor)?;
    let bot = load(&app, id)?;
    let mut all: Vec<Talk> = app.db.read(|r| r.list::<Talk>(TALKS))?.into_iter().filter(|t| t.bot == id).collect();
    all.sort_by_key(|t| std::cmp::Reverse(t.updated));
    Ok(show(&app, &user, &bot, "/talks", false, html! {
        @if all.is_empty() { div class="card empty" { p class="muted" { "Nobody has asked anything yet." } } }
        @else { div class="card scroll" { table {
            thead { tr { th { "First question" } th { "Who" } th { "Last question" } } }
            tbody { @for t in all.iter().take(200) { tr {
                td { a href={ "/bots/" (id) "/talks/" (t.id) } { (t.first) } @if t.contact.is_some() { " " (badge("up", "✓", "Left a message")) } }
                td { (t.contact.as_ref().map_or(&t.who, |c| &c.name)) } td { (time(&app.config, t.updated)) }
            } } }
        } } @if all.len() > 200 { p class="muted" { "The newest 200 of " (all.len()) " are shown." } } }
        p class="muted small" { "Conversations are deleted " (app.config.bots.keep_days) " days after the last question." }
    })?)
}

fn talk_of(app: &App, id: u64, talk: u64) -> Result<Talk> { app.db.read(|r| require(r.get::<Talk>(TALKS, talk)?.filter(|t| t.bot == id), "Conversation")) }

async fn talk_page(State(app): State<App>, Visitor(user): Visitor, Path((id, talk)): Path<(u64, u64)>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let (bot, talk) = (load(&app, id)?, talk_of(&app, id, talk)?);
    let here = format!("/bots/{id}/talks/{}", talk.id);
    let shown = show(&app, &user, &bot, "/talks", false, html! {
        @if let Some(c) = &talk.contact { div class="card" { h2 { "Message for you" } dl class="facts" { dt { "Name" } dd { (c.name) } dt { "Answer to" } dd { (c.reach) } dt { "Message" } dd class="pre" { (c.message) } } } }
        iframe class="messages" src={ (here) "/messages" } title="Messages" {}
        form method="post" action={ (here) "/delete" } { button class="btn danger" { "Delete this conversation" } }
    })?;
    // Pages of the team show no frames otherwise.
    let policy = "default-src 'none'; img-src 'self'; style-src 'self'; frame-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'";
    Ok(([(header::CONTENT_SECURITY_POLICY, policy)], shown).into_response())
}

async fn talk_messages(State(app): State<App>, Visitor(user): Visitor, Path((id, talk)): Path<(u64, u64)>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let (bot, talk) = (load(&app, id)?, talk_of(&app, id, talk)?);
    let messages = app.db.read(|r| talk::messages(r, talk.id))?;
    Ok(crate::ui::framed(&app, StatusCode::OK, public::log(&app, &bot, Some(&talk), &messages, "", true)))
}

async fn talk_delete(State(app): State<App>, Visitor(user): Visitor, Path((id, talk)): Path<(u64, u64)>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    let talk = talk_of(&app, id, talk)?;
    app.db.write(|w| talk::erase(w, &talk))?;
    Ok(go(format!("/bots/{id}/talks")))
}

// ---- Questions without an answer ----

fn missing_view(app: &App, user: &User, id: u64, wrong: (u64, &str, &str)) -> Result<Markup> {
    let bot = load(app, id)?;
    let mut all: Vec<Missing> = app.db.read(|r| r.list::<Missing>(MISSING))?.into_iter().filter(|m| m.bot == id).collect();
    all.reverse();
    show(app, user, &bot, "/missing", false, html! {
        p class="muted below" { "The documents didn't answer these. Write the answer once, and the assistant knows it from then on." }
        @if all.is_empty() { div class="card empty" { p class="muted" { "Nothing is open." } } }
        @for m in &all { @let is_wrong = wrong.0 == m.id; form method="post" action={ "/bots/" (id) "/missing/" (m.id) } class="card" {
            h2 { (m.question) } p class="muted small" { (time(&app.config, m.at)) " · " a href={ "/bots/" (id) "/talks/" (m.talk) } { "Conversation" } }
            label { "Your answer" textarea name="answer" rows="2" { @if is_wrong { (wrong.1) } } } (error_text(if is_wrong { wrong.2 } else { "" }))
            div class="row" { button class="btn primary" { "Teach it" } button class="btn" name="skip" value="yes" { "Not needed" } }
        } }
    })
}

async fn missing_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult { user.need(Role::Editor)?; Ok(missing_view(&app, &user, id, (0, "", ""))?) }

#[derive(Deserialize)]
struct AnswerForm { answer: String, skip: Option<String> }

async fn missing_form(State(app): State<App>, Visitor(user): Visitor, Path((id, one)): Path<(u64, u64)>, Form(form): Form<AnswerForm>) -> PageResult<Response> {
    user.need(Role::Editor)?;
    app.db.read(|r| require(r.get::<Missing>(MISSING, one)?.filter(|m| m.bot == id), "Question"))?;
    let result = if form.skip.is_some() { app.db.write(|w| w.delete(MISSING, one)).map(|_| ()) } else { answer_missing(&app, one, &form.answer).map(|_| ()) };
    match result { Ok(()) => Ok(go(format!("/bots/{id}/missing"))), Err(e) => Ok((e.status, missing_view(&app, &user, id, (one, &form.answer, &e.message))?).into_response()) }
}

// ---- Tools ----

async fn tools_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult {
    user.need(Role::Admin)?;
    let (bot, all) = (load(&app, id)?, app.db.read(|r| tools::of(r, id))?);
    Ok(show(&app, &user, &bot, "/tools", false, html! {
        p class="muted below" { "With a tool, the assistant asks another system, like the state of an order in your shop. Everyone who can ask the assistant can make it use its tools, so only add what every one of them may see or do." }
        @if !all.is_empty() { div class="card scroll" { table { thead { tr { th { "Tool" } th { "Address" } } } tbody { @for t in &all { tr { td { a href={ "/bots/" (id) "/tools/" (t.id) } { (t.name) } p class="muted small" { (t.about) } } td { (if t.posts { "POST " } else { "GET " }) (t.address) } } } } } } }
        a class="btn" href={ "/bots/" (id) "/tools/new" } { "New tool" }
    })?)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ToolForm { name: String, about: String, address: String, inputs: String, posts: Option<String>, header: String, secret: String, remove: Option<String> }

fn tool_view(app: &App, user: &User, id: u64, tool: Option<u64>, f: &ToolForm, error: &str) -> Result<Markup> {
    let bot = load(app, id)?;
    show(app, user, &bot, "/tools", false, html! { form method="post" class="card narrow" { h2 { (if tool.is_some() { "Edit tool" } else { "New tool" }) }
        (field("Name", "name", &f.name).hint("Short, like order_status."))
        (textarea("What it does", "about", &f.about, "The assistant decides by this when to use it. Like: Gives the state of an order. Use it when someone asks where their order is."))
        (field("Address", "address", &f.address).hint("Values go in braces, like https://example.com/api/orders/{number}"))
        (textarea("What it needs", "inputs", &f.inputs, "One value per line with a colon, like: number: The order number, like A-1001. Values that are not in the address are added to it."))
        (checkbox("It changes something: send the values as JSON with POST", "posts", f.posts.is_some()))
        (field("Name of a header", "header", &f.header).hint("For a key, like Authorization.").optional())
        (field("Secret in this header", "secret", "").password("off").hint(if tool.is_some() { "Leave it empty to keep the old one." } else { "Like Bearer abc123. It is never shown again, and the AI never sees it." }).optional())
        (error_text(error))
        div class="row" { button class="btn primary" { "Save" } a class="btn" href={ "/bots/" (id) "/tools" } { "Cancel" } @if tool.is_some() { button class="btn danger" name="remove" value="yes" formnovalidate { "Remove" } } }
    } })
}

async fn tool_new_page(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult { user.need(Role::Admin)?; Ok(tool_view(&app, &user, id, None, &ToolForm::default(), "")?) }

async fn tool_page(State(app): State<App>, Visitor(user): Visitor, Path((id, tool)): Path<(u64, u64)>) -> PageResult {
    user.need(Role::Admin)?;
    let t = require(app.db.read(|r| tools::of(r, id))?.into_iter().find(|t| t.id == tool), "Tool")?;
    Ok(tool_view(&app, &user, id, Some(tool), &ToolForm { name: t.name, about: t.about, address: t.address, inputs: t.inputs, posts: t.posts.then(|| "on".into()), header: t.header, ..ToolForm::default() }, "")?)
}

fn save_tool(app: &App, user: &User, id: u64, tool: Option<u64>, f: &ToolForm) -> PageResult<Response> {
    user.need(Role::Admin)?;
    let result = match tool {
        Some(tool) if f.remove.is_some() => tools::remove(app, id, tool),
        _ => tools::save(app, id, tool.unwrap_or(0), Tool { name: f.name.clone(), about: f.about.clone(), address: f.address.clone(), inputs: f.inputs.clone(), posts: f.posts.is_some(), header: f.header.clone(), secret: f.secret.clone(), ..Tool::default() }).map(|_| ()),
    };
    match result { Ok(()) => Ok(go(format!("/bots/{id}/tools"))), Err(e) => Ok((e.status, tool_view(app, user, id, tool, f, &e.message)?).into_response()) }
}

async fn tool_new_form(State(app): State<App>, Visitor(user): Visitor, Path(id): Path<u64>, Form(form): Form<ToolForm>) -> PageResult<Response> { save_tool(&app, &user, id, None, &form) }
async fn tool_form(State(app): State<App>, Visitor(user): Visitor, Path((id, tool)): Path<(u64, u64)>, Form(form): Form<ToolForm>) -> PageResult<Response> { save_tool(&app, &user, id, Some(tool), &form) }

// ---- Link and website ----

fn share_view(app: &App, user: &User, headers: &HeaderMap, id: u64, new: Option<&str>) -> Result<Markup> {
    let bot = load(app, id)?;
    let (site, websites) = (address_of(app, headers), &app.config.server.websites);
    let address = format!("{site}/ask/{}", bot.code);
    show(app, user, &bot, "/share", false, html! {
        div class="card" { h2 { "Link" }
            @if bot.settings.open { p class="copy" { (address) } br;
                p { "Send it, link to it, or show it inside a page:" }
                @if websites.is_empty() { p class="muted small" { "To show it inside a page, first add the website to " b { "websites" } " under [server] in client.toml." } }
                @else { p class="copy" { "<iframe src=\"" (address) "\" title=\"Questions\" style=\"width:100%;height:680px;border:0\"></iframe>" } p class="muted small" { "This works on " (websites.join(", ")) "." } }
            } @else { p class="muted" { "Only your team can ask. To give it to everyone, turn on \"Everyone with the link can ask\" in its " a href={ "/bots/" (id) "/edit" } { "settings" } "." } }
        }
        @if user.need(Role::Admin).is_ok() { div class="card" { h2 { "For programs" }
            p { "Another program can ask and gets the answer with its sources:" }
            pre class="page-text" { "curl -H \"authorization: Bearer YOUR-KEY\" -H \"content-type: application/json\" -d '{\"question\": \"When are you open?\"}' " (site) "/api/ask" } br;
            @if let Some(key) = new { p { "Copy the key now. It isn't shown again:" } p class="copy" { (key) } br; }
            @else if bot.key.is_some() { p class="muted" { "There is a key. A new one replaces it at once, and the old one stops working." } br; }
            form method="post" { button class="btn" { (if bot.key.is_some() { "Make a new key" } else { "Make a key" }) } }
        } }
    })
}

async fn share_page(State(app): State<App>, headers: HeaderMap, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult { user.need(Role::Editor)?; Ok(share_view(&app, &user, &headers, id, None)?) }

async fn share_form(State(app): State<App>, headers: HeaderMap, Visitor(user): Visitor, Path(id): Path<u64>) -> PageResult {
    user.need(Role::Admin)?;
    let key = new_key(&app, id)?;
    Ok(share_view(&app, &user, &headers, id, Some(&key))?)
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/bots", get(list_page))
        .route("/bots/new", get(new_page).post(new_form))
        .route("/bots/{id}", get(bot_page))
        .route("/bots/{id}/edit", get(edit_page).post(edit_form))
        .route("/bots/{id}/delete", get(delete_page).post(delete_form))
        .route("/bots/{id}/try", post(try_form))
        .route("/bots/{id}/files", post(files_form))
        .route("/bots/{id}/website", post(website_form))
        .route("/bots/{id}/text", post(text_form))
        .route("/bots/{id}/documents/{doc}", get(doc_page).post(doc_form))
        .route("/bots/{id}/talks", get(talks_page))
        .route("/bots/{id}/talks/{talk}", get(talk_page))
        .route("/bots/{id}/talks/{talk}/messages", get(talk_messages))
        .route("/bots/{id}/talks/{talk}/delete", post(talk_delete))
        .route("/bots/{id}/missing", get(missing_page))
        .route("/bots/{id}/missing/{one}", post(missing_form))
        .route("/bots/{id}/tools", get(tools_page))
        .route("/bots/{id}/tools/new", get(tool_new_page).post(tool_new_form))
        .route("/bots/{id}/tools/{tool}", get(tool_page).post(tool_form))
        .route("/bots/{id}/share", get(share_page).post(share_form))
}
