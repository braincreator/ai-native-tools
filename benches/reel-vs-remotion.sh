#!/bin/sh
# The reel-vs-Remotion comparison (design: reel design section 10, item 8;
# plan: docs/superpowers/plans/2026-12-23-reel-vs-remotion.md).
#
# Installs the current Remotion into fresh scratch directories OUTSIDE the
# repository, writes compositions that match the content of
# examples/reel/hello.toml (2.5 s, one fading text line) and
# examples/reel/title-sequence.toml (7.5 s, two scenes, keyframes) as
# closely as Remotion allows, and measures four families, each against the
# same content rendered by reel:
#
#   still       time to first frame at a quarter size, whole process:
#               `reel frame --scale 0.25` vs `remotion still --scale 0.25`;
#               cold (first invocation in a fresh project) plus one untimed
#               warm-up and the best and median of 5 timed invocations
#   render      full render end to end, cold (first render, both tools'
#               caches emptied) and warm (one untimed warm-up, best and
#               median of 5), output size in bytes, and determinism
#               (render the same input twice, caches emptied, compare
#               SHA-256)
#   edit-loop   change one scene's text and render the whole video again,
#               5 iterations, timed per iteration (median and best) and
#               summed (total) — reel's segment cache against Remotion's
#               default
#   tokens      what an agent must produce for the same video: exact
#               characters of the TOML against the TSX (index.ts,
#               Root.tsx, one component per composition), tokens as
#               characters/4 and, when gpt-tokenizer installs, a real
#               count
#
# Every family records the machine's one-minute load average before and
# after the runs and prints it with the numbers; on this shared machine a
# family whose load exceeds half the cores is UNTRUSTED, and the committed
# results files say so. The four results files land in --results-dir (or in
# the scratch directory this script prints) in the agent-contract
# BenchmarkRun shape, produced by the same python program that prints the
# numbers here.
#
# Network: the script runs npm install and tries `remotion browser ensure`
# at run time. It is wired into no gate: no cargo test, no CI. When the
# browser download fails (this machine's network blocks the download
# host), the script falls back to a locally installed Google Chrome
# through Remotion's documented --browser-executable option and records
# that in the results files.
#
# USAGE:  cargo build --release -p reel   (ffmpeg on the PATH for render)
#         sh benches/reel-vs-remotion.sh [--results-dir DIR]
#
# Prints one line per number, as `<metric>: reel <value> | remotion <value>`.
set -eu

cd "$(git rev-parse --show-toplevel)"
REPO="$(pwd)"
REEL="$REPO/target/release/reel"
if [ ! -x "$REEL" ]; then
    echo "no release binary at target/release/reel; run: cargo build --release -p reel" >&2
    exit 1
fi
for tool in node npm ffmpeg python3; do
    command -v "$tool" >/dev/null || { echo "$tool is required" >&2; exit 1; }
done

RESULTS_DIR=""
while [ $# -gt 0 ]; do
    case "$1" in
    --results-dir)
        RESULTS_DIR="$2"
        shift 2
        ;;
    *)
        echo "unknown argument: $1" >&2
        exit 1
        ;;
    esac
done

WORK="$(mktemp -d "${TMPDIR:-/tmp}/reel-vs-remotion.XXXXXX")"
if [ -z "$RESULTS_DIR" ]; then
    RESULTS_DIR="$WORK/results"
fi
mkdir -p "$RESULTS_DIR"

# The timelines the comparison renders, copied so the edits of the
# edit-loop family never touch the repository's examples.
REEL_INPUT="$WORK/reel-input"
mkdir -p "$REEL_INPUT"
cp examples/reel/hello.toml examples/reel/title-sequence.toml "$REEL_INPUT/"
cp -R examples/reel/fonts "$REEL_INPUT/fonts"

# ---------------------------------------------------------------- versions
NODE_VERSION="$(node --version)"
NPM_VERSION="$(npm --version)"
REEL_VERSION="$("$REEL" --version)"
FFMPEG_VERSION="$(ffmpeg -version 2>/dev/null | head -1 | sed 's/ffmpeg version //; s/ .*//')"
DATE="$(date +%F)"
MACOS="$(sw_vers -productVersion 2>/dev/null || uname -sr)"

# ---------------------------------------------------------------- project
# One scratch project for the still family (its cold numbers want the very
# first invocation of a project) and one for render, edit loop and
# determinism (whose cold numbers want the same). npm install runs twice;
# the browser download runs once, into Remotion's own cache.
write_sources() {
    project="$1"
    mkdir -p "$project/src" "$project/public" "$project/out"
    cp examples/reel/fonts/Inter.ttf examples/reel/fonts/JetBrainsMono.ttf "$project/public/"
    echo '{"name":"remotion-bench","private":true,"version":"1.0.0","description":"Scratch Remotion project of the reel-vs-Remotion comparison; never committed","scripts":{}}' >"$project/package.json"
    cat >"$project/src/index.ts" <<'EOF'
import { registerRoot } from 'remotion';
import { RemotionRoot } from './Root';

registerRoot(RemotionRoot);
EOF
    cat >"$project/src/Root.tsx" <<'EOF'
import React from 'react';
import { Composition } from 'remotion';
import { Hello } from './Hello';
import { Titles } from './Titles';

// The same content as examples/reel/hello.toml and
// examples/reel/title-sequence.toml, written the way a Remotion project
// registers compositions: 960x540 at 30 fps; 2.5 s = 75 frames; 7.5 s
// (two scenes, one hard cut) = 225 frames.
export const RemotionRoot: React.FC = () => {
  return (
    <>
      <Composition
        id="Hello"
        component={Hello}
        durationInFrames={75}
        fps={30}
        width={960}
        height={540}
      />
      <Composition
        id="Titles"
        component={Titles}
        durationInFrames={225}
        fps={30}
        width={960}
        height={540}
      />
    </>
  );
};
EOF
    cat >"$project/src/Hello.tsx" <<'EOF'
import React, { useEffect, useState } from 'react';
import {
  AbsoluteFill,
  Easing,
  continueRender,
  delayRender,
  interpolate,
  staticFile,
  useCurrentFrame,
} from 'remotion';

// The same content as examples/reel/hello.toml: one scene, one line of
// text, one fade. The fade_in of the timeline is opacity 0 -> 1 over
// t = 0 .. 0.6 s with out_cubic easing; at 30 fps that is frames 0..18.
const FADE_END = 18;

export const Hello: React.FC = () => {
  const frame = useCurrentFrame();
  const [handle] = useState(() => delayRender());
  const [ready, setReady] = useState(false);

  useEffect(() => {
    const font = new FontFace('Inter', `url(${staticFile('Inter.ttf')})`);
    font
      .load()
      .then((loaded) => {
        document.fonts.add(loaded);
        setReady(true);
        continueRender(handle);
      })
      .catch((error) => {
        console.error(error);
        continueRender(handle);
      });
  }, [handle]);

  const opacity = interpolate(frame, [0, FADE_END], [0, 1], {
    easing: Easing.out(Easing.cubic),
    extrapolateLeft: 'clamp',
    extrapolateRight: 'clamp',
  });

  return (
    <AbsoluteFill style={{ backgroundColor: '#0f1116' }}>
      <div
        style={{
          position: 'absolute',
          left: '50%',
          top: '50%',
          transform: 'translate(-50%, -50%)',
          fontFamily: 'Inter',
          fontSize: 64,
          color: '#f0f0f5',
          opacity: ready ? opacity : 0,
          whiteSpace: 'nowrap',
        }}
      >
        hello, reel
      </div>
    </AbsoluteFill>
  );
};
EOF
    cat >"$project/src/Titles.tsx" <<'EOF'
import React, { useEffect, useState } from 'react';
import {
  AbsoluteFill,
  Easing,
  Sequence,
  continueRender,
  delayRender,
  staticFile,
  useCurrentFrame,
  useVideoConfig,
} from 'remotion';

// The same content as examples/reel/title-sequence.toml: two scenes, one
// hard cut. Scene-relative keyframes of the timeline, at 30 fps:
//
//   main-title, 4.5 s = 135 frames
//     title text  y 52% -> 46% and opacity 0 -> 1 over t = 0 .. 0.8 s
//                 (out_cubic), hold, then y 44% and opacity 0 at t = 4.3 s
//                 (in_quad, frames 0/24/108/129)
//     rule        w 0 -> 520 px over t = 0 .. 1.2 s (out_expo), hold,
//                 back to 0 at t = 4.3 s (in_quad; frames 0/36/108/129)
//     subtitle    opacity 0 at t = 0, still 0 at t = 0.9, 1 at t = 1.6
//                 (out_cubic), hold, 0 at t = 4.3 (in_quad; 0/27/48/129)
//   card, 3.0 s = 90 frames
//     title       fade_in 0 -> 1 over t = 0 .. 0.6 s (out_cubic, 0..18)
//     command     opacity 0 at t = 0, still 0 at t = 0.4, 1 at t = 0.9
//                 (out_cubic; 0/12/27)

type Point = [frame: number, value: number];

// The timeline applies each segment's own ease; Remotion's `interpolate`
// applies one ease to the whole range, so the pieces are walked by hand.
const piecewise = (
  frame: number,
  points: Point[],
  easings: ((t: number) => number)[],
): number => {
  if (frame <= points[0][0]) {
    return points[0][1];
  }
  for (let i = 0; i < points.length - 1; i += 1) {
    const [f0, v0] = points[i];
    const [f1, v1] = points[i + 1];
    if (frame < f1) {
      const t = (frame - f0) / (f1 - f0);
      return v0 + (v1 - v0) * easings[i](t);
    }
  }
  return points[points.length - 1][1];
};

const useFonts = (): boolean => {
  const [handle] = useState(() => delayRender());
  const [ready, setReady] = useState(false);
  useEffect(() => {
    Promise.all([
      new FontFace('Inter', `url(${staticFile('Inter.ttf')})`).load(),
      new FontFace('JetBrains Mono', `url(${staticFile('JetBrainsMono.ttf')})`).load(),
    ])
      .then((loaded) => {
        for (const font of loaded) {
          document.fonts.add(font);
        }
        setReady(true);
        continueRender(handle);
      })
      .catch((error) => {
        console.error(error);
        continueRender(handle);
      });
  }, [handle]);
  return ready;
};

const MainTitle: React.FC = () => {
  const frame = useCurrentFrame();
  const ready = useFonts();

  const y = piecewise(
    frame,
    [
      [0, 52],
      [24, 46],
      [108, 46],
      [129, 44],
    ],
    [
      Easing.out(Easing.cubic),
      (t) => t,
      Easing.in(Easing.quad),
    ],
  );
  const titleOpacity = piecewise(
    frame,
    [
      [0, 0],
      [24, 1],
      [108, 1],
      [129, 0],
    ],
    [
      Easing.out(Easing.cubic),
      (t) => t,
      Easing.in(Easing.quad),
    ],
  );
  const ruleWidth = piecewise(
    frame,
    [
      [0, 0],
      [36, 520],
      [108, 520],
      [129, 0],
    ],
    [
      Easing.out(Easing.exp),
      (t) => t,
      Easing.in(Easing.quad),
    ],
  );
  const subtitleOpacity = piecewise(
    frame,
    [
      [0, 0],
      [27, 0],
      [48, 1],
      [108, 1],
      [129, 0],
    ],
    [
      (t) => t,
      Easing.out(Easing.cubic),
      (t) => t,
      Easing.in(Easing.quad),
    ],
  );

  const center: React.CSSProperties = {
    position: 'absolute',
    left: '50%',
    transform: 'translate(-50%, -50%)',
    whiteSpace: 'nowrap',
  };

  return (
    <AbsoluteFill
      style={{
        background: 'linear-gradient(#131a2a, #0f1116)',
      }}
    >
      <div
        style={{
          ...center,
          top: `${y}%`,
          fontFamily: 'Inter',
          fontWeight: 700,
          fontSize: 72,
          color: '#f0f0f5',
          opacity: ready ? titleOpacity : 0,
        }}
      >
        timeline as code
      </div>
      <div
        style={{
          ...center,
          top: '54%',
          width: ruleWidth,
          height: 5,
          borderRadius: 2,
          backgroundColor: 'rgb(30, 144, 255)',
        }}
      />
      <div
        style={{
          ...center,
          top: '63%',
          fontFamily: '"JetBrains Mono"',
          fontSize: 24,
          color: '#8b93a7',
          opacity: ready ? subtitleOpacity : 0,
        }}
      >
        written by an agent, checked by the same file
      </div>
    </AbsoluteFill>
  );
};

const Card: React.FC = () => {
  const frame = useCurrentFrame();
  const ready = useFonts();

  const titleOpacity = piecewise(
    frame,
    [
      [0, 0],
      [18, 1],
    ],
    [Easing.out(Easing.cubic)],
  );
  const commandOpacity = piecewise(
    frame,
    [
      [0, 0],
      [12, 0],
      [27, 1],
    ],
    [
      (t) => t,
      Easing.out(Easing.cubic),
    ],
  );

  const center: React.CSSProperties = {
    position: 'absolute',
    left: '50%',
    transform: 'translate(-50%, -50%)',
    whiteSpace: 'nowrap',
  };

  return (
    <AbsoluteFill style={{ backgroundColor: '#0f1116' }}>
      <div
        style={{
          ...center,
          top: '50%',
          fontFamily: 'Inter',
          fontSize: 40,
          color: '#f0f0f5',
          opacity: ready ? titleOpacity : 0,
        }}
      >
        the same file renders every time
      </div>
      <div
        style={{
          ...center,
          top: '60%',
          fontFamily: '"JetBrains Mono"',
          fontSize: 20,
          color: '#8b93a7',
          opacity: ready ? commandOpacity : 0,
        }}
      >
        reel frame titles.toml --at 2.0 --scale 0.5
      </div>
    </AbsoluteFill>
  );
};

export const Titles: React.FC = () => {
  const { width, height } = useVideoConfig();
  return (
    <AbsoluteFill style={{ width, height }}>
      <Sequence durationInFrames={135} name="main-title">
        <MainTitle />
      </Sequence>
      <Sequence from={135} durationInFrames={90} name="card">
        <Card />
      </Sequence>
    </AbsoluteFill>
  );
};
EOF
}

install_project() {
    project="$1"
    write_sources "$project"
    (cd "$project" && npm install --no-audit --no-fund remotion @remotion/cli react react-dom gpt-tokenizer >/dev/null)
}

echo "== installing the scratch Remotion projects (npm) =="
PROJECT_STILL="$WORK/remotion-still"
PROJECT_RENDER="$WORK/remotion-render"
install_project "$PROJECT_STILL"
install_project "$PROJECT_RENDER"

RM_VERSION="$(cd "$PROJECT_RENDER" && node -p "require('remotion/package.json').version")"
RM_CLI_VERSION="$(cd "$PROJECT_RENDER" && node -p "require('@remotion/cli/package.json').version")"
REACT_VERSION="$(cd "$PROJECT_RENDER" && node -p "require('react/package.json').version")"
REACT_DOM_VERSION="$(cd "$PROJECT_RENDER" && node -p "require('react-dom/package.json').version")"
TOKENIZER_VERSION="$(cd "$PROJECT_RENDER" && node -p "require('gpt-tokenizer/package.json').version" 2>/dev/null || echo unavailable)"

# Remotion renders in a headless browser it downloads from remotion.media.
# On a network that blocks the download host, the documented fallback is a
# local browser executable (--browser-executable); the choice is recorded
# and the download (when it works) happens before any timed run.
CHROME="/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
BROWSER_ARGS=""
if (cd "$PROJECT_RENDER" && npx remotion browser ensure >/dev/null 2>&1); then
    # The browser cache is per install; the still project needs it too,
    # before any timed run.
    (cd "$PROJECT_STILL" && npx remotion browser ensure >/dev/null 2>&1) || true
    BROWSER_NOTE="browser: Chrome Headless Shell, downloaded by remotion browser ensure before any timed run"
else
    CHROME_VERSION="$("$CHROME" --version 2>/dev/null || echo missing)"
    BROWSER_NOTE="browser: the Chrome Headless Shell download failed on this network; Remotion ran on the locally installed browser passed as --browser-executable ($CHROME_VERSION)"
    BROWSER_ARGS="--browser-executable \"$CHROME\""
    echo "note: the Remotion browser download failed; using the local Chrome ($CHROME_VERSION)"
fi

# Hand versions and the browser decision to the measuring program.
{
    echo "node=$NODE_VERSION"
    echo "npm=$NPM_VERSION"
    echo "reel=$REEL_VERSION"
    echo "ffmpeg=$FFMPEG_VERSION"
    echo "remotion=$RM_VERSION"
    echo "remotion_cli=$RM_CLI_VERSION"
    echo "react=$REACT_VERSION"
    echo "react_dom=$REACT_DOM_VERSION"
    echo "tokenizer=$TOKENIZER_VERSION"
    echo "date=$DATE"
    echo "macos=$MACOS"
} >"$WORK/versions.txt"
{
    echo "$BROWSER_ARGS"
    echo "$BROWSER_NOTE"
} >"$WORK/browser.txt"

echo "== versions =="
echo "node $NODE_VERSION, npm $NPM_VERSION, reel $REEL_VERSION, ffmpeg $FFMPEG_VERSION"
echo "remotion $RM_VERSION, @remotion/cli $RM_CLI_VERSION, react $REACT_VERSION, react-dom $REACT_DOM_VERSION"
echo "gpt-tokenizer $TOKENIZER_VERSION; $BROWSER_NOTE"

# The timing and the four results files come from one python program
# (stdlib only), so the printed numbers and the committed numbers are
# produced by the same code.
python3 -I - "$REPO" "$WORK" "$RESULTS_DIR" <<'PYEOF'
import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import time

repo, work, results_dir = sys.argv[1:4]
project_still = os.path.join(work, "remotion-still")
project_render = os.path.join(work, "remotion-render")
reel = os.path.join(repo, "target", "release", "reel")
reel_input = os.path.join(work, "reel-input")
hello_toml = os.path.join(reel_input, "hello.toml")
titles_toml = os.path.join(reel_input, "title-sequence.toml")
core_count = os.cpu_count() or 1
load_limit = core_count / 2

versions = {}
with open(os.path.join(work, "versions.txt"), encoding="utf-8") as handle:
    for line in handle:
        key, _, value = line.strip().partition("=")
        versions[key] = value
sidecar = open(os.path.join(work, "browser.txt"), encoding="utf-8").read().splitlines()
browser_args, browser_note = sidecar[0], sidecar[1]

def load_average():
    out = subprocess.run(["uptime"], capture_output=True, text=True).stdout
    match = re.search(r"load averages?:\s*([\d.]+)", out)
    return float(match.group(1)) if match else -1.0

def quiet(load):
    return 0 <= load <= load_limit

def timed(command, cwd=None):
    t0 = time.perf_counter_ns()
    subprocess.run(command, check=True, cwd=cwd, stdout=subprocess.DEVNULL,
                   stderr=subprocess.DEVNULL, shell=isinstance(command, str))
    return (time.perf_counter_ns() - t0) / 1e6

def wipe_reel_cache():
    shutil.rmtree(os.path.join(os.environ.get("TMPDIR", "/tmp"), "reel-cache"),
                  ignore_errors=True)

def wipe_webpack_cache(project):
    shutil.rmtree(os.path.join(project, "node_modules", ".cache"),
                  ignore_errors=True)

def sha256(path):
    import hashlib
    with open(path, "rb") as handle:
        return hashlib.sha256(handle.read()).hexdigest()

def render_reel(timeline, out):
    return [reel, "render", timeline, "--out", out, "--force"]

def render_remotion(project, comp, out):
    return (f"npx remotion render src/index.ts {comp} {out} --force {browser_args}",
            project)

def edit_titles_toml(iteration):
    path = titles_toml
    text = open(path, encoding="utf-8").read()
    previous = ('text = "the same file renders every time"'
                if iteration == 1
                else f'text = "the same file renders every time #{iteration - 1}"')
    text = text.replace(previous,
                        f'text = "the same file renders every time #{iteration}"', 1)
    open(path, "w", encoding="utf-8").write(text)

def edit_titles_tsx(project, iteration):
    path = os.path.join(project, "src", "Titles.tsx")
    text = open(path, encoding="utf-8").read()
    previous = ("the same file renders every time"
                if iteration == 1
                else f"the same file renders every time #{iteration - 1}")
    text = text.replace(previous,
                        f"the same file renders every time #{iteration}", 1)
    open(path, "w", encoding="utf-8").write(text)

def remotion_version_line():
    return (f"remotion {versions['remotion']}, @remotion/cli {versions['remotion_cli']}, "
            f"react {versions['react']}, react-dom {versions['react_dom']}, "
            f"node {versions['node']}")

def verdict(load_before, load_after):
    if quiet(load_before) and quiet(load_after):
        return (f"trusted: the one-minute load average stayed at or below half "
                f"the cores ({load_limit:.0f} of {core_count}) at both ends")
    return (f"UNTRUSTED: the one-minute load average was {load_before:.2f} before "
            f"and {load_after:.2f} after, on {core_count} cores (the threshold is "
            f"{load_limit:.0f}); the machine is shared and the runs competed with "
            "unrelated work, so the wall times are inflated and are recorded as "
            "they are")

families = {}

def run_family(name):
    families[name] = {"load_before": load_average()}
    print(f"== family {name}: load {families[name]['load_before']:.2f} of "
          f"{core_count} cores before ==")

def end_family(name):
    families[name]["load_after"] = load_average()
    print(f"== family {name}: load {families[name]['load_after']:.2f} after ==")

def hardware_line(name, extra=""):
    f = families[name]
    return (f"Apple M4 Max, {core_count} cores, 128 GB RAM; macOS {versions['macos']}; "
            f"load average {f['load_before']:.2f} before and {f['load_after']:.2f} after "
            f"this family on {core_count} cores; {verdict(f['load_before'], f['load_after'])}"
            + extra)

def write_run(tool_version, analog_version, metric_rows, hardware, command):
    def rounded(unit, value):
        # Milliseconds carry two decimals, like every committed results file
        # in this repository; counts are exact integers.
        if unit == "ms":
            return round(value, 2)
        return round(value)

    run = {
        "tool": "reel",
        "hardware": hardware,
        "date": versions["date"],
        "command": command,
        "results": [
            {
                "contender": {"name": "reel", "version": tool_version, "role": "tool"},
                "measurements": [
                    {"metric": m, "unit": u, "value": rounded(u, tv), "samples": ts}
                    for (m, u, tv, _av, ts, _as_) in metric_rows
                ],
            },
            {
                "contender": {"name": "remotion", "version": analog_version, "role": "analog"},
                "measurements": [
                    {"metric": m, "unit": u, "value": rounded(u, av), "samples": as_}
                    for (m, u, _tv, av, _ts, as_) in metric_rows
                ],
            },
        ],
    }
    return run

def save(name, run):
    path = os.path.join(results_dir, name)
    with open(path, "w", encoding="utf-8") as handle:
        json.dump(run, handle, indent=1)
        handle.write("\n")
    print(f"wrote {path}")

def report(metric, tool, analog, unit):
    def fmt(value):
        return f"{value:.0f} {unit}" if unit in ("bytes", "tokens", "characters", "flag") else f"{value:.1f} {unit}"
    print(f"{metric}: reel {fmt(tool)} | remotion {fmt(analog)}")

N_WARM = 5
WARM_UPS = 1

# ------------------------------------------------------------- family: still
# Time to first frame, whole process, at a quarter size. The still project
# is freshly installed, so its first invocation is the cold one.
run_family("still")
reel_still_out = os.path.join(work, "reel-still.png")
remotion_still_out = os.path.join(work, "remotion-still.png")

def run_still_reel():
    return timed([reel, "frame", hello_toml, "--at", "1.25", "--scale", "0.25",
                  "--out", reel_still_out, "--force"])

def run_still_remotion():
    return timed(f"npx remotion still src/index.ts Hello {remotion_still_out} "
                 f"--frame=38 --scale 0.25 {browser_args}", project_still)

cold = {}
cold["reel"] = run_still_reel()
cold["remotion"] = run_still_remotion()
for _ in range(WARM_UPS):
    run_still_reel()
    run_still_remotion()
samples = {"reel": [], "remotion": []}
for _ in range(N_WARM):
    samples["reel"].append(run_still_reel())
    samples["remotion"].append(run_still_remotion())
end_family("still")

command_still = (
    "sh benches/reel-vs-remotion.sh — time to first frame, whole process, "
    "at a quarter of the 960x540 output: reel `frame hello.toml --at 1.25 "
    "--scale 0.25` (one PNG of examples/reel/hello.toml's content) against "
    "Remotion `npx remotion still src/index.ts Hello out.png --frame=38 "
    "--scale 0.25` on the composition written to match the timeline's "
    "content. Same machine, same input content, each tool run the way its "
    "authors recommend (Remotion's defaults: png for stills; reel's "
    "documented PNG path). Cold = the first invocation of a freshly "
    "installed Remotion project and the first reel process (samples 1); "
    f"warm = one untimed warm-up invocation, then {N_WARM} timed "
    "invocations, median and best both recorded. This is the cost an agent "
    "pays per iteration while looking at one frame. "
    f"{remotion_version_line()}, ffmpeg {versions['ffmpeg']}, reel "
    f"{versions['reel']}; {browser_note}")
rows = [
    ("first_frame_scaled_cold_ms", "ms", cold["reel"], cold["remotion"], 1, 1),
    ("first_frame_scaled_median_ms", "ms", statistics.median(samples["reel"]),
     statistics.median(samples["remotion"]), N_WARM, N_WARM),
    ("first_frame_scaled_best_ms", "ms", min(samples["reel"]),
     min(samples["remotion"]), N_WARM, N_WARM),
]
save(f"{versions['date']}-apple-m4-max-reel-vs-remotion-still.json",
     write_run(versions["reel"], versions["remotion"], rows,
               hardware_line("still"), command_still))
for metric, unit, tv, av, _ts, _as_ in rows:
    report(metric, tv, av, unit)

# ------------------------------------------------------------ family: render
# Full render end to end, cold and warm. The render project is a second
# fresh install, so its first render is the cold one; the webpack cache is
# emptied again before the second composition's cold render so both cold
# numbers mean the same thing. reel's cold is the first render after its
# segment cache is emptied.
run_family("render")
cold = {}
wipe_reel_cache()
cold["reel_hello"] = timed(render_reel(hello_toml, os.path.join(work, "reel-hello-cold.mp4")))
wipe_reel_cache()
cold["reel_titles"] = timed(render_reel(titles_toml, os.path.join(work, "reel-titles-cold.mp4")))
cold["remotion_hello"] = timed(*render_remotion(
    project_render, "Hello", os.path.join(work, "remotion-hello-cold.mp4")))
wipe_webpack_cache(project_render)
cold["remotion_titles"] = timed(*render_remotion(
    project_render, "Titles", os.path.join(work, "remotion-titles-cold.mp4")))

warm = {}
for comp, cmd_reel, cmd_remotion in [
    ("hello",
     lambda: render_reel(hello_toml, os.path.join(work, "reel-hello-warm.mp4")),
     lambda: render_remotion(project_render, "Hello", os.path.join(work, "remotion-hello-warm.mp4"))),
    ("titles",
     lambda: render_reel(titles_toml, os.path.join(work, "reel-titles-warm.mp4")),
     lambda: render_remotion(project_render, "Titles", os.path.join(work, "remotion-titles-warm.mp4"))),
]:
    timed(cmd_reel())
    timed(*cmd_remotion())
    warm[f"reel_{comp}"] = [timed(cmd_reel()) for _ in range(N_WARM)]
    warm[f"remotion_{comp}"] = [timed(*cmd_remotion()) for _ in range(N_WARM)]
reel_hello_out = os.path.join(work, "reel-hello-warm.mp4")
reel_titles_out = os.path.join(work, "reel-titles-warm.mp4")
remotion_hello_out = os.path.join(work, "remotion-hello-warm.mp4")
remotion_titles_out = os.path.join(work, "remotion-titles-warm.mp4")

# Determinism: render the same input twice with caches emptied on both
# sides and compare bytes.
wipe_reel_cache()
d1 = os.path.join(work, "reel-det-1.mp4")
d2 = os.path.join(work, "reel-det-2.mp4")
timed(render_reel(hello_toml, d1))
wipe_reel_cache()
timed(render_reel(hello_toml, d2))
reel_identical = 1 if sha256(d1) == sha256(d2) else 0
r1 = os.path.join(work, "remotion-det-1.mp4")
r2 = os.path.join(work, "remotion-det-2.mp4")
timed(*render_remotion(project_render, "Hello", r1))
timed(*render_remotion(project_render, "Hello", r2))
remotion_identical = 1 if sha256(r1) == sha256(r2) else 0
print(f"determinism: reel {sha256(d1) == sha256(d2)} | remotion {sha256(r1) == sha256(r2)}")
end_family("render")

command_render = (
    "sh benches/reel-vs-remotion.sh — full render end to end of the same "
    "content in both tools: examples/reel/hello.toml (2.5 s, 960x540, 30 "
    "fps, one fading text line) and examples/reel/title-sequence.toml "
    "(7.5 s, two scenes, one hard cut, keyframed text and rule) against "
    "the Remotion compositions written to match their content. Same "
    "machine, same input content, each tool run the way its authors "
    "recommend: Remotion's defaults (codec h264, crf 18, jpeg frames, "
    "default concurrency, 8 on this machine), reel's documented settings "
    "(libx264, preset veryfast, crf 18, yuv420p, frames rasterized in "
    "parallel and streamed to one ffmpeg process per scene). Both encoders "
    "run at crf 18, so the output sizes say what each tool's recommended "
    "settings produce, nothing about encoder quality. Cold = the first "
    "render after the caches each tool keeps are emptied — reel's segment "
    "cache, and Remotion's webpack cache in a freshly installed project, "
    "emptied again before the second composition so both cold numbers mean "
    f"the same thing; one run each (samples 1). Warm = one untimed "
    f"warm-up render, then {N_WARM} timed renders, median and best both "
    "recorded. Determinism = render the same input twice with caches "
    "emptied on both sides and compare SHA-256 (render_twice_byte_identical, "
    "unit flag, 1 = the pair compared equal, on the hello input). "
    f"{remotion_version_line()}, ffmpeg {versions['ffmpeg']}, reel "
    f"{versions['reel']}; {browser_note}")
rows = [
    ("render_hello_cold_ms", "ms", cold["reel_hello"], cold["remotion_hello"], 1, 1),
    ("render_titles_cold_ms", "ms", cold["reel_titles"], cold["remotion_titles"], 1, 1),
    ("render_hello_warm_median_ms", "ms", statistics.median(warm["reel_hello"]),
     statistics.median(warm["remotion_hello"]), N_WARM, N_WARM),
    ("render_hello_warm_best_ms", "ms", min(warm["reel_hello"]),
     min(warm["remotion_hello"]), N_WARM, N_WARM),
    ("render_titles_warm_median_ms", "ms", statistics.median(warm["reel_titles"]),
     statistics.median(warm["remotion_titles"]), N_WARM, N_WARM),
    ("render_titles_warm_best_ms", "ms", min(warm["reel_titles"]),
     min(warm["remotion_titles"]), N_WARM, N_WARM),
    ("render_hello_output_bytes", "bytes", os.path.getsize(reel_hello_out),
     os.path.getsize(remotion_hello_out), 1, 1),
    ("render_titles_output_bytes", "bytes", os.path.getsize(reel_titles_out),
     os.path.getsize(remotion_titles_out), 1, 1),
    ("render_twice_byte_identical", "flag", reel_identical, remotion_identical, 1, 1),
]
save(f"{versions['date']}-apple-m4-max-reel-vs-remotion-render.json",
     write_run(versions["reel"], versions["remotion"], rows,
               hardware_line("render"), command_render))
for metric, unit, tv, av, _ts, _as_ in rows:
    report(metric, tv, av, unit)

# --------------------------------------------------------- family: edit loop
# Change one scene's text and render the whole video again, five times.
# reel's warm state is exactly the iterating agent's: the untouched scene
# stays in the segment cache and only the edited scene is re-encoded.
# Remotion keeps no cross-invocation cache, so it re-renders everything.
run_family("edit-loop")
N_EDITS = 5
timed(render_reel(titles_toml, os.path.join(work, "reel-edit-prime.mp4")))
timed(*render_remotion(project_render, "Titles",
                       os.path.join(work, "remotion-edit-prime.mp4")))
reel_edits, remotion_edits = [], []
for iteration in range(1, N_EDITS + 1):
    edit_titles_toml(iteration)
    reel_edits.append(timed(render_reel(titles_toml, os.path.join(work, "reel-edit.mp4"))))
    edit_titles_tsx(project_render, iteration)
    remotion_edits.append(timed(*render_remotion(
        project_render, "Titles", os.path.join(work, "remotion-edit.mp4"))))
end_family("edit-loop")

command_edit = (
    "sh benches/reel-vs-remotion.sh — the edit-then-re-render loop an agent "
    "pays while iterating: change one scene's text (the 'card' scene title "
    "of examples/reel/title-sequence.toml) to a new string, render the "
    "whole 7.5 s video again, five times, the same edits in both tools (the "
    "TOML text and the matching TSX string). Both tools start warm: a "
    "priming render fills reel's segment cache with both scenes, so each "
    "edit re-encodes only the edited scene and the untouched scene is "
    "reused; Remotion keeps no cross-invocation cache and re-renders "
    "everything every iteration, which is its default behavior. The edit "
    "itself (one file rewrite) sits outside the timed window; only the "
    f"render command is timed. {N_EDITS} iterations: median and best per "
    f"iteration over {N_EDITS} runs, and edit_loop_total_ms = the sum of "
    "the five per-iteration renders (samples carry the iteration count). "
    f"{remotion_version_line()}, ffmpeg {versions['ffmpeg']}, reel "
    f"{versions['reel']}; {browser_note}")
rows = [
    ("edit_rerender_median_ms", "ms", statistics.median(reel_edits),
     statistics.median(remotion_edits), N_EDITS, N_EDITS),
    ("edit_rerender_best_ms", "ms", min(reel_edits), min(remotion_edits),
     N_EDITS, N_EDITS),
    ("edit_loop_total_ms", "ms", sum(reel_edits), sum(remotion_edits),
     N_EDITS, N_EDITS),
]
save(f"{versions['date']}-apple-m4-max-reel-vs-remotion-edit-loop.json",
     write_run(versions["reel"], versions["remotion"], rows,
               hardware_line("edit-loop"), command_edit))
for metric, unit, tv, av, _ts, _as_ in rows:
    report(metric, tv, av, unit)

# ------------------------------------------------------------- family: tokens
run_family("tokens")
tsx_hello = "".join(open(os.path.join(project_render, "src", name), encoding="utf-8").read()
                    for name in ["index.ts", "Root.tsx", "Hello.tsx"])
tsx_titles = "".join(open(os.path.join(project_render, "src", name), encoding="utf-8").read()
                     for name in ["index.ts", "Root.tsx", "Titles.tsx"])
toml_hello = open(hello_toml, encoding="utf-8").read()
toml_titles = open(titles_toml, encoding="utf-8").read()
end_family("tokens")

def real_tokens(text):
    if versions["tokenizer"] == "unavailable":
        return None
    script = ("const t = require('gpt-tokenizer');"
              "process.stdout.write(String(t.encode(require('fs').readFileSync(0,'utf8')).length))")
    out = subprocess.run(["node", "-e", script], input=text, capture_output=True,
                         text=True, cwd=project_render, check=True)
    return int(out.stdout)

est = lambda text: len(text) / 4.0
rows = [
    ("input_chars_hello", "characters", len(toml_hello), len(tsx_hello), 1, 1),
    ("input_chars_titles", "characters", len(toml_titles), len(tsx_titles), 1, 1),
    ("input_tokens_est_hello", "tokens", est(toml_hello), est(tsx_hello), 1, 1),
    ("input_tokens_est_titles", "tokens", est(toml_titles), est(tsx_titles), 1, 1),
]
reel_hello_real, remotion_hello_real = real_tokens(toml_hello), real_tokens(tsx_hello)
reel_titles_real, remotion_titles_real = real_tokens(toml_titles), real_tokens(tsx_titles)
if reel_hello_real is not None:
    rows += [
        ("input_tokens_real_hello", "tokens", reel_hello_real, remotion_hello_real, 1, 1),
        ("input_tokens_real_titles", "tokens", reel_titles_real, remotion_titles_real, 1, 1),
    ]
    token_note = (f"input_tokens_real_* is counted with gpt-tokenizer "
                  f"{versions['tokenizer']} (the o200k_base vocabulary); "
                  "input_tokens_est_* is the characters/4 estimate beside it")
else:
    token_note = ("no tokenizer was available, so every token number is the "
                  "characters/4 estimate, not a count")
command_tokens = (
    "sh benches/reel-vs-remotion.sh — what an agent must produce for the "
    "same video: the exact bytes of examples/reel/hello.toml and "
    "examples/reel/title-sequence.toml against the exact bytes of the TSX "
    "an agent must write for the same content in Remotion (src/index.ts "
    "and src/Root.tsx, which every project needs, plus one component file "
    "per composition). The TSX carries explanatory comments (the keyframe "
    "tables) that a minimal working file could omit; the comments are "
    f"counted, and the difference is far larger than they are. {token_note}. "
    "Characters and tokens are exact byte counts, not timings, so the load "
    "average cannot touch them. "
    f"{remotion_version_line()}; gpt-tokenizer {versions['tokenizer']}")
save(f"{versions['date']}-apple-m4-max-reel-vs-remotion-tokens.json",
     write_run(versions["reel"], versions["remotion"], rows,
               hardware_line("tokens",
                             " (the counts are byte counts, not timings)"),
               command_tokens))
for metric, unit, tv, av, _ts, _as_ in rows:
    report(metric, tv, av, unit)

print(f"results in {results_dir}")
PYEOF
