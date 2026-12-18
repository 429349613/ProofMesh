//! Composition root for the ProofMesh Host.
mod config;

use config::{Database, Server, env};
use pm_core::auth::Auth;
use pm_postgres::Postgres;
use std::{process::ExitCode, sync::Arc};

const USAGE: &str = "pm-host [serve|migrate|--version|--help]";

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pm-host: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), &'static str> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    if args.next().is_some() {
        return Err(USAGE);
    }
    let migrate = match command.as_deref() {
        None | Some("serve") => false,
        Some("migrate") => true,
        Some("--version" | "-V") => {
            println!("pm-host {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help" | "-h") => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => return Err(USAGE),
    };
    let db = Database::load(&env)?;
    let store = Arc::new(
        Postgres::connect(&db.url, &db.schema)
            .await
            .map_err(|_| "cannot connect to the configured PostgreSQL database and schema")?,
    );
    if migrate {
        let applied = store
            .migrate()
            .await
            .map_err(|_| "schema migration failed, transaction rolled back")?;
        println!("Applied migrations {applied:?}");
        return Ok(());
    }
    store
        .check_schema()
        .await
        .map_err(|_| "incompatible database, check schema and migrations")?;
    let config = Server::load(&env)?;
    let auth = Auth {
        accounts: store.clone(),
        roster: Arc::new(config.roster),
        github_sessions: config.github_sessions,
        github_enforced: config.github_enforced,
    };
    let router = pm_api::router(auth, store, config.api);
    let listener = tokio::net::TcpListener::bind(config.bind)
        .await
        .map_err(|_| "cannot bind listener")?;
    eprintln!(
        "ProofMesh listening on {}",
        listener.local_addr().map_err(|_| "invalid listener")?
    );
    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown())
        .await
        .map_err(|_| "HTTP server failed")
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {},
            _ = term.recv() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}
