# brain-rt: a fast agent runtime

Date: 2026-12-22
Status: draft for execution; the owner delegated the remaining decisions on 2026-12-22
Parent spec: `2026-12-21-ai-native-rust-portfolio-design.md`, section 10 ("brain-rt: existing code to open")

## 1. What this is

`brain-rt` is the owner's existing Rust runtime for AI agents, written for a private product and now published as an open-source crate. It holds the fast, local, model-light parts of an agent: applying edits to text and markup, building and searching a graph of a code base, hybrid text search, local embeddings, a rule engine, and a small decision model. It does one thing on every call: returns a structured result or a structured error, with no network and no service required.

Its user is an AI agent that needs an answer in microseconds, not another model call.

## 2. Where the code comes from

The source is the crate `local/brain-rt` of the owner's private repository, at its latest committed state (about 15,300 lines in 28 files, 9 languages of syntax grammars, 12 direct dependencies). A smaller hand-made copy (about 2,800 lines) exists elsewhere and is ignored: it is an older snapshot.

**Source of truth during this stage:** the private repository stays where the owner keeps working. The published crate begins as a verbatim snapshot of one commit and is cleaned in this repository. Nothing in the private repository is changed. If the two diverge later, the owner decides which one continues; this document does not decide it.

## 3. What it contains

| Module | What it does | Heavy dependencies |
|---|---|---|
| `apply` and `apply/markup` | Applies an edit program (a list of operations) to plain text, word ranges, HTML, SVG, CSS, JSON and JSONL; any invalid step fails the whole call without changing the text | none |
| `warpbuild`, `warpsearch` | Builds a graph of a code base without a model (symbols, imports, communities) and answers queries over it with a trigram index | `rayon` |
| `text_index`, `embed_index`, `content` | BM25 index fused with vectors; index over embeddings; content handling | `rayon` |
| `astchunks` | Splits source code by its syntax tree | `tree-sitter` and nine grammars |
| `core` | A declarative rule engine: conditions over extracted properties lead to a decision | `regex` |
| `embed` | Local text embeddings from ONNX weights and a tokenizer | `ort`, `tokenizers` |
| `latent`, `inference` | Weight manifests with hash checks; a small ONNX classifier that chooses a compute budget | `ort` |
| `encoder` | The always-built `TextEncoder` boundary between the vector indexes and the ONNX encoder, so the indexes stay compiled without `onnx` | none |
| `daemon`, `watch` | An HTTP daemon exposing the runtime, and its file watcher | `tokio`, `notify` |
| `golden` | Reference tests (the golden search fixture) | none |

## 4. Guarantees

1. **No network, no system state, at run time.** The daemon is the only part that listens, and only when started. Weights are loaded from a path the caller gives.
2. **Structured results.** Every public fallible function returns the crate's error type, never a plain string and never a panic on input a caller can supply. One exception: a parser whose structured position error is part of its result — `svg::parse_d` returns `PathError` with the byte offset of the failure, which the caller matches on as data, not as a failure of the crate.
3. **The agent contract.** The CLI and the daemon's error bodies follow `agent-contract`: one JSON envelope, exit codes by error class, an error code, a message, a location where one exists, and a hint.
4. **Deterministic.** Same inputs give the same outputs; parallel code never changes the order of a result.

## 5. Changes from the private version

- **Names.** The crate is `brain-rt`; the binary is `brain-rt`. No product name, internal ticket number or private path appears anywhere in the published files. Amendment (final review): the weight-manifest loader accepts the private product's old schema prefix, so existing weight directories keep loading; the prefix string appears in the loader's source and in exactly one line of the crate's README.
- **Features.** The crate builds with no features: `apply`, `core`, `warpbuild`, `warpsearch`, `text_index`, `content` and `encoder` need only `serde`, `serde_json`, `schemars`, `agent-contract`, `regex`, `sha2` and `rayon`. Optional features add the heavy parts — four of them, as the manifest defines: `ast` (tree-sitter and nine grammars), `onnx` (`embed`, `latent`, `inference`; brings `ort` and `tokenizers`), `daemon` (the HTTP daemon and its watcher; brings `tokio` and `notify`, and implies `onnx` because the daemon's engine holds a `TextEmbed`, and `ast` because its text-corpus builders call `astchunks` unconditionally), and `coreml` (the Apple CoreML execution provider; implies `onnx`, meaningful on Apple silicon only). The default features are none. A user who needs only edit application gets a small, fast build.
- **Dependencies.** `ort` is pinned to one version; the build must not download a binary at build time without saying so: the `onnx` feature's documentation states that `ort` fetches the ONNX Runtime library when it is first built, and how to point it at a local copy.
- **Errors.** One error enum with a code per failure class, a message, an optional location and a hint. The private version returns `Result<_, String>` in about twenty public functions; each is mapped.
- **Manifests.** A new `Cargo.lock` for this crate; the private lockfile lists 685 packages for a larger workspace and is not copied.
- **Model data.** No weights are published. Test fixtures are synthetic (tiny generated ONNX files with published formulas) and stay; the script that generates them is kept next to them.

## 6. Commands

| Command | Purpose |
|---|---|
| `brain-rt apply <program.json> < file` | Applies an edit program to text from stdin; prints the new text, or the JSON envelope with `--json` |
| `brain-rt build <root>` | Builds the graph of a code base; prints the node-link JSON, which is also what `search` takes as input (with `--json` it is carried in the envelope) |
| `brain-rt search <graph.json> <query>` | Answers a query over a built graph |
| `brain-rt scan <rules.json> <payload.json>` | Runs the rule engine over a payload |
| `brain-rt embed <weights-dir> < text` | Embeds lines of text (feature `onnx`) |
| `brain-rt decide <weights-dir> <features.json>` | Chooses a compute budget (feature `onnx`) |
| `brain-rt serve` | Starts the daemon (feature `daemon`) |
| `brain-rt schema [--command <name>]` | JSON Schema of the inputs and outputs |
| `--help`, `--version` | As in every tool of this repository |

Arguments are parsed by hand, as in `agent-contract` and `reel`: unknown commands and flags give usage on stderr, nothing on stdout, exit 1.

## 7. Error codes

All codes follow `agent-contract`'s prefixes. `INPUT_` for what the caller sent: a program that does not parse (`INPUT_PROGRAM`), a step that cannot apply (`INPUT_APPLY`), a graph that does not parse (`INPUT_GRAPH`), rules that do not parse (`INPUT_RULES`), weights missing (`INPUT_WEIGHTS_MISSING`), weights whose hash does not match (`INPUT_WEIGHTS_HASH`), a value of the wrong type (`INPUT_TYPE`; the CLI's `serve` answers with it when `--host` is not a bindable address). `ENV_` for the machine: the ONNX runtime cannot be loaded (`ENV_ONNX`), a command needs a feature the binary was built without (`ENV_FEATURE`; the binary still knows the command and answers it with this code, exit 3). `TOOL_` for failures inside the crate: a local file that neither writes nor reads back (`TOOL_IO`), a corrupted or foreign graph or index cache (`TOOL_CACHE`), and any other internal failure (`TOOL_FAILED`).

## 8. Testing

- **Characterization first.** The snapshot is imported verbatim with its tests; they must pass unchanged before anything is renamed. They are the proof that the port did not change behavior.
- Every renamed or re-signatured public function keeps its tests.
- One test per error code; the conformance kit on every command's `--json` output; a fuzz test over the edit program parser and the graph loader (no panic on arbitrary input).
- Every feature combination runs in CI: a workflow job executes `scripts/features.sh`, which does `cargo check` over all eight `ast`/`onnx`/`daemon` combinations plus `--all-features` (which adds `coreml`), clippy for the default and the all-features sets, and `cargo test` for the default set, each single feature, and `--all-features`. The sets that include `onnx` download the ONNX Runtime library from its vendor's CDN at build time.

## 9. Budgets

Targets, measured in release on the owner's machine and recorded in a benchmark results file in the `agent-contract` format:

| Property | Budget |
|---|---|
| One rule of the rule engine | 1 microsecond |
| One query over a graph of 10,000 nodes | 50 microseconds |
| One edit program of ten steps on a 10 KB text | 50 microseconds |
| Cold start of `brain-rt --version` | 20 ms |

Analogues to compare against, named: aider's search-and-replace edit format (success rate on a corpus of edits with drifted context), `ripgrep` (raw search speed, as the floor for the graph query), and the Morph and Relace apply services (latency and cost per edit; they add a second model, this does not).

## 10. Order of work

1. **Import.** Verbatim snapshot, its tests green in this workspace.
2. **Manifests and features.** New manifest, optional features, new lockfile, license field.
3. **Clean.** Names, ticket numbers, private paths; one error enum replacing the string errors.
4. **Contract.** The CLI, the schemas, the conformance and fuzz tests, the README.
5. **Benchmarks** against the analogues, with results files.
