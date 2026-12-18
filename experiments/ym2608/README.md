# YM2608 listening experiment

This standalone program compares the previous TH2–5 software synthesizer with the player’s production renderer using [Aaron Giles’s ymfm](https://github.com/aaronsgiles/ymfm/tree/7c14828549bcfc0fde5347aa32518eb25386d68b) running the YM2608 at 7,987,200 Hz. The player does not depend on this crate. The tool imports the production PMD renderer directly. For comparison it compiles a second copy of the same sequencer with the previous oscillator in `src/baseline.rs`. Output names retain the original `-current.wav` suffix for that baseline and `-ym2608.wav` for the adopted renderer.

## Listen

Open `target/listen/A-B.wav` after generating the samples. Each pair plays ten seconds of the previous synth followed by the same ten seconds through ymfm. The sampler matches stereo RMS levels and applies a 30 ms fade at each edge. The individual WAVs retain the original render levels.

| Game | Score | Excerpt starts in the score | Previous synth in reel | YM2608 in reel |
|---|---|---:|---:|---:|
| TH2 | BOSS1.M | 8 s | 0:00 | 0:10 |
| TH3 | 00MM.M | 23 s | 0:20 | 0:30 |
| TH4 | ST02.M86 (Bad Apple!!) | 20 s | 0:40 | 0:50 |
| TH5 | ST01.M2 | 15 s | 1:00 | 1:10 |

## Original experiment results on Windows

One release run covered the first ten seconds of all 255 Japanese TH2–5 scores, or the complete score when shorter. Each engine generated 2,525.7 seconds of stereo audio with matching frame counts. Every excerpt contained signal and no output samples reached the 16-bit limits.

| Measurement | Previous synth | YM2608 |
|---|---:|---:|
| Total rendering time | 17.11 s | 40.33 s |
| Speed relative to playback | 147.6× | 62.6× |
| Median time to first 2,048 frames | 0.45 ms | 0.98 ms |
| Standalone executable | 511,488 B | 550,400 B |

The size comparison measures the same command-line program with and without the optional backend, a 38 KiB difference. The timings include sample statistics and exclude HDI reading, duration scanning, WAV writing and audio-device latency. The previous synth ran first for each score. The four scores above and TH5’s split-channel `G_NG00.M` were also rendered through the end of their first pass.

The experiment uses ymfm for FM and SSG. It writes instrument, frequency, volume, pan and key registers on PMD ticks. A windowed-sinc filter converts 166,400 Hz to 44,100 Hz. The existing player handles rhythm WAVs, synthesized fallback drums, limiting and PCM blocks. No rhythm ROM is bundled. Both engines share the PMD decoder’s approximations, including modulation and envelopes. This experiment uses OPNA for all scores, including the 26K arrangements. The measurements establish performance and timing. I did not compare the output with a physical board.

## Reproduce

Run the following in PowerShell from this folder with Rust and an MSVC C++ toolchain installed. The tool uses the same [vendored ymfm sources and BSD license](../../native/ym2608/ymfm/) as the player.

```powershell
cargo test --locked
cargo build --release --locked
cargo build --release --locked --no-default-features --target-dir target/baseline
```

Set `THBGM_TEST_PC98` to the collection directory containing `GAMES`. The program reads the disk images without modifying them. It refuses to overwrite existing WAVs. Use a fresh output directory for another render.

```powershell
$games = Join-Path $env:THBGM_TEST_PC98 'GAMES'
$exe = '.\target\release\thbgm-ym2608.exe'
$scores = 'BOSS1.M', '00MM.M', 'ST02.M86', 'ST01.M2'
foreach ($game in 2..5) {
    $image = Join-Path $games "th0${game}j.hdi"
    & $exe $image --seconds 10 | Set-Content -Encoding ascii "target/results-$game.csv"
    & $exe $image $scores[$game - 2] --out target/listen
}
cargo run --locked --release --example sampler
```

Omit `--out` to measure rendering without writing audio. Omit the score name to measure every PMD score in an image. The CSV loop position is the sequencer’s position in the complete score, even when the excerpt ends earlier. A blank loop field indicates a one-shot track. Generated audio and local test results stay under the ignored `target` directory.
