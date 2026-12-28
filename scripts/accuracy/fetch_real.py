#!/usr/bin/env python3
"""Downloads the real-speech clips named in manifest.json (by dataset row) into DATA_DIR, converted to 16 kHz mono.
Skips clips that are already there. The synthetic, noisy and nothing-said clips come from make_audio.py.
  python3 -I fetch_real.py --data DATA_DIR"""
import argparse, json, os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import hf

ap = argparse.ArgumentParser(); ap.add_argument("--data", required=True); a = ap.parse_args()
man = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "manifest.json")))
for m in man:
    if m["kind"] != "real":
        continue
    out = os.path.join(a.data, m["wav"])
    if os.path.exists(out):
        continue
    os.makedirs(os.path.dirname(out), exist_ok=True)
    row, _ = hf.get_row(m["source"], m["row"])
    assert row["text"] == m["text"], f"{m['id']}: the dataset changed"
    hf.save_wav(row["audio"][0]["src"], out)
    print("fetched", m["id"], file=sys.stderr)
