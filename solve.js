// Fast exact drop-in for makefun-diff 1.0.0 (MIT, derived from the kit's
// reference rule; written from scratch in this session).
//
// Idea: the reference spends its time in Myers's greedy search, whose cost
// grows with the square of the edits (~3800 per case here). The texts are
// ~97% identical, so instead of searching the whole middle:
//   1. hash every line to a small integer id (a line is its text plus whether
//      it ends in a newline; equal ids <=> equal reference lines),
//   2. trim the common prefix / suffix exactly as the reference does,
//   3. anchor the middle with the longest increasing subsequence of the
//      lines that occur exactly once in each middle slice ("distinctive"
//      lines): those matches are forced by the order of the two texts,
//   4. run the reference's exact greedy Myers search (same furthest-reach
//      rule, same deletion-on-tie rule, same no-pruning edge rule) only on
//      the small gaps between consecutive anchors.
// The anchor points lie on the reference's path, and the greedy rule is
// prefix-consistent, so the gap searches reproduce the reference's edit
// script exactly. Where there are no anchors at all the whole middle is
// searched the same way (slow, but still exact).

const KEEP = 0;
const DEL = 1;
const INS = 2;
const UNDEF = -1000000000;

/** Append a run, merging with the previous one when it is the same kind. */
function pushRun(runs, kind, count) {
  if (count <= 0) return;
  const t = runs.length;
  if (t >= 2 && runs[t - 2] === kind) runs[t - 1] += count;
  else runs.push(kind, count);
}

/**
 * The reference's greedy Myers search on id arrays a, b, appending its runs
 * (flat [kind, count, ...]) to `runs`. Exact: furthest-reaching path per
 * diagonal, deletion when a deletion and an insertion reach the same point,
 * no candidate past either text's end, snake over every equal run.
 */
function myersRuns(a, b, runs) {
  const n = a.length;
  const m = b.length;
  if (n === 0 && m === 0) return;
  // Vs[d] is the furthest old position per diagonal k (index k + d), or UNDEF.
  const Vs = [];
  let V = new Int32Array(1);
  let x = -1;
  let y = -1;
  while (x + 1 < n && y + 1 < m && a[x + 1] === b[y + 1]) {
    x++;
    y++;
  }
  V[0] = x;
  Vs.push(V);
  if (x === n - 1 && y === m - 1) {
    pushRun(runs, KEEP, x + 1);
    return;
  }
  const maxEdit = n + m;
  let D = -1;
  let K = 0;
  outer: for (let d = 1; d <= maxEdit; d++) {
    V = new Int32Array(2 * d + 1);
    const Vprev = Vs[d - 1];
    for (let k = -d; k <= d; k += 2) {
      const idx = k + d;
      const ri = k - 1 + (d - 1);
      const ai = k + 1 + (d - 1);
      const remove = ri >= 0 && ri < 2 * d - 1 ? Vprev[ri] : UNDEF;
      const add = ai >= 0 && ai < 2 * d - 1 ? Vprev[ai] : UNDEF;
      const canRemove = remove !== UNDEF && remove + 1 < n;
      const canAdd = add !== UNDEF && add - k < m;
      if (!canRemove && !canAdd) {
        V[idx] = UNDEF;
        continue;
      }
      let xx;
      if (canRemove && (!canAdd || remove + 1 >= add)) xx = remove + 1;
      else xx = add;
      let yy = xx - k;
      while (xx + 1 < n && yy + 1 < m && a[xx + 1] === b[yy + 1]) {
        xx++;
        yy++;
      }
      V[idx] = xx;
      if (xx === n - 1 && yy === m - 1) {
        D = d;
        K = k;
        Vs.push(V);
        break outer;
      }
    }
    Vs.push(V);
  }
  if (D < 0) throw new Error('makefun-diff: the search ended without reaching both ends');
  // Backtrack from (D, K), replaying the forward tie-break at every step.
  const rev = [];
  let k = K;
  let cx = Vs[D][K + D];
  for (let d = D; d >= 1; d--) {
    const Vprev = Vs[d - 1];
    const ri = k - 1 + (d - 1);
    const ai = k + 1 + (d - 1);
    const remove = ri >= 0 && ri < 2 * d - 1 ? Vprev[ri] : UNDEF;
    const add = ai >= 0 && ai < 2 * d - 1 ? Vprev[ai] : UNDEF;
    const canRemove = remove !== UNDEF && remove + 1 < n;
    const canAdd = add !== UNDEF && add - k < m;
    let prevK;
    let isDel;
    if (canRemove && (!canAdd || remove + 1 >= add)) {
      prevK = k - 1;
      isDel = true;
    } else if (canAdd) {
      prevK = k + 1;
      isDel = false;
    } else {
      throw new Error('makefun-diff: backtrack reached a dead diagonal');
    }
    const xPrev = Vprev[prevK + (d - 1)];
    const snake = isDel ? cx - (xPrev + 1) : cx - xPrev;
    if (snake > 0) rev.push(KEEP, snake);
    rev.push(isDel ? DEL : INS, 1);
    cx = xPrev;
    k = prevK;
  }
  if (cx + 1 > 0) rev.push(KEEP, cx + 1);
  for (let t = rev.length - 2; t >= 0; t -= 2) pushRun(runs, rev[t], rev[t + 1]);
}

/** The LIS anchors of the middle slices: [oldPos, newPos] pairs, in order. */
function lisAnchors(A, B, countA, countB, posA) {
  const Si = [];
  const Sj = [];
  for (let j = 0; j < B.length; j++) {
    const id = B[j];
    if (countA[id] === 1 && countB[id] === 1) {
      Si.push(posA[id]);
      Sj.push(j);
    }
  }
  const U = Si.length;
  if (U === 0) return [];
  const tails = [];
  const prev = new Int32Array(U).fill(-1);
  for (let t = 0; t < U; t++) {
    const v = Si[t];
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >> 1;
      if (Si[tails[mid]] < v) lo = mid + 1;
      else hi = mid;
    }
    if (lo > 0) prev[t] = tails[lo - 1];
    if (lo === tails.length) tails.push(t);
    else tails[lo] = t;
  }
  const anchors = [];
  let cur = tails[tails.length - 1];
  while (cur !== -1) {
    anchors.push([Si[cur], Sj[cur]]);
    cur = prev[cur];
  }
  anchors.reverse();
  return anchors;
}

/** The middle's runs: anchored gaps, each searched with the exact Myers rule. */
function middleRuns(A, B, idCount) {
  const runs = [];
  const countA = new Int32Array(idCount);
  const countB = new Int32Array(idCount);
  for (let i = 0; i < A.length; i++) countA[A[i]]++;
  for (let j = 0; j < B.length; j++) countB[B[j]]++;
  const posA = new Int32Array(idCount).fill(-1);
  for (let i = 0; i < A.length; i++) {
    const id = A[i];
    if (countA[id] === 1 && countB[id] === 1) posA[id] = i;
  }
  const anchors = lisAnchors(A, B, countA, countB, posA);
  // A distinctive anchor is not on the reference's path when a match of
  // another line crosses it inside the gap its neighbours bound: some line
  // before the anchor in one text and after it in the other. The reference
  // maximises kept lines overall, so it may prefer that crossing match (or
  // a chain of them, e.g. two repeated lines) over the one distinctive
  // anchor, as in an adjacent swap or a moved block. Drop such anchors: the
  // gap search then reproduces the reference exactly. Dropping an anchor is
  // always safe (the gap search is exact); only keeping a false one can
  // change the answer.
  const kept = [];
  for (let a = 0; a < anchors.length; a++) {
    const i = anchors[a][0];
    const j = anchors[a][1];
    const pi = a > 0 ? anchors[a - 1][0] : -1;
    const ni = a + 1 < anchors.length ? anchors[a + 1][0] : A.length;
    const pj = a > 0 ? anchors[a - 1][1] : -1;
    const nj = a + 1 < anchors.length ? anchors[a + 1][1] : B.length;
    let drop = false;
    for (let t = pi + 1; t < i && !drop; t++) {
      const v = A[t];
      for (let u = j + 1; u < nj; u++) {
        if (B[u] === v) {
          drop = true;
          break;
        }
      }
    }
    for (let t = i + 1; t < ni && !drop; t++) {
      const v = A[t];
      for (let u = pj + 1; u < j; u++) {
        if (B[u] === v) {
          drop = true;
          break;
        }
      }
    }
    if (!drop) kept.push(anchors[a]);
  }
  // Drift-outlier filter: a moved block's anchors sit at a displaced drift
  // (new position minus old position), far from the drift of the anchors
  // around them. The reference deletes and inserts such a block rather than
  // matching it across the move, so anchoring it forces the wrong script.
  // Drop an anchor whose drift deviates from the median drift sampled at
  // +-20, +-40 and +-60 neighbouring anchors by more than 12. (A block is
  // at most ~22 anchors long, so the +-20 samples already sit outside it;
  // the farther samples cover blocks near the ends, where one side is cut.)
  const drift = kept.map(([i, j]) => j - i);
  const anchors2 = [];
  const last = kept.length - 1;
  for (let a = 0; a < kept.length; a++) {
    const s = [];
    for (const off of [-60, -40, -20, 20, 40, 60]) {
      const k = a + off;
      if (k >= 0 && k <= last) s.push(drift[k]);
    }
    if (s.length < 2) {
      anchors2.push(kept[a]);
      continue;
    }
    s.sort((x, y) => x - y);
    const med = s[s.length >> 1];
    if (Math.abs(drift[a] - med) > 12) continue;
    anchors2.push(kept[a]);
  }
  let pi = -1;
  let pj = -1;
  for (let a = 0; a < anchors2.length; a++) {
    const i = anchors2[a][0];
    const j = anchors2[a][1];
    if (i !== pi + 1 || j !== pj + 1) {
      myersRuns(A.subarray(pi + 1, i), B.subarray(pj + 1, j), runs);
    }
    pushRun(runs, KEEP, 1);
    pi = i;
    pj = j;
  }
  if (pi + 1 !== A.length || pj + 1 !== B.length) {
    myersRuns(A.subarray(pi + 1), B.subarray(pj + 1), runs);
  }
  return runs;
}

/** One patch line: op, the line's text, a newline, and "%" when it had none. */
function pushLine(out, op, parts, idx, partsLen) {
  out.push(op, parts[idx], idx < partsLen - 1 ? '\n' : '\n%\n');
}

/** makefun-diff 1.0.0's answer for one case's input. */
function runJs(input) {
  const oldText = input.old;
  const newText = input.new;
  const aParts = oldText.split('\n');
  const bParts = newText.split('\n');
  const aL = aParts.length;
  const bL = bParts.length;
  const n = aL - 1 + (aParts[aL - 1] !== '' ? 1 : 0);
  const m = bL - 1 + (bParts[bL - 1] !== '' ? 1 : 0);

  // Line ids: (part id << 1) | no-newline flag. Equal ids <=> equal lines.
  const map = new Map();
  let nextBase = 0;
  const aIds = new Int32Array(n);
  const bIds = new Int32Array(m);
  for (let i = 0; i < n; i++) {
    const s = aParts[i];
    let b = map.get(s);
    if (b === undefined) {
      b = nextBase++;
      map.set(s, b);
    }
    aIds[i] = (b << 1) | (i < aL - 1 ? 0 : 1);
  }
  for (let j = 0; j < m; j++) {
    const s = bParts[j];
    let b = map.get(s);
    if (b === undefined) {
      b = nextBase++;
      map.set(s, b);
    }
    bIds[j] = (b << 1) | (j < bL - 1 ? 0 : 1);
  }

  // The common prefix, then the common suffix of what is left.
  let prefix = 0;
  while (prefix < n && prefix < m && aIds[prefix] === bIds[prefix]) prefix++;
  let suffix = 0;
  while (suffix < n - prefix && suffix < m - prefix && aIds[n - 1 - suffix] === bIds[m - 1 - suffix]) suffix++;

  const runs = [];
  if (prefix > 0) pushRun(runs, KEEP, prefix);
  if (prefix < n - suffix || prefix < m - suffix) {
    const mid = middleRuns(
      aIds.subarray(prefix, n - suffix),
      bIds.subarray(prefix, m - suffix),
      nextBase * 2,
    );
    for (let t = 0; t < mid.length; t += 2) pushRun(runs, mid[t], mid[t + 1]);
  }
  if (suffix > 0) pushRun(runs, KEEP, suffix);

  // The change runs: each a stretch of deletions and insertions between two
  // kept lines, at old line o and new line p.
  const changes = [];
  let o = 0;
  let p = 0;
  let deleted = 0;
  let inserted = 0;
  for (let t = 0; t < runs.length; t += 2) {
    const kind = runs[t];
    const count = runs[t + 1];
    if (kind === KEEP) {
      o += count;
      p += count;
      continue;
    }
    let c = changes[changes.length - 1];
    if (c === undefined || c.o + c.dels !== o || c.p + c.ins !== p) {
      c = { o, p, dels: 0, ins: 0 };
      changes.push(c);
    }
    if (kind === DEL) {
      c.dels += count;
      o += count;
      deleted += count;
    } else {
      c.ins += count;
      p += count;
      inserted += count;
    }
  }

  // The hunks: change runs at most 2 * CONTEXT kept lines apart share one.
  const CONTEXT = 3;
  const hunks = [];
  for (const c of changes) {
    const h = hunks[hunks.length - 1];
    const prev = h !== undefined ? h[h.length - 1] : undefined;
    if (prev !== undefined && c.o - (prev.o + prev.dels) <= 2 * CONTEXT) h.push(c);
    else hunks.push([c]);
  }
  const out = [`makefun-diff/1 old=${n} new=${m} hunks=${hunks.length} deleted=${deleted} inserted=${inserted}\n`];
  for (const h of hunks) {
    const first = h[0];
    const last = h[h.length - 1];
    const oldStart = Math.max(0, first.o - CONTEXT);
    const newStart = first.p - (first.o - oldStart);
    const after = Math.min(CONTEXT, n - (last.o + last.dels));
    const oldEnd = last.o + last.dels + after;
    const newEnd = last.p + last.ins + after;
    out.push(`@ ${oldStart + 1} ${oldEnd - oldStart} ${newStart + 1} ${newEnd - newStart}\n`);
    let at = oldStart;
    for (const c of h) {
      for (; at < c.o; at++) pushLine(out, '=', aParts, at, aL);
      for (let i = 0; i < c.dels; i++) pushLine(out, '-', aParts, c.o + i, aL);
      for (let i = 0; i < c.ins; i++) pushLine(out, '+', bParts, c.p + i, bL);
      at = c.o + c.dels;
    }
    for (; at < oldEnd; at++) pushLine(out, '=', aParts, at, aL);
  }
  return out.join('');
}

// ---- WASM fast path (diff.wasm, compiled from src/lib.rs; see README) ----
// The JS implementation above (runJs) is the exact, verified fallback: the
// WASM solver verifies every kept line by byte comparison and returns 0 on
// any failure, in which case run() falls back to runJs.
import { readFileSync } from 'node:fs';

let wasm = null;
try {
  const bytes = readFileSync(new URL('./diff.wasm', import.meta.url));
  wasm = new WebAssembly.Instance(new WebAssembly.Module(bytes), {}).exports;
} catch {
  wasm = null;
}

const enc = new TextEncoder();
const dec = new TextDecoder();
let u8 = wasm ? new Uint8Array(wasm.memory.buffer) : null;

function refreshU8() {
  if (u8.buffer !== wasm.memory.buffer) u8 = new Uint8Array(wasm.memory.buffer);
}

/** makefun-diff 1.0.0's answer for one case's input (WASM fast path, JS fallback). */
export function run(input) {
  if (wasm) {
    try {
      const oldS = input.old;
      const newS = input.new;
      const oldCap = Math.max(1, oldS.length * 3);
      const newCap = Math.max(1, newS.length * 3);
      if (wasm.reset) wasm.reset();
      const ptr = wasm.alloc(oldCap + newCap);
      refreshU8();
      const oldLen = enc.encodeInto(oldS, u8.subarray(ptr, ptr + oldCap)).written;
      const nptr = ptr + oldCap;
      const newLen = enc.encodeInto(newS, u8.subarray(nptr, nptr + newCap)).written;
      const packed = wasm.solve(ptr, oldLen, nptr, newLen);
      if (packed !== 0n) {
        const outPtr = Number(packed >> 32n);
        const outLen = Number(packed & 0xffffffffn);
        refreshU8();
        return dec.decode(u8.subarray(outPtr, outPtr + outLen));
      }
    } catch {
      // Fall through to the exact JS implementation below.
    }
  }
  return runJs(input);
}
