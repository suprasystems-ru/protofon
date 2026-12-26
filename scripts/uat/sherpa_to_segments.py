#!/usr/bin/env python3
import argparse, json, re, sys
from pathlib import Path

def main():
    ap=argparse.ArgumentParser()
    ap.add_argument('--in',dest='inp',required=True)
    ap.add_argument('--out',required=True)
    a=ap.parse_args()
    segs=[]
    raw=Path(a.inp).read_bytes()
    text=raw.decode('utf-16', errors='ignore') if b'\x00' in raw[:40] else raw.decode('utf-8', errors='ignore')
    for line in text.splitlines():
        m=re.match(r'\s*([0-9.]+)\s*--\s*([0-9.]+)\s+(speaker_\d+)', line)
        if m:
            segs.append({'start_ms': round(float(m.group(1))*1000), 'end_ms': round(float(m.group(2))*1000), 'speaker': m.group(3)})
    Path(a.out).write_text(json.dumps({'segments':segs}, ensure_ascii=False, indent=2)+'\n', encoding='utf-8')
    print(json.dumps({'segments':len(segs),'out':a.out}))
if __name__=='__main__': main()
