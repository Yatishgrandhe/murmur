"""Small helpers to read single rows (text + audio) from the Hugging Face dataset viewer, no account needed."""
import json, subprocess, time, urllib.parse, urllib.request

API = "https://datasets-server.huggingface.co/rows"

# where each real-speech source comes from and under what license (checked against the dataset cards on 2026-12-28)
SOURCES = {
    "librispeech-dev-clean": dict(dataset="openslr/librispeech_asr", config="clean", split="validation", license="CC BY 4.0", attribution="LibriSpeech (Panayotov et al., 2015), OpenSLR 12, read audiobooks from LibriVox"),
    "librispeech-test-other": dict(dataset="openslr/librispeech_asr", config="other", split="test", license="CC BY 4.0", attribution="LibriSpeech (Panayotov et al., 2015), OpenSLR 12, read audiobooks from LibriVox"),
    "vctk": dict(dataset="sanchit-gandhi/vctk", config="default", split="train", license="CC BY 4.0", attribution="CSTR VCTK Corpus 0.92 (Yamagishi, Veaux, MacDonald, 2019), University of Edinburgh; mirror of CSTR-Edinburgh/vctk"),
    "edacc": dict(dataset="edinburghcstr/edacc", config="default", split="test", license="CC BY-SA 4.0", attribution="EdAcc, the Edinburgh International Accents of English Corpus (Sanabria et al., 2023)"),
}


def get_row(src, row, tries=6):
    s = SOURCES[src]
    q = urllib.parse.urlencode(dict(dataset=s["dataset"], config=s["config"], split=s["split"], offset=row, length=1))
    for i in range(tries):
        time.sleep(1.0)
        try:
            with urllib.request.urlopen(f"{API}?{q}", timeout=60) as r:
                j = json.load(r)
            return j["rows"][0]["row"], j.get("num_rows_total")
        except Exception:
            time.sleep(10 * (i + 1))  # the viewer answers 429 when asked too fast
    raise RuntimeError(f"could not read {src} row {row}")


def save_wav(url, out):
    """Downloads the clip and converts it to 16 kHz mono 16-bit, what the app's recorder hands the speech engine."""
    raw = out + ".dl"
    subprocess.run(["curl", "-sfL", "--retry", "3", "-o", raw, url], check=True)
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", raw, "-ar", "16000", "-ac", "1", "-sample_fmt", "s16", "-f", "wav", out], check=True)
    import os
    os.remove(raw)


def duration(path):
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path], capture_output=True, text=True, check=True)
    return float(r.stdout.strip())
