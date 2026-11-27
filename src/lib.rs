// diff-speed-01: exact makefun-diff 1.0.0 solver, ported from the verified JS
// reference (solve.js). Same algorithm, same tie-breaks, same filters:
// hash lines -> trim prefix/suffix -> LIS anchors over distinctive lines
// -> crossing + drift filters -> exact greedy Myers on the gaps -> hunks.
// A 64-bit line hash stands in for line identity; every kept line pair is
// byte-verified before output, and solve() returns 0 on any mismatch, so a
// hash collision can never produce a wrong patch (the JS host falls back).
//
// v2 notes: dense line ids come from an LSD radix sort + merge (no hash
// table probing); the line hash is a single-multiply FxHash-style mix per
// 8-byte word with a splitmix finalizer; the drift filter uses a tiny
// insertion sort; Myers reuses its Vs buffers across gap calls.

use std::mem;
use std::slice;

#[cfg(target_arch = "wasm32")]
use std::arch::wasm32::*;

const KEEP: u8 = 0;
const DEL: u8 = 1;
const INS: u8 = 2;
const UNDEF: i64 = -1_000_000_000;

#[derive(Clone, Copy)]
struct Line {
    start: usize,
    end: usize, // one past the last byte of the line, trailing '\n' included when present
    hash: u64,
}

#[derive(Clone, Copy)]
struct Run {
    kind: u8,
    count: usize,
}

#[derive(Clone, Copy)]
struct Change {
    o: usize,
    p: usize,
    dels: usize,
    ins: usize,
}

fn push_run(runs: &mut Vec<Run>, kind: u8, count: usize) {
    if count == 0 {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.kind == kind {
            last.count += count;
            return;
        }
    }
    runs.push(Run { kind, count });
}

#[inline]
fn mix64(mut x: u64) -> u64 {
    // splitmix64 finalizer.
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

const HASH_SEED: u64 = 0x243f6a8885a308d3;
const HASH_MUL: u64 = 0x51_7c_c1_b7_27_22_0a_95;

/// 64-bit hash of a line's bytes (trailing '\n' included when present).
/// Folds in the length and the newline flag; the finalizer avalanches.
/// On wasm32 the hash is four independent 32-bit FxHash lanes over the
/// line's 4-byte words (SIMD: one v128 op per 16 bytes); elsewhere it is a
/// scalar 64-bit FxHash. Both are deterministic functions of the line bytes
/// (equal lines => equal hashes); only equality is ever relied on, and the
/// kept-line verification guards the residual collision risk either way.
#[cfg(target_arch = "wasm32")]
const HASH_MUL32: u32 = 0x51_7c_c1_b7;

#[cfg(target_arch = "wasm32")]
#[inline]
fn mix32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x21f0aaad);
    x ^= x >> 15;
    x = x.wrapping_mul(0x735a2d97);
    x ^= x >> 15;
    x
}

#[cfg(target_arch = "wasm32")]
fn line_hash(bytes: &[u8]) -> u64 {
    let n = bytes.len();
    let ptr = bytes.as_ptr();
    let mut v = u32x4(0x243f6a88, 0x85a308d3, 0x13198a2e, 0x03707344);
    let mult = i32x4_splat(HASH_MUL32 as i32);
    let mut i = 0usize;
    while i + 16 <= n {
        // SAFETY: i + 16 <= n, so the 16-byte load is in bounds.
        let chunk = unsafe { v128_load(ptr.add(i) as *const v128) };
        v = i32x4_mul(v128_xor(v, chunk), mult);
        i += 16;
    }
    // Scalar remainder: whole 4-byte words, then tail bytes, into the lanes.
    let mut lanes = [0u32; 4];
    unsafe { v128_store(lanes.as_mut_ptr() as *mut v128, v) };
    let mut lane = 0usize;
    while i + 4 <= n {
        let w = u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        lanes[lane] = (lanes[lane].rotate_left(5) ^ w).wrapping_mul(HASH_MUL32);
        lane = (lane + 1) & 3;
        i += 4;
    }
    let mut tail: u32 = 0;
    let mut shift = 0u32;
    while i < n {
        tail |= (bytes[i] as u32) << shift;
        shift += 8;
        i += 1;
    }
    lanes[lane] = (lanes[lane].rotate_left(5) ^ tail).wrapping_mul(HASH_MUL32);
    let flag: u32 = if bytes.last() == Some(&b'\n') { 0xd6e8feb8 } else { 0xa5a3564e };
    lanes[0] ^= (n as u32).wrapping_mul(0x9e3779b9) ^ flag;
    lanes[2] ^= (n as u32).wrapping_mul(0x85ebca6b) ^ flag;
    let lo = mix32(lanes[0] ^ lanes[1].wrapping_mul(0x9e3779b9));
    let hi = mix32(lanes[2] ^ lanes[3].wrapping_mul(0x85ebca6b));
    ((hi as u64) << 32) | (lo as u64)
}

#[cfg(not(target_arch = "wasm32"))]
fn line_hash(bytes: &[u8]) -> u64 {
    let mut h = HASH_SEED;
    let mut chunks = bytes.chunks_exact(8);
    for chunk in &mut chunks {
        let word = u64::from_le_bytes([
            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
        ]);
        h = (h.rotate_left(5) ^ word).wrapping_mul(HASH_MUL);
    }
    let mut tail: u64 = 0;
    for (i, &byte) in chunks.remainder().iter().enumerate() {
        tail |= (byte as u64) << (i * 8);
    }
    // The tail's length is implied by the byte length folded in below; mix the
    // tail word in so short lines still diffuse.
    h = (h.rotate_left(5) ^ tail).wrapping_mul(HASH_MUL);
    h ^= (bytes.len() as u64).wrapping_mul(0x9e3779b97f4a7c15);
    h ^= if bytes.last() == Some(&b'\n') {
        0xd6e8feb86659fd93
    } else {
        0xa5a3564e27f8862f
    };
    mix64(h)
}

/// Split a text into lines. A line is its bytes including a trailing '\n'
/// when present; the final piece with no '\n' is a line iff non-empty.
/// On wasm32 the scan for '\n' is SIMD (16 bytes per step); elsewhere scalar.
#[cfg(target_arch = "wasm32")]
fn split_lines(bytes: &[u8]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(bytes.len() / 32 + 1);
    let n = bytes.len();
    let ptr = bytes.as_ptr();
    let nl = i8x16_splat(0x0A);
    let mut start = 0usize;
    let mut i = 0usize;
    while i + 16 <= n {
        // SAFETY: i + 16 <= n, so the 16-byte load is in bounds.
        let chunk = unsafe { v128_load(ptr.add(i) as *const v128) };
        let mut mask = i8x16_bitmask(i8x16_eq(chunk, nl));
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            let end = i + bit + 1;
            lines.push(Line { start, end, hash: line_hash(&bytes[start..end]) });
            start = end;
            mask &= mask - 1;
        }
        i += 16;
    }
    // Scalar tail: the bytes from i on were never scanned.
    let mut j = i;
    while j < n {
        if bytes[j] == b'\n' {
            let end = j + 1;
            lines.push(Line { start, end, hash: line_hash(&bytes[start..end]) });
            start = end;
        }
        j += 1;
    }
    if start < n {
        lines.push(Line { start, end: n, hash: line_hash(&bytes[start..]) });
    }
    lines
}

#[cfg(not(target_arch = "wasm32"))]
fn split_lines(bytes: &[u8]) -> Vec<Line> {
    let mut lines = Vec::with_capacity(bytes.len() / 32 + 1);
    let mut start = 0usize;
    for (i, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            let end = i + 1;
            lines.push(Line { start, end, hash: line_hash(&bytes[start..end]) });
            start = end;
        }
    }
    if start < bytes.len() {
        lines.push(Line { start, end: bytes.len(), hash: line_hash(&bytes[start..]) });
    }
    lines
}

/// LSD radix sort of (hash, pos) pairs by hash, 8-bit digits, 8 passes.
/// `scratch` is resized to the input length. Not stable, which is fine:
/// equal hashes are grouped, their relative order is irrelevant.
/// 8-bit digits win here because the inputs (~25k pairs) are smaller than
/// a 16-bit bucket table (65536): the counting/prefix work dominates.
fn radix_sort_pairs(pairs: &mut Vec<(u64, u32)>, scratch: &mut Vec<(u64, u32)>, counts: &mut Vec<u32>) {
    let n = pairs.len();
    if n < 2 {
        return;
    }
    scratch.resize(n, (0, 0));
    counts.clear();
    counts.resize(256, 0);
    let mut src: &mut Vec<(u64, u32)> = pairs;
    let mut dst: &mut Vec<(u64, u32)> = scratch;
    for shift in [0u32, 8, 16, 24, 32, 40, 48, 56] {
        for c in counts.iter_mut() {
            *c = 0;
        }
        for &(hash, _) in src.iter() {
            counts[((hash >> shift) & 0xff) as usize] += 1;
        }
        let mut sum: u32 = 0;
        for c in counts.iter_mut() {
            let t = *c;
            *c = sum;
            sum += t;
        }
        for &(hash, pos) in src.iter() {
            let d = ((hash >> shift) & 0xff) as usize;
            let at = counts[d] as usize;
            dst[at] = (hash, pos);
            counts[d] += 1;
        }
        mem::swap(&mut src, &mut dst);
    }
    // 8 passes is even, so the sorted data is back in `pairs`.
}

/// Assign dense ids to the middle slices' distinct line hashes and collect
/// the LIS candidates (distinctive lines, in B order). Returns
/// (a_ids, b_ids, id_count, candidates).
fn prepare(
    a_mid: &[Line],
    b_mid: &[Line],
) -> (Vec<u32>, Vec<u32>, usize, Vec<(usize, usize)>) {
    let n = a_mid.len();
    let m = b_mid.len();
    let mut a_keys: Vec<(u64, u32)> = Vec::with_capacity(n);
    let mut b_keys: Vec<(u64, u32)> = Vec::with_capacity(m);
    for (i, l) in a_mid.iter().enumerate() {
        a_keys.push((l.hash, i as u32));
    }
    for (j, l) in b_mid.iter().enumerate() {
        b_keys.push((l.hash, j as u32));
    }
    let mut scratch: Vec<(u64, u32)> = Vec::new();
    let mut counts: Vec<u32> = Vec::new();
    radix_sort_pairs(&mut a_keys, &mut scratch, &mut counts);
    radix_sort_pairs(&mut b_keys, &mut scratch, &mut counts);

    let mut a_ids = vec![0u32; n];
    let mut b_ids = vec![0u32; m];
    // cand_b[j] = posA of the distinctive line at B position j, else -1.
    let mut cand_b: Vec<i32> = vec![-1; m];
    let mut id_count = 0usize;
    let (mut i, mut j) = (0usize, 0usize);
    while i < n || j < m {
        let ha = if i < n { a_keys[i].0 } else { u64::MAX };
        let hb = if j < m { b_keys[j].0 } else { u64::MAX };
        if ha < hb {
            let h = ha;
            while i < n && a_keys[i].0 == h {
                a_ids[a_keys[i].1 as usize] = id_count as u32;
                i += 1;
            }
            id_count += 1;
        } else if hb < ha {
            let h = hb;
            while j < m && b_keys[j].0 == h {
                b_ids[b_keys[j].1 as usize] = id_count as u32;
                j += 1;
            }
            id_count += 1;
        } else {
            // Same hash on both sides.
            let h = ha;
            let i0 = i;
            let j0 = j;
            while i < n && a_keys[i].0 == h {
                a_ids[a_keys[i].1 as usize] = id_count as u32;
                i += 1;
            }
            while j < m && b_keys[j].0 == h {
                b_ids[b_keys[j].1 as usize] = id_count as u32;
                j += 1;
            }
            if i - i0 == 1 && j - j0 == 1 {
                cand_b[b_keys[j0].1 as usize] = a_keys[i0].1 as i32;
            }
            id_count += 1;
        }
    }
    let mut candidates: Vec<(usize, usize)> = Vec::with_capacity(cand_b.len());
    for (jj, &pa) in cand_b.iter().enumerate() {
        if pa >= 0 {
            candidates.push((pa as usize, jj));
        }
    }
    (a_ids, b_ids, id_count, candidates)
}

#[inline]
fn previous(v: &[i32], index: i64) -> i64 {
    if index < 0 {
        UNDEF
    } else {
        v.get(index as usize).map_or(UNDEF, |&x| x as i64)
    }
}

/// Reusable buffers for the gap Myers searches.
struct MyersScratch {
    vs: Vec<Vec<i32>>,
    rev: Vec<Run>,
}

impl MyersScratch {
    fn new() -> Self {
        Self { vs: Vec::with_capacity(16), rev: Vec::with_capacity(64) }
    }
}

/// The reference's greedy Myers search on id arrays a, b, appending its runs
/// to `runs`. Exact: furthest-reaching path per diagonal, deletion when a
/// deletion and an insertion reach the same point, no candidate past either
/// text's end, snake over every equal run.
fn myers(a: &[u32], b: &[u32], runs: &mut Vec<Run>, scratch: &mut MyersScratch) -> Option<()> {
    let n = a.len() as i64;
    let m = b.len() as i64;
    if n == 0 && m == 0 {
        return Some(());
    }
    let vs = &mut scratch.vs;
    vs.clear();
    let mut x = -1i64;
    let mut y = -1i64;
    while x + 1 < n && y + 1 < m {
        if a[(x + 1) as usize] != b[(y + 1) as usize] {
            break;
        }
        x += 1;
        y += 1;
    }
    let mut initial = Vec::with_capacity(1);
    initial.push(x as i32);
    vs.push(initial);
    if x == n - 1 && y == m - 1 {
        push_run(runs, KEEP, (x + 1) as usize);
        return Some(());
    }
    let max_edit = a.len() + b.len();
    let mut found: Option<(usize, i64)> = None;
    'search: for d in 1..=max_edit {
        let length = 2 * d + 1;
        let mut v = Vec::with_capacity(length);
        v.resize(length, 0i32);
        let di = d as i64;
        let mut k = -di;
        while k <= di {
            // Short-lived borrows of vs[d-1]; none spans the vs.push below.
            let remove = previous(&vs[d - 1], k - 1 + di - 1);
            let add = previous(&vs[d - 1], k + 1 + di - 1);
            let can_remove = remove != UNDEF && remove + 1 < n;
            let can_add = add != UNDEF && add - k < m;
            let idx = (k + di) as usize;
            if !can_remove && !can_add {
                v[idx] = UNDEF as i32;
                k += 2;
                continue;
            }
            let mut xx = if can_remove && (!can_add || remove + 1 >= add) {
                remove + 1
            } else {
                add
            };
            let mut yy = xx - k;
            while xx + 1 < n && yy + 1 < m && a[(xx + 1) as usize] == b[(yy + 1) as usize] {
                xx += 1;
                yy += 1;
            }
            v[idx] = xx as i32;
            if xx == n - 1 && yy == m - 1 {
                vs.push(v);
                found = Some((d, k));
                break 'search;
            }
            k += 2;
        }
        vs.push(v);
    }
    let (distance, mut k) = found?;
    let index = (k + distance as i64) as usize;
    let mut cx = vs[distance][index] as i64;
    let rev = &mut scratch.rev;
    rev.clear();
    for d in (1..=distance).rev() {
        let prev = &vs[d - 1];
        let di = d as i64;
        let remove = previous(prev, k - 1 + di - 1);
        let add = previous(prev, k + 1 + di - 1);
        let can_remove = remove != UNDEF && remove + 1 < n;
        let can_add = add != UNDEF && add - k < m;
        let (prev_k, is_del) = if can_remove && (!can_add || remove + 1 >= add) {
            (k - 1, true)
        } else if can_add {
            (k + 1, false)
        } else {
            return None;
        };
        let prev_index = (prev_k + di - 1) as usize;
        let x_prev = prev[prev_index] as i64;
        if x_prev == UNDEF {
            return None;
        }
        let snake = if is_del { cx - (x_prev + 1) } else { cx - x_prev };
        if snake < 0 {
            return None;
        }
        if snake > 0 {
            rev.push(Run { kind: KEEP, count: snake as usize });
        }
        rev.push(Run { kind: if is_del { DEL } else { INS }, count: 1 });
        cx = x_prev;
        k = prev_k;
    }
    if cx + 1 > 0 {
        rev.push(Run { kind: KEEP, count: (cx + 1) as usize });
    }
    for run in rev.iter().rev() {
        push_run(runs, run.kind, run.count);
    }
    Some(())
}

/// LIS over the candidates (strictly increasing on the A positions).
fn lis(candidates: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let u = candidates.len();
    if u == 0 {
        return Vec::new();
    }
    let mut tails: Vec<usize> = Vec::with_capacity(u);
    let mut prev: Vec<i32> = vec![-1; u];
    for t in 0..u {
        let value = candidates[t].0;
        let mut lo = 0usize;
        let mut hi = tails.len();
        while lo < hi {
            let mid = (lo + hi) >> 1;
            if candidates[tails[mid]].0 < value {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > 0 {
            prev[t] = tails[lo - 1] as i32;
        }
        if lo == tails.len() {
            tails.push(t);
        } else {
            tails[lo] = t;
        }
    }
    let mut anchors: Vec<(usize, usize)> = Vec::with_capacity(tails.len());
    let mut cur = *tails.last().unwrap() as i32;
    while cur != -1 {
        anchors.push(candidates[cur as usize]);
        cur = prev[cur as usize];
    }
    anchors.reverse();
    anchors
}

/// Upper median of at most 6 drift samples (tiny insertion sort).
fn upper_median(values: &mut [i64; 6], len: usize) -> i64 {
    for i in 1..len {
        let v = values[i];
        let mut j = i;
        while j > 0 && values[j - 1] > v {
            values[j] = values[j - 1];
            j -= 1;
        }
        values[j] = v;
    }
    values[len >> 1]
}

/// The middle's runs: anchored gaps, each searched with the exact Myers rule.
fn middle(
    a: &[u32],
    b: &[u32],
    id_count: usize,
    candidates: &[(usize, usize)],
    runs: &mut Vec<Run>,
    scratch: &mut MyersScratch,
) -> Option<()> {
    let anchors = lis(candidates);
    // Crossing filter (stamp array; same drop decisions as the reference's
    // nested loops): drop an anchor when some line before it in one text
    // appears after it in the other, inside the gap its neighbours bound.
    let mut stamps = vec![0u32; id_count];
    let mut kept: Vec<(usize, usize)> = Vec::with_capacity(anchors.len());
    for at in 0..anchors.len() {
        let (i, j) = anchors[at];
        let (pi, pj) = if at == 0 { (0usize, 0usize) } else { (anchors[at - 1].0 + 1, anchors[at - 1].1 + 1) };
        let (ni, nj) = if at + 1 == anchors.len() { (a.len(), b.len()) } else { anchors[at + 1] };
        let stamp = (at * 2 + 1) as u32;
        for &id in &b[j + 1..nj] {
            stamps[id as usize] = stamp;
        }
        let mut drop = false;
        for &id in &a[pi..i] {
            if stamps[id as usize] == stamp {
                drop = true;
                break;
            }
        }
        if !drop {
            let stamp2 = stamp + 1;
            for &id in &b[pj..j] {
                stamps[id as usize] = stamp2;
            }
            for &id in &a[i + 1..ni] {
                if stamps[id as usize] == stamp2 {
                    drop = true;
                    break;
                }
            }
        }
        if !drop {
            kept.push((i, j));
        }
    }
    // Drift-outlier filter: drop an anchor whose drift deviates from the
    // median drift sampled at +-20, +-40, +-60 neighbouring anchors by > 12.
    let mut a_start = 0usize;
    let mut b_start = 0usize;
    for at in 0..kept.len() {
        let (i, j) = kept[at];
        let mut samples = [0i64; 6];
        let mut len = 0usize;
        for off in [-60i64, -40, -20, 20, 40, 60] {
            let k = at as i64 + off;
            if k >= 0 && (k as usize) < kept.len() {
                let (ki, kj) = kept[k as usize];
                samples[len] = kj as i64 - ki as i64;
                len += 1;
            }
        }
        if len >= 2 {
            let median = upper_median(&mut samples, len);
            if ((j as i64 - i as i64) - median).abs() > 12 {
                continue;
            }
        }
        if i != a_start || j != b_start {
            myers(&a[a_start..i], &b[b_start..j], runs, scratch)?;
        }
        push_run(runs, KEEP, 1);
        a_start = i + 1;
        b_start = j + 1;
    }
    if a_start != a.len() || b_start != b.len() {
        myers(&a[a_start..], &b[b_start..], runs, scratch)?;
    }
    Some(())
}

fn bytes_out(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(bytes);
}

fn number_out(out: &mut Vec<u8>, mut number: usize) {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (number % 10) as u8;
        number /= 10;
        if number == 0 {
            break;
        }
    }
    bytes_out(out, &digits[at..]);
}

fn line_out(out: &mut Vec<u8>, op: u8, source: &[u8], lines: &[Line], index: usize) -> Option<()> {
    let line = lines.get(index)?;
    let bytes = source.get(line.start..line.end)?;
    out.push(op);
    if bytes.last() == Some(&b'\n') {
        bytes_out(out, bytes);
    } else {
        // A source line without a trailing newline gets its own "%" line.
        bytes_out(out, bytes);
        bytes_out(out, b"\n%\n");
    }
    Some(())
}

fn compute(old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    let a_lines = split_lines(old);
    let b_lines = split_lines(new);
    let n = a_lines.len();
    let m = b_lines.len();
    if n + m > i32::MAX as usize {
        return None;
    }

    let mut prefix = 0usize;
    while prefix < n && prefix < m && a_lines[prefix].hash == b_lines[prefix].hash {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix < n - prefix
        && suffix < m - prefix
        && a_lines[n - 1 - suffix].hash == b_lines[m - 1 - suffix].hash
    {
        suffix += 1;
    }

    let mut runs: Vec<Run> = Vec::with_capacity(64);
    push_run(&mut runs, KEEP, prefix);
    let mut scratch = MyersScratch::new();
    if prefix < n - suffix || prefix < m - suffix {
        let a_mid = &a_lines[prefix..n - suffix];
        let b_mid = &b_lines[prefix..m - suffix];
        let (a_ids, b_ids, id_count, candidates) = prepare(a_mid, b_mid);
        middle(&a_ids, &b_ids, id_count, &candidates, &mut runs, &mut scratch)?;
    }
    push_run(&mut runs, KEEP, suffix);

    // Verify every kept pair using complete source bytes, including newline.
    // Hash collisions can therefore never produce an incorrect patch.
    let mut o = 0usize;
    let mut p = 0usize;
    for run in &runs {
        match run.kind {
            KEEP => {
                let oe = o + run.count;
                let pe = p + run.count;
                let aa = a_lines.get(o..oe)?;
                let bb = b_lines.get(p..pe)?;
                for (a, b) in aa.iter().zip(bb.iter()) {
                    if old.get(a.start..a.end)? != new.get(b.start..b.end)? {
                        return None;
                    }
                }
                o = oe;
                p = pe;
            }
            DEL => {
                o += run.count;
                if o > n {
                    return None;
                }
            }
            INS => {
                p += run.count;
                if p > m {
                    return None;
                }
            }
            _ => return None,
        }
    }
    if o != n || p != m {
        return None;
    }

    let mut changes: Vec<Change> = Vec::with_capacity(runs.len());
    o = 0;
    p = 0;
    let mut deleted = 0usize;
    let mut inserted = 0usize;
    for run in &runs {
        if run.kind == KEEP {
            o += run.count;
            p += run.count;
            continue;
        }
        let merge = match changes.last() {
            Some(c) => c.o + c.dels == o && c.p + c.ins == p,
            None => false,
        };
        if !merge {
            changes.push(Change { o, p, dels: 0, ins: 0 });
        }
        let c = changes.last_mut()?;
        match run.kind {
            DEL => {
                c.dels += run.count;
                o += run.count;
                deleted += run.count;
            }
            INS => {
                c.ins += run.count;
                p += run.count;
                inserted += run.count;
            }
            _ => return None,
        }
    }

    let mut hunks: Vec<(usize, usize)> = Vec::with_capacity(changes.len());
    for i in 0..changes.len() {
        let merge = if let Some(&(_, end)) = hunks.last() {
            let previous = &changes[end - 1];
            changes[i].o - (previous.o + previous.dels) <= 6
        } else {
            false
        };
        if merge {
            hunks.last_mut()?.1 = i + 1;
        } else {
            hunks.push((i, i + 1));
        }
    }

    // Output: pre-reserve generously; the patch is ~half the input size.
    let mut out: Vec<u8> = Vec::new();
    out.try_reserve_exact((old.len() + new.len()) / 2 + 1024).ok();
    bytes_out(&mut out, b"makefun-diff/1 old=");
    number_out(&mut out, n);
    bytes_out(&mut out, b" new=");
    number_out(&mut out, m);
    bytes_out(&mut out, b" hunks=");
    number_out(&mut out, hunks.len());
    bytes_out(&mut out, b" deleted=");
    number_out(&mut out, deleted);
    bytes_out(&mut out, b" inserted=");
    number_out(&mut out, inserted);
    bytes_out(&mut out, b"\n");

    for &(start, end) in &hunks {
        let h = &changes[start..end];
        let first = h.first()?;
        let last = h.last()?;
        let old_start = first.o.saturating_sub(3);
        let new_start = first.p - (first.o - old_start);
        let last_old_end = last.o + last.dels;
        let after = 3usize.min(n - last_old_end);
        let old_end = last_old_end + after;
        let new_end = last.p + last.ins + after;

        bytes_out(&mut out, b"@ ");
        number_out(&mut out, old_start + 1);
        bytes_out(&mut out, b" ");
        number_out(&mut out, old_end - old_start);
        bytes_out(&mut out, b" ");
        number_out(&mut out, new_start + 1);
        bytes_out(&mut out, b" ");
        number_out(&mut out, new_end - new_start);
        bytes_out(&mut out, b"\n");

        let mut at = old_start;
        for c in h {
            for index in at..c.o {
                line_out(&mut out, b'=', old, &a_lines, index)?;
            }
            for index in c.o..c.o + c.dels {
                line_out(&mut out, b'-', old, &a_lines, index)?;
            }
            for index in c.p..c.p + c.ins {
                line_out(&mut out, b'+', new, &b_lines, index)?;
            }
            at = c.o + c.dels;
        }
        for index in at..old_end {
            line_out(&mut out, b'=', old, &a_lines, index)?;
        }
    }
    Some(out)
}

/// A reusable input arena: the host writes both texts here once per case.
/// Without it, every case leaks ~6 MB of input buffers and wasm linear
/// memory grows (and faults pages in) again and again. The host calls
/// `reset()` at the start of each case, after the previous case's output
/// has been read; the solver's own output buffer is a separate Rust heap
/// allocation and is unaffected by the reset.
static mut ARENA_PTR: usize = 0;
static mut ARENA_CAP: usize = 0;
static mut ARENA_BUMP: usize = 0;

/// Rewind the input arena for the next case. See `alloc`.
#[no_mangle]
pub extern "C" fn reset() {
    unsafe {
        ARENA_BUMP = 0;
    }
}

/// Returns writable bytes of at least `size`, usually from the reused arena.
/// Zero-sized requests still receive writable, non-null storage. Allocation
/// failure is reported as a null pointer.
#[no_mangle]
pub extern "C" fn alloc(size: usize) -> *mut u8 {
    let size = size.max(1);
    unsafe {
        if ARENA_PTR != 0 && ARENA_BUMP + size <= ARENA_CAP {
            let ptr = (ARENA_PTR + ARENA_BUMP) as *mut u8;
            ARENA_BUMP += size;
            return ptr;
        }
        if ARENA_PTR == 0 || size > ARENA_CAP {
            // First use, or a case bigger than the arena: (re)allocate a
            // fresh arena big enough for this request. The old arena, if
            // any, is intentionally leaked (the process is short-lived).
            let cap = size.max(ARENA_CAP * 2).max(1 << 20);
            let mut buffer = Vec::<u8>::new();
            if buffer.try_reserve_exact(cap).is_err() {
                return std::ptr::null_mut();
            }
            ARENA_PTR = buffer.as_mut_ptr() as usize;
            ARENA_CAP = cap;
            ARENA_BUMP = 0;
            mem::forget(buffer);
        }
        // The request fits the arena but not at the current bump (the
        // previous case's tail): fall back to a one-off leaked buffer.
        // This only happens if a case is bigger than the arena's free tail.
        let mut buffer = Vec::<u8>::new();
        if buffer.try_reserve_exact(size).is_err() {
            return std::ptr::null_mut();
        }
        let ptr = buffer.as_mut_ptr();
        mem::forget(buffer);
        ptr
    }
}

// On wasm, validate against the current linear-memory boundary before forming
// slices. On other targets, the caller must supply valid readable allocations.
fn valid_range(pointer: *const u8, length: usize) -> bool {
    if length == 0 {
        return true;
    }
    if pointer.is_null() || length > isize::MAX as usize {
        return false;
    }
    let end = match (pointer as usize).checked_add(length) {
        Some(end) => end,
        None => return false,
    };
    #[cfg(target_arch = "wasm32")]
    {
        let memory_bytes = (core::arch::wasm32::memory_size::<0>() as u64) * 65_536;
        if end as u64 > memory_bytes {
            return false;
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = end;
    }
    true
}

/// The host supplies readable input ranges and does not mutate them during
/// this call. All output storage is leaked for the host to read.
#[no_mangle]
pub extern "C" fn solve(
    old_ptr: *const u8,
    old_len: usize,
    new_ptr: *const u8,
    new_len: usize,
) -> u64 {
    if !valid_range(old_ptr, old_len) || !valid_range(new_ptr, new_len) {
        return 0;
    }
    // SAFETY: Nonempty ranges were checked against wasm linear memory above;
    // the interface requires the host to provide readable, stable input bytes.
    // Empty ranges avoid from_raw_parts, which requires a non-null pointer.
    let old = if old_len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(old_ptr, old_len) }
    };
    let new = if new_len == 0 {
        &[]
    } else {
        unsafe { slice::from_raw_parts(new_ptr, new_len) }
    };
    let mut out = match compute(old, new) {
        Some(out) => out,
        None => return 0,
    };
    let length = match u32::try_from(out.len()) {
        Ok(length) => length,
        Err(_) => return 0,
    };
    let pointer = out.as_mut_ptr() as usize;
    if pointer > u32::MAX as usize {
        return 0;
    }
    mem::forget(out);
    ((pointer as u64) << 32) | length as u64
}
