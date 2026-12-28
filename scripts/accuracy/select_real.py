#!/usr/bin/env python3
"""One-off: draws the real-speech clips (seeded) and writes scripts/accuracy/real.json. Re-running
with the same seed gives the same rows. Needs network, ffmpeg and curl. Audio goes to --out, never the repo.
  python3 select_real.py --out DATA_DIR"""
import argparse, json, os, random, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import hf

PLAN = [  # source, clips wanted, min/max seconds, speaker cap
    ("librispeech-dev-clean", 30, 2.5, 20, 1),
    ("librispeech-test-other", 34, 2.5, 20, 2),
    ("vctk", 30, 2.5, 15, 2),
    ("edacc", 20, 2.5, 15, 1),
]


def ok_text(src, row):
    t = row["text"]
    if src == "edacc":
        return len(t.split()) >= 5 and not any(c in t for c in "<>[]") and not t.strip().startswith("(")
    if src == "vctk":
        return str(row.get("text_id", "0")).isdigit() and int(row["text_id"]) > 24
    return True


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--seed", type=int, default=1228)
    a = ap.parse_args()
    out = []
    for src, want, lo, hi, cap in PLAN:
        rng = random.Random(f"{a.seed}-{src}")
        total = hf.get_row(src, 0)[1]  # the first row also tells how many rows there are
        seen_spk, got, tried = {}, 0, set()
        d = os.path.join(a.out, src)
        os.makedirs(d, exist_ok=True)
        while got < want and len(tried) < want * 8:
            i = rng.randrange(total)
            if i in tried:
                continue
            tried.add(i)
            cache = os.path.join(d, f"{src}-{i}.json")  # a rerun reuses rows it has already read
            if os.path.exists(cache):
                row = json.load(open(cache))
            else:
                try:
                    row, _ = hf.get_row(src, i)
                except RuntimeError:
                    continue
                json.dump(row, open(cache, "w"))
            spk = str(row.get("speaker_id") or row.get("speaker") or row.get("id") or i)
            if seen_spk.get(spk, 0) >= cap or not ok_text(src, row):
                continue
            wav = os.path.join(d, f"{src}-{i}.wav")
            if not os.path.exists(wav):
                hf.save_wav(row["audio"][0]["src"], wav)
            dur = hf.duration(wav)
            if not lo <= dur <= hi:
                continue
            seen_spk[spk] = seen_spk.get(spk, 0) + 1
            got += 1
            meta = {k: row[k] for k in ("accent", "l1", "gender", "region") if k in row}
            out.append(dict(id=f"{src}-{i}", category=("libri-clean" if src.endswith("clean") else "libri-other" if src.endswith("other") else "accent-read" if src == "vctk" else "accent-conv"),
                            source=src, row=i, speaker=spk, text=row["text"], dur_s=round(dur, 2), meta=meta, license=hf.SOURCES[src]["license"]))
            print(src, got, "/", want, f"{dur:.1f}s", row["text"][:60], file=sys.stderr)
    json.dump(out, open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "real.json"), "w"), indent=1)


main()
