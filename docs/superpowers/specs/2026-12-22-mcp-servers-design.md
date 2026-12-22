# MCP servers for the portfolio's tools

Date: 2026-12-22
Status: decided by the controller under the owner's delegation of 2026-12-22
Parent spec: `2026-12-21-ai-native-rust-portfolio-design.md`, section 4 ("MCP surface stays small")

## 1. Why

An agent that already runs inside a harness (a coding agent, an IDE assistant, the owner's harness) should reach `reel` and `brain-rt` without opening a shell. MCP is the common interface. Every tool of this repository exposes the same abilities through the library, the CLI and MCP; the MCP server is a thin adapter over the same functions the CLI calls.

## 2. One rule above all: the schema costs tokens on every turn

Every tool's name, description and input schema is loaded into the agent's context before the first message. A server is therefore designed by its budget: **the JSON of `tools/list` must stay under 6,000 characters**, and there must be **at most six tools per server**. A test asserts both. Descriptions say what the tool does, when to use it and what comes back, in two to four sentences; they do not repeat the CLI documentation. The full JSON Schema of inputs and outputs is available on demand through a `schema` tool, so it is loaded only when an agent asks.

## 3. Transport and lifecycle

- **stdio.** One process per session, started by the harness; no ports, no daemon.
- **No state that matters.** Every call carries its own arguments. A server may cache what is expensive and keyed by content (fonts, images, a built graph) but must return the same answer after a restart.
- **Paths.** A path argument is resolved relative to the process's working directory, as the CLI does. A tool that writes a file (a frame, a contact sheet) writes under a session directory in the system's temporary directory unless the caller gives `out`; it never overwrites an existing file unless `overwrite` is true.
- **No shell, no network, no environment reads** inside the server beyond the working directory and the temporary directory.
- **Errors.** A tool that fails returns an MCP error with the text `CODE: message — hint` built from the tool's own `Error` type (reel: the `agent-contract` error; brain-rt: its `Error`). The code is the same code the CLI would exit with.

## 4. `reel` MCP server

Binary `reel-mcp` in the `reel` crate, behind a crate feature `mcp` (off by default), so that users of the CLI do not compile the MCP SDK.

| Tool | Input | Output |
|---|---|---|
| `validate_timeline` | `timeline: path` | output size, fps, length, scenes (id, start, duration), or the list of located errors |
| `render_frame` | `timeline`, `at: number`, `scale?: number` (0 < scale ≤ 1), `out?: path` | path of the PNG, width, height, scene id, scene time |
| `render_contact_sheet` | `timeline`, `per_scene?: integer` (1 to 12), `scale?: number` | path, width, height, number of tiles, and the list of tile times |
| `reel_schema` | `command?: "validate" \| "frame" \| "sheet" \| "timeline"` | the JSON Schema |

Four tools. Each output is the same JSON the CLI returns in its envelope's `result`.

## 5. `brain-rt` MCP server

Binary `brain-rt-mcp` in the `brain-rt` crate, behind a crate feature `mcp` (off by default). Commands of heavy features are listed only when the server was built with them; a server built without `onnx` or `daemon` does not advertise those tools.

| Tool | Input | Output |
|---|---|---|
| `apply_edit` | `program: JSON` (the edit program), `text: string` | the new text, added and removed line counts, the signature |
| `build_graph` | `root: path` | the node-link graph |
| `search_graph` | `graph: JSON`, `query: string`, `limit?: integer` | hits (id, label, source file, community, score) |
| `scan_rules` | `rules: JSON`, `payload: JSON` | the decision, labels, severity, matches |
| `brain_rt_schema` | `command?: string` | the JSON Schema of a command's input and output |

Five tools, always available with no default features.

## 6. Found while demonstrating the tools on 2026-12-22

Three defects surfaced when an agent used `brain-rt` by hand. They are fixed with the server:

1. **A query of several words finds nothing.** `brain-rt search graph.json "overflow container"` returns zero hits, because the query is treated as one substring. An agent asks in phrases. Required: a query is split on whitespace; a hit must match every term (each term a substring, case-insensitive, as today); the result is ranked by the sum of term scores. A single term behaves exactly as before. Amendment (review of 2026-12-22): when a query has more than one term and no node carries every term, the search returns the nodes that carry the most terms, ranked by the number of matched terms, then by the sum of the term scores; each hit carries `matched_terms` (how many of the query's terms it carries), and the text output says that the match is partial, for example `no full match for "anchor rotation"; closest (1 of 2 terms): …`. A query with one term behaves exactly as before.
2. **Empty results are silent.** In text mode a search with no hits prints nothing and exits 0; so does `reel`-style success. Required: text mode prints `no hits for "<query>"`; JSON mode keeps the empty list and adds nothing else.
3. **The rule format is not discoverable.** `brain-rt scan` with a pack lacking a `domains` object answers a correct error, but nothing short of reading the source tells an agent what a valid pack looks like. Required: `brain-rt schema --command scan` contains a complete valid example pack and payload, and the error's hint points to that command.

## 7. Testing

- An in-process MCP client (the SDK's own client over an in-memory transport) lists the tools and calls each one against the fixtures; every call's output equals what the CLI returns for the same input.
- The token-budget test: `tools/list` JSON under 6,000 characters, at most six tools.
- The four gates and `scripts/wasm-check.sh` pass; the `mcp` feature builds and its tests pass under `cargo test -p <crate> --features mcp`.

## 8. Minimum supported Rust

The MCP SDK for Rust (`rmcp` 3.17.0, Apache-2.0) requires Rust 1.88. The workspace's `rust-version` is 1.85. Each crate that carries an MCP binary declares `rust-version = "1.88"` itself; the workspace keeps 1.85 so that users of the libraries and CLIs alone are not forced to upgrade.

## 9. Token cost: the four modes (added on 2026-12-22 after the owner's objection)

Section 2 keeps the standing cost small. The owner pointed out that the cost can be removed outright in the right harness. A server is therefore built to work well in four modes, from the cheapest standing cost upward:

| Mode | What sits in the agent's context while the tools are unused | What the server must provide |
|---|---|---|
| **Shell only** | nothing | a self-documenting CLI (`--help`, errors with a hint, `schema` on demand) and an agent card (below) |
| **Deferred tools** | the tool names only | tools marked as deferred when the SDK supports it; names that say what the tool does without their descriptions |
| **Direct MCP** | the `tools/list` JSON | the budget of section 2 |
| **Code execution** | one code tool | compact JSON outputs, files written to disk and returned as paths, composite tools so that a chain is one call |

- **Composite tools.** A chain of calls costs far more in intermediate results than in definitions. `render_contact_sheet` already replaces up to twelve frame calls. `brain-rt` gets the same shape: `search_graph` accepts either a built graph or a `root` path, so that "build then search" is one call and the graph never passes through the context unless asked for.
- **Agent card.** Each tool ships a file of at most 400 tokens (a `SKILL.md` in the format the owner's harness already loads, and the same text at `<tool> --agent-card` on stdout): when to use the tool, the three or four commands that cover most cases, the three mistakes agents make most, and how to get the schema. A harness that supports progressive disclosure loads it only when the task matches; an agent in a shell reads it when it decides to.
- **Measured, not claimed.** The comparison stage measures tokens per task for the same job in each mode, with the numbers in a committed results file, in the format of `agent-contract`. Reductions published by vendors (98.7 % on one example; 38–63 % at named customers; one independent test with 92 % fewer tokens on one task and 2.2 times the cost on another) are vendor or third-party figures and are quoted as such, never as ours.
- **Limits, stated.** Code execution pays off on multi-step chains and not on single calls; it needs a sandbox in the harness. Deferred loading is a harness feature and cannot be forced from the server. A cached prompt prefix makes repeated definitions cheap but not free.
