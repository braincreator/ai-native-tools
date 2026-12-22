# ci-ensure-rust.sh — dot-source me: `. "$(dirname -- "$0")/ci-ensure-rust.sh"`.
#
# Makes the repository's pinned Rust toolchain available on the PATH. When
# cargo and rustup are already there (developer machines, GitHub-hosted
# runners after dtolnay/rust-toolchain) this is a no-op. When they are not
# (the GitVerse cloud runner is an ubuntu-24.04 container whose preinstalled
# tools are not documented), it bootstraps rustup with --default-toolchain
# none, so rust-toolchain.toml stays the single source of truth for the
# channel and the rustfmt/clippy components — rustup installs them on the
# first cargo call inside the repository.
#
# Each workflow step gets a fresh environment, so the PATH fix below is what
# lets later steps find the rustup shims even if the runner's default PATH
# does not include ~/.cargo/bin.

if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    # Installed by an earlier step, just not on this shell's PATH.
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustup >/dev/null 2>&1; then
    echo "bootstrapping rustup (the pinned toolchain comes from rust-toolchain.toml)"
    if command -v curl >/dev/null 2>&1; then
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs
    else
        wget -qO- https://sh.rustup.rs
    fi | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
    PATH="$HOME/.cargo/bin:$PATH"
    export PATH
fi

# An exported PATH does not reach the next workflow step. Runners that
# honour the job's path file (GitVerse's does) get ~/.cargo/bin from here;
# on a developer shell the export above is enough.
if [ -n "${GITHUB_PATH:-}" ] && [ -d "$HOME/.cargo/bin" ]; then
    echo "$HOME/.cargo/bin" >> "$GITHUB_PATH"
fi
