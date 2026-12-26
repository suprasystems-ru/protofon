#!/usr/bin/env python3
"""Live loopback UAT for v2: record a Russian TTS phrase, then inspect Raw/Refined."""
import argparse
import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

try:
    import winsound
except Exception:
    winsound = None

sys.path.insert(0, str(Path(__file__).resolve().parent))
from api_client import post


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", required=True)
    ap.add_argument("--audio", default="assets/uat/glossary_phrase.wav")
    ap.add_argument("--source", default="loopback")
    ap.add_argument("--out", default="docs/uat/v2v3v4/v2/live_uat.json")
    a = ap.parse_args()
    report = {"url": a.url, "audio": a.audio}
    boot = post(a.url, "boot")
    report["app_root"] = boot.get("app_root")
    cfg = boot.get("config", {})
    report["stt_model_path"] = cfg.get("stt_model_path")

    post(a.url, "clear")
    r = post(a.url, "save_config", {"audio_source": a.source})
    report["save_config"] = r
    if not r.get("ok"):
        print(json.dumps(report, ensure_ascii=False, indent=2)); return 1

    r = post(a.url, "stt_load", {}, timeout=240)
    report["stt_load"] = r
    if not r.get("ok"):
        print(json.dumps(report, ensure_ascii=False, indent=2)); return 1

    ffplay = shutil.which("ffplay")
    if not ffplay:
        report["error"] = "ffplay not found"
        print(json.dumps(report, ensure_ascii=False, indent=2)); return 1
    start = post(a.url, "start")
    report["start"] = start
    if not start.get("ok"):
        print(json.dumps(report, ensure_ascii=False, indent=2)); return 1
    time.sleep(1.0)
    s1 = post(a.url, "state")
    report["state_recording_start"] = {k: s1.get(k) for k in ("phase", "buffer_ms", "rms", "elapsed_ms", "error")}
    if winsound is not None and a.audio.lower().endswith(".wav"):
        winsound.PlaySound(a.audio, winsound.SND_FILENAME)
    else:
        p = subprocess.Popen([ffplay, "-nodisp", "-autoexit", "-loglevel", "error", a.audio], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            p.wait(timeout=20)
        except subprocess.TimeoutExpired:
            p.kill()
    time.sleep(1.0)
    s2 = post(a.url, "state")
    report["state_recording_end"] = {k: s2.get(k) for k in ("phase", "buffer_ms", "rms", "elapsed_ms", "error")}
    time.sleep(2.0)
    stop = post(a.url, "stop", {"name": "uat-v2-live"}, timeout=240)
    report["stop"] = stop
    time.sleep(1.0)
    state = post(a.url, "state")
    report["phase"] = state.get("phase")
    segs = state.get("segments", [])
    report["segments"] = [{"start_ms": s.get("start_ms"), "raw": s.get("raw"), "refined": s.get("refined"), "replacements": s.get("replacements", [])} for s in segs]
    report["raw_text"] = "\n".join(s.get("raw", "") for s in segs)
    report["refined_text"] = "\n".join(s.get("refined", "") for s in segs)
    expected = ["Битрикс24", "PROTOFON", "GigaAM v4", "1С"]
    report["expected_in_refined"] = {e: (e in report["refined_text"]) for e in expected}
    report["raw_has_b3x"] = "B3x" in report["raw_text"] or "б3" in report["raw_text"].lower()
    report["replacement_count"] = sum(len(s.get("replacements", [])) for s in segs)
    report["ok"] = bool(segs) and all(report["expected_in_refined"].values()) and report["replacement_count"] > 0
    Path(a.out).parent.mkdir(parents=True, exist_ok=True)
    Path(a.out).write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"ok": report["ok"], "phase": report["phase"], "segments": len(segs), "raw": report["raw_text"], "refined": report["refined_text"], "replacement_count": report["replacement_count"], "expected": report["expected_in_refined"]}, ensure_ascii=False, indent=2))
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
