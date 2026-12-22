---
name: brain-rt
description: A fast, local runtime for AI agents - applies edit programs to text, builds and searches a code-base graph, runs a rule engine. No network, no model calls.
---

# brain-rt

Use when an agent needs a fast local answer: edit text by a program
(`apply`), map a code base (`build`), find symbols in it (`search`), or
decide by rules (`scan`). With `--json` every command answers one JSON
envelope; without it, plain text. Exit 0 ok, 1 your input, 2 tool, 3
environment.

```
brain-rt apply <program.json> < file        # edit program over stdin
brain-rt build <root> > graph.json          # node-link graph of a code base
brain-rt search <graph.json> "<query>"      # find symbols in the graph
brain-rt scan <rules.json> <payload.json>   # rule engine decision
```

The three mistakes agents make most:

1. Edit programs: every step is `{"op", "args"}` with positional args
   from the ten ops (`add_line`, `remove_line`, `replace_block`,
   `move_block`, `wrap_block`, `swap_ids`, `rename_id`, `insert_import`,
   `dedup_lines`, `normalize_fmt`). `replace_block` takes a START and an
   END line before the replacement lines.
2. A search query is split on whitespace and a hit should match every
   term; if none does, the closest nodes (most terms matched) still come
   back, each hit naming `matched_terms`.
3. A rule pack needs a `domains` object next to `packs`; run
   `brain-rt schema --command scan` for a complete valid example.

Schemas: `brain-rt schema` lists the commands; `brain-rt schema
--command <name>` prints one command's input and output.
