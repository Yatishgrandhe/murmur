#!/usr/bin/env python3
"""Scores the engine's output against the manifest: word error rate per group with bootstrap 95%
intervals, paired differences against a baseline, invented text on nothing-said clips and latency.
  python3 -I score.py --manifest manifest.json --results RESULTS_DIR [--baseline MODEL/CFG] [--split all|A|B]
RESULTS_DIR holds raw output of the eval test, one file per model and round: `<model>__r<k>.txt`
(lines starting with `EVAL {json}`). Intervals resample whole clips (10,000 times, seeded); a paired
difference uses the same resamples for both settings, so it is much tighter than two separate intervals."""
import argparse, collections, glob, json, os, re, sys
import numpy as np
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from normalize import normalize, errors

REAL = ["libri-clean", "libri-other", "accent-read", "accent-conv"]
SYN = ["syn-names", "syn-code", "syn-numbers", "syn-commands", "syn-short", "syn-pauses"]
NOISY = ["noisy-20dB", "noisy-10dB", "noisy-5dB"]
GROUPS = {"real (all)": REAL, **{c: [c] for c in REAL}, "noisy (all)": NOISY, **{c: [c] for c in NOISY}, "synthetic (all)": SYN, **{c: [c] for c in SYN}}
B = 10000


def load(results_dir):
    """-> {key: {clip id: {"hyp": str, "ms": [..]}}} and {key: set of rounds}"""
    res = collections.defaultdict(dict)
    for f in sorted(glob.glob(os.path.join(results_dir, "*__r*.txt"))):
        model = os.path.basename(f).split("__")[0]
        for line in open(f, errors="replace"):
            if not line.startswith("EVAL "):
                continue
            j = json.loads(line[5:])
            key = f"{model}/{j.get('cfg') or 'default'}"
            cid = os.path.basename(j["wav"])[:-4]
            r = res[key].setdefault(cid, {"hyp": j["hyp"], "ms": [], "hyps": set()})
            r["ms"] += j.get("ms_all") or [j["ms"]]
            r["hyps"].add(j["hyp"])
    return res


def per_clip(man, res):
    """key -> {id: (errors, ref words, hyp words)} (empty reference: every hyp word is an error)"""
    out = {}
    for key, clips in res.items():
        d = {}
        for m in man:
            r = clips.get(m["id"])
            if r is None:
                continue
            ref, hyp = normalize(m["text"]), normalize(r["hyp"])
            d[m["id"]] = (errors(ref, hyp), len(ref), len(hyp))
        out[key] = d
    return out


class Boot:
    def __init__(self, seed=1228):
        self.rng = np.random.default_rng(seed)
        self.cache = {}

    def idx(self, ids):
        k = tuple(ids)
        if k not in self.cache:
            self.cache[k] = self.rng.integers(0, len(ids), size=(B, len(ids)))
        return self.cache[k]

    def wer(self, pc, ids):
        e = np.array([pc[i][0] for i in ids], float); n = np.array([pc[i][1] for i in ids], float)
        ix = self.idx(ids)
        samples = e[ix].sum(1) / np.maximum(n[ix].sum(1), 1)
        return e.sum() / max(n.sum(), 1), np.percentile(samples, [2.5, 97.5]), samples

    def diff(self, pa, pb, ids):
        """WER(a) - WER(b) with the same resamples; negative = a is better"""
        ea = np.array([pa[i][0] for i in ids], float); eb = np.array([pb[i][0] for i in ids], float); n = np.array([pa[i][1] for i in ids], float)
        ix = self.idx(ids)
        s = (ea[ix].sum(1) - eb[ix].sum(1)) / np.maximum(n[ix].sum(1), 1)
        return (ea.sum() - eb.sum()) / max(n.sum(), 1), np.percentile(s, [2.5, 97.5])


def ids_for(man, cats, split):
    return [m["id"] for m in man if m["category"] in cats and (split == "all" or m["split"] == split)]


def pct(x):
    return f"{100 * x:.1f}"


def table_wer(man, pcs, boot, keys, split, groups):
    print(f"| setting | " + " | ".join(f"{g} (n={len(ids_for(man, GROUPS[g], split))})" for g in groups) + " |")
    print("|---|" + "---|" * len(groups))
    for k in keys:
        cells = []
        for g in groups:
            ids = [i for i in ids_for(man, GROUPS[g], split) if i in pcs[k]]
            if not ids:
                cells.append("-"); continue
            w, (lo, hi), _ = boot.wer(pcs[k], ids)
            cells.append(f"{pct(w)} ({pct(lo)}-{pct(hi)})")
        print(f"| {k} | " + " | ".join(cells) + " |")


def table_diff(man, pcs, boot, keys, base, split, groups):
    print(f"Difference in WER points against {base} (negative = better); `*` = interval excludes zero.\n")
    print("| setting | " + " | ".join(groups) + " |")
    print("|---|" + "---|" * len(groups))
    for k in keys:
        if k == base:
            continue
        cells = []
        for g in groups:
            ids = [i for i in ids_for(man, GROUPS[g], split) if i in pcs[k] and i in pcs[base]]
            if not ids:
                cells.append("-"); continue
            d, (lo, hi) = boot.diff(pcs[k], pcs[base], ids)
            cells.append(f"{100 * d:+.2f} ({100 * lo:+.2f} to {100 * hi:+.2f}){'*' if lo > 0 or hi < 0 else ''}")
        print(f"| {k} | " + " | ".join(cells) + " |")


def table_silence(man, pcs, keys, split):
    ids = ids_for(man, ["nothing-said"], split)
    print("| setting | clips with invented text | words invented |\n|---|---|---|")
    for k in keys:
        got = [i for i in ids if i in pcs[k]]
        print(f"| {k} | {sum(pcs[k][i][2] > 0 for i in got)} of {len(got)} | {sum(pcs[k][i][2] for i in got)} |")


def table_latency(man, res, keys):
    dur = {m["id"]: m.get("dur_s") for m in man}
    print("| setting | median ms | p95 ms | passes timed | median ms, clips under 8 s |\n|---|---|---|---|---|")
    for k in keys:
        allms, short = [], []
        for cid, r in res[k].items():
            m = next((m for m in man if m["id"] == cid), None)
            if m is None or m["category"] == "nothing-said":
                continue  # the trim returns at once when nothing is said
            allms += r["ms"]
            if (dur.get(cid) or 99) < 8:
                short += r["ms"]
        if allms:
            print(f"| {k} | {np.median(allms):.0f} | {np.percentile(allms, 95):.0f} | {len(allms)} | {np.median(short) if short else float('nan'):.0f} |")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--manifest", required=True); ap.add_argument("--results", required=True)
    ap.add_argument("--baseline", default="small.en-q5_1/default"); ap.add_argument("--split", default="all", choices=["all", "A", "B"])
    ap.add_argument("--keys", default="", help="regex: only settings whose name matches")
    ap.add_argument("--section", default="all", choices=["all", "wer", "diff", "silence", "latency", "stability"])
    a = ap.parse_args()
    man = json.load(open(a.manifest)); res = load(a.results)
    keys = [k for k in sorted(res) if re.search(a.keys, k)]
    if a.baseline in keys:
        keys.remove(a.baseline); keys.insert(0, a.baseline)
    pcs = per_clip(man, res); boot = Boot()
    sect = lambda s: a.section in ("all", s)
    if sect("wer"):
        print(f"### Word error rate %, 95% interval (split: {a.split})\n"); table_wer(man, pcs, boot, keys, a.split, list(GROUPS)); print()
    if sect("diff"):
        print(f"### Paired difference (split: {a.split})\n"); table_diff(man, pcs, boot, keys, a.baseline, a.split, list(GROUPS)); print()
    if sect("silence"):
        print(f"### Invented text on nothing-said clips (split: {a.split})\n"); table_silence(man, pcs, keys, a.split); print()
    if sect("latency"):
        print("### Time from end of speech to text\n"); table_latency(man, res, keys); print()
    if sect("stability"):
        # sampling is deterministic here (greedy, or beam); a different text on a repeat pass is worth knowing
        unstable = {k: sum(len(r["hyps"]) > 1 for r in res[k].values()) for k in keys}
        print("Clips whose text changed between rounds: " + ", ".join(f"{k}: {v}" for k, v in unstable.items()))


main()
