// No console window: a double-click opens only the settings. Pal Engine still reads the
// server's stdout and stderr through the pipes it passes.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod elevenlabs;
mod lifecycle;
mod logging;
mod presets;
mod server;
mod settings;
mod upstream;
mod vault;

#[cfg(test)]
mod gateway_tests;

use std::io::Write;
use std::sync::Arc;

const TOKEN_ENV: &str = "PAL_ENGINE_SESSION_TOKEN";

fn parent_pid(args: &[String]) -> u32 {
    args.iter()
        .position(|a| a == "--parent-pid")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn default_vault() -> Arc<dyn vault::Vault> {
    #[cfg(windows)]
    {
        Arc::new(vault::WinVault)
    }
    #[cfg(not(windows))]
    {
        Arc::new(vault::MemoryVault::default())
    }
}

fn run_server(parent: u32) -> i32 {
    let token = std::env::var(TOKEN_ENV).unwrap_or_default();
    std::env::remove_var(TOKEN_ENV);
    if token.chars().count() < 32 {
        eprintln!("error: {TOKEN_ENV} is missing or too short");
        return 2;
    }
    let store = config::ProviderStore::new(default_vault(), config::providers_path());
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread().enable_all().build() else {
        eprintln!("error: could not start the server runtime");
        return 1;
    };
    runtime.block_on(async move {
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
        lifecycle::watch_stdin(stop_tx.clone());
        if parent != 0 && !lifecycle::watch_parent(parent, stop_tx.clone()) {
            warn!("Parent process {parent} is not running");
            return 0;
        }
        store.refresh();
        let state = match server::AppState::new(store, token) {
            Ok(state) => state,
            Err(error) => {
                warn!("{error}");
                return 2;
            }
        };
        let stop = async move {
            if let Some(reason) = stop_rx.recv().await {
                info!("Stopping: {reason}");
            }
        };
        match server::serve(state, stop).await {
            Ok(()) => 0,
            Err(error) => {
                warn!("Server stopped: {}", error.kind());
                1
            }
        }
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version") {
        let mut out = std::io::stdout();
        let _ = writeln!(out, "{}", env!("CARGO_PKG_VERSION"));
        let _ = out.flush();
        return;
    }
    if args.iter().any(|a| a == "--serve") {
        let code = run_server(parent_pid(&args));
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // The stdin watcher may still be blocked in a read: leave without waiting on it.
        std::process::exit(code);
    }
    // --settings, or no mode at all (a double-click on the exe).
    settings::run(default_vault());
}
