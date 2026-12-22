use std::path::PathBuf;

use ruvia::mcp::server::McpStdioServer;
use ruvia::mcp::service::McpService;
use ruvia::storage::Database;

fn print_help() {
    eprintln!(
        "ruvia-mcp {} — Local STDIO Model Context Protocol server for Ruvia\n\
         \n\
         USAGE:\n\
           ruvia-mcp [OPTIONS]\n\
         \n\
         OPTIONS:\n\
           --data-dir <PATH>   Use a custom Ruvia data directory (default: OS local data dir)\n\
           --version           Print version information and exit\n\
           --help              Print this help message and exit",
        env!("CARGO_PKG_VERSION")
    );
}

#[tokio::main]
async fn main() {
    // All diagnostic logs MUST go to stderr so stdout carries pure JSON-RPC frames.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .without_time()
        .init();

    let mut data_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                print_help();
                return;
            }
            "--version" | "-V" => {
                println!("ruvia-mcp {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--data-dir" => match args.next() {
                Some(path) if !path.trim().is_empty() => data_dir = Some(PathBuf::from(path)),
                _ => {
                    eprintln!("Error: --data-dir requires a path argument.");
                    std::process::exit(2);
                }
            },
            other => {
                eprintln!("Error: unrecognized argument '{other}'. Use --help for usage.");
                std::process::exit(2);
            }
        }
    }

    let db = match data_dir {
        Some(dir) => Database::open_in_dir(&dir),
        None => Database::open_default(),
    };
    let db = match db {
        Ok(db) => db,
        Err(e) => {
            eprintln!("Failed to open Ruvia database: {}", e.user_message());
            std::process::exit(1);
        }
    };

    let service = McpService::new(db);
    let server = McpStdioServer::new(service);
    if let Err(e) = server.serve_stdio().await {
        tracing::error!("MCP STDIO server exited with error: {e}");
        std::process::exit(1);
    }
}
