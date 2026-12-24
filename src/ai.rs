//! Asking Claude, or a model on your own computer that understands the same requests.

use crate::config::Ai as Settings;
use anthropic::types::beta::messages::{BetaCacheControl, BetaContentBlock, BetaFallbacksParam, BetaMessage, BetaMessageParam, BetaOutputConfig, BetaUsage, MessageCreateParams};
use anthropic::{ApiErrorKind, CallError, Client, ClientBuilder};
use serde_json::json;
use std::time::Duration;

/// The longest answer, in tokens. Thinking counts too.
const LONGEST: i64 = 16_000;

pub struct Ai {
    client: std::result::Result<Client, String>,
    settings: Settings,
}

impl Ai {
    pub fn new(settings: &Settings) -> Self {
        // Another server must never get the key for Claude.
        let builder = if settings.base_url.is_empty() { ClientBuilder::from_env() } else {
            let key = std::env::var("AI_KEY").ok().filter(|k| !k.trim().is_empty()).unwrap_or_else(|| "none".into());
            Client::builder().base_url(&settings.base_url).api_key(key)
        };
        let client = builder.timeout(Duration::from_secs(300)).build().map_err(|e| { eprintln!("the AI can't be used: {e}"); no_key() });
        Self { client, settings: settings.clone() }
    }

    /// Starts a conversation. Add what follows to it and never change what is there, or Claude refuses it.
    pub fn conversation(&self, system: &str, first: &str) -> MessageCreateParams {
        let params = MessageCreateParams::new(self.settings.model.as_str(), [BetaMessageParam::user(first)], LONGEST)
            .system(system)
            .cache_control(BetaCacheControl::ephemeral());
        if !self.settings.base_url.is_empty() { return params }
        let effort = json!({ "effort": self.settings.effort });
        let params = params.add_beta("server-side-fallback-2026-07-01").fallbacks(BetaFallbacksParam::Default);
        match serde_json::from_value::<BetaOutputConfig>(effort) { Ok(effort) => params.output_config(effort), Err(_) => params }
    }

    /// The next answer, ready to be added to the conversation.
    pub async fn ask(&self, params: &MessageCreateParams) -> std::result::Result<BetaMessage, String> {
        let client = self.client.as_ref().map_err(Clone::clone)?;
        let mut answer = client.beta().messages().create(params).await.map_err(|e| explain(&e))?;
        clean(&mut answer.content);
        Ok(answer)
    }

    /// What an answer cost in US dollars, if the price is known.
    pub fn cost(&self, usage: &BetaUsage) -> f64 {
        let p = &self.settings;
        let tokens = |n: Option<i64>| n.unwrap_or(0) as f64;
        (usage.input_tokens as f64 * p.price_in + tokens(usage.cache_creation_input_tokens) * p.price_in * 1.25
            + tokens(usage.cache_read_input_tokens) * p.price_cached + usage.output_tokens as f64 * p.price_out) / 1e6
    }
}

fn no_key() -> String {
    "The AI has no key that works. Set ANTHROPIC_API_KEY on the server, or AI_KEY for an AI of your own, and start the program again".into()
}

/// Leaves out what the API refuses to read again: empty texts, and what a model began before another one took over.
fn clean(content: &mut Vec<BetaContentBlock>) {
    let taken_over = content.iter().rposition(|b| b.kind() == "fallback").unwrap_or(0);
    let mut n = 0;
    content.retain(|block| {
        let is_before = n < taken_over;
        n += 1;
        match block {
            BetaContentBlock::Text(text) => !text.text.is_empty(),
            other => !is_before || other.kind() == "fallback",
        }
    });
}

fn explain(error: &CallError) -> String {
    eprintln!("asking the AI failed: {error}");
    match error {
        CallError::Api(e) => match e.kind() {
            ApiErrorKind::Authentication => no_key(),
            ApiErrorKind::PermissionDenied => "The key isn't allowed to use this AI model".into(),
            ApiErrorKind::NotFound => "The AI model in the settings doesn't exist".into(),
            ApiErrorKind::RateLimit => "The AI is used too much right now. Try again in a few minutes".into(),
            ApiErrorKind::BadRequest | ApiErrorKind::PaymentRequired if e.to_string().contains("credit") => "The AI account has no credit left".into(),
            ApiErrorKind::BadRequest => "The AI refused the request. The server's log says why".into(),
            _ => "The AI has a problem right now. Try again later".into(),
        },
        CallError::Timeout(_) => "The AI didn't answer in time".into(),
        CallError::Connection(_) => "The AI could not be reached".into(),
        // The key is looked for when the first question is sent.
        CallError::Request(e) if e.to_string().contains("credential") => no_key(),
        _ => "The AI's answer can't be used. The server's log says more".into(),
    }
}
