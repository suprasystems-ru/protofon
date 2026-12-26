#!/usr/bin/env python3
import json
import urllib.request


def post(url: str, cmd: str, args: dict | None = None, timeout: int = 30) -> dict:
    body = json.dumps({"cmd": cmd, "args": args or {}}, ensure_ascii=False).encode("utf-8")
    req = urllib.request.Request(url.rstrip("/") + "/api", data=body, method="POST", headers={"Content-Type": "application/json; charset=utf-8", "Accept": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        raw = resp.read().decode("utf-8")
    return json.loads(raw)
