# brain-rt

A fast, local runtime for AI agents: text edited by programs (`apply`),
a graph of a code base (`warpbuild`/`warpsearch`), hybrid text search
(`text_index`), a rule engine (`core`), local embeddings on ONNX
(`embed`), a compute-budget classifier (`inference`) and a localhost
HTTP daemon (`daemon`). The same error everywhere —
[`brain_rt::error::Error`] with a class code (`INPUT_*`/`ENV_*`/`TOOL_*`),
a message and a hint.

The build with no features covers the model-light core; `ast`, `onnx`,
`daemon` and `coreml` add the heavy parts (see the header of `src/lib.rs`).

## Model weights (feature `onnx`)

The encoder loads from an operator-provided weights directory with a
`manifest.json`. The manifest schema is `brain-rt/<version>`; the loader also accepts the legacy prefix `growo/brain/<version>` of already deployed weight directories.

## Examples

Measurement scripts named for what they measure (`cargo run --release -p
brain-rt --example <name>`):

- `edit-bench` — `apply` on real edits from the repository's history
  (clean, shifted, CRLF); no feature needed.
- `embed-bench` — TextEmbed throughput on chunk documents; `onnx` plus
  operator weights.
- `embed-smoke` — a quick smoke of the real encoder; `onnx` plus weights.
- `daemon-bench` — the per-file incremental graph cache and the HTTP
  daemon against a process per query; `daemon`.
- `search-quality-bench` — golden-set search quality (graph, expanded
  graph, BM25, semantic/hybrid with weights); built under `daemon`.
- `static-model-bench` — CPU dynamic encoder vs CoreML static shapes;
  `coreml`.

License — Apache-2.0.
