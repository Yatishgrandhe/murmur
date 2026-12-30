<p align="center"><img src="src-tauri/icons/icon.png" width="128" alt="Murmur icon"></p>

<h1 align="center">Murmur</h1>
<p align="center"><b>Hold a key. Talk. Polished text appears wherever you're typing.</b><br>
For macOS and Windows. Uses the Claude or ChatGPT plan you already pay for.<br>
Open source under the <a href="LICENSE">Apache License 2.0</a>.</p>

---

Murmur is a voice-dictation app. Hold **⌥ Space** (macOS) or **Ctrl + Shift + Space** (Windows), say what you mean,
um's and all, and let go. Murmur turns your speech into text on your computer, has Claude or ChatGPT rewrite it into
what you meant to type, and pastes it into the app you're in: Slack, Gmail, VS Code, Notes, anything.

> "um so I was thinking we should meet on tuesday no wait wednesday at like three to talk about the launch"
>
> → **We should meet on Wednesday at 3 to talk about the launch.**

## Why it's different

- **No new subscription.** Murmur connects to your existing **Claude Pro/Max** plan through the official Claude Code
  app, or your **ChatGPT Plus/Pro** plan through the official Codex app. Murmur never sees your password.
  (Free ChatGPT speech recognition reads the access token Codex saved and sends it only to chatgpt.com.)
  API keys and a no-AI mode are there too.
- **Fast.** About **1 second** from letting go of the key to finished text, on an M4 MacBook (measured below).
- **Free, offline speech-to-text that ships in the installer.** A Whisper model (small.en, 190 MB) comes with
  Murmur and runs on your computer: no download, no account, nothing uploaded. On an M-series Mac a 10-second
  dictation transcribes in about 0.1 s. You can switch to ChatGPT's transcription (free with a ChatGPT plan, through
  Codex's sign-in) or to the recognizer built into your OS. Claude has no speech-to-text service other apps may use,
  so Claude does the rewrite.
- **Writes for the app you're in.** Casual in Slack, a ready-to-send email in Mail, exact text in VS Code or the
  terminal, a full prompt in ChatGPT or Claude. Murmur reads only which app is in front (never what's on screen) and
  picks the style; change or turn off any of it under AI Rewrite.
- **Updates itself.** Murmur checks every hour, downloads new versions in the background and installs them by itself
  when you're not dictating. Every release is signed with the same certificate, so permissions and settings carry over.
- **One download.** The installer is about 190 MB, almost all of it the speech model. Nothing else to fetch.

## Install

1. Open the [**Releases**](../../releases/latest) page and download one file:
   - **macOS (Apple Silicon):** `Murmur_x.y.z_aarch64.dmg` (about 190 MB). Open it and drag Murmur into
     **Applications**, then open it from there. Running it straight from the disk image works, but macOS then won't
     remember its permissions. The first time, **right-click Murmur → Open**: the release isn't notarized by Apple yet.
   - **Windows 10/11 (x64):** `Murmur_x.y.z_x64-setup.exe` (about 190 MB). It installs for your user only, with no admin
     prompt. If SmartScreen warns you, click **More info → Run anyway**.
2. Open Murmur. A setup window lists only the steps you haven't done yet: anything already allowed or connected
   (after a reinstall or update, say) is skipped.
3. When setup is done, Murmur offers to move the installer file it finds in your Downloads folder to the Trash
   (Recycle Bin on Windows). Nothing is removed unless you click **Move to Trash**; **Keep** leaves it alone and Murmur
   won't ask about that file again.

**Nothing else gets installed.** The installer contains only Murmur and its speech model. It doesn't download voice
models, runtimes or helpers, and it adds no background services beyond Murmur itself (and its optional "Open at
login" entry). On Windows Murmur uses the WebView2 runtime that ships with the OS. WebView2 comes with
Windows 11 and with current Windows 10; on an old Windows 10 without it, install the Evergreen runtime from Microsoft
first. The only optional download is the Claude Code or Codex app, and only if you click **Install** for it.

### Permissions

Murmur asks for each permission only when you click its button in setup, after saying what it's for. It never pops
a system prompt on its own, and if a key press finds something missing it opens setup instead.

| Permission | macOS | Windows | Why |
|---|---|---|---|
| Microphone | System prompt (once) | Settings › Privacy & security › Microphone › *Let desktop apps access your microphone* | To hear you while you hold the shortcut, or while the wake word is on |
| Speech recognition | System prompt (once) | Settings › Privacy & security › Speech › **Online speech recognition** | Only for the **Built-in** voice engine (the OS's recognizer; on Windows it sends audio to Microsoft). The default bundled model doesn't need it, so setup doesn't ask |
| Accessibility | System Settings › Privacy & Security › Accessibility | not needed | To press ⌘V for you, and to read the selected text for voice editing. Optional: without it the text is copied and you paste it yourself |

Murmur never asks for Screen Recording, Full Disk Access, Input Monitoring, contacts or files.

**After an update (macOS):** macOS ties permissions to the app's code signature. From v0.6.1 every release is signed
with the same Murmur certificate, so updates keep Microphone and Accessibility. (The first update to v0.6.1 asks once
more, because earlier builds were signed differently.) If an update ever finds a stale entry (Accessibility shown
**on** but not working, or a microphone refusal from an older build), Murmur clears only its own entry on first
launch so the setup button shows the macOS prompt again. The app carries the `audio-input` entitlement that macOS
requires before it will show the microphone prompt at all.

### Writing style per app

**AI Rewrite → Match the app you're in** (on by default). When you press the shortcut, Murmur looks at which app is in
front (its bundle id on macOS, its exe name on Windows) and uses that context's style:

| Context | Apps | Default style |
|---|---|---|
| Chat | Slack, Discord, Teams, WhatsApp, Telegram, Messages, Signal | Casual |
| Email | Mail, Outlook, Spark, Superhuman, Thunderbird | Email |
| Code & terminal | VS Code, Cursor, Windsurf, Xcode, JetBrains IDEs, Zed, Terminal, iTerm, Warp, Ghostty, Windows Terminal | Clean |
| AI assistants | ChatGPT, Claude, Codex, Perplexity | Prompt |
| Notes & docs | Notes, Notion, Obsidian, Word, Pages, Bear | your main style |

**Websites count too.** In a browser (Safari, Chrome, Arc, Edge, Brave, Firefox, Opera, Vivaldi, Dia…)
Murmur keeps only the site's host, read through Accessibility (UI Automation on Windows), never the page, its title or the full URL: Gmail and
Outlook on the web get Email, Slack/Discord/WhatsApp web get Casual, ChatGPT/Claude/Gemini get Prompt, Google Docs
and Notion get your notes style. Unknown sites use your main style. In a terminal or code
editor it also checks the window title for an AI assistant running there (Claude Code, Codex…). None of this is logged,
saved or sent.

Any other app uses your main style. With Prompt Mode on (menu bar), apps listed here still get their own style (a Slack message stays a message) and every other app gets a prompt. History shows which app and style each
dictation used.

### Editing selected text by voice

Select text in any app, hold the shortcut and say what to change: "make this shorter", "fix the grammar", "translate
to Spanish", "turn this into bullet points". The AI rewrites the selection and Murmur pastes the result over it. If
what you say isn't an instruction, it replaces the selection with your words.

- Murmur reads the selection only at the moment you press the shortcut: through Accessibility on macOS and UI
  Automation on Windows. It never copies with ⌘C/Ctrl+C to find out (some editors copy the whole line when nothing is
  selected). Password fields and Murmur's own window are skipped, and selections over 8,000 characters are ignored.
- The selected text is sent only to the AI you chose, and the log records its length, never its contents.
- If the AI fails, the selection is left exactly as it was.
- Needs an AI provider (not "No rewrite") and Accessibility. Turn it off in **AI Rewrite → Edit selected text by voice**.

### Updates

Murmur checks `releases/latest/download/latest.json` 20 seconds after launch and every hour, downloads a new version
in the background (verified against the update-signing key built into the app) and installs it **by itself** once
Murmur is idle: no dictation running or in the last 2 minutes, settings window closed (or left behind
other apps for 10 minutes). It then reopens quietly in the menu bar (on macOS a small helper waits for the old process to exit first, so the single-instance check doesn't stop
the new one). **Restart to update** on Home, **Check for Updates…** in the menu bar, or quitting install it sooner.
Turn it off under Shortcut → **Update automatically**. Versions before 0.7.0 don't have the updater (install 0.7.x by
hand once), and 0.7.0/0.7.1 install only on restart or quit, so their first hop to 0.7.2 needs one of those.

### Speech recognition (Voice)

**Voice → Speech recognition** chooses how your voice becomes text:

- **On this computer** (default): the Whisper small.en model (q5_1 quantized, 190 MB, from
  [whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp)) bundled in the installer, run by whisper.cpp (Metal on
  Apple Silicon, CPU on Windows). It's loaded and warmed up when Murmur starts, silence is trimmed, and the encoder only
  processes as much audio as you spoke, so a dictation takes well under a second on Apple Silicon (measured below)
  and longer on a PC, where it runs on the CPU. English only: for
  other languages Murmur uses ChatGPT if you're signed in, otherwise the built-in recognizer. On macOS the wake word
  uses this model too, so Speech Recognition permission isn't needed. The very first launch after installing compiles
  the model's GPU code once (about 10 s, in the background).
- **ChatGPT plan** (free with a plan): needs the official Codex app signed in with ChatGPT (`codex login`). Murmur sends
  the trimmed recording to `https://chatgpt.com/backend-api/transcribe` with the login Codex saved in
  `~/.codex/auth.json`, the same request Codex's backend client makes. Murmur never refreshes or changes that login:
  when the access token is close to expiring (every 10 days), it runs Codex once (`codex exec "Reply with just: ok"`)
  so Codex refreshes it, then reads the file again. This is Codex's endpoint, not a published API, so OpenAI may change
  it; pick On this computer if it stops working. If Codex keeps its login in the keychain, set
  `cli_auth_credentials_store = "file"` in `~/.codex/config.toml`.
- **Built-in**: Apple Speech on macOS, Windows speech recognition on Windows.

Silent clips are never transcribed, and phrases speech models invent from silence ("Thank you.", "Thanks for
watching!") are dropped.

Why no Claude option? Anthropic offers no speech-to-text API, and its terms don't allow third-party apps to use
Claude.ai logins, so Claude (Pro/Max through Claude Code) does the rewrite only. The wake word always runs on the
computer and never uploads audio.

### Connecting your AI account

Murmur shows **Connected** only after a real test: it sends one short message ("testing one two three") through your
account and checks that a rewrite comes back. Until then it says **Signed in, not verified** or **Not connected**.

1. **Install** the official app: Claude Code for a Claude plan, Codex for a ChatGPT plan. Murmur's **Install** button
   opens a terminal running the vendor's own installer.
2. **Sign in.** The **Sign in** button opens a terminal running `claude auth login` or `codex login`, which opens
   claude.ai or chatgpt.com in your browser. You sign in there with your own account; Murmur never sees your password
   or tokens.
3. **Verify.** Murmur runs the test message automatically once you're signed in (or click **Verify**). Every successful
   dictation renews it. If a rewrite fails because you're signed out, Murmur drops back to *not verified* and asks you
   to sign in again.

Free accounts: Claude Code needs a Claude Pro or Max plan (or an API key); Codex works with ChatGPT plans that include
it. With no AI connected, Murmur still works and pastes the raw transcript.

## Using it

| Do this | Result |
|---|---|
| **Hold** the shortcut, talk, release | Dictate a sentence or a paragraph |
| **Tap** the shortcut once | Hands-free: talk, then just stop. The take ends after 3 s of quiet, in every app (adjustable from 1.5 to 5 s in **Shortcut → Stop after a pause of**). Tap again to end it at once |
| Click **■** on the pill | Stop now: while listening, finish at once and write what you said; while transcribing or polishing, drop the result (nothing is pasted, but what you said goes to History marked *stopped*). Also in the menu bar as **Stop Dictation** |
| **Esc** | Cancel (while listening: nothing is kept), or drop the result (while transcribing or polishing: same as **■**) |
| Say "Hey Murmur" (wake word on) | Starts a hands-free dictation, like the tap. On a Mac you can say it all at once: "Hey Murmur, tell John I'm running late"; on Windows, wait for the pill first. Either way it keeps listening until 3 s of quiet (or your chosen pause), the stop button or the shortcut |
| Say "no questions" in Prompt Mode | The prompt tells the assistant to proceed on stated assumptions instead of asking you questions (or turn off **Prompts may ask clarifying questions**). Talking *about* questions ("if I say no questions…") doesn't count |
| Click **Research** on the pill, or say "research this first" (Prompt Mode) | Searches the web and adds findings with sources under the prompt |
| Say a **snippet's** phrase ("my address") | Pastes the text you saved for it, exactly, without any AI |
| End with "Send it." (off by default) | Presses Return after pasting, in chat apps and AI assistants only |
| Say "new paragraph", "new line", "comma", "question mark"… | Formatting, typed for you |

**Wake word.** Setup offers it on first run (off unless you turn it on), and it's under **Shortcut → Wake word**
afterwards. Turning it on asks for the microphone only then, if Murmur doesn't have it yet; if you refuse, it stays off
and tells you where to allow it. While on, the microphone stays on (macOS shows the orange dot) and listening happens
on your computer only: a loudness check splits the sound into bursts of speech, and only those bursts go through the
bundled speech model, one pass each (about 0.1 s on Apple Silicon), checked for the phrase and then discarded. Nothing
is recorded, saved or sent until you say the phrase. Turned off, the microphone closes. On Windows, Windows' offline
phrase recognizer does the listening.

**Prompt Mode** turns what you say into a full prompt for an AI assistant. It has no length limit: the prompt is as long
as the request needs, and a reply that stops at the model's output limit is continued automatically (API providers) or
logged (Claude Code / Codex). Each dictation is classified (coding, writing, research, analysis, planning or general)
and the prompt is shaped for it: a coding prompt asks for diffs and how to test them, a research prompt for sources and
citations, and so on.

*Earlier prompts.* When you come back to a problem, Murmur looks through your History on your computer for up to 3
earlier prompts about it, and gives them to the prompt writer as background, so "it's still slow on Windows" becomes a
prompt that says what "it" is and what you already asked. Only earlier **prompts** are used (never emails or messages),
and only ones written by the AI you are using now, so nothing goes to a company that hasn't had it already. The pill
says when it does this. Say "start fresh" to skip it once, or turn off **AI Rewrite → Link earlier prompts**. Clearing History
clears what can be linked.

*Research.* Press **Research** on the pill while you talk, or say "research this first": your AI searches the web while
the prompt is being written, and up to 6 findings go under the prompt, each with a source that was in the search results.
It usually takes 10 to 20 seconds; **Skip** pastes the prompt without it. Under **AI Rewrite → Research first** you can make it
automatic (errors, versions, comparisons; never for short requests) or turn it off. It needs a Claude or ChatGPT plan as
your AI. What you said (and the closest earlier prompt, if one is linked) goes to that AI, which writes the search
queries. Murmur removes email addresses, numbers of 7 or more digits and long keys first, and the research step can only
search: it can't open files or run anything. Findings are text from the internet, so check a source before you rely on it.

A floating pill at the bottom of the screen shows live waves while you talk, then *Transcribing → Polishing → ✓*.
Murmur lives in the menu bar (or the Windows system tray). From there you can open settings, start dictation, or quit.

**Writing styles:** Clean (minimal edits), Polished (professional), Casual, Email, or Custom (describe your own).
**Write in:** speak one language and have the text come out in another (14 languages; your AI translates).
**Snippets:** phrases that paste a saved text. Said inside a longer sentence, a phrase is just words. They are kept in Murmur's
settings file, readable only by your user account, so don't put passwords in them.
**Dictionary:** add names and jargon ("Kubernetes", "Priya") so they're always spelled right.
**History:** every dictation is kept locally with the raw transcript next to the rewrite, and can be searched. **Copy Last Dictation** in the
menu bar puts the latest one back on the clipboard.

**If something goes wrong after you spoke:** your words are not thrown away. If the microphone drops out mid-take (unplugged,
AirPods out of range, the Mac slept), what it heard before that is transcribed and the pill says so. If the text can't be
pasted it is on the clipboard (the pill says so), and it is always in History. If transcription fails, or Murmur quits or
crashes while it is working, Murmur keeps that one recording on your computer, transcribes it again a minute later (or at
the next start) and puts the words in History as *Recovered*. While a take is being processed its audio is in a
`pending-….wav` file in Murmur's data folder (below), deleted once the words are in History; after a failure it becomes
`failed-….wav`, deleted once it has been transcribed (at most the latest five are kept). Audio is never uploaded by this
(it only goes where your chosen voice engine sends it). A settings or History file that can't be read is renamed to
`.unreadable` next to it instead of being overwritten. Clearing History deletes all of these.

## How it connects to your plan

| Option | What Murmur runs | You pay |
|---|---|---|
| **Claude** (default) | `claude -p --model haiku` (Claude Code, signed in with your Claude account) | Nothing extra: counts toward your Pro/Max usage |
| **ChatGPT** | `codex exec` (OpenAI Codex CLI, signed in with ChatGPT) | Nothing extra: counts toward your Plus/Pro usage |
| Claude API / OpenAI API | Direct HTTPS with your key (stored in the system keychain) | Per-token API pricing |
| No rewrite | Nothing | Free, offline |

**The latency trick:** Murmur starts the CLI the moment you *press* the key, so its 3–5 s startup overlaps with you
talking. It also takes Claude's answer the moment it arrives, without waiting ~1.3 s for the CLI to finish its
bookkeeping. Rewrites are told to never *answer* what you dictated. "What's the capital of France?" gets typed,
not answered, and so does "ignore previous instructions…".

If the AI fails (signed out, usage limit hit, offline), Murmur pastes your raw transcript and says why. You never lose
what you said.

## Measured (Apple M4, Claude Haiku via a Pro plan)

Bundled Whisper small.en (q5_1, Metal), release build, model already loaded, over 191 test clips: half finish within
0.08 s and nine in ten within 0.13 s. A 10 s clip takes about 0.1 s.

| Model | Word error rate, same 191 clips |
|---|---|
| tiny.en (shipped up to 0.7.7) | 17.2% |
| base.en | 12.7% |
| **small.en (shipped now)** | **8.6%** |

The clips are mostly synthesized voices, some with added noise, so expect different numbers from your own microphone.

Loading the model at launch takes about 0.2 s (about 10 s once, the first time ever, while macOS compiles its GPU
code). The table below is from an earlier version.

| Clip | Whisper | Release → text pasted |
|---|---|---|
| 9.4 s, self-correction ("Tuesday, no wait, Wednesday") | 0.26 s | **0.85 s** |
| 7.4 s, list | 0.24 s | **0.86 s** |
| 1.6 s, question (must not be answered) | 0.16 s | **0.67 s** |
| Prompt-injection attempt | 0.18 s | 0.75 s, typed verbatim ✓ |

Speed depends on the AI service: Claude Haiku usually answers in about 0.9 s, with occasional slow ones around 3 s.
ChatGPT plans can only use Codex's full model, so they take about 3–4.5 s.

To test the whole app, windows included, with a recorded clip standing in for the mic (the WAV can come from macOS `say`):

```bash
MURMUR_SELFTEST=clip.wav MURMUR_REPORT=report.jsonl MURMUR_SELFTEST_PROVIDER=claude \
  Murmur.app/Contents/MacOS/murmur
```

The report lists what each window rendered (pill size, how many wave pixels were lit, the text shown), where the
windows sit on screen, each pipeline stage with its time, and the final text. Nothing is pasted unless
`MURMUR_SELFTEST_PASTE=1` is set.

## Build from source

Requirements: Rust (stable), Node 18+ and CMake. On Windows you also need the Visual Studio C++ build tools and LLVM
(for whisper.cpp's bindings).

```bash
npm install
bash scripts/fetch-model.sh   # the 190 MB speech model bundled into the app (checksum-verified)
npx tauri dev          # run with hot reload
npx tauri build        # .app + .dmg on macOS, setup .exe on Windows
npm test               # UI lint and tests
cd src-tauri && cargo test --release
```

`npx tauri build` also makes signed update packages, which need the release signing key; see
[CONTRIBUTING.md](CONTRIBUTING.md) for the command that skips them, the self-test and the code layout.

Releases are built by GitHub Actions: pushing a tag like `v0.1.0` builds the macOS and Windows installers and attaches them
to a GitHub Release (`.github/workflows/release.yml`). Pull requests and pushes to `main` run tests, clippy and a release
build on both macOS and Windows (`ci.yml`).

### Project layout

```
src-tauri/src/
  lib.rs       shortcut state machine (hold / tap-for-hands-free / esc), pipeline, windows, tray, commands
  audio.rs     mic capture thread, live levels for the waves, 16 kHz resampling, silence gate, UI chimes
  stt.rs       picks the speech engine; OS recognition: Apple Speech (macOS), Windows.Media.SpeechRecognition (Windows)
  apps.rs      frontmost app (NSWorkspace / foreground window exe) → writing context → style
  selection.rs selected text for voice editing: macOS Accessibility (AXSelectedText), Windows UI Automation
  snippets.rs  saved texts pasted by phrase, and "send it"
  updater.rs   background update check/download (tauri-plugin-updater), install on restart or quit
  local_stt.rs bundled Whisper small.en via whisper.cpp: loaded at launch, length-sized encoder context, freed at exit
  vad.rs       energy VAD (silence trim / "nothing said"), WAV encoding, phantom-phrase filter
  chatgpt_stt.rs free ChatGPT-plan speech-to-text through Codex's sign-in (backend-api/transcribe), refresh via codex
  llm.rs       rewrite prompt + styles, Claude Code / Codex / API providers, pre-warming, output cleanup
  cli.rs       finds the claude/codex CLIs (GUI apps get a bare PATH), login status, install/sign-in terminals
  paste.rs     clipboard + ⌘V/Ctrl+V, clipboard restore, macOS Accessibility check
  keep.rs      keeps a take's audio on disk until its words are in History (pending-….wav, failed-….wav) and recovers it
ui/            overlay pill (canvas waves) and the settings / onboarding window. Plain HTML/CSS/JS, no build step
```

## Troubleshooting

- **Nothing pastes (macOS):** enable Murmur under Privacy & Security › Accessibility. If it's already on (common after
  an update), click **Reset Murmur's entry** in setup and allow it again. Until then, Murmur copies the rephrased text
  and the pill says "⌘V to paste".
- **Reinstalling:** your settings, history and connection status live in `~/Library/Application Support/Murmur`
  (macOS) or `%APPDATA%\Murmur` (Windows), which reinstalling doesn't touch, so setup only shows what's still missing.
  To start over completely, delete that folder.
- **Building it yourself on a Mac:** `./scripts/install-mac.sh` builds, signs with your Apple Development certificate
  if you have one (so permissions survive rebuilds), installs to /Applications and starts it.
- **What happened?** `~/Library/Logs/Murmur/murmur.log` records each dictation step: mic, audio level, transcript and
  result. It holds no audio.
- **"Not connected" / "Signed in, not verified":** open Murmur › AI Rewrite. Click **Sign in** (or run
  `claude auth login` / `codex login`), then **Verify**. The error from the test message is shown there.
- **Shortcut does nothing:** another app may own it. Pick a different one under Shortcut.
- **Intel Macs / Linux:** not in the prebuilt releases yet. Build from source.

## License

Murmur is open source under the [Apache License 2.0](LICENSE). Contributions are welcome ([CONTRIBUTING.md](CONTRIBUTING.md)),
security reports go through [SECURITY.md](SECURITY.md), and dependencies are credited in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Speech recognition by OpenAI's Whisper model (MIT) through whisper.cpp (MIT), by ChatGPT (with your plan),
or by the operating system (Apple Speech on macOS, Windows speech recognition on Windows).
Murmur is an independent project and is not affiliated with Anthropic or OpenAI.
