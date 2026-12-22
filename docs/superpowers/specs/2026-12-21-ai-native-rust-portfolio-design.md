# AI-native Rust portfolio: tools for AI agents and an autonomous pipeline

Date: 2026-12-21
Status: draft, awaiting user review

## 1. Context and goal

The user is building an open-source portfolio to get hired. The portfolio is a family of tools and libraries in Rust that are AI-native: designed specifically for AI agents (LLM agents driving them through CLI and MCP), very fast, and optimized for how agents actually work. Alongside the tools there is one autonomous pipeline that builds, tests, ships to production, produces a demo video for each release and posts it to social networks.

Facts fixed by the user:

- All repositories are public. Every push goes to GitHub and GitVerse at the same time.
- There is no private code of the user's to start from. The starting points are other open-source projects, which we study in order to build something clearly better or, preferably, unique.
- The target employer is not yet known, so no single direction (infrastructure, agent tooling, creative tooling) is prioritized.
- Social networks: YouTube, X, Telegram, LinkedIn, Instagram, VK Video, TikTok.
- Autonomy: the pipeline runs end to end and stops at exactly one approval gate; publishing and posting happen only after the user approves.
- Production means a public release, a WASM demo, and later a hosted service. The WASM demo is the minimum.
- Besides the flagship, agents build further AI-native Rust tools and libraries in parallel, aimed at uniqueness, quality, speed and optimization, to make agents highly capable in specific areas.
- One parallel tool already exists as the user's private code and is to be open-sourced: the brain-rt runtime (section 10).

## 2. Success criteria

1. From one merge to the main branch, `ship` produces: passing checks, a release draft, a WASM demo build, a rendered release video and drafts of seven posts, without human intervention.
2. After one approval, the approved artifacts are published and posted, and nothing is published that the user has not approved.
3. Every tool satisfies the shared agent contract (section 4) and its performance budgets (section 9). A budget regression fails CI.
4. Every repository is open and identical on GitHub and GitVerse.
5. Each tool either beats a named existing project on a measured property or does something no existing project does. "Named project" and "measured property" are recorded in that tool's own spec.

## 3. Structure

One monorepository, a Cargo workspace, two remotes (GitHub and GitVerse). A tool moves to its own repository only when it has its own audience.

| Crate | Role |
|---|---|
| `agent-contract` | Shared "tool that is convenient for an agent": output envelope, exit codes, errors with a fix hint, conformance test kit |
| `reel` | Flagship: timeline-as-code video engine, CLI and MCP server |
| `ship` | Pipeline: check, build, release, demo, video, posts, approval gate, publish |
| `publish` | Publishing adapters: crates.io, GitHub and GitVerse releases, documentation site, OpenPost |
| one crate per parallel tool | see section 10 |

All names are working names. Whether they are free on crates.io is not verified.

Build order: `agent-contract` first, then `reel` and `ship` together (the pipeline is built on the same contract and uses the engine), then the parallel tools.

## 4. Agent contract (`agent-contract`)

Every crate is usable as a library, a CLI and an MCP server, and behaves the same in all three.

- **Output.** With `--json`, stdout is one JSON envelope with a schema version: result, error list, timings. Without it, output is for humans. Nothing is written to stdout in JSON mode except the envelope.
- **Schema.** `<tool> schema` prints the JSON Schema of every output, so the schema itself can live outside the agent's context until needed.
- **Errors.** Each error has: stable code, message, location (file, line, column where applicable), and `hint`, a sentence that says how to fix it. Exit codes are shared across all tools: 0 ok, 1 wrong input, 2 tool failure, 3 environment (missing dependency, no credentials).
- **Determinism.** Same input gives byte-identical output. Randomness is only through an explicit seed. Parallelism never changes output.
- **Headless first.** No interactive prompts, no TTY requirement, no colors outside a terminal.
- **MCP surface stays small.** Six to eight tools per server; large outputs are written to a file and returned as a path plus summary.
- **Conformance kit.** `agent-contract` ships a test suite that every tool runs in CI, so the contract cannot drift.

## 5. Video engine (`reel`)

**Input.** A declarative timeline file (scenes, tracks, clips, keyframes, captions) in TOML, with a grammar file for constrained decoding. Media files are referenced, never embedded.

**Architecture.** The core performs no input or output: timeline file → internal representation → validation → frame plan → raster. FFmpeg is an external dependency used only through an adapter, to decode sources and encode the output.

**Rendering.** Own CPU raster compositor (tiny-skia for geometry, cosmic-text for text shaping with bundled fonts). CPU is chosen so that a timeline renders to a byte-identical frame on every machine and in WASM. Frames are rendered in parallel across cores and streamed to the encoder through a pipe, with no intermediate files.

**What makes it agent-native:**

- **Cheap look.** One frame at time `t` as PNG, a contact sheet of scenes, a low-resolution proxy.
- **Incremental rendering.** Segments are cached by content hash; editing one scene re-renders only that scene.
- **Semantic errors.** "Clip at 3.2 s overflows its track by 0.4 s: shorten it or move it", with the location in the timeline file.
- **MCP server** on the official Rust SDK (`rmcp`), six to eight tools.

**WASM build.** The same core compiled to WASM powers a browser demo: a timeline editor with live preview, no server.

**Not in the first version.** GPU rendering, 3D scenes, editing existing footage with transitions beyond hard cuts, multi-track audio mixing.

## 6. Pipeline (`ship`)

A graph of stages. Each stage is a pure function from an artifact manifest to an artifact manifest. Artifacts are content-addressed, so a run resumes from any stage and nothing is computed twice.

| Stage | Output |
|---|---|
| check | format, clippy with warnings denied, tests, performance budgets |
| build | binaries per target, WASM build |
| release | release draft: crates.io, GitHub and GitVerse, documentation site |
| demo | WASM demo ready for static hosting |
| video | release video rendered by `reel` from the changelog, the benchmark results and a template |
| posts | draft posts for seven networks, respecting each network's length and video limits |
| gate | user approves the manifest of hashes |
| publish | approved artifacts published, then posted through OpenPost |

**Gate.** `ship approve <run>` approves one manifest that lists every artifact hash. After the gate only approved hashes are used; if anything is rebuilt, the approval is void.

**Where a model is used.** Building, rendering and drafting are deterministic and template-based. A model is optional and only writes text (changelog, script, posts). Without a model key the pipeline is fully functional on template text.

**Failure handling.** Published post IDs are recorded, so a rerun never duplicates a post. A failure in one network does not roll back the release or the other posts; the report shows what succeeded. Secrets live in local storage and never in the repository.

**Host.** GitHub Actions. Whether GitVerse offers a comparable runner is not verified; GitVerse is a mirror for now and becomes a second runner if it does.

## 7. Publishing and production

- **Push.** One push updates both remotes. A hook in `ship` verifies both point at the same commit.
- **Accounts.** The portfolio lives under the user's own accounts, which already exist: `braincreator` on GitHub (the `gh` command is logged in over HTTPS; SSH is not set up there) and `BrainCreator` on GitVerse (an SSH key and stored HTTPS credentials). No new organization is created.
- **GitVerse, verified in its documentation on 2026-12-22.** A public API at `https://api.gitverse.ru` with a bearer token created at `https://gitverse.ru/settings/tokens`; `POST /user/repos` creates a repository; releases are created with `POST /repos/{owner}/{repo}/releases` and assets uploaded with `POST /repos/{owner}/{repo}/releases/{release_id}/assets`. CI workflows are YAML files in `.gitverse/workflows/` in the GitHub Actions style (`on`, `jobs`, `run`, `uses`), with a hosted cloud runner. GitVerse also offers Pages for static sites and a package registry.
- **CI on both hosts.** The same gates run twice: on GitHub through `.github/workflows/ci.yml` and on GitVerse through a workflow under `.gitverse/workflows/`. The GitVerse workflow is generated from the GitHub one by `ship`, so the two cannot drift.
- **Release.** `publish` uploads to crates.io and creates releases with binaries and the same tag on GitHub and GitVerse.
- **Documentation site.** Generated from the crate and deployed with the release.
- **Demo.** WASM demo deployed to static hosting with each release.
- **Install recipe.** Every release publishes, next to the binaries, a versioned machine-readable install recipe: the file per platform, its SHA-256, a command that checks the tool runs, what it requires, and a description for agents. The recipe is produced by `publish` and collected into one index per release. The user's product the owner's harness reads that index and offers each tool for installation by one click; nothing is bundled into the owner's harness. The recipe format follows `agent-contract` (one schema, JSON output).
- **Posting.** Through OpenPost (`getopenpost/openpost`), a self-hosted publishing service written in Go under AGPL-3.0, verified in its code on 2026-12-22. `ship` creates a draft with `POST /api/v1/publications`, then publishes with `POST /api/v1/publications/{id}/publish-now`, which places the approval gate exactly between the two calls. Retries carry an `Idempotency-Key` (replays return the stored result for 24 hours). Media is uploaded as a file; Instagram and TikTok fetch it from a public HTTPS URL. OpenPost runs on PostgreSQL 17 only. `ship` talks to it over HTTP as a separate process; no OpenPost code enters our repositories.
- **VK Video.** OpenPost has no VK support at all. `publish` carries its own VK Video adapter.
- **Platform approvals.** X, YouTube, Telegram and LinkedIn work once the operator has registered a developer app or a bot and supplied its credentials to OpenPost. TikTok requires an audit before posts are public. Instagram requires Meta app review, a business account and public media hosting. LinkedIn organization features require approved permissions.
- **Hosted service.** A render-over-HTTP service is planned as a separate project once a release exists; it needs hosting and is out of scope here.

## 8. Engineering standard

- **Layering.** Core without input or output; adapters at the edges (FFmpeg, file system, CLI, MCP, network).
- **Supply chain.** Lockfile committed, `cargo-deny`, `cargo-semver-checks`, documented minimum supported Rust version.
- **CLI design.** Human output by default, JSON on request, color only in a terminal.
- **Error design.** Location, what happened, how to fix.
- **Visual design.** Release video templates with proper typography and motion; a clean timeline editor in the demo.

## 9. Performance budgets

These are targets, not measurements. Each is enforced in CI by a benchmark comparison; a regression beyond noise fails the run.

| Property | Budget |
|---|---|
| CLI cold start | 20 ms |
| Timeline validation | 50 ms |
| One 1080p frame | 10 ms per core |
| 30 s video, full render | 10 s |
| Incremental re-render after a one-scene edit | proportional to that scene |

Every parallel tool defines its own budgets in its spec, in the same table form.

### Benchmarks and comparisons

Every tool ships quality benchmarks and a comparison with its named analogs. The results feed the release video, so they are produced as data, not as prose.

**What every tool has:**

- **Benchmarks** under `benches/<tool>/`, runnable with one command, covering the properties that matter to agents: speed, memory, tokens of output, and correctness on a fixed corpus.
- **A comparison with analogs** against the project named in the tool's "must beat" row. Each comparison states the measured property, the exact versions, and the command that reproduces it.
- **A results file** per run, in a shared machine-readable format defined in `agent-contract`: tool, version, analog name and version, metric, unit, value per contender, hardware, date, and the command. A file is accepted only if it was produced by the committed script on a clean run.
- **A written method** in the repository: what is measured, what is excluded, and known weaknesses of the measurement.

**Rules for honest numbers:**

- Same machine, same inputs, same settings for every contender; warm-up and repetition counts stated.
- Each contender is run in the way its authors recommend, not in a deliberately unfavorable configuration.
- Results the tool loses are published together with the results it wins.
- Claimed numbers in the README and in videos must trace to a committed results file. The `ship` check stage verifies this and fails if a number has no source.

**In the video.** The `video` stage reads the results files and renders the comparison as charts through a `reel` template. A release video never shows a number that is not in a committed results file.

## 10. Parallel tools track

Agents build additional AI-native Rust tools concurrently with the flagship, on the same contract and the same engineering standard.

**Selection rule.** A tool enters the track only if a landscape study of its area shows either (a) no agent-native tool exists, or (b) an existing tool can be beaten on a measured property that matters to agents (tokens, latency, determinism, reliability). Each tool gets its own spec with a "must beat" row.

**First wave**, revised on 2026-12-22 after one landscape study per area (each study read primary sources: repositories, documentation, issue trackers):

| Working name | Area | Verdict of the study | Must beat |
|---|---|---|---|
| `brain-rt` | Fast agent runtime | Existing private code of the user; all its Rust modules are published: `apply`, `warpbuild`, `warpsearch`, `core`, `latent`, `inference`, `embed`. The Python wrapper is not published. | aider edit formats, Morph and Relace APIs |
| `artboard` | 2D and vector design kernel | Build. No small headless Rust kernel with a declarative language and a built-in layout checker exists; agents today use closed platforms, bridges to desktop editors, or code plus screenshots (1,100 to 232,000 tokens per iteration). Models fail at exactly what a deterministic checker can verify: overlap, overflow, misalignment. It does not duplicate `reel`: the shared part is two dependencies, and its own part is the vector scene, layout solving, the language, the checker and SVG/PDF export. | satori and screenshot pipelines, raw SVG with resvg, Typst, GIMP and Inkscape bridges |
| `reel` | Timeline-as-code video engine | The flagship; design in `2026-12-21-reel-design.md`. | Remotion, FFmpeg-based workflows |

**Decided against, with the reason:**

| Area | Why not |
|---|---|
| `gaze`, headless browser | Both slots are taken by well-funded products: vercel-labs/agent-browser (Rust CLI over the DevTools protocol, about 57,000 stars) and Cloudflare Kitesurf (a Rust and WASM browser engine for agents, Apache-2.0). The one open property, token cost per step through snapshot differences, is one optional flag away from being a Playwright feature. |
| CAD kernel or CAD tool | Taken three times over (SolidCraft in Rust with about 22,500 stars; text-to-cad with about 29,000; vcad; Sculta for meshes). Fornjot, the Rust B-rep kernel, was shut down after 5.4 years with its goals unreached. A kernel is not a portfolio-sized project. |
| Another game engine | The slot is occupied and an engine is a multi-year effort. |

**Reserve list**, each with a stated reason to wait: a deterministic headless verification harness around Bevy (the niche is open, but Bevy may ship it itself; its own remote protocol and test examples exist), a CAD verifier for tolerances and drawing-to-model consistency (needs an exact geometry engine, which forfeits the small pure-Rust property), universal UI self-verification harness, agent-native audio kernel.

**A competitor to measure against.** The author of Sculta publishes a family of Rust tools for agents (Sculta, bonedry, and others named in their READMEs), each with a CLI, a four-tool MCP server and benchmarks against the incumbent. Breadth does not win against that; a few tools with measured superiority do.

**brain-rt: existing code to open.** The source is the owner's own runtime. Every Rust module is published as the crate `brain-rt`; the Python wrapper is not published. The plan that recorded the cleaning of the source stays out of the public repository.

Work needed before it can be published, in this order:

1. **Decide the module set.** Only modules that stand alone without the owner's harness are published; the rest are split out or dropped. The Python wrapper stays out of the first release unless it is useful without the owner's harness.
2. **Remove the owner's harness coupling.** Crate name, comments that reference internal tickets and private paths, and any the owner's harness-specific behavior.
3. **Establish one source of truth.** The published repository becomes the origin; the hand-copy step is removed.
4. **Bring it up to the engineering standard.** Tests for every published module, budgets, `agent-contract` conformance, CLI and MCP server, since today it is a library only.
5. **Secret and provenance scan** before the first push to a public remote.

**How parallel work stays coherent:**

- Each tool is a separate crate directory with one owning agent, its own spec, plan and tests.
- Every tool passes the `agent-contract` conformance suite and declares its budgets before its first feature.
- Shared code moves into `agent-contract` or a new shared crate only when two tools need it; nothing is shared speculatively.
- No tool touches another tool's directory. Conflicts are impossible by construction.

## 11. Testing

- **`agent-contract`:** conformance suite, run by every tool.
- **`reel`:** golden frames by PNG hash; determinism (two runs, identical file); incremental rendering (editing one scene leaves other segments cached); error message snapshots; property tests for parser and planner; fuzzing of the timeline parser; screenshot tests of the WASM demo.
- **`ship`:** end-to-end run in a sandbox against a fake OpenPost, from a commit to "posted", publishing nothing.
- **`publish`:** contract tests against recorded responses of each service.
- **Benchmarks:** each benchmark script has a test that runs it on a tiny input and checks that the results file it writes parses and contains every required field.
- **Parallel tools:** defined per tool, plus the shared conformance suite and budgets.

## 12. Risks and unverified facts

| Item | Status |
|---|---|
| GitVerse: the request body of `POST /user/repos` (field names for visibility and description), whether push-to-create works over SSH, the runner images and the action sources; no API token exists yet in the machine's stored credentials | Documentation read; these details not verified |
| OpenPost: a single maintainer, near-daily releases, two breaking releases in 2026 (version 8 dropped SQLite, version 9 renamed every MCP tool; the HTTP API stayed stable), and its own statement that no posting path has passed its final live check on its hosted service | Pin one OpenPost version in the pipeline; the HTTP API is the only surface used; contract tests against recorded responses catch a breaking upgrade before a release |
| Crate names free on crates.io | Not verified |
| Developer approval timelines for X, LinkedIn, Instagram, TikTok | Outside our control |
| Market demand figures for video and browser tooling | Partly from third-party articles, not checked against primary sources |
| Performance budgets | Targets; first implementation will show which are realistic |
| CPU-only rendering limits visual quality | Accepted for v1; GPU is a later adapter |
| brain-rt: no tests found in the current copy; depends on a pre-release `ort` and on `tokenizers` with `onig` | Known; tests are written in step 6, heavy dependencies become optional features |
| brain-rt: published code originated in another private repository of the owner's harness product | Confirmed by the user on 2026-12-21; the audit of 2026-12-22 found no secrets, a foreign 685-package lockfile to regenerate, product names and internal ticket numbers in comments, and plain-string errors in 22 public functions |
| the owner's harness catalog: the install-by-click path depends on a unified catalog in the owner's harness that does not exist yet | Proposed in an RFC in the owner's harness repository; until it exists, install recipes are consumed by hand or by script |

## 13. Order of work

1. `agent-contract` with the conformance suite and the benchmark results format.
2. `reel` core, CLI, then MCP server, WASM demo, benchmarks against Remotion and FFmpeg-based workflows.
3. `ship` check and build stages, running on the first two crates.
4. `publish` release and demo adapters, with both remotes.
5. `reel`-rendered release video with benchmark charts and post drafts, the gate, OpenPost adapter.
6. `brain-rt`: copy all Rust modules into the repository, clean them (product names, ticket numbers, private paths), regenerate the lockfile, put `inference` and `embed` behind an optional `onnx` feature, replace the string errors with the contract's errors, add the CLI and the MCP server; benchmarks against aider edit formats, Morph and Relace. One agent, in its own worktree.
7. `artboard`: a design spec, then a plan with benchmarks against satori and screenshot pipelines, raw SVG with resvg, and Typst. One agent, in its own worktree.
8. Reserve items are started only after the first wave is released with benchmarks.

## 14. Open questions

1. License: resolved on 2026-12-21. Apache-2.0 for all repositories; the text is in `LICENSE` at the root and the `license` field is set in the workspace manifest. OpenPost stays an external service under its own license.
2. Accounts: resolved on 2026-12-22. The existing personal accounts `braincreator` (GitHub) and `BrainCreator` (GitVerse) are used; the owner holds the credentials. The repository's public name is not chosen yet.
3. Which hosted service, if any, to plan after the first release.
4. brain-rt ownership and scope: resolved. The user confirmed on 2026-12-21 that the code is theirs to publish and on 2026-12-22 that every Rust module is published; the Python wrapper is not.
