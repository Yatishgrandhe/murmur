# Contributing to Murmur

Bug reports and pull requests are welcome. By contributing you agree that your work is released under the
[Apache License 2.0](LICENSE). Security problems go through [SECURITY.md](SECURITY.md), not public issues.

## Set up

- Rust (stable, via [rustup](https://rustup.rs)) and Node.js (CI uses 22)
- CMake
- macOS: Xcode command-line tools (`xcode-select --install`)
- Windows: Visual Studio 2022 C++ build tools and LLVM (whisper.cpp's bindings need libclang; set `LIBCLANG_PATH` to
  LLVM's `bin` folder if the build can't find it)

```bash
npm install
bash scripts/fetch-model.sh   # the speech model, checksum-verified (Git Bash on Windows)
npx tauri dev
```

The Rust code won't bundle without the model in `src-tauri/resources/`.

## Test

```bash
npm test                      # ESLint and the UI tests (tests/ui)
cd src-tauri
cargo test --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
```

CI ([ci.yml](.github/workflows/ci.yml)) runs these on pull requests and pushes to `main`, the Rust steps on both macOS and
Windows, followed by a release build. The code is formatted by hand with long lines: don't run `cargo fmt`, match what's
around your change, and keep both platforms compiling.

Some tests are benchmarks or checks against real recordings or a real AI account. They do nothing, or are ignored, unless
you set the variables named in their doc comments (`local_stt.rs`, `vad.rs`, `wake.rs`, `llm.rs`).

The website is separate: `cd website && npm install && npm run build` (type check and build).

## Build the app

```bash
npx tauri build --config '{"bundle":{"createUpdaterArtifacts":false}}'
```

This makes a `.app` and `.dmg` on macOS or a setup `.exe` on Windows, under `src-tauri/target/release/bundle/`. The `--config`
part skips the update packages, which are signed with a key only the release workflow has. In Windows PowerShell,
run `scripts\install-windows.ps1` instead (it builds with the same override and installs).

## Self-test

The self-test runs one whole dictation through the real app and windows, with a WAV file standing in for the microphone,
then quits (`run_selftest` in `src-tauri/src/lib.rs`). On macOS, after a build:

```bash
MURMUR_SELFTEST="$PWD/clip.wav" MURMUR_REPORT="$PWD/report.jsonl" \
  src-tauri/target/release/bundle/macos/Murmur.app/Contents/MacOS/murmur
```

| Variable | Effect |
|---|---|
| `MURMUR_SELFTEST` | Path of the WAV file to dictate |
| `MURMUR_REPORT` | File that receives JSON lines: window positions, pipeline stages and timings, and the raw and final text |
| `MURMUR_SELFTEST_PROVIDER` | Rewrite provider for this run: `claude`, `codex`, `anthropic`, `openai` or `off` |
| `MURMUR_SELFTEST_STYLE` | Writing style for this run |
| `MURMUR_SELFTEST_TAP` | Tap instead of hold, so the take has to end by itself in the quiet after the clip |
| `MURMUR_SELFTEST_PASTE` | Set to `1` to really paste. Without it nothing is typed into other apps |

Quit a running Murmur first (it allows one instance). The self-test uses your real settings, and the result is added to your
History. The report contains the dictated text, so check it before sharing.

## Code layout

```
src-tauri/src/
  main.rs         entry point
  lib.rs          shortcut state machine, pipeline, windows, tray, commands, self-test
  audio.rs        microphone capture, levels, resampling, end of speech, chimes
  vad.rs          energy VAD, silence trimming, WAV encoding, phantom-phrase filter
  stt.rs          picks the speech engine; the OS's recognizers
  local_stt.rs    bundled Whisper model through whisper.cpp
  chatgpt_stt.rs  ChatGPT-plan speech-to-text through Codex's sign-in
  wake.rs         "Hey Murmur"
  apps.rs         app or website in front → writing context → style
  selection.rs    reads the selected text for voice editing
  llm.rs          rewrite prompts and styles, AI providers, output cleanup
  cli.rs          finds the claude / codex CLIs, sign-in status
  paste.rs        clipboard and paste, Accessibility check
  perms.rs        permission state and repair
  setup.rs        first-run tidy-up of the installer
  settings.rs     settings, defaults, migration
  updater.rs      background updates
ui/               overlay pill and settings / setup window (plain HTML, CSS, JS)
tests/ui/         UI tests (node --test with jsdom)
website/          landing page (React + Vite)
scripts/          model download, local install scripts
```

## Pull requests

Keep them focused, add a test when the logic can be tested, and say which OS you tried it on. Never commit keys, tokens,
recordings or logs.
