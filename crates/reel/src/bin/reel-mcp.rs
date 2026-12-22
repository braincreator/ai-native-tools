//! `reel-mcp`: the MCP server of `reel`, over stdio. One process per
//! session, started by the harness; no ports, no daemon. The tools are the
//! four of design section 4, each calling the same functions the CLI calls.

use rmcp::{ServiceExt, transport::stdio};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server = reel::mcp::ReelServer::new();
    // serve() waits for the harness's `initialize`; in a terminal with no
    // client the future stays pending, which is the documented behavior of
    // a stdio server started by hand.
    let service = server.serve(stdio()).await?;
    let reason = service.waiting().await?;
    eprintln!("reel-mcp: {reason:?}");
    Ok(())
}
