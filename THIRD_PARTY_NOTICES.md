# Third-party notices

Murmur is licensed under Apache-2.0 ([LICENSE](LICENSE)). It builds on the work below, each under its own license. This list covers the
notable parts, not every transitive dependency. The full, exact list is in `src-tauri/Cargo.lock`, `package-lock.json` and
`website/package-lock.json`; `cargo metadata` prints each crate's license.

## Speech recognition

| Component | Used as | License |
|---|---|---|
| [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and ggml | Compiled into the app | MIT, Copyright (c) 2023-2024 The ggml authors |
| [Whisper model weights](https://github.com/openai/whisper), converted to ggml format by [ggerganov/whisper.cpp](https://huggingface.co/ggerganov/whisper.cpp) | Bundled in the installers | MIT, Copyright (c) 2022 OpenAI |
| [whisper-rs](https://codeberg.org/tazz4843/whisper-rs) and whisper-rs-sys | Rust bindings | Unlicense |

Both MIT components above come with these terms, with the copyright lines shown in the table:

> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation
> files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy,
> modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
> Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
> Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
> WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
> COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
> OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Rust crates in the app

| Crates | License |
|---|---|
| tauri, tauri-build and the tauri plugins (updater, autostart, global-shortcut, single-instance) | MIT or Apache-2.0 |
| window-vibrancy, serde, serde_json, reqwest, arboard, keyring, parking_lot, dirs, tempfile, core-foundation, windows, windows-sys | MIT or Apache-2.0 |
| enigo, trash, which, objc2, objc2-foundation, block2 | MIT |
| objc2-speech | MIT, Apache-2.0 or Zlib |
| cpal, hound | Apache-2.0 |

Among the transitive dependencies:

- **MPL-2.0** (file-level copyleft, source available on crates.io, used unmodified): cssparser, cssparser-macros, dtoa-short,
  option-ext, selectors.
- **Apache-2.0 / ISC**: ring, rustls-webpki, untrusted.
- **CDLA-Permissive-2.0**: the Mozilla root certificates in webpki-roots and webpki-root-certs.
- **Unicode-3.0**: the ICU4X crates.
- **BSL-1.0**: clipboard-win, error-code.

All of these allow distribution as part of an Apache-2.0 project. No dependency requires the GPL or AGPL.

## Murmur Blood

[Blood](https://github.com/anomalyco/blood)'s standard library is compiled into the app in `blood/`: MIT, Copyright (c) 2026 Anomaly (the MIT terms
above). Its Unicode tables are Copyright © 1991-2026 Unicode, Inc., under the [Unicode License V3](https://www.unicode.org/license.txt).

## JavaScript

The app's own interface (`ui/`) is plain HTML, CSS and JavaScript with no runtime npm packages. Build and test tools
(Tauri CLI, ESLint, globals, jsdom) are MIT or Apache-2.0 / MIT.

The website ships React, React DOM and Framer Motion (all MIT), built with Vite (MIT) and TypeScript (Apache-2.0).

## Trademarks

Claude, ChatGPT, Codex, Apple, macOS and Windows are trademarks of their owners. Murmur is an independent project and is not
affiliated with or endorsed by any of them.
