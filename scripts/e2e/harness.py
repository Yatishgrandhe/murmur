"""macOS end-to-end harness for Murmur: speech from `say` stands in for the microphone
(MURMUR_SELFTEST), a real app is brought to the front, and the JSON report is checked.

It never presses Return and never sends anything. Each run gets its own HOME, so the user's
settings, history, logs and login items are not touched; only ~/Library/Keychains is linked in,
which is what keeps the `claude` / `codex` sign-in working. Windows it opens are left open.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import wave
from array import array

REPO = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
DEFAULT_BINARY = os.path.join(REPO, "src-tauri/target/release/bundle/macos/Murmur.app")
REAL_HOME = os.path.expanduser("~")

PAUSE_S = 3.0     # quiet that must end a take
GAP_S = 2.5       # pause inside a sentence that must not

PLAIN = ["The quarterly report is ready and I uploaded it to the shared folder this morning."]
HALVES = ["I wanted to tell you that the meeting moved to Thursday afternoon,",
          "so please bring the budget spreadsheet with you."]
EMAIL = ["Hi Sam, I finished the draft of the proposal. Can you review it before Friday and tell me "
         "if the budget section needs more detail? Thanks."]
CASUAL = ["I am running about ten minutes late, save me a seat near the front."]
ASK = ["Help me write a Python script that renames all the photos in a folder by the date they were taken."]

# front: bundle id that must be in front. paste: "safe" = --paste is enough (the target is a fresh,
# unsent compose window or a temp file); "risky" = it would land in whatever the user has open, so
# --paste-all is needed.
SCENARIOS = {
    "textedit-pause": dict(app="TextEdit", front="com.apple.TextEdit", context=None, style="clean",
                           say=HALVES, fit="clean", words=["thursday", "spreadsheet"], paste="safe"),
    "mail": dict(url="mailto:test@example.com?subject=Murmur%20e2e%20test", front="com.apple.mail",
                 context="email", style="email", say=EMAIL, fit="email", words=["proposal", "friday"], paste="safe"),
    "messages": dict(url="imessage://murmur-e2e@example.com", front="com.apple.MobileSMS", context="chat",
                     style="casual", say=CASUAL, fit="casual", words=["late", "seat"], paste="safe"),
    "messages-pause": dict(url="imessage://murmur-e2e@example.com", front="com.apple.MobileSMS", context="chat",
                           style="casual", say=HALVES, fit="casual", words=["thursday", "spreadsheet"], paste="safe"),
    "notes": dict(app="Notes", front="com.apple.Notes", context="docs", style="clean",
                  say=PLAIN, fit="clean", words=["report", "folder"], paste="risky"),
    "slack": dict(app="Slack", front="com.tinyspeck.slackmacgap", context="chat", style="casual",
                  say=CASUAL, fit="casual", words=["late", "seat"], paste="risky"),
    "claude-app": dict(app="Claude", front="com.anthropic.claudefordesktop", context="ai", style="prompt",
                       say=ASK, fit="prompt", words=["python", "photo"], paste="risky"),
    "gmail": dict(app="Google Chrome", front="com.google.Chrome", browser=True,
                  url="https://mail.google.com/mail/?view=cm&fs=1&to=test@example.com&su=Murmur+e2e+test",
                  context="email", style="email", say=EMAIL, fit="email", words=["proposal", "friday"], paste="safe"),
    "claude-web": dict(app="Google Chrome", front="com.google.Chrome", browser=True, url="https://claude.ai/new",
                       context="ai", style="prompt", say=ASK, fit="prompt", words=["python", "photo"], paste="safe"),
}

GREETING = re.compile(r"^(hi|hello|hey|dear|good (morning|afternoon|evening))\b[^\n.!?]{0,40}[,:!]?\s*$", re.I)
SIGNOFF = re.compile(r"^(thanks|thank you|many thanks|best|best regards|kind regards|regards|cheers|sincerely|warmly)\b[^\n]{0,20}$", re.I)


def run(*cmd, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def screen_locked():
    return '"CGSSessionScreenIsLocked"=Yes' in run("ioreg", "-n", "Root", "-d1").stdout


def front_app():
    asn = run("lsappinfo", "front").stdout.strip()
    m = re.search(r'="([^"]+)"', run("lsappinfo", "info", "-only", "bundleid", asn).stdout)
    return m.group(1) if m else ""


def murmur_running():
    out = run("ps", "-axo", "pid=,comm=").stdout
    return [l.strip() for l in out.splitlines() if os.path.basename(l.split(None, 1)[-1]).lower() == "murmur"]


def speak(parts, path):
    """16 kHz mono WAV of the parts with exactly GAP_S of silence between them; returns when the speech ends (s)."""
    samples = array("h")
    for i, text in enumerate(parts):
        aiff, wav = f"{path}.{i}.aiff", f"{path}.{i}.wav"
        subprocess.run(["say", "-o", aiff, text], check=True)
        subprocess.run(["afconvert", "-f", "WAVE", "-d", "LEI16@16000", "-c", "1", aiff, wav], check=True)
        with wave.open(wav) as w:
            part = array("h", w.readframes(w.getnframes()))
        loud = [n for n, v in enumerate(part) if abs(v) > 500]
        if not loud:
            raise RuntimeError("`say` produced silence")
        if i:
            samples.extend([0] * int(GAP_S * 16000))
        samples.extend(part[loud[0]:loud[-1] + 1])
    end = len(samples) / 16000
    samples.extend([0] * 8000)
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(16000)
        w.writeframes(samples.tobytes())
    return end


def make_home(root, provider):
    home = os.path.join(root, "home")
    conf = os.path.join(home, "Library/Application Support/Murmur")
    os.makedirs(conf)
    os.symlink(os.path.join(REAL_HOME, "Library/Keychains"), os.path.join(home, "Library/Keychains"))
    # end_pause_ms is left out on purpose: the shipped default is what gets tested
    settings = dict(onboarded=True, provider=provider, style="clean", voice="local", app_styles=True,
                    voice_edit=False, auto_update=False, sounds=False, wake_word=False, restore_clipboard=True)
    with open(os.path.join(conf, "settings.json"), "w") as f:
        json.dump(settings, f)
    return home


def clipboard_get():
    """The clipboard's text, or None when it holds none."""
    p = subprocess.run(["pbpaste"], capture_output=True)
    return p.stdout or None


def clipboard_set(data):
    subprocess.run(["pbcopy"], input=data)


class Checks:
    def __init__(self):
        self.rows = []

    def add(self, name, ok, detail=""):
        self.rows.append(("PASS" if ok else "FAIL", name, detail))

    def skip(self, name, detail):
        self.rows.append(("SKIP", name, detail))


def open_target(sc, out):
    if sc.get("app") == "TextEdit":
        doc = os.path.join(out, "murmur-e2e.txt")
        open(doc, "w").close()
        subprocess.run(["open", "-a", "TextEdit", doc], check=True)
        return doc
    cmd = ["open"]
    if sc.get("app"):
        cmd += ["-a", sc["app"]]
    if sc.get("url"):
        cmd.append(sc["url"])
    subprocess.run(cmd, check=True)
    return None


def wait_front(bundle, timeout=20):
    end = time.time() + timeout
    while time.time() < end:
        if front_app() == bundle:
            time.sleep(3)  # let the window and its text field settle
            return front_app() == bundle
        time.sleep(0.3)
    return False


def read_report(path):
    lines = []
    if os.path.exists(path):
        with open(path) as f:
            for l in f:
                try:
                    lines.append(json.loads(l))
                except ValueError:
                    pass
    return lines


def fit_checks(c, fit, text):
    lines = [l.strip() for l in text.splitlines() if l.strip()]
    first, last = (lines[0], lines[-1]) if lines else ("", "")
    if fit == "email":
        c.add("email: greeting line", bool(GREETING.match(first)), first[:60])
        c.add("email: several lines", len(lines) >= 3, f"{len(lines)} lines")
    elif fit == "casual":
        c.add("casual: no greeting", not re.match(r"(hi|hello|hey|dear)\b", first, re.I), first[:60])
        c.add("casual: no sign-off", not (len(lines) > 1 and SIGNOFF.match(last)), last[:60])
    elif fit == "prompt":
        answered = re.match(r"(sure|certainly|absolutely|here('s| is| are)|of course)\b", first, re.I)
        code = "```" in text or re.search(r"^\s*(import \w+|from \w+ import|def \w+\()", text, re.M)
        c.add("prompt: not an answer", bool(text) and not answered and not code, first[:60])
    else:
        c.add("clean: nothing added", bool(lines) and not GREETING.match(first), first[:60])


def run_scenario(name, sc, a, out):
    c = Checks()
    os.makedirs(out)
    wav = os.path.join(out, "speech.wav")
    speech_end = speak(sc["say"], wav)
    paste = a.paste_all or (a.paste and sc["paste"] == "safe")
    locked = screen_locked()
    doc = None
    if locked:
        c.skip("target in front", "screen is locked: app not opened")
    else:
        if sc.get("app") and not any(os.path.isdir(os.path.join(d, sc["app"] + ".app")) for d in ("/Applications", "/System/Applications")):
            c.skip("app installed", sc["app"] + " not found")
            return c
        doc = open_target(sc, out)
        ok = wait_front(sc["front"])
        c.add("target in front", ok, front_app())
        if not ok:
            return c  # never dictate (let alone paste) into some other app

    report = os.path.join(out, "report.jsonl")
    home = make_home(out, a.provider)
    env = {k: v for k, v in os.environ.items() if not k.startswith("MURMUR_")}
    env.update(HOME=home, CFFIXED_USER_HOME=home, MURMUR_SELFTEST=wav, MURMUR_SELFTEST_TAP="1", MURMUR_REPORT=report)
    env.setdefault("CODEX_HOME", os.path.join(REAL_HOME, ".codex"))
    paste = paste and not locked
    if paste:
        env["MURMUR_SELFTEST_PASTE"] = "1"
    saved = clipboard_get()
    front_after = ""
    try:
        with open(os.path.join(out, "app.log"), "w") as log:
            p = subprocess.Popen([a.binary], env=env, stdout=log, stderr=log)
            try:
                code = p.wait(timeout=speech_end + 90)
            except subprocess.TimeoutExpired:
                code = "timeout"
            finally:
                if p.poll() is None:
                    p.kill()
                    p.wait()
        front_after = front_app()
        if paste and doc:
            for _ in range(20):  # TextEdit autosaves a little after a change
                with open(doc, encoding="utf-8", errors="replace") as f:
                    if all(w in f.read().lower() for w in sc["words"]):
                        break
                time.sleep(1)
    finally:
        if saved is not None and clipboard_get() != saved:
            clipboard_set(saved)

    r = read_report(report)

    def events(kind):
        return [e for e in r if e.get("kind") == kind]

    def one(kind):
        ev = events(kind)
        return ev[-1] if ev else None

    c.add("app exited cleanly", code == 0, f"exit {code}")
    press, target, stop, stt, result = (one(k) for k in ("press", "target_app", "auto_stop", "stt", "result"))
    errors = [e["data"] for e in events("error")] + (["cancelled"] if events("cancel") else [])
    c.add("no errors", not errors, "; ".join(map(str, errors))[:160])

    ui = [e["data"]["error"] for e in r if e.get("kind", "").startswith("ui:") and isinstance(e.get("data"), dict) and e["data"].get("error")]
    c.add("no UI script errors", not ui, "; ".join(ui)[:160])

    accessibility = bool(press and press["data"].get("accessibility"))
    blind = locked or (sc.get("browser") and not accessibility)
    why = "screen is locked" if locked else "reading a browser's page needs Accessibility"
    if blind:
        c.skip("context + style", why)
    else:
        got = (target["data"].get("context"), target["data"].get("style")) if target else (None, None)
        c.add("context + style", got == (sc["context"], sc["style"]), f"got {got}, want {(sc['context'], sc['style'])}")
    if target and "pause_ms" in target["data"]:
        c.add("end pause >= 3000 ms", target["data"]["pause_ms"] >= PAUSE_S * 1000, f"{target['data']['pause_ms']} ms")

    # The replayed clip is returned whole even if the take ended early, so the words alone can't
    # prove "one take": the time of the automatic stop does.
    if press and stop and stop["data"].get("spoke"):
        took = (stop["t"] - press["t"]) / 1000
        quiet = took - speech_end
        c.add("stopped by itself", True)
        c.add(f"stopped ~{PAUSE_S:.0f} s after speech", PAUSE_S - 0.4 <= quiet <= PAUSE_S + 1.2, f"{quiet:.2f} s after the last word")
        if len(sc["say"]) > 1:
            c.add(f"one take over a {GAP_S} s pause", len(events("auto_stop")) == 1 and len(events("audio")) == 1 and took > speech_end,
                  f"stopped at {took:.1f} s, speech ends at {speech_end:.1f} s")
    else:
        c.add("stopped by itself", False, "no auto_stop after speech")

    raw = (result and result["data"].get("raw")) or ""
    text = (result and result["data"].get("text")) or ""
    c.add("speech heard", bool(stt and stt["data"].get("ok")) and bool(raw), raw[:100])
    low = raw.lower()
    c.add("both halves / key words", all(w in low for w in sc["words"]), ", ".join(sc["words"]))
    said = [x.strip().lower() for x in re.split(r"[.!?]+", raw) if len(x.split()) > 3]
    c.add("nothing heard twice", len(said) == len(set(said)), raw[-100:] if len(said) != len(set(said)) else "")
    if result:
        d = result["data"]
        rewrote = not d.get("warning") and (d.get("provider") != "off" or a.provider == "off")
        c.add("rewrite succeeded", rewrote, str(d.get("warning") or d.get("provider")))
    else:
        c.add("result", False, "no result line")
    if blind or a.provider == "off":
        c.skip("output fits style", why if blind else "no rewriter")
    else:
        fit_checks(c, sc["fit"], text)

    if paste:
        d = result["data"] if result else {}
        if not accessibility:
            c.skip("pasted", "no Accessibility for processes started from here (text went to the clipboard)")
        else:
            focus = one("focus")
            c.add("pasted", bool(result) and not d.get("copied") and not d.get("warning"), f"focus={focus and focus['data']}")
            c.add("target still in front", front_after == sc["front"], front_after)
            if doc:
                with open(doc, encoding="utf-8", errors="replace") as f:
                    c.add("text is in the document", bool(text) and text.strip() in f.read(), doc)
    else:
        c.skip("pasted", "not asked (--paste)" if not a.paste else "needs --paste-all (would land in your own content)")
    with open(os.path.join(out, "output.txt"), "w") as f:
        f.write(f"RAW:\n{raw}\n\nTEXT:\n{text}\n")
    return c


def main():
    ap = argparse.ArgumentParser(description="Murmur macOS end-to-end test")
    ap.add_argument("--only", action="append", help="scenario name (repeatable)")
    ap.add_argument("--binary", default=DEFAULT_BINARY, help="murmur executable or Murmur.app")
    ap.add_argument("--paste", action="store_true", help="really paste into fresh/unsent targets")
    ap.add_argument("--paste-all", action="store_true", help="also paste into Notes, Slack and Claude (lands in what is open there)")
    ap.add_argument("--provider", default="claude", help="claude | codex | off")
    ap.add_argument("--out", help="folder for reports (default: a new temp folder)")
    ap.add_argument("--allow-locked", action="store_true", help="check only the audio/AI plumbing while the screen is locked")
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args()
    if a.list:
        print("\n".join(SCENARIOS))
        return 0
    a.paste = a.paste or a.paste_all
    names = a.only or list(SCENARIOS)
    unknown = [n for n in names if n not in SCENARIOS]
    if unknown:
        ap.error(f"unknown scenario {unknown}; see --list")
    if a.binary.rstrip("/").endswith(".app"):
        a.binary = os.path.join(a.binary, "Contents/MacOS/murmur")
    a.binary = os.path.abspath(a.binary)
    if sys.platform != "darwin" or not os.access(a.binary, os.X_OK):
        print(f"need macOS and a built app at {a.binary}", file=sys.stderr)
        return 2
    if murmur_running():
        print("Murmur is already running (a second copy would just hand over to it). Quit it first:", *murmur_running(), sep="\n  ", file=sys.stderr)
        return 2
    if screen_locked() and not a.allow_locked:
        print("The screen is locked, so no app can be in front. Unlock it, or use --allow-locked for a plumbing-only run.", file=sys.stderr)
        return 2

    if a.out:
        os.makedirs(a.out, exist_ok=True)
        root = tempfile.mkdtemp(prefix="run-", dir=a.out)
    else:
        root = tempfile.mkdtemp(prefix="murmur-e2e-")
    results = {}
    for n in names:
        print(f"== {n}", flush=True)
        try:
            c = run_scenario(n, SCENARIOS[n], a, os.path.join(root, n))
        except Exception as e:  # one broken scenario must not hide the others
            c = Checks()
            c.add("harness", False, repr(e))
        finally:
            shutil.rmtree(os.path.join(root, n, "home"), ignore_errors=True)  # rmtree doesn't follow the keychain link
        results[n] = c.rows
        for status, check, detail in c.rows:
            print(f"  {status}  {check:<32} {detail}".rstrip().replace("\n", " "), flush=True)

    print(f"\n{'scenario':<16} {'result':<10} pass fail skip")
    failed = skipped = False
    for n, rows in results.items():
        k = {s: sum(r[0] == s for r in rows) for s in ("PASS", "FAIL", "SKIP")}
        blocked = any(r[0] == "SKIP" and r[1] != "pasted" for r in rows)
        failed |= bool(k["FAIL"])
        skipped |= blocked
        verdict = "FAIL" if k["FAIL"] else "INCOMPLETE" if blocked else "PASS"
        print(f"{n:<16} {verdict:<10} {k['PASS']:>4} {k['FAIL']:>4} {k['SKIP']:>4}")
    print(f"\nreports: {root}")
    if not screen_locked():
        print("Left open for you to close: the TextEdit, Mail, Messages and browser windows this run opened (unsent; Mail may keep a draft).")
    return 1 if failed else 3 if skipped else 0


if __name__ == "__main__":
    sys.exit(main())
