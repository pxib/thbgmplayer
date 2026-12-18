# CPU and memory audit

## December 18, 2026 YM2608 integration

TH2–5 playback and export now share the statically linked ymfm renderer. The Windows release grew from 7,921,664 to 7,946,752 bytes (+24.5 KiB). TH1 still uses MDRV98. The PMD duration scan does not construct a chip.

All 255 Japanese TH2–5 scores rendered for their entire first pass, with exact frame counts, signal and no samples at the 16-bit limits. The production renderer produced byte-identical WAVs to the [listening experiment](experiments/ym2608/README.md) for `BOSS1.M`, `00MM.M`, `ST02.M86` and `ST01.M2`. The reference files were the individual YM2608 renders before level matching.

## December 18, 2026 initial PC-98 playback measurements

The initial PMD implementation shared the MDRV98 synthesizer. Duration scans advance to each part's next command in memory. Playback renders one pass in 2,048-frame blocks and uses the existing 64 KiB PCM cache with a temporary file for the tail. The decoder keeps per-part state and repeat counters without expanding the score into a list of notes. No external PMD driver or temporary score file is needed.

On one Windows test run, the first buffer was ready in 0.73–2.52 ms for four tracks, one each from Touhou 2–5. The duration scan for Touhou 5's 173 tracks took 45 ms. These are test-profile observations with cached timing for the playback probes. They exclude output-device latency. The release executable was 7,921,664 bytes, up 24 KiB from the previous local executable. The size difference includes any other changes between the two builds.

To repeat the checks, set `THBGM_TEST_PC98` to the collection folder containing `GAMES` and run `cargo test -- pc98 exports_touhou_1 --ignored --nocapture`. The full render checks every PMD score for a signal, clipping and exact agreement between the duration scan and emitted frame count.

## December 17, 2026 performance pass

Windows release probes compared `c20f90a` with the updated player. Each figure below is the median of three runs per build. Each run used one warm-up and seven timed iterations. The second pair reversed the build order.

| Workload | Before | After | Time saved |
| --- | ---: | ---: | ---: |
| Scan the 34-folder Touhou library | 10.63 ms | 3.24 ms | 69.5% |
| Prepare the library queue after discovery | 235.41 ms | 230.40 ms | 2.1% |
| Read 50 seconds of Ten Desires with Spirit World off | 35.18 ms | 22.19 ms | 36.9% |
| Read the same track with Spirit World on | 56.83 ms | 38.39 ms | 32.5% |
| Export three passes of the PCM track to WAV | 246.72 ms | 74.39 ms | 69.8% |
| Paint 100 changes to a small overlay | 134.37 ms | 9.47 ms | 93.0% |

Archive discovery uses directory entry types and checks metadata separately for links and unknown types. The game data reader extracts bit fields from buffered bytes. Queue preparation still loads every playlist, and its timing ranges overlapped.

The audio probe opened `th13_01.wav` and hashed 4,410,000 interleaved samples per mode outside the Windows mixer. Both hashes matched the original build. The player now mixes stereo channels together and uses the exact 2:1 mapping when both the intro and loop lengths support it.

Exports read PCM in blocks, apply gain only within the fade, and reuse the open source for repeated passes. In a separate Shuusou Gyoku test, exporting three passes of `sh01_01.mid` to WAV fell from **2,149 ms to 736 ms** (median of three warm exports per build). The MIDI loop uses the existing temporary PCM cache. Both export probes used a 2.5-second fade and produced matching file checksums across builds for each track.

The renderer probe alternated adding and removing an 80 × 20 overlay on a 640 × 480 scene containing 22 text rows. It measured geometry comparison and software painting. The final pixel hashes matched. A fractional-DPI test also compares each incremental frame against a full repaint as a layer appears, its clipping rectangle moves, and the layer disappears.

The Windows desktop benchmark ran twice per release in alternating pair order with four seconds per state. Each run verified playback, minimize and restore, 11 or 12 switches, and stop. CPU readings varied widely, including at idle. During switching, the sampled peak working set rose from 32.9–33.1 MiB to 37.2–37.4 MiB. Peak private commit was 9.53–9.58 MiB before and 9.45–9.48 MiB after. These short runs leave the cause of the working set difference unresolved.

The release build, 53 standard tests and 12 installed-fixture tests passed. Four more tests require the PMDWin DLL, which was unavailable.

### Total working-set follow-up

The earlier switching result of 32.9–33.1 MiB before and 37.2–37.4 MiB after was revisited using the preserved `c20f90a` release (`target/perf/dec17-pass/original-player.exe`, SHA-256 `1c5823eaec5cf25635fcb2a0f54c6de5e13c803a59d3700466871f5fe47efcc5`) and the release including the MIDI changes (SHA-256 `a7f0d97f20a091f241e257e7e323bc681a9efb14642b64efa2e347314927a794`).

Three fresh-launch pairs ran in before/after, after/before, before/after order. Both builds used the same isolated 24-track PCM fixture and four seconds per state. On this desktop, every switching sample completed two UI Automation-verified switches. The total working set and private commit columns are medians of sampled peaks. Private resident and executable image columns are medians of the page snapshots at the end of each state.

| Scenario | Total working set before → after (MiB) | Private commit before → after (MiB) | Private resident before → after (MiB) | Shareable main executable pages before → after (MiB) |
| --- | ---: | ---: | ---: | ---: |
| Idle | 37.32 → 37.37 | 10.49 → 10.38 | 8.75 → 8.78 | 2.754 → 2.762 |
| Playing | 40.05 → 40.07 | 11.10 → 11.15 | 9.32 → 9.32 | 2.988 → 2.992 |
| Minimized | 37.70 → 37.62 | 8.71 → 8.76 | 6.95 → 6.87 | 3.000 → 3.000 |
| Switching | 40.36 → 40.53 | 11.50 → 11.61 | 9.56 → 9.73 | 3.027 → 3.035 |
| Stopped | 40.44 → 40.45 | 11.46 → 11.45 | 9.63 → 9.51 | 3.047 → 3.059 |

The 4 MiB increase did not recur. Across the three pairs, switching peak differences were +0.35, +0.05 and −0.12 MiB. The median increase of 0.17 MiB is almost entirely private resident pages, and peak private commit increased by 0.11 MiB. The main executable grew by 90.5 KiB on disk, and resident executable pages during switching increased by 8 KiB at the median. The difference in absolute working-set levels and verified switch counts between audit runs makes direct comparison of the older and newer absolute figures inappropriate.

A fourth pair forced exactly 12 verified track switches, matching the higher switch count of the original audit. Switching peak working set decreased from 40.67 to 40.61 MiB, peak private commit from 11.74 to 11.69 MiB, and end-of-state private residency from 9.891 to 9.793 MiB. Shareable executable pages rose from 3.023 to 3.039 MiB. The stopped working set decreased from 40.65 to 40.49 MiB. This run provides no indication that repeated switching accumulates additional resident memory relative to the baseline.

Archived page snapshots from December 12 (`target/perf/working-set-isolated.csv`) also recorded two launches from the same `followup-after-image/touhou_bgm_player.exe` path. Total resident pages differed by 5.45 MiB (33.59 to 39.04 MiB). Private resident pages differed by 0.03 MiB (7.39 to 7.42 MiB), while shareable executable `.text` and `.rdata` pages differed by 4.51 MiB (1.87 to 6.38 MiB). This establishes that multi-MiB variation in executable residency occurred in earlier measurements without comparable private allocation growth. The December 17 original switching samples lack page-level snapshots, so their precise source cannot be recovered retrospectively.

The follow-up collects `QueryWorkingSet` snapshots, classifies shareable pages by mapped filename and the player's PE sections, and aggregates non-shareable pages as private. The API's Shared bit indicates that a page is shareable. This does not establish how many other processes currently share it. The snapshots are observational and do not trim or prefault the player's pages.

```powershell
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -Seconds 4 -Trials 3 -WorkingSetDetailCsv ./target/working-set-detail.csv
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -Seconds 2 -Trials 1 -SwitchCount 12 -WorkingSetDetailCsv ./target/working-set-12-switches.csv
```

Raw per-run summaries and page snapshots are in `target/perf/ws-regression`. The measurements support retaining the existing production changes. There is no evidence of a persistent 4 MiB private allocation regression from this workload.

## December 13, 2026 re-audit

The Windows release built from `cb33322` plus the working-tree Seihou changes is **7,699,456 bytes (7.34 MiB)**. It is 814,080 bytes (11.8%) larger than the 6,885,376-byte executable preserved from the earlier audit. The new executable's SHA-256 is `91f27780da42b98b3c0e128353bc5ff63dc2fecccb540f82f74a06be39c78686`. The comparison spans intervening library, search, and playback changes as well as the Seihou support. The release was built offline with Rust 1.100.1.

### Paired Windows PCM playback

The benchmark ran three pairs of fresh launches on Windows build 26200, reversing the build order in the second pair. Each launch used isolated settings and the same 24-track looped stereo ZWAV fixture at 44.1 kHz. Playback ran at zero volume. The table shows the median of three eight-second samples per build. The script records sampled peaks for private commit and total working set, and an end-of-sample snapshot for private resident memory. Each switching sample completed four UI Automation-verified changes.

| Scenario | CPU-ms/s previous → current | Private commit MiB previous → current | Private resident MiB previous → current | Total working set MiB previous → current |
| --- | ---: | ---: | ---: | ---: |
| Idle | 0.00 → 0.00 | 9.89 → 10.35 | 8.27 → 8.73 | 40.65 → 41.89 |
| Visible playback | 5.70 → 7.60 | 10.80 → 11.15 | 8.91 → 9.36 | 43.28 → 44.45 |
| Minimized playback | 7.58 → 1.90 | 8.38 → 8.66 | 6.51 → 6.87 | 40.83 → 41.97 |
| Switching | 9.93 → 16.50 | 11.23 → 11.66 | 9.33 → 9.64 | 43.66 → 44.85 |
| Stopped | 0.00 → 1.94 | 11.15 → 11.61 | 9.36 → 9.55 | 43.70 → 44.66 |

Switching CPU was higher in all three pairs. The previous executable ranged from 9.86 to 11.54 CPU-ms/s and the current executable ranged from 14.78 to 28.13 CPU-ms/s. The median difference is 0.66 percentage points of one logical core. This workload includes painting, audio, settings writes, and the player's response to UI Automation. Attribution and switch latency require separate measurements. The visible, minimized, and stopped CPU ranges overlap between builds. Median private residency rose by 0.19 to 0.46 MiB across the five states.

Three fresh current-build trials measured time from a posted native click to the first detected PCM frame in WASAPI process loopback. First play had a median of 55.32 ms (46.57–58.00 ms), and resume had a median of 51.14 ms (50.28–57.64 ms). Audio was present at all 205 minimized probes across three seven-second samples. The probes run roughly every 100 ms, so these samples can miss shorter gaps.

On the interactive Explorer desktop, one eight-second tray-hidden run measured 35.01 MiB peak total working set, 6.47 MiB peak private commit, and 4.96 MiB private resident memory at the end of the sample. A separate seven-second run detected audio at all 67 tray-hidden probes. Both runs verified Explorer icon registration and restored the same playing track through the notification icon. These are current-build spot checks.

```powershell
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -Seconds 8 -Trials 3 -PrivateWorkingSet
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -StartupLatency -Seconds 7 -Trials 3
```

### Seihou source costs

An optimized probe measured the installed soundtracks with a warm filesystem cache and the default Windows General MIDI bank. Each value is the median of five runs after one warm-up. Playlist loading covers all tracks. The other columns use the first track with repeats enabled and measure the source directly, outside the UI and WASAPI.

| Soundtrack | Tracks | Playlist load | Source open at start | Source open at 30 s | Decode first 10 s after open |
| --- | ---: | ---: | ---: | ---: | ---: |
| Shuusou Gyoku MIDI | 20 | 17.87 ms | 51.30 ms | 297.67 ms | 70.16 ms |
| Kioh Gyoku WAV | 10 | 0.42 ms | 0.03 ms | 0.07 ms | 5.61 ms |
| Banshiryuu C67 loose Vorbis | 19 | 1.38 ms | 1.03 ms | 6.88 ms | 25.97 ms |
| Banshiryuu C74 packed Vorbis | 32 | 1,974.28 ms | 27.45 ms | 31.86 ms | 23.47 ms |

- **Shuusou Gyoku MIDI.** A new source loads the instrument bank and renders from the start of the score to reach a seek target. When repeats are enabled, it retains the loop's stereo PCM as it renders the first pass. The full sample payload ranges from 2.76 to 19.63 MiB across the 20 installed tracks, plus any spare vector capacity and synthesizer memory. Later passes read the cached samples. Preparing a replacement source can overlap the old source's lifetime.
- **Banshiryuu C74 packed Vorbis.** Opening the playlist range-decodes and verifies 44.9 MiB of Ogg members to read their metadata. The direct Open path does this on the UI thread. The temporary buffers are processed one member at a time. Opening or seeking a track decodes its whole archive member again and keeps the resulting compressed Ogg in memory for the source's lifetime. The largest member in this installation is 3.23 MiB. C67 uses file-backed Vorbis readers.
- **Existing Vorbis streams.** The shared decoder now boxes its backing reader to support both files and in-memory Ogg members. The source adds one reader allocation and dispatches reads and seeks through that reader. The isolated Vorbis timings further down describe the earlier buffer change.
- **Library indexing and export.** Search and shuffle both load archive playlists. Their workers check cancellation between games, so an in-progress C74 playlist load can finish after cancellation. Archive export opens a fresh source for each pass. This reloads the MIDI bank and renders up to the loop point for later MIDI passes, or decompresses the full Ogg member for each C74 pass.

### Library indexing and shuffle

The same optimized probe measured current-build queue and index preparation over five warm runs. Library discovery and loading the Music Room catalog were outside the timed section. The query column is the median of the per-run means for two text queries (`reimu` and `imperishable night`) and the Boss themes filter, each performed 100 times per run.

| Library | Folders | Tracks | Shuffle queue preparation | Search index build | Mean query time |
| --- | ---: | ---: | ---: | ---: | ---: |
| Touhou Project | 34 | 896 | 255.47 ms | 257.37 ms | 6.75 µs |
| Seihou Project | 4 | 81 | 2,009.35 ms | 1,995.81 ms | 0.59 µs |

C74 playlist loading alone takes about as long as the full Seihou queue and index builds. The installed Touhou track count differs from the earlier shuffle workload.

### Re-audit verification

The Windows release built successfully. All 50 standard tests and 12 fixture tests passed, including playback advancement, seek and loop checks, export, and all four Seihou installations. Four PC-98 tests that require the matching PMDWin DLL were skipped.

### Seihou optimization pass

C74 now keeps the last successfully verified playlist in memory and reuses a single decompression buffer when building it. The cache checks the canonical path, file length, modification time, and freshly decoded member index. The first load still verifies every Ogg member. Each playback source also verifies its own member when it opens.

On the installed C74 archive, a repeated load dropped from **1,789.35 ms to 0.31 ms**, using the median of five calls after the first load in each process. The first calls took 1,775.17 ms and 1,972.37 ms, respectively. The repeated-load speedup comes from skipping the Ogg member scan on a cache hit.

MIDI loop playback now uses the same spill cache as PC-98. The longest installed loop kept **64 KiB** of its **19.63 MiB** PCM payload in memory and spilled 19.56 MiB to a temporary file. The synthesizer is released after the first pass finishes. If the spill file cannot be opened, the source falls back to storing the loop in memory.

The longest MIDI loop produced identical PCM hashes on the first pass, the following full loop, and a sample window after a 30-second seek. These source-level timings are the median of three warm runs and include hashing for the full passes.

| MIDI workload | Before | After |
| --- | ---: | ---: |
| Render first 122.5 seconds | 2,937.52 ms | 3,280.29 ms |
| Replay 116.7 seconds from the loop cache | 32.14 ms | 48.01 ms |
| Open source at 30 seconds | 1,215.87 ms | 1,358.83 ms |

The MIDI change trades memory for temporary-file I/O. Rendering and playback measurements here were taken outside WASAPI. The paired PCM switching result above spans earlier revisions and still needs attribution.

The optimized Windows release is 7,763,968 bytes (7.40 MiB) with SHA-256 `d5d235f2f8e2677817df9e9c4f226610e190e3741c7b6d3d7649dc025f51075c`. The release build, all 50 standard tests, and the installed Seihou fixture passed. The fixture checks that MIDI loop playback matches linear decoding beyond the spill boundary.

### MIDI instrument-bank residency

Interactive MIDI playback now renders ahead into the bounded PCM cache and releases the synthesizer and its instrument bank as soon as the render finishes. Seeks, loop-count changes, and output-device changes reuse that render while the track is active. Playback can begin from the first buffered frames. An early seek beyond the rendered audio waits at the requested position until those samples are ready. The cache stores the whole rendered track on disk, including the intro. If the spill file is unavailable, playback uses the direct synthesizer.

A separate Windows process probe measured the instrument-bank load before rendering any MIDI. Loading the default Windows General MIDI DLS bank added 5.75 MiB of private commit on top of the synthesizer. Loading the tested GeneralUser GS SoundFont added 32.31 MiB. This accounts for the sustained memory difference even when the loop PCM is already on disk. The full bank is still needed temporarily while the score renders.

The Windows player ran the first installed Shuusou Gyoku track at zero volume, with fresh launches of the previous and updated releases for each bank. The steady playback figures are the mean of the last four samples in one eight-second run per release and bank. Peak private commit is the highest sampled value during the run.

| Instrument bank | Steady private commit before → after | Steady working set before → after | Peak private commit before → after |
| --- | ---: | ---: | ---: |
| Windows General MIDI DLS | 18.22 → 12.66 MiB | 49.83 → 45.68 MiB | 18.22 → 18.49 MiB |
| GeneralUser GS SF2 | 45.78 → 12.44 MiB | 78.72 → 45.75 MiB | 45.78 → 45.97 MiB |

The release build and all 50 standard tests passed. The installed Seihou fixture verified the new buffered playback path against linear MIDI decoding across the loop boundary and into the disk-backed portion of the cache.

## Earlier audits

### Windows release benchmark

The baseline was built from the existing working tree, including the New Classic changes already present. The test used a 24-track synthetic stereo ZWAV archive at 44.1 kHz, with a one-second intro and a nonzero native loop point. Windows UI Automation drove the app at zero volume and confirmed playback, successive track changes, and stop. Each row is the median of three 12-second samples. CPU time is per second of elapsed time, so 10 CPU-ms/s is 1% of one logical core. The memory columns show the median of the peak sampled value in each run.

| Scenario | CPU-ms/s before | CPU-ms/s after | Private MiB before | Private MiB after | Total working set MiB before | Total working set MiB after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle with the playlist open | 0.00 | 0.00 | 9.64 | 9.96 | 35.25 | 40.09 |
| Visible playback | 14.20 | 11.66 | 10.82 | 10.76 | 38.35 | 42.74 |
| Minimized playback | 5.17 | 5.18 | 8.69 | 8.32 | 36.18 | 40.25 |
| Switching between two tracks | 25.44 | 12.16 | 11.28 | 11.38 | 38.80 | 43.09 |
| Stopped after switching | 1.29 | 1.29 | 11.30 | 11.09 | 38.82 | 42.91 |

The software renderer now consumes the shapes from egui without cloning them. It compares the old and new geometry, clears the affected scanlines, and redraws the intersecting geometry in paint order. It still presents the entire cached bitmap for Windows redraw requests. Changes to window size, DPI, and textures force a full repaint. Tests compare the incremental output with a full repaint at fractional DPI, including overlapping geometry and a removed shape.

The first runs showed a roughly 4 MiB increase in total working set. A shorter paired run separated private resident memory from the total. Private working set changed from 8.09 to 8.37 MiB at idle, 8.98 to 8.85 MiB during visible playback, 6.85 to 6.44 MiB when minimized, and 9.17 to 9.23 MiB during switching. Both builds processed three verified switches in that run. Most of the increase in total working set was in non-private resident pages. The CPU savings during playback and switching justify the small private-memory differences observed here.

Run the benchmark from Windows PowerShell with an audio output device and a desktop session. Build and copy each release executable before replacing it with the next revision. The script uses isolated settings and a temporary archive. It emits machine-readable rows, with optional private working-set snapshots via Windows performance counters.

```powershell
cargo build --release --offline
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe |
    Export-Csv -NoTypeInformation ./target/performance.csv
```

### Shuffle library

The shuffle worker now loads playable entries directly into its queue. It previously built the search index, allocated normalized search keys for every track, and cloned the entries into a temporary list per game before discarding that index.

An optimized Rust comparison used the installed library with 34 folders and 909 tracks. Both paths returned the same paths and filenames in the same order. Timing is the median of five runs after one warm-up per path. A separate pass counted allocation requests and peak live bytes on the worker thread.

| Measurement | Before | After |
| --- | ---: | ---: |
| Queue preparation | 257.89 ms | 242.17 ms |
| Allocation requests | 67,341 | 60,839 |
| Peak live allocation | 4,266,690 bytes | 4,263,370 bytes |
| Live allocation at return | 1,427,869 bytes | 1,431,286 bytes |

The approximately 3 KiB increase at return was measured before the worker's vector was converted to the playback queue. Peak allocation decreased slightly. Archive parsing and queue shuffling are still required.

The final Windows executable started Shuffle library from the installed collection and returned to the starting track after Next followed by Previous.

### Remaining costs

| Area | Finding and disposition |
| --- | --- |
| Idle and playback UI | Idle reached zero accounted CPU. Visible playback still rebuilds the egui widget tree and tessellates it to compare geometry. Text formatting, text layout, and temporary mesh allocations occur on progress frames. The retained scene is released on minimize along with the framebuffer. The font atlas stays ready for restoration. |
| Minimized and paused playback | The seek bar stops requesting periodic frames on minimize. The transport now waits for source completion and control messages. A paused session retains its open output and playback state for immediate resume. |
| Track switching | A new decoder and sink are prepared while the current track can still play. Queued sources release their decoder if replaced before the mixer pulls a sample. Switches also copy small metadata and persist changed selections with a temporary settings write and rename. The benchmark verified each new UI title after an 80 ms settling interval. It did not measure acoustic onset. |
| PCM and standalone files | Archive PCM streams through a bounded reader. Opening an archive source also clones the track metadata, including strings the PCM iterator does not use. Standalone compressed audio can open twice to build a looping decoder and may decode to count exact frames for finite repeats or fades. These costs were identified from the source. Their contribution to switch latency was not isolated. |
| Mixer and timeline | The source publishes its position for each sample. Finite playback also converts the sample count to a frame and applies the fade schedule. Publishing less frequently or changing the arithmetic would need sample-level verification for seeks and fade boundaries as well as a CPU benchmark. |
| Vorbis and Opus | Vorbis reuses its interleaved PCM buffer. Lewton still allocates internal decode scratch, and Ogg still allocates packet data. The New Classic decoder still returns an owned PCM vector per packet. Vorbis seeks and Opus loop jumps rebuild decoder state using preroll. |
| PC-98 | The first 64 KiB of rendered audio stays in memory and the tail spills to a temporary file to support seeking and looping. The active decoder and current PCM are retained across seeks on the same score. Background duration scans serialize and check cancellation between scores. Reducing the startup buffer or changing the render worker requires measuring underruns and cold-start latency on the original files. |
| Library, search, and saved lists | Search retains its searchable keys, indexed playlists, and the last query results until invalidation. Saved-track resolution caches archive lists for the duration of a resolve operation. The shuffle worker only builds the queue. |
| Export and integrations | Export wakes the UI on events and also schedules progress frames, including while minimized or waiting on a file conflict. Conflict handling polls for cancellation every 50 ms while blocked on a reply. Discord polls its IPC connection when connected, backs off when unavailable, and blocks when idle. Windows media controls are initialized on first playback and retained afterward. Audio device enumeration runs on request. The release playback benchmark left optional export and Discord activity disabled. |

The benchmark covers the Windows software renderer and PCM playback on one host. Standard minimize was verified. The baseline window stayed visible to Windows when the tray option was exercised in this desktop session, so a tray-specific sample could not be collected. The non-Windows renderer, paused-output overhead, active Discord IPC, PMDWin rendering, and export throughput need separate quantitative coverage.

### Verification

The Windows release build succeeded. The 41 standard tests and 11 additional fixture tests passed. The fixture tests covered track advancement without GUI frames, Spirit World switching, the installed Opus and Vorbis soundtracks, Touhou 6 loop points, Uwabami Breakers, FLAC PCM round-tripping, Touhou 1 looped export, and library navigation during playback.

### Follow-up audit

#### Packet allocation and buffer lifetime

Vorbis now converts only the frames playback will consume and reuses one interleaved PCM buffer. Seek and loop preroll still decode all required packets to preserve the overlap state. The release comparison alternated the two implementations in one executable and hashed every emitted sample from four installed Touhou 15.5 tracks. Allocation counts include decode scratch, compressed packets, and output buffers. Timing is the median of eight runs per implementation.

| Vorbis workload | Time before | Time after | Allocation requests before | Allocation requests after | Peak live bytes before | Peak live bytes after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 160 seconds of sequential audio | 339.84 ms | 350.47 ms | 502,532 | 492,040 | 260,986 | 266,111 |
| 24 end seeks and loop crossings | 246.77 ms | 230.67 ms | 455,352 | 449,376 | 264,776 | 263,540 |

Both PCM hashes matched. The sequential path spent about 0.07 ms more per second of decoded audio and used about 5 KiB more at peak. The retained change removes the output allocation on virtually every packet and speeds up loop and seek preparation in this workload.

New Classic now initializes its Opus decoder once on open. On 120 opens across four installed tracks, median time fell from 98.36 to 91.65 ms and allocation requests fell from 21,420 to 20,460. Peak live allocation remained 69,374 bytes. Sequential decode and loop-crossing hashes also matched. The current decoder API supplies an owned packet buffer. Deeper allocation reuse would require changing the decoder implementation or dependency. [ruopus decoder API](https://docs.rs/ruopus/0.1.2/ruopus/struct.OpusDecoder.html)

Finished export reports now release the export dialog's playlist reference as soon as the report arrives. The regression test found one owner retaining 2,048 entries before the fix and zero afterward, releasing 245,760 bytes of entry storage when the report is the last owner, plus the track data those entries own.

#### Playback completion notifications

Rodio's source teardown wakes the transport after the sink has accounted for completion. A position identity associates each message with its current track, seek, or output-device instance. The transport retains the single output drain deadline so submitted audio can finish playing. In 20 end-seek trials on WASAPI, median time to an inactive playback snapshot fell from 62.82 to 9.58 ms, including the seek and audio callback. The running transport has no periodic completion timer.

#### Renderer residency and tray measurement

Page-level snapshots of the pre-renderer and current-baseline executables reproduced a 2.42 MiB idle working-set increase. The mapped executable image accounted for 2.34 MiB of it and private pages accounted for 0.08 MiB. These snapshots attribute the reproduced difference to residency in the executable image. The larger difference in the earlier playback samples remains specific to those samples. [Windows working-set snapshots](https://learn.microsoft.com/en-us/windows/win32/psapi/working-set-information)

In repeat launches with isolated settings, executable residency varied even with the same binary. Two launches of the final executable reported 4.05 and 1.43 MiB resident from its `.text` section and 2.33 and 0.44 MiB from `.rdata`. Private residency was 7.42 and 7.39 MiB. The retained renderer data does not account for that multi-MiB swing.

The benchmark now finds the player by process ID and window title, avoiding untitled Windows input windows. The `-Tray` run requires an Explorer taskbar, waits for the player to hide, checks that it stays hidden through the sample, restores it through the tray callback, and verifies the same track is still playing. This bench session exposes no Explorer taskbar, so there are no tray-specific numbers. The `-Archive`, `-TrackIndex`, `-FirstTrack`, and `-SecondTrack` options allow attribution runs with installed audio.

#### Follow-up Windows playback sample

The same benchmark script ran against the preserved baseline and the final executable, using the synthetic looped ZWAV archive. Each build ran one eight-second sample per state and completed four verified switches. Private and total working-set figures are sampled peaks.

| Scenario | CPU-ms/s before | CPU-ms/s after | Private MiB before | Private MiB after | Total working set MiB before | Total working set MiB after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 0.00 | 0.00 | 10.05 | 10.20 | 40.76 | 40.89 |
| Visible playback | 21.05 | 7.64 | 10.83 | 10.79 | 43.33 | 43.34 |
| Minimized playback | 3.84 | 3.81 | 8.56 | 8.58 | 40.94 | 40.89 |
| Switching | 21.39 | 4.94 | 11.27 | 11.45 | 43.72 | 43.80 |
| Stopped | 0.00 | 1.91 | 11.27 | 11.12 | 43.75 | 43.62 |

These short process-level samples include the mixer, UI rendering, and Windows UI Automation. The large visible and switching CPU differences are descriptive. The decoder and completion benchmarks above isolate the effects of the changes. Acoustic onset, active Discord IPC, PMDWin, and a desktop tray session remain outside this follow-up's quantitative coverage.

The release build, 42 standard tests, and four installed-fixture tests passed. The fixture checks covered auto-advance without GUI frames, the Spirit World timeline, New Classic seek and loop samples, and the installed Twilight Frontier streams. The benchmark also ran successfully with an explicit archive and track index.

### Hidden playback and startup latency

The startup probe plays a quiet synthetic 1 kHz ZWAV tone with a phase-aligned native loop. It prepares process-filtered WASAPI capture before issuing Play, verifies silence before each command, and measures from posting the click to the first timestamped PCM frame above the signal threshold. The probe reads audio from the benchmark player process and saves timing data only. First-play trials each use a fresh player process. Resume trials pause and resume within that process. [Process loopback API](https://learn.microsoft.com/en-us/windows/win32/api/mmdeviceapi/nf-mmdeviceapi-activateaudiointerfaceasync) · [WASAPI packet timestamps](https://learn.microsoft.com/en-us/windows/win32/api/audioclient/nf-audioclient-iaudiocaptureclient-getbuffer)

| Native click to digital output | Trials | Median | Range |
| --- | ---: | ---: | ---: |
| First play | 6 | 55.1 ms | 47.4–56.8 ms |
| Resume after pause | 6 | 53.7 ms | 50.7–58.0 ms |

A separate UI Automation trial reached digital audio at about 2.06 s for both commands. The Invoke call itself took about 2.00 s in this desktop session, which makes that control path unsuitable for diagnosing ordinary startup latency here.

Two successful spot checks on the earlier baseline gave first-play times of 55–59 ms and resume times of 61 ms, rounded. Two other baseline attempts timed out before observing audio. These checks are insufficient for a before/after latency claim.

The player produced audio at all 204 probes across three seven-second minimized runs and all 204 probes across three seven-second Win32-hidden runs. Both workloads crossed the four-second track boundary and verified that the original track was still playing after restore. These probes are spaced roughly 100 ms apart. Short interruptions can fall between probes.

The sandbox desktop has no Explorer taskbar. The Win32-hidden run tests playback with the minimized window hidden directly. The Explorer registration, tray menu, and shell callback require a full desktop tray run. The onset measurements cover digital PCM at the process loopback capture point. Physical speaker, headphone, or Bluetooth onset requires a synchronized external capture.

```powershell
# Digital onset and playback while minimized
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -StartupLatency -Seconds 7
# Same onset probe with a real tray-hidden playback sample on an Explorer desktop
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -StartupLatency -Tray -Seconds 7
# Hidden-window playback without shell registration
./tools/benchmark-windows.ps1 -Exe ./target/release/touhou_bgm_player.exe -StartupLatency -HiddenWindow -Seconds 7
```

### Release size and Explorer tray verification

The Windows release executable is **6,885,376 bytes (6.57 MiB)**. Its SHA-256 is `60ff41edd1ff0457bd2dcd2071751f2eeda867389d6f6b7d70ecb404af36934e`.

The isolated command desktop lacked a taskbar. An approved run on the interactive Explorer desktop verified actual tray hide and restore. The benchmark minimized the playing window, verified that Explorer had registered the player's window and icon ID, and checked that the window stayed hidden during the sample. It invoked the real notification icon through Explorer, then verified that the same window was visible, the original track was still playing, and Explorer had removed the tray icon. This run supersedes the earlier hidden-window proxy for tray verification. [Windows notification icon lookup](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shell_notifyicongetrect)

All three eight-second tray trials passed. In a separate seven-second run, WASAPI loopback detected audio at all 68 probes while the player was tray-hidden, including across a native loop boundary. Explorer activation restored the player with the original track still playing.

| Player state | Total working set (MiB) | Private resident RAM (MiB) | Private commit (MiB) |
| --- | ---: | ---: | ---: |
| Idle with 24-track fixture open | 23.24 | 6.44 | 7.39 |
| Visible playback | 30.56 | 6.93 | 8.37 |
| Tray-hidden playback | 29.14 | 4.70 | 6.12 |
| Track switching after restore | 32.45 | 7.93 | 9.49 |
| Stopped after switching | 32.18 | 7.63 | 9.52 |

Each value is the median of three runs on the Explorer desktop. Total working set and private commit are sampled peaks within each run. Private resident RAM is the end-of-sample snapshot. The tray run's highest sampled working set was 37.45 MiB during switching across all three trials.

A separate eight-second ordinary minimized playback run on the same desktop measured 33.09 MiB total working set, 4.67 MiB private resident RAM, and 6.26 MiB private commit.
