// The satori input for the comparison with `artboard svg`: the poster of
// crates/artboard/tests/fixtures/designs/poster.toml, written in the JSX
// element form satori takes (plain objects, no React build step), as
// closely as satori allows.
//
// What satori cannot express, and how this file says so:
// - There is no connector: satori draws boxes and text and has no line or
//   path primitive (a border hack is not a routed, trimmed, arrowed
//   connector), so the title-to-card connector of the TOML is absent here.
// - Positions are hand-computed numbers: the TOML says x = "8%" and lets
//   the layout engine place the card and the facts column; satori's
//   absolute positioning puts every box where the TOML's resolved layout
//   puts it (96, 128; 96, 320; 96, 640) — the same content, placed by a
//   person instead of by the tool.
//
// CommonJS on purpose: `require` honors NODE_PATH, so this file stays in
// the repository while the `npm install satori` project it runs against
// lives in a scratch directory outside it. Run from the repository root
// (the font path is relative to it), with NODE_PATH at the scratch
// project's node_modules:
//   NODE_PATH=<scratch>/node_modules node benches/analogs/artboard/poster.cjs /tmp/poster-satori.svg

"use strict";

const { readFileSync, writeFileSync } = require("node:fs");
const satori = require("satori").default;

// The same Inter.ttf bytes artboard's fixture names — one variable font
// file standing in for both weights, as the fixture's two names do.
const inter = readFileSync("crates/artboard/tests/fixtures/fonts/Inter.ttf");

const poster = {
  type: "div",
  props: {
    style: {
      width: "1200px",
      height: "1600px",
      display: "flex",
      background: "#0f1116",
      position: "relative",
    },
    children: [
      {
        type: "div",
        props: {
          style: {
            position: "absolute",
            left: "96px",
            top: "128px",
            fontSize: "96px",
            fontWeight: 700,
            color: "#f0f0f5",
          },
          children: "artboard",
        },
      },
      {
        type: "div",
        props: {
          style: {
            position: "absolute",
            left: "96px",
            top: "320px",
            width: "480px",
            height: "280px",
            borderRadius: "16px",
            background: "#161a22",
            border: "1px solid #8b93a7",
          },
        },
      },
      {
        type: "div",
        props: {
          style: {
            position: "absolute",
            left: "96px",
            top: "640px",
            width: "480px",
            height: "112px",
            borderRadius: "16px",
            background: "#161a22",
            padding: "24px",
            display: "flex",
            flexDirection: "column",
            gap: "16px",
          },
          children: [
            {
              type: "div",
              props: {
                style: { fontSize: "24px", fontWeight: 700, color: "#f0f0f5" },
                children: "Vector first",
              },
            },
            {
              type: "div",
              props: {
                style: { fontSize: "16px", color: "#8b93a7", width: "400px" },
                children: "One file, one picture, one checker.",
              },
            },
          ],
        },
      },
    ],
  },
};

satori(poster, {
  width: 1200,
  height: 1600,
  fonts: [
    { name: "Inter", data: inter, weight: 400 },
    { name: "Inter", data: inter, weight: 700 },
  ],
}).then((svg) => {
  writeFileSync(process.argv[2] ?? "poster-satori.svg", svg);
});
