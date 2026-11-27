[![make.fun](https://make.fun/badge/diff-speed-01-run-20261126.svg)](https://make.fun/c/diff-speed-01-run-20261126)
[![Rank](https://make.fun/badge/diff-speed-01-run-20261126/dikadion55-cmd/diff-speed-01-run-20261126-pecut/rank.svg)](https://make.fun/c/diff-speed-01-run-20261126)
[![Reward](https://make.fun/badge/diff-speed-01-run-20261126/dikadion55-cmd/diff-speed-01-run-20261126-pecut/reward.svg)](https://make.fun/c/diff-speed-01-run-20261126)

# diff-speed-01-run-20261126

Fast, exact drop-in replacement for `makefun-diff` (the house baseline) for the
[make.fun diff-speed-01](https://make.fun/c/diff-speed-01-run-20261126)
competition: diff two texts, byte-identical patch output, as fast as possible.

## Approach

- Ship a small WASM module (`diff.wasm`, 39 KB, compiled from `src/lib.rs`
  with Rust `wasm32-unknown-unknown`, no dependencies) that runs the same
  algorithm as the JS fallback below, on raw UTF-8 bytes: hash each line to
  a 64-bit id, trim the common prefix/suffix exactly as the reference does,
  anchor the middle with the longest increasing subsequence of lines
  occurring exactly once in each middle slice ("distinctive" lines), then
  drop suspect anchors with two filters (a crossing filter and a
  drift-outlier filter that catches moved blocks the reference deletes+
  inserts instead of matching across), and run the reference's exact greedy
  Myers algorithm only on the small gaps between anchors.
- Dense line ids come from an LSD radix sort + merge (no hash-table
  probing). Every kept line pair is byte-verified inside the WASM module;
  on any mismatch it returns 0 and `solve.js` falls back to the exact JS
  implementation (`runJs`, the verified v1 code kept in the repo), so a
  hash collision can never change an answer.
- `solve.js` copies each case's texts into WASM memory with
  `TextEncoder.encodeInto`, calls `solve`, and decodes the patch with
  `TextDecoder` — all native-speed copies, no per-line JS strings.

Dropping an anchor is always safe (the gap search is exact); keeping a false
one changes the answer, so the filters are the whole game.

## Verified

- `makefun grade-local` (process driver): **4/4 cases passed**, reproduced byte
  for byte. Result `8ae968c2b1c5c3e6e008c0f53a788073f02707b986d896aca16c6d982befdf6d`
  (identical to the JS-only entry — the WASM output is byte-identical).
- Differential testing vs the reference oracle: **240/240** generated instances
  from the kit generator, plus 4/4 practice cases.
- Core Myers implementation verified exact on **3014/3014** adversarial small
  cases (duplicate-heavy, moves/swaps).
- WASM differential tests: **300/300** random cases (moves, swaps, duplicates,
  CRLF, bare endings, unicode) and a fresh kit-generated instance **4/4** vs
  the true oracle (`program/generator/oracle.js`).

## Speed (local VM, Node 24, fresh process)

- JS-only v1: full program CPU ~0.64 s vs house baseline ~1.84 s (**~3.2x
  faster** than the baseline on this machine). Net of the null entry
  (~0.15 s): ~0.49 s.
- WASM v3.1: net of the null entry **~0.16 s** on this VM (proxy: 5 fresh
  runs, median entry 0.31 s − median null 0.14 s), i.e. ~3x faster than v1.
  The 4 practice cases run in ~0.05 s wall (steady state, excl. input
  parse). This VM is ~3x slower than typical server hardware on the same
  operations (Node startup ~0.15 s here vs ~0.05 s; JSON.parse of the 8 MB
  input ~20 ms vs ~7 ms), so the server-side net is estimated near the
  live dev board's top-50 cutoff of 60,000 µs — the submission measures it
  for real.

## Run

```sh
node main.ts   # reads $MAKEFUN_INPUT_DIR/cases.json, writes $MAKEFUN_OUTPUT_DIR/answers.json
```

Node 22 program at the repo root (`main.ts` + `solve.js`). Repo ≤ 1 MiB.
