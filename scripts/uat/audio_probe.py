#!/usr/bin/env python3
import argparse
import json
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from api_client import post


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", required=True)
    a = ap.parse_args()
    url = a.url
    out = {}
    boot = post(url, "boot")
    out["config"] = {k: boot.get("config", {}).get(k) for k in ("audio_source", "input_device", "stt_model_path")}
    r = post(url, "stt_load", {}, timeout=240)
    out["stt_load"] = r
    if not r.get("ok"):
        print(json.dumps(out, ensure_ascii=False, indent=2)); return 1
    for source in ("mic", "loopback"):
        out[source] = {}
        out[source]["save"] = post(url, "save_config", {"audio_source": source})
        out[source]["start"] = post(url, "start")
        time.sleep(0.8)
        out[source]["state1"] = {k: post(url, "state").get(k) for k in ("phase", "rms", "buffer_ms", "error")}
        time.sleep(2.0)
        out[source]["state2"] = {k: post(url, "state").get(k) for k in ("phase", "rms", "buffer_ms", "error")}
        out[source]["stop"] = post(url, "stop", {"name": "audio-probe-" + source})
        time.sleep(0.3)
    print(json.dumps(out, ensure_ascii=False, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
