//! brain-rt-serve — the HTTP daemon: the brain-rt engine in one
//! process; clients talk over localhost and pay no cold start
//! (encoder + graph build) per request.
//!
//! Run: brain-rt-serve [--port 8795] [--host 127.0.0.1]
//! The root is set by a POST /build {"root": ...} request.
//! The encoder comes from $BRAIN_RT_WEIGHTS_DIR or $HOME/weights/text_embed
//! (no weights → text-only: /query_hybrid and /semantic answer 400).

use brain_rt::daemon::{DEFAULT_PORT, Daemon, serve};
use brain_rt::error::Result;

#[tokio::main]
async fn main() -> Result<()> {
    let mut host = String::from("127.0.0.1");
    let mut port = DEFAULT_PORT;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--port" => {
                port = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(DEFAULT_PORT);
            }
            "--host" => {
                host = args.next().unwrap_or_else(|| host.clone());
            }
            other => {
                eprintln!(
                    "unknown argument {other:?}; usage: \
                    brain-rt-serve [--port 8795] [--host 127.0.0.1]"
                );
                std::process::exit(2);
            }
        }
    }
    let addr = format!("{host}:{port}")
        .parse()
        .map_err(|e| brain_rt::error::Error::io(format!("{host}:{port}: {e}")))?;
    let daemon = Daemon::new();
    let enc = daemon.te.is_some();
    eprintln!("brain-rt-serve on http://{addr} (encoder: {enc})");
    serve(addr, daemon).await
}
