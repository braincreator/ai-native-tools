// The broken input of the "does the tool check anything" comparison, in
// satori's form: the satori poster with the badge inside the card and the
// caption at 2.3:1 on the card. Satori renders it, exit 0, and says
// nothing — the defects are the reader's problem. Derived from
// poster.cjs in this directory; run the same way:
//   NODE_PATH=<scratch>/node_modules node benches/analogs/artboard/poster-broken.cjs /tmp/poster-broken-satori.svg

"use strict";

const { readFileSync, writeFileSync } = require("node:fs");
const satori = require("satori").default;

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
        // The badge: a sibling inside the card's box. Satori draws it.
        type: "div",
        props: {
          style: {
            position: "absolute",
            left: "504px",
            top: "336px",
            width: "64px",
            height: "32px",
            borderRadius: "8px",
            background: "#10141c",
          },
        },
      },
      {
        // The caption: 2.3:1 on the card. Satori draws it.
        type: "div",
        props: {
          style: {
            position: "absolute",
            left: "120px",
            top: "560px",
            fontSize: "16px",
            color: "#4a5364",
          },
          children: "barely readable",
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
  writeFileSync(process.argv[2] ?? "poster-broken-satori.svg", svg);
});
