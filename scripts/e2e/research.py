#!/usr/bin/env python3
"""Prompt Mode research, end to end, in the real app with fake `claude` / `codex` programs.

    scripts/e2e/research.py [--binary PATH] [--only NAME[,NAME]] [--list] [--real claude|codex]

Each scenario starts the app once with its own HOME, recorded speech from `say` in place of the
microphone (MURMUR_SELFTEST), and a script (MURMUR_SELFTEST_STEPS) that presses the pill's buttons by
dispatching real pointerdown events in the overlay web view. fake-cli.sh stands in for the AI
(failing, hanging, slow, noisy). Nothing is pasted, and the real home, microphone, clipboard and
network are never used. `--real` runs a few scenarios with the signed-in CLI instead (sign-in is
linked from the real home, read only); it costs a few real requests.
"""

import argparse
import atexit
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FAKE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fake-cli.sh")
PLAIN = "Add a dark mode toggle to the settings screen of my dashboard and keep the choice between launches."
ASKED = "Okay, the Windows transcription is still slow after the c make change. Research this first. Check how whisper handles compiler flags, then fix the build."
LEFTOVER = "sleep 31337"   # what the fake search's child process looks like
PRESS = "press;wait:listening;click:#research;sleep:100;release"   # the tap that turns Research on and goes hands-free
APP_MB = 600   # the app alone peaks near 450 MB with its speech model; a flood without the cap reached 2-10 GB

# ── what one run produced ──

class Run:
    def __init__(self, events, home, fake_dir, peak_mb, exit_code):
        self.ev, self.home, self.fake_dir, self.peak_mb, self.exit_code = events, home, fake_dir, peak_mb, exit_code

    def of(self, kind, **match):
        return [e for e in self.ev if e["kind"] == kind and all(e["data"].get(k) == v for k, v in match.items())]

    def step(self, name):
        return [e for e in self.ev if e["kind"] == "step" and e["data"]["step"] == name]

    def probes(self, sel):   # what the pill's buttons looked like, in order
        return [e["data"] for e in self.of("ui:selftest") if e["data"].get("sel") == sel]

    @property
    def results(self):
        return self.of("result")

    @property
    def delivered(self):
        return [e for e in self.results if not e["data"].get("stopped")]

    def history(self):
        try:
            return json.load(open(os.path.join(self.home, "Library/Application Support/Murmur/history.json")))
        except Exception:
            return []

    def fake_log(self):
        try:
            return open(os.path.join(self.fake_dir, "log")).read().splitlines()
        except Exception:
            return []

    def leftovers(self):
        return [e["data"]["count"] for e in self.of("procs")]

# ── running the app ──

def say_wav(text, path):
    aiff = path + ".aiff"
    subprocess.run(["say", "-o", aiff, text], check=True)
    subprocess.run(["afconvert", "-f", "WAVE", "-d", "LEI16@16000", aiff, path], check=True)
    os.remove(aiff)

def run_app(binary, wav, steps, provider="claude", research="", env=None, limit=150, fake=True, real_home=False):
    base = tempfile.mkdtemp(prefix="murmur-research-e2e-")
    home, fake_dir, bin_dir = [os.path.join(base, d) for d in ("home", "fake", "bin")]
    for d in (home, fake_dir, bin_dir, os.path.join(home, "Library/Application Support/Murmur")):
        os.makedirs(d, exist_ok=True)
    if real_home:   # the sign-in only; never written to
        for d in ("Library/Keychains", ".claude", ".claude.json", ".codex", ".local", ".bun", ".nvm"):
            src = os.path.expanduser("~/" + d)
            if os.path.exists(src) and not os.path.exists(os.path.join(home, d)):
                os.symlink(src, os.path.join(home, d))
    for name in ("claude", "codex"):
        os.symlink(FAKE, os.path.join(bin_dir, name))
    settings = dict(provider=provider, style="prompt", app_styles=False, voice_edit=False, onboarded=True, auto_update=False, sounds=False,
                    settings_rev=1, end_pause_ms=1000, link_context=False, research="button", wake_word=False)
    json.dump(settings, open(os.path.join(home, "Library/Application Support/Murmur/settings.json"), "w"))
    report = os.path.join(base, "report.jsonl")
    e = dict(os.environ, HOME=home, MURMUR_SELFTEST=wav, MURMUR_SELFTEST_STEPS=steps, MURMUR_REPORT=report, FAKE_DIR=fake_dir, FAKE_RESEARCH=research, OMP_NUM_THREADS="1")
    if fake:
        e["PATH"] = bin_dir + ":" + e["PATH"]
    e.update(env or {})
    p = subprocess.Popen([binary], env=e, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    peak = [0.0]
    def watch():   # the app's own memory, to see what noisy output does to it
        while p.poll() is None:
            out = subprocess.run(["ps", "-o", "rss=", "-p", str(p.pid)], capture_output=True, text=True).stdout.strip()
            if out:
                peak[0] = max(peak[0], int(out) / 1024)
            time.sleep(0.25)
    threading.Thread(target=watch, daemon=True).start()
    try:
        code = p.wait(limit)
    except subprocess.TimeoutExpired:
        p.kill()
        code = "timeout"
    events = []
    if os.path.exists(report):
        for line in open(report):
            try:
                events.append(json.loads(line))
            except ValueError:
                pass
    # nothing of the test may be left running (the app is gone, so anything still here is a leak)
    time.sleep(0.5)   # a killed one needs a moment to go
    left = [pid for what in (base, LEFTOVER, "yes aaaaaaaaaaaaaaaaaaaaaaaa", 'yes {"type":"system","pad"') for pid in subprocess.run(["pgrep", "-f", "--", what], capture_output=True, text=True).stdout.split()]
    for pid in left:
        subprocess.run(["kill", "-9", pid], capture_output=True)
    r = Run(events, home, fake_dir, peak[0], code)
    r.base = base
    if os.environ.get("KEEP"):
        print("      kept", base)
    else:
        atexit.register(shutil.rmtree, base, True)
    r.left_after_exit = len(left)
    return r

# ── scenarios ──

def ok_delivered(r, c, finding=None):
    c(len(r.delivered) == 1, "the prompt was delivered once")
    if r.delivered:
        d = r.delivered[0]["data"]
        c("Fake prompt" in d.get("text", ""), "it is the AI's prompt, not the raw words")
        if finding is None:
            c("Research findings" not in d.get("text", ""), "no findings in it")
        else:
            c(finding in d.get("text", "") and d["text"].count("Research findings") == 1, f"findings in it: {finding}")
    return r.delivered[0]["data"] if r.delivered else {}

def s_button(r, c):
    d = ok_delivered(r, c, "Finding number 1")
    rs = r.probes("#research")
    c(len(rs) == 3 and rs[0]["click"] and rs[0]["found"] and rs[0]["pressed"] == "true", "pressing Research in the pill turned it on")
    c(len(rs) == 3 and rs[1]["marked"] == "1" and rs[1]["pressed"] == "true", "still on before the release")
    c(len(rs) == 3 and rs[2]["found"] and rs[2]["pressed"] == "true" and rs[2]["marked"] is None, "after hold -> hands-free re-render it is a new button and still on")
    c(r.of("prompt")[0]["data"]["research"] is True and r.of("prompt")[0]["data"]["button"] is True, "the pipeline ran the search because of the button")
    c(r.of("research", ok=True, findings=1), "research found 1")
    c(r.probes("#skip") and r.probes("#skip")[0]["found"], "Skip is on the pill while it searches")
    c(d.get("warning") is None, "no warning")

def s_toggle_off(r, c):
    ok_delivered(r, c)
    rs = r.probes("#research")
    c([x.get("pressed") for x in rs] == ["true", "false", "false", "false"], f"on, off, and still off after the re-render: {[x.get('pressed') for x in rs]}")
    c(r.of("prompt")[0]["data"]["research"] is False and not r.of("research"), "no search ran")

def s_none(r, c):
    ok_delivered(r, c)
    c(not r.of("research") and not r.probes("#skip"), "no search, no Skip button, when nobody asked")

def s_skip(r, c):
    d = ok_delivered(r, c)
    skip = r.step("click:#skip")[0]["t"]
    took = r.delivered[0]["t"] - skip
    c(took < 3000, f"prompt delivered {took} ms after Skip")
    c(r.of("research", ok=True, findings=0, stopped=True), "the search was stopped, with no findings")
    c(d.get("warning") is None, "no warning after Skip")
    c(r.leftovers() == [0, 0], f"no search process left (right after Skip, and at the end): {r.leftovers()}")
    c(r.left_after_exit == 0, f"nothing left after the app exited: {r.left_after_exit}")

def s_stop(r, c):
    c(not r.delivered and r.results and r.results[0]["data"].get("stopped"), "nothing delivered")
    h = r.history()
    c(len(h) == 1 and "stopped" in h[0]["app"].lower() and h[0]["text"] == h[0]["raw"] and not h[0].get("findings"), "what was said is in History, marked as stopped")
    c(r.of("stop", mode="Processing"), "the stop came from the pill's button during processing")
    c(r.leftovers() == [0], f"no search process left: {r.leftovers()}")
    c(r.left_after_exit == 0, f"nothing left after the app exited: {r.left_after_exit}")

def failing(why, within_ms=15_000):
    def check(r, c):
        d = ok_delivered(r, c)
        c(d.get("warning") == why, f"pill message: {d.get('warning')!r}")
        c(d.get("provider") == "claude" or d.get("provider") == "codex", "the prompt itself still came from the AI")
        c(d.get("ms", 1e9) < within_ms, f"took {d.get('ms')} ms")
        c(r.left_after_exit == 0, f"no process left after the app exited: {r.left_after_exit}")
    return check

def s_garbage(r, c):
    ok_delivered(r, c, "Finding number 1 after garbage")

def s_noisy(r, c):
    d = ok_delivered(r, c)
    c(r.peak_mb < APP_MB, f"the app's memory peaked at {r.peak_mb:.0f} MB")
    c(d.get("ms", 1e9) < 75_000, f"took {d.get('ms')} ms")
    c(d.get("warning") is not None, f"pill message: {d.get('warning')!r}")
    c(r.leftovers() == [0] and r.left_after_exit == 0, "no process left")

def s_limit(r, c):
    d = ok_delivered(r, c)
    ms = r.of("research")[0]["data"]["ms"]
    c(59_000 < ms < 63_000, f"gave up after {ms} ms")
    c(d.get("warning") == "No research in this prompt: took too long.", f"pill message: {d.get('warning')!r}")
    c(r.leftovers() == [0] and r.left_after_exit == 0, "no process left")

def s_voice(r, c):
    ok_delivered(r, c, "Finding number 1")
    c(r.of("prompt")[0]["data"]["button"] is None and r.of("prompt")[0]["data"]["research"] is True, "'research this first' alone started it")

def s_two_plain(r, c):
    c(len(r.delivered) == 2, "two prompts delivered")
    a, b = (r.delivered + [{"data": {}}, {"data": {}}])[:2]
    c("Finding number 1" in a["data"].get("text", ""), "first has its findings")
    c("Research findings" not in b["data"].get("text", ""), "second has none (nobody pressed Research for it)")
    rs = r.probes("#research")
    c(rs and rs[-1]["found"] and rs[-1]["pressed"] == "false", f"second take's button starts off: {rs[-1:] }")
    p = r.of("prompt")
    c(len(p) == 2 and p[1]["data"]["research"] is False and p[1]["data"]["button"] is None, "second ran no search")
    h = r.history()
    c([len(x.get("findings", [])) for x in h] == [0, 1], f"history findings per prompt (newest first): {[len(x.get('findings', [])) for x in h]}")
    c(r.fake_log() and len([x for x in r.fake_log() if " start " in x]) == 1, "the fake AI searched once")

def s_two_stopped(r, c):
    c(len(r.delivered) == 1, "only the second prompt was delivered")
    d = r.delivered[0]["data"] if r.delivered else {}
    c("Finding number 2" in d.get("text", "") and "Finding number 1" not in d.get("text", ""), "second has its own findings only")
    c(len(r.of("result", stopped=True)) == 1, "the stopped one delivered nothing")
    rs = [x for x in r.probes("#research") if not x["click"]]
    c(rs and rs[0]["found"] and rs[0]["pressed"] == "false", f"second take's button starts off: {[x.get('pressed') for x in rs]}")
    c([(len(x.get("findings", [])), "stopped" in x["app"].lower()) for x in r.history()] == [(1, False), (0, True)], "History has the second prompt, and the stopped one's words")
    c(r.leftovers() == [0] and r.left_after_exit == 0, f"no process left: {r.leftovers()} / {r.left_after_exit}")

def s_two_skipped(r, c):
    c(len(r.delivered) == 2, "two prompts delivered")
    a, b = (r.delivered + [{"data": {}}, {"data": {}}])[:2]
    c("Research findings" not in a["data"].get("text", ""), "first was skipped: no findings")
    c("Finding number 2" in b["data"].get("text", ""), "second was not skipped by the first one's Skip")
    c(r.leftovers() == [0] and r.left_after_exit == 0, f"no process left: {r.leftovers()} / {r.left_after_exit}")

def codex_ok(r, c):
    ok_delivered(r, c, "Finding number 1")

HOLD = f"{PRESS};wait:researching"
TO_END = f"{PRESS};idle"
SCENARIOS = {
    # name: (text, steps, fake modes, provider, check, env)
    "button":      (PLAIN, "press;wait:listening;click:#research;probe:#research;sleep:100;release;sleep:600;probe:#research;wait:researching;probe:#skip;idle", "ok", "claude", s_button, {}),
    "toggle-off":  (PLAIN, "press;wait:listening;click:#research;click:#research;probe:#research;sleep:100;release;sleep:600;probe:#research;idle", "ok", "claude", s_toggle_off, {}),
    "not-asked":   (PLAIN, "press;wait:listening;sleep:100;release;idle", "ok", "claude", s_none, {}),
    "voice":       (ASKED, "press;wait:listening;sleep:100;release;idle", "ok", "claude", s_voice, {}),
    "skip":        (PLAIN, f"{HOLD};sleep:1500;click:#skip;sleep:700;procs:{LEFTOVER};idle;procs:{LEFTOVER}", "hang", "claude", s_skip, {}),
    "stop":        (PLAIN, f"{HOLD};sleep:1500;click:#stop;sleep:700;procs:{LEFTOVER};idle;sleep:1500", "hang", "claude", s_stop, {}),
    "fail":        (PLAIN, TO_END, "fail", "claude", failing("No research in this prompt: the AI couldn't search."), {}),
    "exit1":       (PLAIN, TO_END, "exit1", "claude", failing("No research in this prompt: the AI couldn't search."), {}),
    "noresult":    (PLAIN, TO_END, "noresult", "claude", failing("No research in this prompt: the AI couldn't search."), {}),
    "nosearch":    (PLAIN, TO_END, "nosearch", "claude", failing("No research in this prompt: the AI answered without searching."), {}),
    "none":        (PLAIN, TO_END, "none", "claude", failing("Research found nothing useful, so this is the prompt alone."), {}),
    "garbage":     (PLAIN, TO_END, "garbage", "claude", s_garbage, {}),
    "huge":        (PLAIN, f"{TO_END};procs:{LEFTOVER}", "huge", "claude", s_noisy, {}),
    "hugeline":    (PLAIN, f"{TO_END};procs:{LEFTOVER}", "hugeline", "claude", s_noisy, {}),
    "limit":       (PLAIN, f"{TO_END};procs:{LEFTOVER}", "hang", "claude", s_limit, {}),
    "codex":       (PLAIN, "press;wait:listening;click:#research;sleep:100;release;idle", "ok", "codex", codex_ok, {}),
    "codex-skip":  (PLAIN, f"{HOLD};sleep:1500;click:#skip;sleep:700;procs:{LEFTOVER};idle;procs:{LEFTOVER}", "hang", "codex", s_skip, {}),
    "two":         (PLAIN, f"{TO_END};press;wait:listening;probe:#research;sleep:100;release;idle", "ok", "claude", s_two_plain, {}),
    "two-stopped": (PLAIN, f"{HOLD};sleep:800;stop;press;wait:listening;probe:#research;click:#research;sleep:100;release;idle;procs:{LEFTOVER}", "hang,ok", "claude", s_two_stopped, {}),
    "two-skipped": (PLAIN, f"{HOLD};sleep:1000;click:#skip;idle;{PRESS};idle;procs:{LEFTOVER}", "hang,ok", "claude", s_two_skipped, {}),
}
SLOW = {"limit": 150}

# against the signed-in CLI (a few real requests): name -> (steps, check)
REAL = {
    "button": (PLAIN.replace("dark mode toggle", "dark mode toggle in a Tauri 2 app"), "press;wait:listening;click:#research;sleep:100;release;idle",
               lambda r, c: (c(len(r.delivered) == 1, "delivered"), c(r.of("research"), f"research ran: {[e['data'] for e in r.of('research')]}"))),
    "skip": (PLAIN, f"{HOLD};sleep:4000;click:#skip;sleep:700;idle",
             lambda r, c: (c(len(r.delivered) == 1 and r.delivered[0]["t"] - r.step("click:#skip")[0]["t"] < 3000, "delivered promptly after Skip"),
                           c(r.of("research", stopped=True), "search stopped"))),
    "stop": (PLAIN, f"{HOLD};sleep:3000;click:#stop;sleep:700;idle;sleep:1500", lambda r, c: c(not r.delivered, "nothing delivered")),
}

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--binary", default=os.path.join(os.environ.get("CARGO_TARGET_DIR", os.path.join(REPO, "src-tauri/target")), "release/murmur"))
    ap.add_argument("--only", default="")
    ap.add_argument("--list", action="store_true")
    ap.add_argument("--real", choices=["claude", "codex"])
    a = ap.parse_args()
    if a.list:
        print("\n".join(list(SCENARIOS) + [f"real:{n}" for n in REAL]))
        return 0
    if not os.path.exists(a.binary):
        sys.exit(f"no binary at {a.binary} (build with: cargo build --release --features tauri/custom-protocol)")
    want = [x for x in a.only.split(",") if x]
    wavs, failed, ran = {}, 0, 0
    work = tempfile.mkdtemp(prefix="murmur-research-wav-")
    def wav(text):
        if text not in wavs:
            wavs[text] = os.path.join(work, f"{len(wavs)}.wav")
            say_wav(text, wavs[text])
        return wavs[text]
    def report(name, r, check):
        nonlocal failed, ran
        ran += 1
        res = []
        check(r, lambda ok, what: res.append((bool(ok), what)))
        bad = [w for ok, w in res if not ok]
        failed += bool(bad) or r.exit_code != 0
        print(f"{'FAIL' if bad or r.exit_code != 0 else 'ok  '} {name} (app exit {r.exit_code}, peak {r.peak_mb:.0f} MB)")
        for ok, w in res:
            print(f"      {'ok  ' if ok else 'FAIL'} {w}")
    jobs = [] if a.real else [n for n in SCENARIOS if not want or n in want]
    for name in jobs:
        text, steps, modes, provider, check, env = SCENARIOS[name]
        report(name, run_app(a.binary, wav(text), steps, provider, modes, env, limit=SLOW.get(name, 100)), check)
    if a.real:
        for name, (steps, check) in REAL.items():
            if want and name not in want:
                continue
            report(f"real {a.real} {name}", run_app(a.binary, wav(PLAIN), steps, a.real, "", fake=False, real_home=True, limit=170), check)
    shutil.rmtree(work, ignore_errors=True)
    print(f"{ran - failed}/{ran} scenarios passed")
    return 1 if failed else 0

if __name__ == "__main__":
    sys.exit(main())
