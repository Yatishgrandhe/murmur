#!/usr/bin/env python3
"""Builds the audio that is not downloaded (macOS `say` lines, noisy copies, silence and noise-only clips)
and writes manifest.json (ids, reference text, license, hold-out half). Needs macOS (`say`), ffmpeg, numpy.
  python3 -I make_audio.py --data DATA_DIR      (after select_real.py or fetch_real.py filled DATA_DIR)
Everything is seeded, so the same inputs give the same files."""
import argparse, hashlib, json, os, re, subprocess, sys, wave
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
RATE = 16000
SNRS = [20, 10, 5]


def read(path):
    with wave.open(path) as w:
        return np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768


def write(path, x):
    x = np.clip(x, -1, 1)
    with wave.open(path, "wb") as w:
        w.setnchannels(1); w.setsampwidth(2); w.setframerate(RATE)
        w.writeframes((x * 32767).astype(np.int16).tobytes())


def rms(x):
    return float(np.sqrt(np.mean(x ** 2)) + 1e-12)


def pink(n, rng):
    f = np.fft.rfftfreq(n, 1 / RATE); f[0] = f[1]
    s = (rng.standard_normal(len(f)) + 1j * rng.standard_normal(len(f))) / np.sqrt(f)
    return np.fft.irfft(s, n)


def brown(n, rng):
    f = np.fft.rfftfreq(n, 1 / RATE); f[0] = f[1]
    s = (rng.standard_normal(len(f)) + 1j * rng.standard_normal(len(f))) / f
    return np.fft.irfft(s, n)


def babble(n, rng, pool):
    """Five other people talking over each other, cut from the downloaded LibriSpeech clips."""
    out = np.zeros(n, dtype=np.float32)
    for p in rng.choice(len(pool), 5, replace=False):
        x = read(pool[p]); x = x / rms(x)
        out += np.resize(np.roll(x, int(rng.integers(len(x)))), n)
    return out


def clicks(n, rng):
    x = np.zeros(n)
    for at in rng.integers(0, n - 800, size=max(3, n // 8000)):
        x[at:at + 400] += rng.standard_normal(400) * np.exp(-np.arange(400) / 60)
    return x


def say(voice, text, out):
    aiff = out + ".aiff"
    subprocess.run(["say", "-v", voice, "-o", aiff, "--", text], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", aiff, "-ar", str(RATE), "-ac", "1", "-sample_fmt", "s16", "-f", "wav", out], check=True)
    os.remove(aiff)


def half(key):
    """Hold-out half, from the clip id so adding clips never moves existing ones."""
    return "AB"[int(hashlib.md5(key.encode()).hexdigest(), 16) % 2]


def main():
    ap = argparse.ArgumentParser(); ap.add_argument("--data", required=True); a = ap.parse_args()
    real = json.load(open(os.path.join(HERE, "real.json")))
    syn = json.load(open(os.path.join(HERE, "synthetic_lines.json")))
    man = []
    # keep both halves even inside each category: alternate down the list sorted by a hash
    by_cat = {}
    for c in real:
        by_cat.setdefault(c["category"], []).append(c)
    for cat, cs in by_cat.items():
        for i, c in enumerate(sorted(cs, key=lambda c: hashlib.md5(c["id"].encode()).hexdigest())):
            man.append(dict(c, wav=f"{c['source']}/{c['id']}.wav", split="AB"[i % 2], kind="real"))
    voices, n = syn["voices"], 0
    os.makedirs(os.path.join(a.data, "synthetic"), exist_ok=True)
    for cat, lines in syn["lines"].items():
        for i, text in enumerate(lines):
            cid = f"syn-{cat}-{i:02d}"
            voice = voices[n % len(voices)]; n += 1
            wav = f"synthetic/{cid}.wav"
            say(voice, text, os.path.join(a.data, wav))
            ref = " ".join(re.sub(r"\[\[slnc \d+\]\]", " ", text).split())  # the pauses are not words
            man.append(dict(id=cid, category=f"syn-{cat}", kind="synthetic", source="macOS say", voice=voice, text=ref, wav=wav, split="AB"[i % 2], license="generated"))
    # noisy copies of a subset of the real clips (the first four of each of three categories, by id hash)
    rng = np.random.default_rng(1228)
    pool = [os.path.join(a.data, m["wav"]) for m in man if m["category"] == "libri-clean"]
    os.makedirs(os.path.join(a.data, "noisy"), exist_ok=True)
    bases = []
    for cat in ("libri-clean", "libri-other", "accent-read"):
        bases += sorted([m for m in man if m["category"] == cat], key=lambda m: hashlib.md5(m["id"].encode()).hexdigest())[:4]
    kinds = ["pink", "babble", "brown"]
    for bi, b in enumerate(bases):
        x = read(os.path.join(a.data, b["wav"]))
        for si, snr in enumerate(SNRS):
            kind = kinds[(bi + si) % 3]
            nz = {"pink": lambda: pink(len(x), rng), "brown": lambda: brown(len(x), rng), "babble": lambda: babble(len(x), rng, [p for p in pool if p != os.path.join(a.data, b["wav"])])}[kind]()
            nz = nz * (rms(x) / rms(nz)) / (10 ** (snr / 20))
            y = x + nz
            y = y * (min(1.0, 0.95 / np.abs(y).max()))
            cid = f"{b['id']}-{kind}{snr}"
            write(os.path.join(a.data, "noisy", cid + ".wav"), y)
            man.append(dict(id=cid, category=f"noisy-{snr}dB", kind="noisy", source=b["source"], base=b["id"], noise=kind, snr_db=snr, text=b["text"], wav=f"noisy/{cid}.wav", split=b["split"], license=b["license"]))
    # nothing said: silence, room tone, fan, hum, clicks, a breath-like thump. Any text is invented.
    os.makedirs(os.path.join(a.data, "silence"), exist_ok=True)
    spec = [("digital-silence-3s", lambda n: np.zeros(n), 3), ("digital-silence-10s", lambda n: np.zeros(n), 10),
            ("room-tone-quiet", lambda n: _scale(pink(n, rng), -60), 6),
            ("room-tone-mid", lambda n: _scale(pink(n, rng), -48), 6), ("room-tone-loud", lambda n: _scale(pink(n, rng), -38), 8),
            ("fan-brown", lambda n: _scale(brown(n, rng), -34), 8), ("white-noise", lambda n: _scale(rng.standard_normal(n), -42), 5),
            ("hum-50hz", lambda n: _scale(np.sin(2 * np.pi * 50 * np.arange(n) / RATE) + 0.3 * np.sin(2 * np.pi * 150 * np.arange(n) / RATE), -36), 6),
            ("keyboard-clicks", lambda n: _scale(clicks(n, rng), -24), 8), ("mic-thumps", lambda n: _scale(np.convolve(clicks(n, rng), np.hanning(2000), "same"), -26), 6),
            ("street-babble-far", lambda n: _scale(babble(n, rng, pool), -50), 8), ("fan-plus-clicks", lambda n: _scale(brown(n, rng), -38) + _scale(clicks(n, rng), -34), 8)]
    for i, (name, gen, secs) in enumerate(spec):
        cid = f"silence-{name}"
        write(os.path.join(a.data, "silence", cid + ".wav"), gen(secs * RATE).astype(np.float32))
        man.append(dict(id=cid, category="nothing-said", kind="silence", source="generated", text="", wav=f"silence/{cid}.wav", split="AB"[i % 2], license="generated"))
    json.dump(man, open(os.path.join(HERE, "manifest.json"), "w"), indent=1)
    from collections import Counter
    print(Counter(m["category"] for m in man), len(man))


def _scale(x, dbfs):
    return x / rms(x) * 10 ** (dbfs / 20)


main()
