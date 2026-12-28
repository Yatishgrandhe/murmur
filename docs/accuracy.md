# Speech accuracy benchmark

A small, repeatable test of the bundled speech engine (Whisper small.en, q5_1) against alternatives. No audio is in the repo: `scripts/accuracy/manifest.json` lists every clip (id, reference text, source, license, hold-out half) and the scripts rebuild the audio.

## Rerun

```sh
D=/some/folder/data                      # clips go here, never in the repo (about 50 MB)
python3 -I scripts/accuracy/fetch_real.py --data $D     # real clips, by dataset row (network, ffmpeg, curl)
python3 -I scripts/accuracy/make_audio.py --data $D     # macOS `say` lines, noisy copies, nothing-said clips (needs numpy); rewrites manifest.json
# models: official ggml files from https://huggingface.co/ggerganov/whisper.cpp (MIT) in one folder, e.g. ggml-small.en-q8_0.bin
cd src-tauri && cargo test --release --lib --no-run     # copy the printed test binary somewhere safe
BIN=/copy/of/binary scripts/accuracy/run.sh $D /models /results 3     # 3 rounds, order of models rotates
python3 -I scripts/accuracy/score.py --manifest scripts/accuracy/manifest.json --results /results [--split A|B]
```

The eval itself is `local_stt::eval::eval` (ignored test; `MURMUR_TUNES="name~beam=5;..."`, `MURMUR_REPS`, `MURMUR_VOCAB`). Settings run one after another on each clip so load from other programs hits all alike. `select_real.py` is how the real clips were drawn (seeded); `fetch_real.py` is enough to rerun.

## The set (216 clips)

| group | clips | source | license |
|---|---|---|---|
| libri-clean / libri-other | 30 / 34 | LibriSpeech dev-clean / test-other (Panayotov et al. 2015, LibriVox readers), via `openslr/librispeech_asr` | CC BY 4.0 |
| accent-read | 30 | VCTK 0.92, CSTR, Univ. of Edinburgh (Yamagishi et al.), 110 speakers with accents, via mirror `sanchit-gandhi/vctk`; license from `CSTR-Edinburgh/vctk` | CC BY 4.0 |
| accent-conv | 20 | EdAcc, Edinburgh International Accents of English Corpus (Sanabria et al. 2023), conversational, via `edinburghcstr/edacc` | CC BY-SA 4.0 |
| noisy-20/10/5 dB | 12 each | 12 of the clips above (libri-clean, libri-other, accent-read) with pink, brown ("fan") or 5-voice babble noise mixed in at that SNR | derived, same licenses |
| synthetic (names, code, numbers, commands, short, pauses) | 54 | macOS `say`, six voices (US, UK, AU, IE, IN, ZA), my own lines; **easier than real speech, reported apart** | generated |
| nothing-said | 12 | digital silence, room tone, fan, hum, clicks, thumps, distant babble | generated |

Real clips are 2.5-20 s, one to two per speaker. Clips were split into halves A and B by a hash of the id (balanced per category). Choices were read on A and checked on B.

**Scoring** (`normalize.py`): both sides lower-cased, punctuation and hyphens removed, numbers/money/percent/ordinals/times/years spelled out the same way, "ok"=okay, "a.m."=am, filler sounds (uh, um, hmm) dropped. Spelling variants and homophones count as errors. WER = (substitutions + deletions + insertions) / reference words, summed over a group. Intervals: 10,000 bootstrap resamples of whole clips; differences use the same resamples for both settings (paired). With 20-30 clips per group, intervals are wide: small differences cannot be resolved.

**Dictionary**: every run passed the same 25-term dictionary (the names and code words in the synthetic lines, plus a few extras). A user with an empty dictionary gets no prompt, which is the `noprompt` row. The names clips are the best case for the prompt (the right words are in the dictionary).

**Conditions**: M-series Mac (Metal), other chats running on the same GPU (load average about 6), release build, model warmed, 3 rounds per model with the order rotated, 3 passes timed per clip. Latency = time inside `transcribe_with` on a finished recording (silence trim + decode), i.e. end of speech to text, without paste. Memory = peak footprint of the test process (one model plus the test harness; the small.en process ran seven settings). Text never changed between rounds (decoding is deterministic).

## Results (all 216 clips; WER %, 95% interval)

| setting | real (114) | libri-clean | libri-other | accent-read | accent-conv | noisy (36) | synthetic (54) | syn-names |
|---|---|---|---|---|---|---|---|---|
| **small.en-q5_1 default (bundled)** | 8.8 (6.2-11.7) | 3.5 | 6.9 | 3.6 | 27.8 (17.8-39.8) | 4.2 (1.5-8.0) | 4.8 (2.3-7.8) | 7.2 |
| small.en-q5_1 no prompt | 7.2 (5.4-9.1) | 3.2 | 6.0 | 4.1 | 20.4 (14.6-27.5) | 4.7 | 8.7 (5.3-12.7) | 23.7 (15.2-35.0) |
| small.en-q5_1 beam 3 | 9.4 | 3.1 | 6.9 | 3.6 | 32.3 | 4.1 | 4.3 | 7.2 |
| small.en-q5_1 beam 5 | 7.9 (5.9-10.1) | 3.4 | 6.6 | 3.6 | 23.3 | 3.3 | 3.8 | 5.2 |
| small.en-q5_1 full 30 s window | 8.7 | 3.1 | 6.5 | 3.6 | 29.4 | 4.1 | 5.3 | 5.2 |
| small.en-q5_1 single pass (no temperature fallback) | 8.8 | identical to default on every clip | | | | | | |
| small.en-q8_0 | 8.4 (6.0-11.2) | 3.2 | 6.6 | 3.6 | 26.8 | 4.2 | 4.4 | 7.2 |
| base.en-q5_1 | 10.8 (8.3-13.5) | 4.4 | 10.5 | 5.9 | 28.8 | 10.1 (5.2-16.7) | 7.5 | 14.4 |
| large-v3-turbo-q5_0 | 9.3 (5.8-13.9) | 2.1 | 5.0 | 3.6 | 38.3 (24.1-54.9) | 1.7 (0.4-3.3) | 4.1 | 6.2 |

Noisy by SNR (20 / 10 / 5 dB), default: 2.3 / 6.8 / 3.6 (n=12 each, intervals 0-16: too few to rank SNRs).

Paired difference against the default, WER points (negative = better), `*` = interval excludes 0. Real = 114 clips.

| setting | real, half A | real, half B | real, all | synthetic names, all |
|---|---|---|---|---|
| no prompt | -2.29* | -0.99 | -1.59 (-3.52 to -0.10)* | **+16.5 (+10.2 to +23.2)*** |
| beam 5 | -1.61 | -0.30 | -0.90 (-2.57 to +0.23) | -2.1 (-5.0 to 0) |
| beam 3 | +0.92 | +0.30 | +0.58 | 0 |
| full window | +1.15 | -1.09* | -0.05 | -2.1 |
| small.en q8_0 | -0.57 | -0.20 | -0.37 (-0.78 to 0.00) | 0 |
| base.en q5_1 | +2.06 | +1.98 | +2.02 (+0.18 to +3.96)* worse | +7.2* worse |
| large-v3-turbo q5_0 | -1.03 | +1.88 | +0.53 (-2.83 to +4.85) | -1.0 |

Invented text on the 12 nothing-said clips (clips with any text / words): default 1 / 13, q8_0 1 / 1, beam 5 2 / 10, beam 3 2 / 19, no fallback 2 / 19, base 3 / 9, large-v3-turbo 3 / 42.

The default's one hit is the clip of distant babble, which does contain (unintelligible) voices: it wrote nothing on silence, room tone, fans, hum, clicks or thumps.

The prompt's cost on accented conversation comes mostly from three of the 20 clips (edacc-1355, edacc-3916, edacc-224), one of which lost the first half of its sentence.

| model | file / installer cost | peak memory | median ms (p95), all clips | median, clips under 8 s |
|---|---|---|---|---|
| base.en q5_1 | 57 MB (-124 MB) | 365 MB | 49 (94) | 45 |
| **small.en q5_1 (bundled)** | 181 MB | 699 MB | 87 (192) | 83 |
| small.en q8_0 | 252 MB (+71 MB) | 608 MB | 81 (147) | 75 |
| large-v3-turbo q5_0 | 574 MB (+393 MB) | 934 MB | 180 (244) | 176 |
| beam 5 (small.en q5_1) | same | same | 118 (290) | 112 |
| beam 3 | same | same | 107 (249) | 102 |
| full 30 s window | same | same | 124 (240) | 121 |

medium.en q5_0 (539 MB) was not measured: too big for the installer, and large-v3-turbo covers the bigger-model question.

## Conclusion

**No default changes.** No alternative beat the current settings by a margin that excludes zero on real speech in both halves without a cost:

- **Dictionary prompt**: leaving it off lowers real-speech WER by 1.6 points (significant on all clips and on half A, not on B), but only when the dictionary has no words relevant to the speech; with relevant words it cuts name errors from 24% to 7%. Real speech with an unrelated dictionary is worse by that margin (mostly the conversational accented clips, 28% vs 20%, interval wide). Keep the prompt. Worth a follow-up: pass only dictionary terms likely to be spoken, or fewer than 40.
- **Beam 5**: -0.9 points on real speech (not significant, half B -0.3), +31 ms median, +100 ms p95. Not a clear win. **Beam 3** is not better than greedy. **Full window** is no better and 40% slower. **No temperature fallback** changed no clip here (the fallback matters on long loops, which this set lacks), so this benchmark cannot argue for removing it.
- **q8_0**: -0.4 points (not significant), same speed, 71 MB larger installer, one fewer invented word group. Not enough to justify the size.
- **base.en**: worse on real speech and in noise (+2.0, +5.9 points, significant) for 124 MB less; not worth it.
- **large-v3-turbo q5_0** (recommendation only; the bundled model must not change here): clearly better on clean read speech (libri-clean -1.5*, noisy -2.6*) but not on all real speech (+0.5, interval -2.8 to +4.9, driven by conversational accented clips, 38% vs 28%), twice the latency, 393 MB larger installer, 42 invented words on nothing-said clips. No case at this cost.

Caveats: 20-34 clips per group, one run on one machine under shared load, synthetic lines are easy and the dictionary case is the best case. Real accent-conv numbers (EdAcc's reference text has its own errors) are the least reliable.
