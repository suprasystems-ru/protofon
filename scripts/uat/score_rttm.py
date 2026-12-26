#!/usr/bin/env python3
"""Frame-based DER / speaker-attribution scorer for PROTOFON UAT.

Inputs:
  --rttm FILE       reference NIST RTTM
  --segments FILE   PROTOFON JSON: {"segments":[{start_ms,end_ms,speaker|speaker_name}]}
                    or a plain list of segments; milliseconds are expected.
  --step-ms N       frame step, default 10
  --json-out FILE   optional JSON report
  --markdown-out FILE optional Markdown report

Output: JSON on stdout unless --quiet is given.
"""
from __future__ import annotations

import argparse
import itertools
import json
import math
import sys
from pathlib import Path

DEFAULT_STEP_MS = 10


def parse_rttm(text: str):
    segs = []
    for line in text.splitlines():
        parts = line.split()
        if len(parts) >= 8 and parts[0] == "SPEAKER":
            onset = float(parts[3])
            dur = float(parts[4])
            spk = parts[7]
            if dur > 0:
                segs.append((onset, onset + dur, spk))
    return segs


def parse_hyp(obj):
    segs = obj.get("segments", obj) if isinstance(obj, dict) else obj
    out = []
    for s in segs or []:
        if "start_ms" in s:
            st, en = float(s["start_ms"]), float(s["end_ms"])
        elif "start" in s:
            st, en = float(s["start"]) * 1000.0, float(s["end"]) * 1000.0
        else:
            continue
        spk = s.get("speaker_name") or s.get("speaker") or s.get("speaker_id") or "UNKNOWN"
        if en > st:
            out.append((st / 1000.0, en / 1000.0, str(spk)))
    return out


def sample_frames(ref, hyp, step_ms):
    step = step_ms / 1000.0
    t0 = min([x[0] for x in ref] + [x[0] for x in hyp] + [0.0])
    t1 = max([x[1] for x in ref] + [x[1] for x in hyp] + [t0 + step])
    n = max(1, int(math.ceil((t1 - t0) / step)))
    ref_labels = sorted({s for _, _, s in ref})
    hyp_labels = sorted({s for _, _, s in hyp})
    ref_idx = {s: i for i, s in enumerate(ref_labels)}
    hyp_idx = {s: i for i, s in enumerate(hyp_labels)}
    ref_sets = [set() for _ in range(n)]
    hyp_sets = [set() for _ in range(n)]
    for st, en, spk in ref:
        a = max(0, int(math.floor((st - t0) / step)))
        b = min(n, int(math.ceil((en - t0) / step)))
        for i in range(a, b):
            ref_sets[i].add(spk)
    for st, en, spk in hyp:
        a = max(0, int(math.floor((st - t0) / step)))
        b = min(n, int(math.ceil((en - t0) / step)))
        for i in range(a, b):
            hyp_sets[i].add(spk)
    return t0, step, n, ref_labels, hyp_labels, ref_sets, hyp_sets


def best_mapping(ref_labels, hyp_labels, overlap):
    """Map each hyp label to a distinct ref label (or None) maximizing overlap."""
    h, r = len(hyp_labels), len(ref_labels)
    if h == 0:
        return {}
    if r == 0:
        return {x: None for x in hyp_labels}
    if h <= 6 and r <= 6:
        best = None
        # allow each hyp to match one ref or stay unmatched; iterate injective maps
        target = min(h, r)
        for perm in itertools.permutations(ref_labels, target):
            for chosen in itertools.combinations(range(h), target):
                m = {hyp_labels[i]: None for i in range(h)}
                for idx, i in enumerate(chosen):
                    m[hyp_labels[i]] = perm[idx]
                score = sum(overlap.get((hl, m[hl]), 0.0) for hl in hyp_labels if m[hl] is not None)
                if best is None or score > best[0]:
                    best = (score, m)
        return best[1]
    # greedy fallback for many speakers
    pairs = sorted(((v, hl, rl) for (hl, rl), v in overlap.items()), reverse=True)
    m = {x: None for x in hyp_labels}
    used = set()
    for v, hl, rl in pairs:
        if m.get(hl) is None and rl not in used:
            m[hl] = rl
            used.add(rl)
    return m


def score(ref, hyp, step_ms=DEFAULT_STEP_MS):
    if not ref:
        raise ValueError("empty reference RTTM")
    t0, step, n, ref_labels, hyp_labels, ref_sets, hyp_sets = sample_frames(ref, hyp, step_ms)
    # overlap weights on frames where both have exactly one speaker
    overlap = {}
    for rs, hs in zip(ref_sets, hyp_sets):
        if len(rs) == 1 and len(hs) == 1:
            r = next(iter(rs)); h = next(iter(hs))
            overlap[(h, r)] = overlap.get((h, r), 0.0) + step
    mapping = best_mapping(ref_labels, hyp_labels, overlap)
    miss = fa = confusion = ref_frames = 0
    for rs, hs in zip(ref_sets, hyp_sets):
        if rs:
            ref_frames += 1
        if rs and not hs:
            miss += 1
        elif hs and not rs:
            fa += 1
        elif rs and hs:
            # speaker confusion if no hyp label maps into the reference speaker set
            ok = any(mapping.get(h) in rs for h in hs)
            if not ok:
                confusion += 1
    denom = max(1, ref_frames)
    der = (miss + fa + confusion) / denom
    # segment-level accuracy: dominant reference speaker inside each hyp segment
    ref_frames_in_seg = 0
    correct_frames = 0
    for st, en, hl in hyp:
        counts = {}
        for rst, ren, rl in ref:
            a = max(st, rst); b = min(en, ren)
            if b > a:
                counts[rl] = counts.get(rl, 0.0) + (b - a)
        if not counts:
            continue
        total = sum(counts.values())
        ref_frames_in_seg += total
        mapped = mapping.get(hl)
        if mapped is not None:
            correct_frames += counts.get(mapped, 0.0)
    seg_acc = correct_frames / ref_frames_in_seg if ref_frames_in_seg else 0.0
    return {
        "der": round(der, 6),
        "miss_rate": round(miss / denom, 6),
        "false_alarm_rate": round(fa / denom, 6),
        "confusion_rate": round(confusion / denom, 6),
        "ref_speakers": ref_labels,
        "hyp_speakers": hyp_labels,
        "speaker_count_ref": len(ref_labels),
        "speaker_count_hyp": len(hyp_labels),
        "mapping": mapping,
        "segment_accuracy": round(seg_acc, 6),
        "frame_step_ms": step_ms,
        "frames": n,
        "reference_speech_sec": round(ref_frames * step, 3),
    }


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("--rttm", required=True)
    ap.add_argument("--segments", required=True)
    ap.add_argument("--step-ms", type=int, default=DEFAULT_STEP_MS)
    ap.add_argument("--json-out")
    ap.add_argument("--markdown-out")
    ap.add_argument("--quiet", action="store_true")
    a = ap.parse_args(argv)
    ref = parse_rttm(Path(a.rttm).read_text(encoding="utf-8"))
    obj = json.loads(Path(a.segments).read_text(encoding="utf-8"))
    hyp = parse_hyp(obj)
    res = score(ref, hyp, a.step_ms)
    text = json.dumps(res, ensure_ascii=False, indent=2)
    if a.json_out:
        Path(a.json_out).write_text(text + "\n", encoding="utf-8")
    if a.markdown_out:
        md = [
            "# Speaker UAT score",
            "",
            f"- DER: **{res['der']:.3f}** (miss {res['miss_rate']:.3f}, FA {res['false_alarm_rate']:.3f}, confusion {res['confusion_rate']:.3f})",
            f"- Speakers: ref {res['speaker_count_ref']}, hyp {res['speaker_count_hyp']}",
            f"- Segment accuracy: **{res['segment_accuracy']:.1%}**",
            f"- Mapping: `{json.dumps(res['mapping'], ensure_ascii=False)}`",
            f"- Ref: {res['ref_speakers']}",
            f"- Hyp: {res['hyp_speakers']}",
        ]
        Path(a.markdown_out).write_text("\n".join(md) + "\n", encoding="utf-8")
    if not a.quiet:
        print(text)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
