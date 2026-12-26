#!/usr/bin/env python3
"""Download compact UAT fixtures from mexus/ru-book-mix-10h (CC-BY-4.0).

Uses an HTTP range request and streams the tar (WebDataset) without storing the
full 180 MB shard.  Outputs files into <project>/assets/uat and writes hashes.
"""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import tarfile
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
UAT_DIR = ROOT / "assets" / "uat"
DOC_DIR = ROOT / "docs" / "uat" / "v2v3v4"
MANIFEST_URL = "https://huggingface.co/datasets/mexus/ru-book-mix-10h/resolve/main/manifest.jsonl"
SHARD_URL = "https://huggingface.co/datasets/mexus/ru-book-mix-10h/resolve/main/{shard}"
TARGETS = ["rec_0055", "rec_0460", "rec_0012"]


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_manifest() -> dict[str, dict]:
    local = ROOT / "tmp" / "ru-book-mix-manifest.jsonl"
    if not local.exists():
        local.parent.mkdir(parents=True, exist_ok=True)
        print(f"downloading manifest -> {local}")
        urllib.request.urlretrieve(MANIFEST_URL, local)
    rows = {}
    for line in local.read_text(encoding="utf-8").splitlines():
        if line.strip():
            row = json.loads(line)
            rows[row["file_id"]] = row
    return rows


def ffprobe(path: Path) -> dict | None:
    exe = shutil.which("ffprobe")
    if not exe:
        return None
    try:
        out = subprocess.check_output(
            [exe, "-v", "error", "-show_entries", "format=duration:stream=sample_rate,channels,codec_name", "-of", "json", str(path)],
            stderr=subprocess.DEVNULL,
            text=True,
            timeout=30,
        )
        return json.loads(out)
    except Exception as exc:  # pragma: no cover - diagnostics only
        print(f"ffprobe failed for {path}: {exc}", file=sys.stderr)
        return None


def fetch_shard(shard: str, wanted: set[str]) -> set[str]:
    url = SHARD_URL.format(shard=shard)
    print(f"streaming {url} for {sorted(wanted)}")
    req = urllib.request.Request(url, headers={"User-Agent": "PROTOFON-UAT/1.0"})
    got: set[tuple[str, str]] = set()
    with urllib.request.urlopen(req, timeout=120) as resp:
        with tarfile.open(fileobj=resp, mode="r|") as tf:
            for member in tf:
                base = os.path.basename(member.name)
                stem, ext = os.path.splitext(base)
                if stem in wanted and ext in (".flac", ".rttm", ".json"):
                    src = tf.extractfile(member)
                    if src is None:
                        continue
                    dst = UAT_DIR / f"ru_book_mix_{stem}{ext}"
                    dst.write_bytes(src.read())
                    got.add((stem, ext))
                    print(f"  extracted {dst.name} ({dst.stat().st_size} bytes)")
                if all((fid, ext) in got for fid in wanted for ext in (".flac", ".rttm", ".json")):
                    break
    missing = {fid for fid in wanted if any((fid, ext) not in got for ext in (".flac", ".rttm", ".json"))}
    if missing:
        raise RuntimeError(f"not found in {shard}: {sorted(missing)}")
    return {fid for fid, _ in got}


def main() -> int:
    UAT_DIR.mkdir(parents=True, exist_ok=True)
    DOC_DIR.mkdir(parents=True, exist_ok=True)

    # 1. User's test file.
    src = ROOT / "tmp" / "test16k.wav"
    dst = UAT_DIR / "test_16k.wav"
    if src.exists():
        shutil.copy2(src, dst)
        print(f"copied test file -> {dst}")
    elif not dst.exists():
        print(f"WARNING: {src} not found", file=sys.stderr)

    # 2. Russian multi-speaker fixtures.
    manifest = load_manifest()
    shards: dict[str, set[str]] = {}
    for fid in TARGETS:
        if fid not in manifest:
            raise RuntimeError(f"{fid} not in manifest")
        shards.setdefault(manifest[fid]["shard"], set()).add(fid)
    for shard, wanted in shards.items():
        # Skip files already extracted and non-empty.
        need = {fid for fid in wanted if not all((UAT_DIR / f"ru_book_mix_{fid}{ext}").exists() for ext in (".flac", ".rttm", ".json"))}
        if need:
            fetch_shard(shard, need)
        else:
            print(f"already extracted: {sorted(wanted)}")

    # 3. Validation + hashes.
    rows = []
    for fid in TARGETS:
        meta = manifest[fid]
        flac = UAT_DIR / f"ru_book_mix_{fid}.flac"
        rttm = UAT_DIR / f"ru_book_mix_{fid}.rttm"
        js = UAT_DIR / f"ru_book_mix_{fid}.json"
        if not (flac.exists() and rttm.exists() and js.exists()):
            raise RuntimeError(f"missing files for {fid}")
        probe = ffprobe(flac)
        info = {
            "file_id": fid,
            "shard": meta["shard"],
            "n_speakers": meta["n_speakers"],
            "speakers": meta["speakers"],
            "duration": meta["duration"],
            "flac_sha256": sha256(flac),
            "rttm_sha256": sha256(rttm),
            "rttm_url": SHARD_URL.format(shard=meta["shard"]),
            "ffprobe": probe,
        }
        rows.append(info)
        print(f"{fid}: speakers={meta['n_speakers']} flac_sha256={info['flac_sha256'][:16]}...")
    (UAT_DIR / "fixtures.json").write_text(json.dumps(rows, ensure_ascii=False, indent=2), encoding="utf-8")

    sums = []
    if dst.exists():
        sums.append(f"{sha256(dst)}  test_16k.wav")
    for fid in TARGETS:
        for ext in (".flac", ".rttm", ".json"):
            p = UAT_DIR / f"ru_book_mix_{fid}{ext}"
            sums.append(f"{sha256(p)}  {p.name}")
    (UAT_DIR / "SHA256SUMS.txt").write_text("\n".join(sums) + "\n", encoding="utf-8")

    attribution = """# UAT attribution

## ru-book-mix-10h

- Dataset: https://huggingface.co/datasets/mexus/ru-book-mix-10h
- License: **CC-BY-4.0**
- Used clips: rec_0055 (2 speakers), rec_0460 (4 speakers), rec_0012 (1 speaker, same voice as one rec_0055 speaker)
- Files are used only for local UAT of speaker diarization; they are not part of the PROTOFON distribution.
- Source shards: data/shard-0000.tar, data/shard-0003.tar; manifest.jsonl.
"""
    (DOC_DIR / "ATTRIBUTION.md").write_text(attribution, encoding="utf-8")
    print("wrote", UAT_DIR / "SHA256SUMS.txt")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
