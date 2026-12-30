# Murmur Blood

Murmur's Mac app written in [Blood](https://github.com/anomalyco/blood) instead of Rust. It shares the pages in `ui/`
with the Rust app and does the same things; the Rust app stays the one for Windows and macOS 12 to 14.

| Folder | What |
|---|---|
| `core` | Everything that only computes: audio, end of speech, wake word, prompts, cleaning AI output, settings. No files, no network, fuzzed. |
| `store` | Settings, history and unfinished recordings on disk, private to the user and written crash-safely. |
| `whisper` | whisper.cpp behind a small C file. |
| `app` | The app: one event loop in Blood that owns all state, and `native/mac.m`, the only code that talks to macOS. |
| `transcribe` | `murmur-transcribe MODEL FILE.wav...`, the speech recognition on its own. |

## Build

Needs an Apple Silicon Mac with macOS 15+, Xcode's command-line tools, CMake and Blood 0.0.27
(`curl -fsSL https://blood-lang.org/install.sh | sh`).

```sh
scripts/fetch-model.sh                                  # the speech model, once
blood/whisper/build-whisper.sh <whisper.cpp 1.8.3>      # once; the source is inside the whisper-rs-sys 0.15.0 crate
cd blood && blood test core && blood test store
app/bundle.sh --dmg                                     # target/Murmur Blood.app and the disk image
```

## What to know

- **Blood is at version 0.0.x.** Its checker can still accept a program it shouldn't, and there are few users to find such
  bugs. That is why this app ships next to the Rust one instead of replacing it.
- **A trap ends the app.** Blood has no way to catch one, unlike a Rust panic. The recording of a finished take is on disk
  before it is transcribed, so the next start recovers it into History.
- **TLS and the keychain are macOS's own**, not Blood's: requests go through `NSURLSession`, never follow redirects, and only
  use https.
- **It doesn't update itself.** It checks GitHub for a `blood-v…` release and opens its page.

## Automatic test

`MURMUR_SELFTEST=clip.wav "target/Murmur Blood.app/Contents/MacOS/murmur-blood"` plays the clip as if it came from the
microphone, through the real windows, and quits. It never reads or writes your own settings and history. The steps and
injected faults are described in `app/selftest.blood`.

## Release

Run the **Blood app** workflow with a tag such as `blood-v0.10.0`. It makes a draft pre-release with the signed disk image;
publish it when you're ready. Keep "Set as the latest release" off: installed Rust apps update to whatever is latest.
