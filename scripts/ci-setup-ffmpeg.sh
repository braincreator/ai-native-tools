#!/bin/sh
# Workflow Setup step (GitVerse only — GitHub-hosted ubuntu runners ship
# FFmpeg preinstalled): best-effort FFmpeg for reel's render tests.
#
# Without FFmpeg the render tests skip themselves with a printed notice
# (crates/reel/tests/cli.rs, needs_ffmpeg), so a failed install must not
# fail the job — it only loses render coverage. This script therefore
# always exits 0 and reports what happened.
set -eu

if command -v ffmpeg >/dev/null 2>&1; then
    echo "ffmpeg already present: $(ffmpeg -version 2>/dev/null | head -n 1)"
    exit 0
fi

if ! command -v apt-get >/dev/null 2>&1; then
    echo "ffmpeg not found and apt-get unavailable; reel render tests will skip with a notice"
    exit 0
fi

if [ "$(id -u)" = 0 ]; then
    if apt-get update && apt-get install -y --no-install-recommends ffmpeg; then
        echo "ffmpeg installed: $(ffmpeg -version 2>/dev/null | head -n 1)"
        exit 0
    fi
elif command -v sudo >/dev/null 2>&1; then
    if sudo apt-get update && sudo apt-get install -y --no-install-recommends ffmpeg; then
        echo "ffmpeg installed: $(ffmpeg -version 2>/dev/null | head -n 1)"
        exit 0
    fi
fi

echo "ffmpeg install failed; reel render tests will skip with a notice"
exit 0
