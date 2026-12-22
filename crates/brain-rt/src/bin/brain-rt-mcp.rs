//! `brain-rt-mcp`: the MCP server of brain-rt over stdio (feature `mcp`).
//! One process per session, started by the harness; no ports, no daemon.
//! stdout is the transport — anything meant for a person goes nowhere.

#[cfg(feature = "mcp")]
fn main() {
    let code = match serve() {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("brain-rt-mcp: {error}");
            2 // TOOL_: the transport or the server itself broke
        }
    };
    std::process::exit(code);
}

/// The server until the client closes the session: initialize, answer
/// requests, end when stdin ends. Everything else is rmcp's stdio loop.
#[cfg(feature = "mcp")]
fn serve() -> Result<(), String> {
    use rmcp::ServiceExt;

    let runtime = tokio::runtime::Runtime::new().map_err(|error| error.to_string())?;
    runtime.block_on(async move {
        let server = brain_rt::mcp_server::BrainRtServer::new();
        let service = server
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|error| error.to_string())?;
        // the quit reason (cancelled or closed) is the normal end
        service
            .waiting()
            .await
            .map(|_quit: rmcp::service::QuitReason| ())
            .map_err(|error| error.to_string())
    })
}

/// Compiled without the feature, the binary still knows itself: one line
/// on stderr, exit 3 — the ENV_ class, as the CLI answers its feature-off
/// commands.
#[cfg(not(feature = "mcp"))]
fn main() {
    eprintln!("brain-rt-mcp needs the mcp feature of brain-rt: rebuild with --features mcp");
    std::process::exit(3);
}
