mod alert;
mod config;
mod history;
mod model;
mod monitor;
mod web;

use std::env;
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
use web::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Parse command line arguments
    let args: Vec<String> = env::args().collect();
    let mut config_path = "config.json".to_string();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-d" => {
                if i + 1 < args.len() {
                    let dir = &args[i + 1];
                    if let Err(e) = env::set_current_dir(dir) {
                        eprintln!("Failed to change directory to {}: {}", dir, e);
                        std::process::exit(1);
                    }
                    i += 1;
                } else {
                    eprintln!("Missing argument for -d");
                    std::process::exit(1);
                }
            }
            "-c" => {
                if i + 1 < args.len() {
                    config_path = args[i + 1].clone();
                    i += 1;
                } else {
                    eprintln!("Missing argument for -c");
                    std::process::exit(1);
                }
            }
            _ => {}
        }
        i += 1;
    }

    tracing_subscriber::registry()
        .with(tracing_subscriber::EnvFilter::new(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "netwatch=info".into()),
        ))
        .with(tracing_subscriber::fmt::layer())
        .init();

    let path = PathBuf::from(config_path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(std::path::Path::new("."));
    anyhow::ensure!(
        parent.canonicalize()? != env::current_dir()?
            || ![history::STATE, history::CACHE, "cache.json.tmp"]
                .iter()
                .any(|&file| path.file_name() == Some(file.as_ref())),
        "Config path overlaps a runtime file"
    );
    let store = config::Store::open(path).await?;
    let addr = "0.0.0.0:3000";
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let (commands, rx) = mpsc::channel(64);
    let (alerts, alert_rx) = mpsc::channel(256);
    let (shutdown, stop) = watch::channel(false);
    let delivery = tokio::spawn(alert::run(alert_rx));
    let engine = tokio::spawn(monitor::run(store, rx, alerts, stop.clone()));
    tracing::info!("Web Server listening on http://{}", addr);
    let result = axum::serve(listener, web::app(AppState { commands, stop }))
        .with_graceful_shutdown(shutdown_signal(shutdown.clone()))
        .await;
    shutdown.send_replace(true);
    engine.await?;
    match tokio::time::timeout(Duration::from_secs(30), delivery).await {
        Ok(result) => result?,
        Err(_) => tracing::warn!("Timed out draining pending webhooks"),
    }
    result?;
    Ok(())
}

async fn shutdown_signal(shutdown: watch::Sender<bool>) {
    let ctrl_c = async {
        tokio::signal::ctrl_c()
            .await
            .expect("failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("failed to install signal handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }

    tracing::info!("Stopping monitoring, saving cache and draining alerts");
    shutdown.send_replace(true);
}

#[cfg(test)]
mod tests;
