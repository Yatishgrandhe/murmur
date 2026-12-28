# Memory and CPU: idle, listening, 100 dictations

Measured on a Mac Studio with release builds, their own settings folder, a recorded 4 second clip
instead of the microphone, and AI off. The display was asleep and the screen locked. One run per build.
"Before" is 0.9.0 plus the test hook; "after" has the two changes below.

## Results

| 100 dictations in a row | Before | After |
|---|---|---|
| App memory (footprint) after dictation 50 / 100 | 258 / 269 MB | 251 / 254 MB |
| Settings page (resident) at 1 / 53 / 100 | 38 / 66 / 122 MB | 38 / 40 / 42 MB |
| Pill page (resident) at 1 / 53 / 100 | 33 / 73 / 83 MB | 32 / 72 / 84 MB |
| Open files, start / end | 69 / 69 | 69 / 68 |
| Leftover child processes | 0 | 0 |

| After the changes | CPU |
|---|---|
| Idle for 82 s | 0.01 s in the app, 0.00 s in its pages |
| Listening for 51 s | 3% of one core in the app, 3.3% in its pages |

## What changed

- **Pill:** its page redrew up to 60 times a second even while nothing was shown. It now stops until the
  next dictation. The runs above can't show the saving, because macOS pauses redrawing while the display is
  asleep. What it cost before: an installed 0.8.0 copy that had saved no dictations used 568 s of CPU in one
  of its two pages during about 76 minutes with the display on, about 12% of one core.
- **Settings page:** it rebuilt the whole History after every dictation, even while hidden. It now waits
  until it is shown.

## Still open

- The pill page grows about 0.2 MB per dictation after the first 30, before and after these changes. Whether it levels off needs a longer run.

## Not measured

- Battery drain on a laptop.
- CPU with the display on after the pill change.
- Listening before the changes.
