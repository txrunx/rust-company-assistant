use super::*;
use crate::tests::{listen, server, server_with, Server};
use axum::http::Uri;
use redb::ReadableTableMetadata;
use axum::response::{Html, IntoResponse};
use reqwest::Method;

type Heard = Arc<Mutex<Vec<Value>>>;

fn say(text: &str) -> Value { json!({ "type": "text", "text": text }) }
fn act(tool: &str, input: Value) -> Value { json!({ "type": "tool_use", "id": "toolu_1", "name": tool, "input": input }) }

/// A server that answers like Claude, but follows a list.
async fn ai(moves: Vec<Value>) -> (String, Heard) {
    let heard: Heard = Default::default();
    let kept = heard.clone();
    let answer = move |Json(asked): Json<Value>| async move {
        let n = { let mut kept = kept.lock().unwrap(); kept.push(asked); kept.len() - 1 };
        let Some(part) = moves.get(n).cloned() else { return (StatusCode::BAD_REQUEST, Json(json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "The list is over" } }))) };
        let stop = if part["type"] == "tool_use" { "tool_use" } else { "end_turn" };
        (StatusCode::OK, Json(json!({ "id": format!("msg_{n}"), "type": "message", "role": "assistant", "model": "test", "stop_reason": stop, "stop_sequence": null, "content": [part], "usage": { "input_tokens": 1000, "output_tokens": 100 } })))
    };
    (format!("http://{}", listen(Router::new().fallback(answer)).await), heard)
}

/// The shop's website and its other system.
async fn shop() -> String {
    let answer = |uri: Uri, headers: axum::http::HeaderMap, body: String| async move {
        match uri.path() {
            "/" => Html("<title>Shop</title><p>We sell bicycles.</p><a href='/hours'>Hours</a><a href='/secret'>Secret</a><a href='https://elsewhere.example/'>Other</a>").into_response(),
            "/hours" => Html("<title>Hours</title><p>Open from nine to five.</p>").into_response(),
            "/secret" => Html("<p>Not for programs.</p>").into_response(),
            "/robots.txt" => "User-agent: *\nDisallow: /secret".into_response(),
            "/moved" => (StatusCode::FOUND, [("location", "/orders/7")]).into_response(),
            path => format!("{path} {} {body}", headers.get("x-key").and_then(|v| v.to_str().ok()).unwrap_or("no key")).into_response(),
        }
    };
    format!("http://{}", listen(Router::new().fallback(answer)).await)
}

struct Setup { s: Server, admin: String, heard: Heard, key: String }

async fn with(moves: Vec<Value>, settings: Value) -> Setup {
    let (url, heard) = ai(moves).await;
    let s = server_with(&format!("[bots]\nallow_private_addresses = true\n[ai]\nbase_url = \"{url}\"\n")).await;
    let admin = s.setup().await;
    let mut new = json!({ "name": "Helper", "open": true });
    new.as_object_mut().unwrap().extend(settings.as_object().unwrap().clone());
    assert_eq!(s.call(&admin, Method::POST, "/api/bots", new).await.0, 200);
    s.call(&admin, Method::POST, "/api/bots/1/texts", json!({ "name": "Prices", "text": "A repair costs 40 dollars.\nMore: https://shop.example/repair" })).await;
    let key = new_key(&s.app, 1).unwrap();
    Setup { s, admin, heard, key }
}

impl Setup {
    async fn ask_in(&self, question: &str, conversation: &str) -> (u16, Value) {
        let answer = self.s.request("", Method::POST, "/api/ask").bearer_auth(&self.key).json(&json!({ "question": question, "conversation": conversation })).send().await.unwrap();
        (answer.status().as_u16(), answer.json().await.unwrap())
    }

    async fn ask(&self, question: &str) -> Value { self.ask_in(question, "").await.1 }
    async fn show(&self) -> Value { self.s.call(&self.admin, Method::GET, "/api/bots/1", Value::Null).await.1 }

    async fn read_all(&self) -> Value {
        for _ in 0..200 {
            let bot = self.show().await;
            if bot["documents"].as_array().unwrap().iter().all(|d| d["is_reading"] == false) { return bot }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("reading never ended")
    }

    /// What the AI was told in a request.
    fn told(&self, n: usize) -> String { self.heard.lock().unwrap()[n]["messages"].to_string() }
    fn add_tool(&self, tool: Tool) -> Result<Tool> { tools::save(&self.s.app, 1, 0, Tool { name: "order".into(), about: "Orders".into(), ..tool }) }
}

#[tokio::test]
async fn the_ai_gets_fitting_passages_with_the_question() {
    let t = with(vec![say("Hi")], json!({})).await;
    t.ask("What does a repair cost?").await;
    assert!(t.told(0).contains("[1] Prices"));
}

#[tokio::test]
async fn answers_carry_their_sources() {
    let t = with(vec![say("40 dollars [1].")], json!({})).await;
    assert_eq!(t.ask("What does a repair cost?").await["sources"][0]["name"], "Prices");
}

#[tokio::test]
async fn searching_again_finds_other_passages() {
    let t = with(vec![act("search_documents", json!({ "words": "repair" })), say("40 dollars [1].")], json!({})).await;
    t.ask("How much?").await;
    assert!(t.told(1).contains("A repair costs 40"));
}

#[tokio::test]
async fn open_questions_reach_the_team() {
    let t = with(vec![act("not_in_documents", json!({ "question": "Do you rent bikes?" })), say("I don't know.")], json!({})).await;
    t.ask("rent?").await;
    assert_eq!(t.show().await["missing"][0]["question"], "Do you rent bikes?");
}

#[tokio::test]
async fn an_answered_question_is_known_from_then_on() {
    let t = with(vec![act("not_in_documents", json!({ "question": "Do you rent bikes?" })), say("No idea"), say("Yes")], json!({})).await;
    t.ask("rent?").await;
    t.s.send_form(&t.admin, "/bots/1/missing/1", "answer=For+20+dollars+a+day").await;
    t.ask("Can I rent bikes?").await;
    assert!(t.told(2).contains("For 20 dollars a day"));
}

#[tokio::test]
async fn messages_for_the_team_are_kept() {
    let t = with(vec![act("leave_message", json!({ "name": "Ann", "reach": "ann@example.com", "message": "Call me" })), say("Done")], json!({ "takes_messages": true })).await;
    t.ask("Call me").await;
    assert_eq!(t.show().await["talks"][0]["contact"]["name"], "Ann");
}

#[tokio::test]
async fn messages_are_only_taken_when_wanted() {
    let t = with(vec![act("leave_message", json!({ "name": "Ann", "reach": "ann@example.com", "message": "Call me" })), say("Done")], json!({})).await;
    t.ask("Call me").await;
    assert_eq!(t.show().await["talks"][0]["contact"], Value::Null);
}

#[tokio::test]
async fn a_conversation_goes_on() {
    let t = with(vec![say("40 dollars [1]."), say("Yes")], json!({})).await;
    let first = t.ask("What does a repair cost?").await;
    t.ask_in("Sure?", first["conversation"].as_str().unwrap()).await;
    assert_eq!(t.heard.lock().unwrap()[1]["messages"][1]["role"], "assistant");
}

#[tokio::test]
async fn a_failed_answer_says_sorry() {
    let t = with(vec![], json!({})).await;
    assert_eq!(t.ask("Hello?").await["failed"], true);
}

#[tokio::test]
async fn it_stops_at_the_limit_of_the_day() {
    let t = with(vec![say("Hi"), say("Hi")], json!({ "most_per_day": 1 })).await;
    t.ask("One").await;
    assert_eq!(t.ask_in("Two", "").await.0, 422);
}

#[tokio::test]
async fn it_stops_when_the_money_is_used() {
    let t = with(vec![say("Hi"), say("Hi")], json!({ "most_per_month": 0.01 })).await;
    t.s.app.db.write(|w| change_uses(&t.s.app, w, 1, |u| u.cost = 0.02)).unwrap();
    assert_eq!(t.ask_in("Two", "").await.0, 422);
}

#[test]
fn a_new_month_begins_with_nothing_used() {
    let old = Uses { day: "2026-01-31".into(), today: 5, month: "2026-01".into(), answers: 9, cost: 3.0, is_told: true };
    assert_eq!(old.now("2026-02-01"), Uses { day: "2026-02-01".into(), month: "2026-02".into(), ..Uses::default() });
}

#[tokio::test]
async fn programs_need_the_key() {
    let t = with(vec![say("Hi")], json!({})).await;
    let code = load(&t.s.app, 1).unwrap().code;
    let answer = t.s.request("", Method::POST, "/api/ask").bearer_auth(code).json(&json!({ "question": "Hi" })).send().await.unwrap();
    assert_eq!(answer.status(), 401);
}

// ---- Tools ----

#[tokio::test]
async fn tools_fill_in_the_address_and_send_the_secret() {
    let t = with(vec![act("order", json!({ "number": "A 1/2" })), say("Sent")], json!({})).await;
    t.add_tool(Tool { address: format!("{}/orders/{{number}}", shop().await), inputs: "number: The number".into(), header: "x-key".into(), secret: "abc".into(), ..Tool::default() }).unwrap();
    t.ask("Where is it?").await;
    assert!(t.told(1).contains("/orders/A%201%2F2 abc"));
}

#[tokio::test]
async fn tools_that_change_something_send_json() {
    let t = with(vec![act("order", json!({ "number": "7" })), say("Done")], json!({})).await;
    t.add_tool(Tool { address: format!("{}/cancel", shop().await), inputs: "number: The number".into(), posts: true, ..Tool::default() }).unwrap();
    t.ask("Cancel it").await;
    assert!(t.told(1).replace('\\', "").contains(r#"{"number":"7"}"#));
}

#[tokio::test]
async fn tools_do_not_follow_to_other_addresses() {
    let t = with(vec![act("order", json!({})), say("Hm")], json!({})).await;
    t.add_tool(Tool { address: format!("{}/moved", shop().await), ..Tool::default() }).unwrap();
    t.ask("Where is it?").await;
    assert!(t.told(1).contains("answered 302"));
}

#[tokio::test]
async fn a_value_cannot_choose_the_server() {
    let t = with(vec![], json!({})).await;
    assert!(t.add_tool(Tool { address: "https://{host}/orders".into(), inputs: "host: The host".into(), ..Tool::default() }).is_err());
}

#[tokio::test]
async fn a_kept_secret_does_not_go_to_another_server() {
    let t = with(vec![], json!({})).await;
    let old = t.add_tool(Tool { address: "https://a.example/x".into(), header: "x-key".into(), secret: "abc".into(), ..Tool::default() }).unwrap();
    assert!(tools::save(&t.s.app, 1, old.id, Tool { address: "https://b.example/x".into(), secret: String::new(), ..old }).is_err());
}

#[tokio::test]
async fn the_secret_of_a_tool_is_not_shown() {
    let t = with(vec![], json!({})).await;
    t.add_tool(Tool { address: "https://a.example/x".into(), header: "x-key".into(), secret: "abc-secret".into(), ..Tool::default() }).unwrap();
    assert!(!t.s.page(&t.admin, "/bots/1/tools/1").await.1.contains("abc-secret"));
}

#[tokio::test]
async fn editors_cannot_change_tools() {
    let t = with(vec![], json!({})).await;
    let editor = t.s.add_user(&t.admin, "editor").await;
    assert_eq!(t.s.page(&editor, "/bots/1/tools").await.0, 403);
}

// ---- Documents ----

#[tokio::test]
async fn a_website_is_read_with_its_pages() {
    let t = with(vec![], json!({})).await;
    t.s.app.apps.bots.shelf.add_website(&t.s.app, 1, &shop().await, 20).unwrap();
    assert_eq!(t.read_all().await["documents"][1]["pages"], 2);
}

#[tokio::test]
async fn one_page_can_be_enough() {
    let t = with(vec![], json!({})).await;
    t.s.app.apps.bots.shelf.add_website(&t.s.app, 1, &shop().await, 1).unwrap();
    assert_eq!(t.read_all().await["documents"][1]["pages"], 1);
}

#[tokio::test]
async fn pages_that_programs_may_not_read_are_refused() {
    let t = with(vec![], json!({})).await;
    t.s.app.apps.bots.shelf.add_website(&t.s.app, 1, &format!("{}/secret", shop().await), 1).unwrap();
    assert!(t.read_all().await["documents"][1]["problem"].as_str().unwrap().contains("robots.txt"));
}

#[tokio::test]
async fn private_addresses_are_refused() {
    let s = server().await;
    s.setup().await;
    save(&s.app, None, Settings { name: "A".into(), most_per_day: 1, most_per_month: 1.0, ..Settings::default() }).unwrap();
    assert!(s.app.apps.bots.shelf.add_website(&s.app, 1, "http://127.0.0.1/", 1).is_err());
}

#[tokio::test]
async fn a_file_with_the_same_name_replaces_the_old_one() {
    let t = with(vec![], json!({})).await;
    for text in ["Old rules", "New rules"] {
        t.s.app.apps.bots.shelf.add_file(&t.s.app, 1, "rules.txt", text.into()).unwrap();
        t.read_all().await;
    }
    let doc: Doc = t.s.app.db.read(|r| t.s.app.apps.bots.shelf.docs(r, 1)).unwrap().pop().unwrap();
    assert_eq!(t.s.app.db.read(|r| t.s.app.apps.bots.shelf.text_of(r, &doc)).unwrap()[0].text, "New rules");
}

#[tokio::test]
async fn a_bad_file_keeps_what_was_known() {
    let t = with(vec![], json!({})).await;
    for text in ["Old rules", "  "] {
        t.s.app.apps.bots.shelf.add_file(&t.s.app, 1, "rules.txt", text.into()).unwrap();
        t.read_all().await;
    }
    assert_eq!(t.show().await["documents"][1]["passages"], 1);
}

#[tokio::test]
async fn removed_documents_are_forgotten() {
    let t = with(vec![], json!({})).await;
    t.s.call(&t.admin, Method::DELETE, "/api/bots/1/documents/1", Value::Null).await;
    assert!(t.s.app.apps.bots.shelf.find(&t.s.app, 1, "repair", 5).await.unwrap().is_empty());
}

#[tokio::test]
async fn assistants_do_not_know_what_others_know() {
    let t = with(vec![], json!({})).await;
    t.s.call(&t.admin, Method::POST, "/api/bots", json!({ "name": "Other" })).await;
    assert!(t.s.app.apps.bots.shelf.find(&t.s.app, 2, "repair", 5).await.unwrap().is_empty());
}

// ---- Visitors ----

async fn chat(t: &Setup, form: &'static str) -> String {
    let code = load(&t.s.app, 1).unwrap().code;
    let answer = t.s.request("", Method::POST, &format!("/ask/{code}")).header("content-type", "application/x-www-form-urlencoded").body(form).send().await.unwrap();
    answer.headers().get("location").map_or(String::new(), |v| v.to_str().unwrap().to_owned())
}

async fn answered(t: &Setup, here: &str) -> String {
    for _ in 0..200 {
        let page = t.s.page("", &format!("{here}/messages")).await.1;
        if !page.contains("Looking for the answer") { return page }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it never answered")
}

#[tokio::test]
async fn visitors_ask_without_signing_in() {
    let t = with(vec![say("40 dollars [1].")], json!({})).await;
    let here = chat(&t, "text=What+does+a+repair+cost").await;
    assert!(answered(&t, &here).await.contains("40 dollars [1]."));
}

#[tokio::test]
async fn closed_assistants_do_not_answer_visitors() {
    let t = with(vec![], json!({ "open": false })).await;
    let code = load(&t.s.app, 1).unwrap().code;
    assert_eq!(t.s.page("", &format!("/ask/{code}")).await.0, 404);
}

#[tokio::test]
async fn only_known_addresses_can_be_clicked() {
    let t = with(vec![say("See https://shop.example/repair or https://evil.example/")], json!({})).await;
    let here = chat(&t, "text=What+does+a+repair+cost").await;
    let page = answered(&t, &here).await;
    assert!(page.contains("href=\"https://shop.example/repair\"") && !page.contains("href=\"https://evil.example/"));
}

#[tokio::test]
async fn visitors_do_not_see_the_steps() {
    let t = with(vec![act("search_documents", json!({ "words": "repair" })), say("Yes")], json!({})).await;
    let here = chat(&t, "text=Hello").await;
    assert!(!answered(&t, &here).await.contains("Searched for"));
}

#[tokio::test]
async fn programs_that_fill_in_everything_are_ignored() {
    let t = with(vec![], json!({})).await;
    chat(&t, "text=Hello&website=spam").await;
    assert_eq!(t.show().await["talks"], json!([]));
}

#[tokio::test]
async fn a_visitor_can_say_whether_it_helped() {
    let t = with(vec![say("Yes")], json!({})).await;
    let here = chat(&t, "text=Hello").await;
    answered(&t, &here).await;
    t.s.request("", Method::POST, &format!("{here}/vote")).header("content-type", "application/x-www-form-urlencoded").body("id=2&helpful=true").send().await.unwrap();
    assert!(answered(&t, &here).await.contains("Helpful"));
}

// ---- The team ----

#[tokio::test]
async fn viewers_cannot_read_conversations() {
    let t = with(vec![], json!({})).await;
    let viewer = t.s.add_user(&t.admin, "viewer").await;
    assert_eq!(t.s.page(&viewer, "/bots/1/talks").await.0, 403);
}

#[tokio::test]
async fn the_team_sees_the_messages_in_a_frame() {
    let t = with(vec![say("Hi")], json!({})).await;
    t.ask("Hello").await;
    let page = t.s.request(&t.admin, Method::GET, "/bots/1/talks/1").send().await.unwrap();
    assert!(page.headers()["content-security-policy"].to_str().unwrap().contains("frame-src 'self'"));
}

#[tokio::test]
async fn viewers_can_ask() {
    let t = with(vec![say("Hi")], json!({ "open": false })).await;
    let viewer = t.s.add_user(&t.admin, "viewer").await;
    t.s.send_form(&viewer, "/bots/1/try", "text=Hello").await;
    assert_eq!(t.show().await["talks"][0]["first"], "Hello");
}

#[tokio::test]
async fn every_page_opens() {
    let t = with(vec![say("40 [1].")], json!({})).await;
    t.ask("repair").await;
    for path in ["", "/new", "/1", "/1/edit", "/1/delete", "/1/documents/1", "/1/talks", "/1/talks/1", "/1/talks/1/messages", "/1/missing", "/1/tools", "/1/tools/new", "/1/share"] {
        assert_eq!(t.s.page(&t.admin, &format!("/bots{path}")).await.0, 200, "{path}");
    }
}

#[tokio::test]
async fn a_rejected_form_keeps_what_was_typed() {
    let t = with(vec![], json!({})).await;
    let answer = t.s.request(&t.admin, Method::POST, "/bots/new").header("content-type", "application/x-www-form-urlencoded").body("name=&job=Be+kind&most_per_day=5&most_per_month=5").send().await.unwrap();
    assert!(answer.text().await.unwrap().contains("Be kind"));
}

#[tokio::test]
async fn old_conversations_are_forgotten() {
    let t = with(vec![say("Hi")], json!({})).await;
    t.ask("Hello").await;
    t.s.app.db.write(|w| { let talk: Talk = w.get(TALKS, 1)?.unwrap(); w.put(TALKS, 1, &Talk { updated: 1, ..talk }) }).unwrap();
    forget_old(&t.s.app).unwrap();
    assert_eq!(t.show().await["talks"], json!([]));
}

#[tokio::test]
async fn deleting_an_assistant_leaves_nothing() {
    let t = with(vec![say("Hi")], json!({})).await;
    t.ask("Hello").await;
    remove(&t.s.app, 1).unwrap();
    assert_eq!(t.s.app.db.read(|r| Ok(r.0.open_table(PASSAGES)?.len()? + r.0.open_table(MESSAGES)?.len()? + r.0.open_table(TOKENS)?.len()? + r.0.open_table(CODES)?.len()?)).unwrap(), 0);
}
