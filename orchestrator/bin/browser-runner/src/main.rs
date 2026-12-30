//! The browser runner (ADR 0154): one HTTP service that keeps a headless browser for each chat that is browsing.
//!
//! `browser-runner serve` listens. For a chat's first page it starts itself again as `browser-runner exec`, which lowers its
//! own limits and becomes `obscura mcp`: a process with an empty environment, spoken to over its pipes. `browser-runner
//! install` copies this program to a folder, so that it can run in Obscura's own image, which has no shell and no `cp`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::Context as _;
use clap::{Parser, Subcommand};

mod child;
mod pool;
mod server;

/// Keeps the headless browsers of the chats.
#[derive(Debug, Parser)]
struct Args {
    #[command(subcommand)]
    what: What,
}

#[derive(Debug, Subcommand)]
enum What {
    /// Listens for calls.
    Serve {
        /// Where.
        #[arg(long, env = "BROWSER_RUNNER_LISTEN", default_value = "0.0.0.0:8080")]
        listen: SocketAddr,
        /// The most browsers at once. Each may take 400 MiB of memory.
        #[arg(long, env = "BROWSER_RUNNER_PLACES", default_value_t = 4, value_parser = clap::value_parser!(u8).range(1..=32))]
        places: u8,
        /// How long a browser nobody uses is kept, in seconds.
        #[arg(long, env = "BROWSER_RUNNER_IDLE_SECS", default_value_t = 300, value_parser = clap::value_parser!(u32).range(1..=3600))]
        idle_secs: u32,
        /// The program of Obscura.
        #[arg(long, env = "BROWSER_RUNNER_OBSCURA", default_value = "/obscura")]
        obscura: PathBuf,
    },
    /// Becomes one browser. The service starts this itself.
    #[command(hide = true)]
    Exec {
        /// The program of Obscura.
        obscura: PathBuf,
    },
    /// Copies this program to a file.
    Install {
        /// Where.
        to: PathBuf,
    },
}

fn main() -> anyhow::Result<()> {
    match Args::parse().what {
        What::Exec { obscura } => child::become_browser(&obscura),
        What::Install { to } => {
            std::fs::copy(std::env::current_exe()?, &to)
                .with_context(|| format!("cannot write {}", to.display()))?;
            Ok(())
        }
        What::Serve {
            listen,
            places,
            idle_secs,
            obscura,
        } => serve(
            listen,
            pool::Settings {
                obscura,
                places: places.into(),
                idle: Duration::from_secs(idle_secs.into()),
            },
        ),
    }
}

#[tokio::main]
async fn serve(listen: SocketAddr, settings: pool::Settings) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    anyhow::ensure!(
        settings.obscura.is_file(),
        "there is no {}",
        settings.obscura.display()
    );
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    tracing::info!(address = %listener.local_addr()?, places = settings.places, "listening");
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    axum::serve(listener, server::routes(pool::Pool::new(settings)))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        })
        .await?;
    Ok(())
}
