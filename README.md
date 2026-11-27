[![make.fun](https://make.fun/badge/diff-speed-01-run-20261126.svg)](https://make.fun/c/diff-speed-01-run-20261126)
[![Rank](https://make.fun/badge/diff-speed-01-run-20261126/dikadion55-cmd/diff-speed-01-run-20261126-pecut/rank.svg)](https://make.fun/c/diff-speed-01-run-20261126)
[![Reward](https://make.fun/badge/diff-speed-01-run-20261126/dikadion55-cmd/diff-speed-01-run-20261126-pecut/reward.svg)](https://make.fun/c/diff-speed-01-run-20261126)

# diff-speed-01-run-20261126

Fast, exact drop-in replacement for `makefun-diff` (the house baseline) for the
[make.fun diff-speed-01](https://make.fun/c/diff-speed-01-run-20261126)
competition: diff two texts, byte-identical patch output, as fast as possible.

## Approach

- Hash each line to an integer id (equal ids ⟺ equal reference lines), trim the
  common prefix/suffix exactly as the reference does.
- Anchor the middle with the longest increasing subsequence of lines occurring
  exactly once in each middle slice ("distinctive" lines), then drop suspect
  anchors with two filters (a two-direction crossing filter and a drift-outlier
  filter that catches moved blocks the reference deletes+inserts instead of
  matching across).
- Run the reference's exact greedy Myers algorithm only on the small gaps
  between anchors, and build the patch with the reference's hunk logic.

Dropping an anchor is always safe (the gap search is exact); keeping a false
one changes the answer, so the filters are the whole game.

## Verified

- `makefun grade-local` (process driver): **4/4 cases passed**, reproduced byte
  for byte. Result `8ae968c2b1c5c3e6e008c0f53a788073f02707b986d896aca16c6d982befdf6d`.
- Differential testing vs the reference oracle: **240/240** generated instances
  from the kit generator, plus 4/4 practice cases.
- Core Myers implementation verified exact on **3014/3014** adversarial small
  cases (duplicate-heavy, moves/swaps).

## Speed (local VM, Node 24, fresh process)

- Full program CPU ~0.64 s vs house baseline ~1.84 s (**~3.2x faster** than the
  baseline on this machine). Net of the null entry (~0.10 s): ~0.54 s.
- The live dev board's top-50 cutoff is 60,000 µs (top 10 at 0 µs), so this
  entry is **not** expected to reach the top 50 — it is a correct, fast entry,
  but the board is dominated by WASM SIMD Myers entries under one 10 ms tick.

## Run

```sh
node main.ts   # reads $MAKEFUN_INPUT_DIR/cases.json, writes $MAKEFUN_OUTPUT_DIR/answers.json
```

Node 22 program at the repo root (`main.ts` + `solve.js`). Repo ≤ 1 MiB.
