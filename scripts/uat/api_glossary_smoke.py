#!/usr/bin/env python3
import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from api_client import post


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--url", required=True)
    ap.add_argument("--out", default="")
    a = ap.parse_args()
    url = a.url
    report = {"url": url, "steps": []}

    def call(cmd, args=None):
        r = post(url, cmd, args or {})
        report["steps"].append({"cmd": cmd, "ok": r.get("ok"), "error": r.get("error", "")})
        return r

    boot = call("boot")
    root = boot.get("app_root", "")
    assert boot.get("ok"), boot
    report["app_root"] = root

    terms = [
        {"canonical": "Битрикс24", "aliases": ["b3x", "би трикс", "битрикс двадцать четыре"]},
        {"canonical": "PROTOFON", "aliases": ["прото фон"]},
        {"canonical": "GigaAM v4", "aliases": ["гига эм"]},
        {"canonical": "1С", "aliases": ["один эс", "один ц"]},
    ]
    existing = {str(t.get("canonical", "")).lower(): t.get("id", "") for t in call("glossary_list").get("terms", [])}
    for t in terms:
        # Reuse an existing migrated term (e.g. GigaAM) instead of creating a duplicate.
        match = None
        for canon, tid in existing.items():
            if canon == t["canonical"].lower() or (t["canonical"].startswith("GigaAM") and canon == "gigaam"):
                match = tid
                break
        if match:
            args = dict(t)
            args["id"] = match
            call("glossary_update", args)
        else:
            call("glossary_add", t)
    settings = call("glossary_settings", {"threshold": 0.84, "normalize_numbers": True, "ignore_spaces": True, "highlight_replacements": True, "use_espeak": False})
    report["settings_ok"] = settings.get("ok")
    test = call("glossary_test", {"text": "поставили B3x два четыре и прото фон, гига эм, один эс"})
    report["test"] = test
    export = call("glossary_export", {"path": root + "\\glossary_export.json", "format": "json"})
    report["export"] = export
    listing = call("glossary_list")
    report["terms_count"] = len(listing.get("terms", []))

    text = test.get("text", "")
    expected = ["Битрикс24", "PROTOFON", "GigaAM v4", "1С"]
    report["expected_ok"] = {e: (e in text) for e in expected}
    report["replacements"] = [{"from": r.get("from"), "to": r.get("to"), "score": r.get("score")} for r in test.get("replacements", [])]
    ok = all(report["expected_ok"].values()) and len(test.get("replacements", [])) >= 4
    report["ok"] = ok
    if a.out:
        Path(a.out).parent.mkdir(parents=True, exist_ok=True)
        Path(a.out).write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({"ok": ok, "text": text, "terms_count": report["terms_count"], "expected_ok": report["expected_ok"], "replacements": report["replacements"]}, ensure_ascii=False, indent=2))
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
