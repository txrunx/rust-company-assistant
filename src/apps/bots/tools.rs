//! What an assistant can ask other systems, like the state of an order.

use super::*;
use crate::web::{explain, read_body};
use std::collections::BTreeMap;

pub const OWN: [&str; 3] = ["search_documents", "not_in_documents", "leave_message"];
const MOST_BODY: usize = 200_000;
/// What the AI gets to see of an answer.
const MOST_LETTERS: usize = 12_000;
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tool {
    pub id: u64,
    pub bot: u64,
    pub name: String,
    pub about: String,
    /// It changes something, so its values are sent as JSON with POST.
    pub posts: bool,
    /// With names in braces, like https://example.com/orders/{number}
    pub address: String,
    /// One per line, like "number: The order number, like A-1001".
    pub inputs: String,
    pub header: String,
    pub secret: String,
}

impl Tool {
    pub fn fields(&self) -> Vec<(String, String)> {
        self.inputs.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split_once(':').map_or((l.trim().to_owned(), String::new()), |(a, b)| (a.trim().to_owned(), b.trim().to_owned()))).collect()
    }

    pub fn cleaned(self) -> Result<Self> {
        let is_word = |w: &str| !w.is_empty() && w.len() <= 40 && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        let tool = Self { name: self.name.trim().to_lowercase().replace([' ', '-'], "_"), about: required(&self.about, "What it does", 1000)?, address: required(&self.address, "Address", 1000)?, inputs: text(&self.inputs, "What it needs", 2000)?, header: text(&self.header, "Name of the header", 100)?, secret: text(&self.secret, "Secret", 2000)?, ..self };
        if !is_word(&tool.name) { return Err(AppError::invalid("Enter a short name with plain letters, like: order_status")) }
        if OWN.contains(&tool.name.as_str()) { return Err(AppError::invalid("This name is already used by the assistant itself")) }
        let fields = tool.fields();
        if fields.len() > 10 || fields.iter().any(|f| !is_word(&f.0)) { return Err(AppError::invalid("Enter up to 10 values, one per line, like: number: The order number")) }
        // A visitor must never choose which server is asked.
        let host_end = tool.address.find("://").and_then(|i| tool.address[i + 3..].find(['/', '?']).map(|e| i + 3 + e)).unwrap_or(tool.address.len());
        if tool.address[..host_end].contains('{') { return Err(AppError::invalid("Values can only be used after the name of the server")) }
        let mut plain = tool.address.clone();
        for (name, _) in &fields { plain = plain.replace(&format!("{{{name}}}"), "x"); }
        if plain.contains(['{', '}']) { return Err(AppError::invalid("The address uses a value that is not in the list")) }
        check_url(&plain)?;
        if !tool.header.is_empty() && reqwest::header::HeaderName::from_bytes(tool.header.as_bytes()).is_err() { return Err(AppError::invalid("The name of the header is not valid")) }
        if reqwest::header::HeaderValue::from_str(&tool.secret).is_err() { return Err(AppError::invalid("The secret has letters that can't be sent")) }
        if tool.header.is_empty() != tool.secret.is_empty() { return Err(AppError::invalid("Enter both the name of the header and the secret, or neither")) }
        Ok(tool)
    }

    /// Where it asks, with the values filled in.
    fn filled(&self, values: &BTreeMap<String, String>) -> std::result::Result<url::Url, String> {
        let mut address = self.address.clone();
        for (name, _) in self.fields() {
            let value = values.get(&name).map_or("", String::as_str);
            // "." and ".." would lead to another address.
            if address.contains(&format!("{{{name}}}")) && (value.trim().is_empty() || value.chars().all(|c| c == '.')) { return Err(format!("{name} is missing")) }
            address = address.replace(&format!("{{{name}}}"), &url::form_urlencoded::byte_serialize(value.trim().as_bytes()).collect::<String>().replace('+', "%20"));
        }
        url::Url::parse(&address).map_err(|_| "The address is not valid".into())
    }

    pub async fn call(&self, app: &App, input: &Value) -> std::result::Result<String, String> {
        let values: BTreeMap<String, String> = self.fields().into_iter().filter_map(|(name, _)| { let v = &input[&name]; let v = v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, str::to_owned); (!v.is_empty()).then_some((name, v.chars().take(LONGEST).collect())) }).collect();
        let mut url = self.filled(&values)?;
        if !app.config.bots.allow_private_addresses && literal_is_private(&url) { return Err("Private network addresses are not allowed".into()) }
        let rest: BTreeMap<&String, &String> = values.iter().filter(|(name, _)| !self.address.contains(&format!("{{{name}}}"))).collect();
        let request = if self.posts { app.apps.bots.caller.post(url).json(&rest) } else {
            if !rest.is_empty() { url.query_pairs_mut().extend_pairs(rest); }
            app.apps.bots.caller.get(url)
        };
        let request = if self.header.is_empty() { request } else { request.header(&self.header, &self.secret) };
        let load = async {
            let mut response = request.send().await.map_err(|e| explain(&e))?;
            let status = response.status();
            let body = String::from_utf8_lossy(&read_body(&mut response, MOST_BODY).await?).chars().take(MOST_LETTERS).collect::<String>();
            if status.is_success() { Ok(if body.trim().is_empty() { "Done".into() } else { body }) } else { Err(format!("The other system answered {}", status.as_u16())) }
        };
        tokio::time::timeout(LIMIT, load).await.unwrap_or_else(|_| Err("The other system didn't answer in time".into()))
    }
}

pub fn of(r: &Reader, bot: u64) -> Result<Vec<Tool>> { Ok(r.list::<Tool>(TOOLS)?.into_iter().filter(|t| t.bot == bot).collect()) }

/// `id` is 0 for a new one. An empty secret keeps the old one, as long as the server stays the same.
pub fn save(app: &App, bot: u64, id: u64, new: Tool) -> Result<Tool> {
    let host = |address: &str| url::Url::parse(address.split('{').next().unwrap_or("")).ok().map(|u| u.origin());
    app.db.write(|w| {
        require(w.get::<Bot>(BOTS, bot)?, "Assistant")?;
        let all: Vec<Tool> = w.list::<Tool>(TOOLS)?.into_iter().filter(|t| t.bot == bot).collect();
        let mut new = new;
        if id > 0 {
            let old = require(all.iter().find(|t| t.id == id), "Tool")?;
            if new.secret.trim().is_empty() && !new.header.trim().is_empty() {
                if host(&old.address) != host(new.address.trim()) { return Err(AppError::invalid("Enter the secret again, because the server is another one")) }
                new.secret.clone_from(&old.secret);
            }
        }
        let tool = Tool { id: if id > 0 { id } else { w.next_id(TOOLS)? }, bot, ..new.cleaned()? };
        if all.iter().any(|t| t.name == tool.name && t.id != tool.id) { return Err(AppError::conflict("There is already a tool with this name")) }
        if all.len() >= 20 && id == 0 { return Err(AppError::invalid("An assistant can have 20 tools at most")) }
        w.put(TOOLS, tool.id, &tool)?;
        Ok(tool)
    })
}

pub fn remove(app: &App, bot: u64, id: u64) -> Result<()> {
    app.db.write(|w| { require(w.get::<Tool>(TOOLS, id)?.filter(|t| t.bot == bot), "Tool")?; w.delete(TOOLS, id)?; Ok(()) })
}
