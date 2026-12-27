//! The command runner (ADR 0143): a small HTTP service that runs one shell command over a few files.
//!
//! `command-runner serve` listens; for each request it starts itself again as `command-runner exec`, a process with an
//! empty environment and low limits that runs one job and ends. The shell in it is an interpreter (`bashkit`) over a
//! file system in memory, and its Python runs in a WebAssembly sandbox: a command starts no program, opens no file of
//! this machine and has no socket.

use std::net::SocketAddr;

use anyhow::Context as _;
use clap::{Parser, Subcommand};

mod child;
mod server;
mod shell;

/// Runs shell commands for the agents of a chat, each in a process of its own.
#[derive(Debug, Parser)]
struct Args {
    #[command(subcommand)]
    what: What,
}

#[derive(Debug, Subcommand)]
enum What {
    /// Listens for jobs.
    Serve {
        /// Where.
        #[arg(long, env = "COMMAND_RUNNER_LISTEN", default_value = "0.0.0.0:8080")]
        listen: SocketAddr,
        /// The most commands at once. Each may take 512 MiB of memory.
        #[arg(long, env = "COMMAND_RUNNER_PLACES", default_value_t = 2, value_parser = clap::value_parser!(u8).range(1..=64))]
        places: u8,
    },
    /// Runs the one job on standard input. The service starts this itself.
    #[command(hide = true)]
    Exec,
}

fn main() -> anyhow::Result<()> {
    match Args::parse().what {
        What::Exec => child::main(),
        What::Serve { listen, places } => serve(listen, places),
    }
}

#[tokio::main]
async fn serve(listen: SocketAddr, places: u8) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let listener = tokio::net::TcpListener::bind(listen)
        .await
        .with_context(|| format!("cannot listen on {listen}"))?;
    tracing::info!(address = %listener.local_addr()?, places, "listening");
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    axum::serve(listener, server::routes(places.into()))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = term.recv() => {}
                _ = tokio::signal::ctrl_c() => {}
            }
        })
        .await?;
    Ok(())
}
