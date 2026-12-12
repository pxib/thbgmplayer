# CPU and memory audit

## Windows release benchmark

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

## Shuffle library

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

## Remaining costs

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

## Verification

The Windows release build succeeded. The 41 standard tests and 11 additional fixture tests passed. The fixture tests covered track advancement without GUI frames, Spirit World switching, the installed Opus and Vorbis soundtracks, Touhou 6 loop points, Uwabami Breakers, FLAC PCM round-tripping, Touhou 1 looped export, and library navigation during playback.

## Follow-up audit

### Packet allocation and buffer lifetime

Vorbis now converts only the frames playback will consume and reuses one interleaved PCM buffer. Seek and loop preroll still decode all required packets to preserve the overlap state. The release comparison alternated the two implementations in one executable and hashed every emitted sample from four installed Touhou 15.5 tracks. Allocation counts include decode scratch, compressed packets, and output buffers. Timing is the median of eight runs per implementation.

| Vorbis workload | Time before | Time after | Allocation requests before | Allocation requests after | Peak live bytes before | Peak live bytes after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 160 seconds of sequential audio | 339.84 ms | 350.47 ms | 502,532 | 492,040 | 260,986 | 266,111 |
| 24 end seeks and loop crossings | 246.77 ms | 230.67 ms | 455,352 | 449,376 | 264,776 | 263,540 |

Both PCM hashes matched. The sequential path spent about 0.07 ms more per second of decoded audio and used about 5 KiB more at peak. The retained change removes the output allocation on virtually every packet and speeds up loop and seek preparation in this workload.

New Classic now initializes its Opus decoder once on open. On 120 opens across four installed tracks, median time fell from 98.36 to 91.65 ms and allocation requests fell from 21,420 to 20,460. Peak live allocation remained 69,374 bytes. Sequential decode and loop-crossing hashes also matched. The current decoder API supplies an owned packet buffer. Deeper allocation reuse would require changing the decoder implementation or dependency. [ruopus decoder API](https://docs.rs/ruopus/0.1.2/ruopus/struct.OpusDecoder.html)

Finished export reports now release the export dialog's playlist reference as soon as the report arrives. The regression test found one owner retaining 2,048 entries before the fix and zero afterward, releasing 245,760 bytes of entry storage when the report is the last owner, plus the track data those entries own.

### Playback completion notifications

Rodio's source teardown wakes the transport after the sink has accounted for completion. A position identity associates each message with its current track, seek, or output-device instance. The transport retains the single output drain deadline so submitted audio can finish playing. In 20 end-seek trials on WASAPI, median time to an inactive playback snapshot fell from 62.82 to 9.58 ms, including the seek and audio callback. The running transport has no periodic completion timer.

### Renderer residency and tray measurement

Page-level snapshots of the pre-renderer and current-baseline executables reproduced a 2.42 MiB idle working-set increase. The mapped executable image accounted for 2.34 MiB of it and private pages accounted for 0.08 MiB. These snapshots attribute the reproduced difference to residency in the executable image. The larger difference in the earlier playback samples remains specific to those samples. [Windows working-set snapshots](https://learn.microsoft.com/en-us/windows/win32/psapi/working-set-information)

In repeat launches with isolated settings, executable residency varied even with the same binary. Two launches of the final executable reported 4.05 and 1.43 MiB resident from its `.text` section and 2.33 and 0.44 MiB from `.rdata`. Private residency was 7.42 and 7.39 MiB. The retained renderer data does not account for that multi-MiB swing.

The benchmark now finds the player by process ID and window title, avoiding untitled Windows input windows. The `-Tray` run requires an Explorer taskbar, waits for the player to hide, checks that it stays hidden through the sample, restores it through the tray callback, and verifies the same track is still playing. This bench session exposes no Explorer taskbar, so there are no tray-specific numbers. The `-Archive`, `-TrackIndex`, `-FirstTrack`, and `-SecondTrack` options allow attribution runs with installed audio.

### Follow-up Windows playback sample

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

## Hidden playback and startup latency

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

## Final release size and Explorer tray verification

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
