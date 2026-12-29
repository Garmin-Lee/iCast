// SPDX-License-Identifier: GPL-3.0-only
//! Headless core executable & CLI (`icast-core.exe`).
//!
//! Subcommands:
//! - `serve` (or no args): start the line-delimited JSON-RPC stdio server
//! - `--self-test`: verify C ABI 18 layout, native core, AirPlay runtime and JSON channel
//! - `devices`: print connected USB iOS devices as JSON
//! - `diagnostics`: print Apple USB / driver / protocol diagnostics
//! - `update check [--repo owner/repo]`: check GitHub Releases for a newer version
//! - `update status`: print staged pending update state as JSON

use std::path::PathBuf;

use icast_core::{
    build_diagnostics_report, list_usb_devices_once, run_self_test, run_stdio_server, CoreConfig,
    APP_VERSION,
};
use icast_updater::{check_latest_release, load_pending, UpdatePaths, WinHttpTransport};

fn kernel_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = kernel_dir();

    let result: Result<(), String> = match args.first().map(String::as_str) {
        None | Some("serve") => run_stdio_server(CoreConfig::from_kernel_dir(dir)),
        Some("--self-test") => run_self_test(&dir).map(|report| print!("{report}")),
        Some("devices") => list_usb_devices_once(&dir).and_then(|list| {
            let json = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
            println!("{json}");
            Ok(())
        }),
        Some("diagnostics") => build_diagnostics_report(&dir).map(|text| print!("{text}")),
        Some("update") => run_update_cli(&args[1..]),
        Some("--version") | Some("-V") => {
            println!("icast-core {APP_VERSION}");
            Ok(())
        }
        Some("--help") | Some("-h") => {
            print_help();
            Ok(())
        }
        Some(other) => Err(format!("Unknown subcommand: {other}\nRun `icast-core --help` for usage.")),
    };

    if let Err(err) = result {
        eprintln!("{err}");
        std::process::exit(1);
    }
}

fn run_update_cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("status") => {
            let paths = UpdatePaths::default_user_paths();
            let pending = load_pending(&paths);
            let out = serde_json::to_string_pretty(&serde_json::json!({
                "currentVersion": APP_VERSION,
                "pending": pending,
            }))
            .map_err(|e| e.to_string())?;
            println!("{out}");
            Ok(())
        }
        Some("check") => {
            let repo = args
                .windows(2)
                .find(|w| w[0] == "--repo")
                .map(|w| w[1].clone())
                .or_else(|| std::env::var("ICAST_UPDATE_REPO").ok())
                .unwrap_or_else(|| icast_protocol::DEFAULT_UPDATE_REPO.to_string());
            if repo.trim().is_empty() {
                return Err("Missing --repo <owner/repo> or ICAST_UPDATE_REPO".to_string());
            }
            let transport = WinHttpTransport::new(APP_VERSION);
            match check_latest_release(&transport, &repo, APP_VERSION).map_err(|e| e.to_string())? {
                Some(c) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "updateAvailable": true,
                            "currentVersion": APP_VERSION,
                            "latestVersion": c.version,
                            "releaseUrl": c.release_url,
                            "asset": c.zip_name,
                            "size": c.zip_size,
                        }))
                        .map_err(|e| e.to_string())?
                    );
                }
                None => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "updateAvailable": false,
                            "currentVersion": APP_VERSION,
                        }))
                        .map_err(|e| e.to_string())?
                    );
                }
            }
            Ok(())
        }
        _ => Err("Usage: icast-core update <check --repo owner/repo | status>".to_string()),
    }
}

fn print_help() {
    println!(
        "icast-core {APP_VERSION} - Headless iPhone USB & AirPlay Mirroring Engine\n\n\
         USAGE:\n\
         \ticast-core [COMMAND]\n\n\
         COMMANDS:\n\
         \tserve                      Run line-delimited JSON-RPC stdio server (default)\n\
         \t--self-test                Verify ABI, native core, AirPlay runtime and JSON IPC\n\
         \tdevices                    List connected USB iOS devices (JSON)\n\
         \tdiagnostics                Print Apple USB & driver diagnostics\n\
         \tupdate check --repo <r>    Check GitHub Releases for a newer version\n\
         \tupdate status              Show staged pending update status"
    );
}
