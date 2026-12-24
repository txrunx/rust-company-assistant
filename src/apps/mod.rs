//! Every app lives in its own folder here and is switched on in `client.toml`.
//! This file is the only place that connects them to the rest of the program.

pub mod bots;

use crate::auth::Role;
use crate::config::Config;
use crate::db::Writer;
use crate::error::Result;
use crate::{alerts, App};
use axum::Router;

/// What the apps keep in memory while the program runs.
pub struct Running {
    pub bots: bots::Engine,
}

impl Running {
    pub fn new(config: &Config) -> std::result::Result<Self, String> {
        Ok(Self {
            bots: bots::Engine::new(config)?,
        })
    }
}

pub fn create_tables(w: &Writer) -> Result<()> {
    bots::create_tables(w)?;
    Ok(())
}

pub fn routes(config: &Config) -> Router<App> {
    let mut router = Router::new();
    if config.apps.bots {
        router = router.merge(bots::routes());
    }
    if config.apps.use_alerts() {
        router = router.merge(alerts::routes());
    }
    router
}

/// Menu entries of the enabled apps: address, label and the role that sees it.
/// The first one a person may see is their start page.
pub fn menu(config: &Config) -> Vec<(&'static str, &'static str, Role)> {
    let mut menu = Vec::new();
    if config.apps.bots {
        menu.push(bots::MENU);
    }
    if config.apps.use_alerts() {
        menu.push(alerts::MENU);
    }
    menu
}

pub fn start_jobs(app: &App) {
    if app.config.apps.bots {
        tokio::spawn(bots::run_learner(app.clone()));
    }
}

/// Runs every hour.
pub fn tidy(app: &App) -> Result<()> {
    bots::forget_old(app)?;
    Ok(())
}

