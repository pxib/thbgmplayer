# Touhou BGM Player

A Rust desktop player for Touhou music. It streams tracks directly from game archives and uses the native loop points when available. The player also supports MP3, WAV, FLAC, and OGG files.

Building requires Rust and a C++17 compiler. On Windows, install the MSVC C++ build tools, run `cargo build --release`, then open `target\release\touhou_bgm_player.exe` to launch the player without a console window.

## Inspiration

- [DTM9025/musicroom](https://github.com/DTM9025/musicroom) — inspiration for the block-based renderer AND tagging system!! <3
- [BearKidsTeam/thplayer](https://github.com/BearKidsTeam/thplayer) — the original inspiration for this project!!!!! <333
- [ReC98](https://github.com/nmlgc/ReC98) - investigation of pc-98 game source code and used it as a reference!!

## TBH

This project was developed entirely using Codex and Antigravity, with human-directed design, testing, and evaluation. It is freely available for everyone to use, study, modify, and distribute.

## Open a game

Open **Settings → Library** and choose the folder containing your games, or paste the folder path and click **Apply**. Click a game in the sidebar to browse its tracks while the current song keeps playing. Use **Refresh** or press **F5** to rescan the library and reload the open game.

Use the search box above the track list to find a track by title, character name, or filename across your library. Each result shows its game. Click a result to play it, or click **Clear** to return to the open game's track list.

Search accepts Japanese and English titles wherever both are available. Right-click a track in the starter catalog and choose **Related Versions** to play versions in your library or open source links for fan arrangements. The catalog includes Cirno's theme, along with selected themes for Sakuya, Remilia, Flandre, and Reisen.

Open **Advanced search** below the search box and select **This game only** to limit searches and filters to the open game. With no library configured, searches use the open game automatically. **Clear** resets the query and theme filter while keeping the selected scope.

Use **Filter** in Advanced search to find stage themes, boss themes, or character themes. Choose **Extra boss themes** and click **Shuffle results** to shuffle just those tracks. Stage and boss filters cover Touhou 4–8, the numbered shooters from 10 through 18, Touhou 20, and Fairy Wars. The character filter also includes cataloged fighting-game themes.

Choose **Imperishable Night route** to select the Stage 4 fight and Final A or Final B. **Play route** queues the stage and boss themes in game order through the ending and staff roll. Filtered queues use the current loop count and fade settings.

Tracks in the bundled [character theme catalog](src/character_themes.rs) show a dimmed character credit after the Music Room title. The catalog covers selected themes from Touhou 1 and 6–20, plus Touhou 14.5 and 17.5, including shared themes and alternate versions.

Right-click a track in a game or search result to add it to **Favourites** or a custom playlist. To create a playlist, click **+** beside **Playlists** and enter a name. Each playlist can include tracks from multiple games. Use the menu beside a saved track to remove it or change its position in a custom playlist.

Saved tracks stay visible if their source goes missing. After moving a game, point the library at its new location and refresh. The player can reconnect when it finds a single folder with the original game folder name and the expected track files. Move any local track index override with the game. For a renamed installation, reopen the game and add its tracks from the new location.

The player remembers your library folder, volume, playback mode, loop count, fade-out duration, last opened game, and selected track.

To open a source directly, click **Open Game Folder…**, browse to a folder or paste a path, then click **Load**. You can also drop a Touhou game executable, game folder, or BGM archive onto the window. The player reads the track index from the game's data archive and shows Music Room titles when available. Click a track to play it.

~~~powershell
cargo run
~~~

Keep the game data archive (such as `th08.dat`) beside the BGM archive (such as `thbgm.dat`). The player reads the original files in place. Trial editions may use `thbgm_tr.dat`.

For a standalone BGM archive, place a same-named `.fmt` file next to it, drop both files together, or set **Track index override** under **Open Game Folder… → Advanced**.

ZWAV support covers files with a 52-byte-record index and 16-bit PCM audio. Embedded indices can be read from PBG4, PBGZ, and THA1 game archives. Playback requires an audio output device.

For **Uwabami Breakers (黄昏酒場)**, keep `alcostg.dat` beside `albgm.dat`. Open the game folder, `alcostg.exe`, or `albgm.dat` to play all seven tracks with their original loop points. The game appears in the library as a spinoff.

## Bilingual Music Room

Under **Settings → Music Room**, choose **Japanese**, **English**, or **Both** for track titles. Search always checks both languages where available. When a translation is missing, the player uses the title supplied by the game or its filename.

THBGM includes an English title and commentary snapshot from [Touhou Patch Center contributors](music-room-data/README.md), available offline on first launch. To use a newer snapshot, select the `repos/thpatch/lang_en` folder inside a [Touhou Patch Center English patch installation](https://www.thpatch.net/wiki/Touhou_Patch_Center:Download), then click **Load translations**. The patch supplements the bundled data and takes precedence for matching entries. Press **F5** to reload updated local files.

Right-click a track and choose **View music commentary** to read the original commentary and any available English translation in the same window. Coverage follows the game and translation files you have.

The newer and older shooter spinoffs use the same translation catalog as the main games. Twilight Frontier collaborations match their named archive tracks against the Japanese Music Room titles. English coverage varies by game and track. The bundle also recognizes the available translation for Uwabami Breakers.

For tracks that need a manual entry, create `music-room.local.json` beside the THBGM executable. Use a game code and the source filename stem in lowercase. Any of the three translation fields can be omitted. Local entries supplement the patch and can supply translations for tracks such as PC-98 scores and fighting-game archive members.

```json
{
  "th04": {
    "st02": {
      "english_title": "Bad Apple!!"
    }
  }
}
```

## Touhou Koumakyou: New Classic

Open the TH06NC installation folder or `th06nc.exe`. The library lists it under the main games alongside the original Touhou 6. Choose **New Classic** or **Classic** above the track list. New Classic is selected by default, and the player remembers the selected soundtrack when you reopen it. Both soundtracks are available in library search and shuffle. Tracks use English Music Room titles and Japanese commentary from `data/th06IN.dat`. Playback, seeking, and export read the game's Opus files directly and use the loop points in `data/th06MD.dat`.

## Twilight Frontier collaborations

Open the game folder, executable, or music archive. Playback, seeking, and export read the original WAV or Vorbis members directly. Keep any companion PAK beside the main PAK to include its additional or updated tracks.

| Game | Music archive |
| --- | --- |
| TH7.5 · Immaterial and Missing Power | `th075bgm.dat` |
| TH10.5 · Scarlet Weather Rhapsody | `th105b.dat` |
| TH12.3 · Hisoutensoku | `th123b.dat` |
| TH13.5 · Hopeless Masquerade | `th135.pak`, `th135b.pak` |
| TH14.5 · Urban Legend in Limbo | `th145.pak`, `th145b.pak` |
| TH15.5 · Antinomy of Common Flowers | `th155.pak`, `th155b.pak` |
| TH17.5 · Sunken Fossil World | `data.cga` |

Hisoutensoku lists the tracks shipped in its own archive. Open Scarlet Weather Rhapsody for the tracks shared by the two games. The TH15.5 playlist omits the `_20.ogg` stage-select previews.

Track lists show the Japanese Music Room titles. Titles and commentary from the game catalogs take precedence over the bundled title mappings.

## Seihou Project

Choose the **Seihou Project** folder under **Settings → Library** to discover all four installations, including Banshiryuu C67 and C74 in nested folders. You can also open an individual game folder or executable.

| Game | Soundtrack source |
| --- | --- |
| Shuusou Gyoku | Original MIDI in `MUSIC.DAT` |
| Kioh Gyoku | `WAVE/kog_*.wav` with loop points from `MUSIC.DAT` |
| Banshiryuu C67 | `music/bsr_*.ogg` beside `bgdat.ac5` |
| Banshiryuu C74 | Vorbis tracks in `music.ac6` |

Shuusou Gyoku uses the Windows General MIDI bank by default. To choose a different instrument bank or play on another platform, place a General MIDI SoundFont named `gm.sf2` beside `MUSIC.DAT` or set `THBGM_MIDI_BANK` to the path of an SF2 or DLS file. The instrument bank determines how the MIDI sounds.

## 雪晶石 -Malice Eater-

Open the distribution folder (`雪晶石 -Malice Eater-`), the inner `雪晶石` game folder, `雪晶石.exe`, or `Sound.dat`. The player streams all 24 Vorbis tracks directly from `Sound.dat` (18 Music Room tracks with Japanese titles, composer commentary, and native loop points, plus 6 ending and event tracks). The game appears in the library under spinoffs.

## PC-98 music

THBGM reads the FM tracks directly from Touhou 1–5 `.hdi` images. The library lists the original Japanese editions from collections with separate English and Japanese images. Opening an English image from such a collection opens the matching Japanese image in the same folder. The track list shows Music Room titles. Hover over a title to see the score filename.

When both FM soundtracks are available, choose **FM 86** or **FM 26K** above the track list. FM 86 is selected by default, and the player remembers the selected soundtrack when you reopen it. Selecting a soundtrack changes the tracks being browsed. Both versions are available in library search and shuffle, and can be saved to playlists or exported as audio.

The track list fills in durations in the background when you open an image or change soundtracks. For looping tracks, the duration covers the intro and one pass through the loop.

Choose **Settings → Playback → PC-98 Renderer** for Touhou 2–5 playback and export, including FM 26K arrangements. Changing the renderer restarts the current Touhou 2–5 track and applies to new exports. Touhou 1 always uses MDRV98.

- **YM2608** is the default. It uses the built-in Rust PMD sequencer and [ymfm](https://github.com/aaronsgiles/ymfm) for FM and SSG. The [ymfm source and license](native/ym2608/ymfm/) are included in the repository.
- **PMDWin** is optional on Windows. Place C60’s [PMDWin 0.52](https://c60.la.coocan.jp/download.html) `PMDWin.dll` beside the player executable or set `THBGM_PMDWIN_DLL` to its full path. Match the DLL to the player's architecture. Reopen Settings to check again. PMDWin is grayed out if the player cannot load a compatible DLL. The player remembers your selection and falls back to YM2608 at startup if PMDWin is unavailable.

Keep the collection’s `2608_*.WAV` rhythm samples beside the images. The built-in renderer synthesizes any missing drums.

Playback starts with the first audio buffer. You can seek within the buffered portion as it grows.

## Windows MIDI soundtracks

Open Touhou 6, 7, 8 or 9 and choose **MIDI** beside **WAV** above the track list when playable MIDI scores are present in the original data archive. The selection changes the soundtrack being browsed; select a track to play it. MIDI tracks also appear in library search and shuffle, and can be saved to playlists or exported as audio.

The player uses the original MIDI loop controller events where available. Some editions contain empty MIDI placeholders, which are omitted. Tracks without loop events repeat from the beginning.

Touhou 8's full MIDI soundtrack and the seven MIDI arrangements retained in Touhou 9's game data are supported, including their empty key-signature metadata events.

MIDI playback uses the Windows General MIDI DLS bank by default. Place `gm.sf2` beside the game data archive or set `THBGM_MIDI_BANK` to a compatible SF2 or DLS file to choose a different instrument bank. The original MIDI arrangements were written for the Roland SC-88Pro, so the selected bank affects their sound.

## Playback

Click a track or press **Play** to start. Previous and Next follow the game or saved playlist you started playing from. Use the seek bar during playback or while paused. The loop marker shows where playback returns at the end of the track.

- **Loop track** uses infinite looping by default.
- **Play once** plays the selected track and stops.
- **Sequential** plays from the selected track to the end of the queue.
- **Shuffle** plays the selected track first, then plays the remaining tracks in random order once each. Previous follows that order in reverse.
- **Shuffle library** starts with the selected track, then shuffles tracks from across the configured game library once each. Previous follows that order in reverse. The library queue is prepared in the background.

In **Settings → Playback**, set **Loop count** to **Infinite**, enter a positive count under **Custom**, or choose **By playback mode** to use each mode’s default. A count of 1 plays one pass. Tracks with native loop points play the intro once and repeat the loop section. Other tracks repeat from the beginning. **Play once** always plays a single pass.

**Fade-out** can be disabled or set to 1, 3, 5, 10, or a custom number of seconds. The fade ends at the last frame of a finite playback run. A fade longer than the full run starts at the first frame.

Paired tracks from Touhou 13: Ten Desires appear once in the track list and start in their normal arrangement. The **Spirit World** checkbox switches arrangements with a short crossfade at the current position, including while paused.

| Shortcut | Action |
| --- | --- |
| **Space** | Play or pause |
| **Ctrl+Left / Ctrl+Right** | Previous or next track. Use **Command** on macOS. |
| **S** | Stop |
| **F5** | Refresh the library |

On Windows, system media controls support play, pause, stop, previous, and next during a playback session, including when another window has focus. You can also control the player from the Windows media panel.

On Windows, enable **Minimize to system tray** under **Settings → Window** to hide the player when you minimize it and keep playback running. Click the tray icon to restore the window. Right-click it for **Play**, **Pause**, or **Resume**, as well as **Previous**, **Next**, **Stop**, **Restore**, and **Quit**. If Windows puts the icon in the overflow area, open the **Show hidden icons** arrow on the taskbar.

### Discord Rich Presence (Windows)

Enable **Discord Rich Presence** under **Settings → Playback** to share the current track title and game name, when available, through the Discord desktop app. Under **Settings → Music Room → Track titles**, **English** shares the English title, and **Japanese** and **Both** share the Japanese title, using the usual fallbacks when a title is unavailable. Discord updates during playback when you change the language or reload translations. Pausing, stopping, or closing the player clears the activity.

The player comes with a Discord Application ID. To use a custom application, set `THBGM_DISCORD_APP_ID` to its Application ID before launching the player or building a release.

## Audio export

Right-click any available track and choose **Export track…**. To export a whole game or audio folder, open the **…** menu beside its title and choose **Export all tracks…**. In Favourites and custom playlists, choose **Export available tracks…** from the same menu.

Choose WAV, FLAC, MP3, OGG, Opus, AAC, AIFF, ALAC, or WavPack, an existing output folder, a positive loop count, and a fade-out duration. WAV and AIFF use 16-bit PCM at the source sample rate. MP3, OGG, Opus, and AAC let you choose an encoding bitrate. Compressed format exports require FFmpeg on `PATH`.

A loop count of 1 renders the intro and one loop pass. Additional passes start at the native loop point. Touhou 6 export reads loop points from a matching `.pos` file or the original game data archive when available. Tracks without loop points repeat from the beginning. The fade ends at the last frame, and zero seconds disables it.

The export window shows batch progress and lets you cancel while the player remains usable. Completed tracks stay in the output folder. Files with matching names can be skipped or replaced after confirmation. Duplicate names within a batch receive numbered suffixes.

On the **Tagging** tab, enable **Write audio tags** to embed the title, artist, album, track number, genre and Music Room commentary in exported files. Tags are prefilled using the available game and Music Room data. Choose Japanese, English or Both and select **Auto-fill tags** to regenerate them. Edit individual tracks in a batch, or apply the selected artist, album and genre to every track. WAV tags are written directly and the other formats use FFmpeg.

## Fan arrangements

Arrangement titles, credits, and release information are available offline. Source links open in a browser.

Right-click a track with catalog entries and choose **Fan Arrangements** to open its arrangements without starting playback. This is also available in search results, Favourites, and custom playlists.

The starter catalog is in [arrangements.json](arrangements.json). To add entries without rebuilding, create an `arrangements.local.json` file beside the executable (`target/debug` for `cargo run`) and restart the player. The local file uses the same JSON array format and adds to the bundled entries.

```json
[
  {
    "title": "Arrangement title",
    "artist": "Artist or circle",
    "originals": [
      { "game": "th09", "track": "th09_04" },
      { "game": "th06", "track": "th06_11" }
    ]
  }
]
```

Each entry needs at least one original. Add more game and track pairs to `originals` for arrangements based on several compositions. You can also add a `release` string and an HTTP or HTTPS `source_url`.

Use the game code and the original track's filename without its extension. For example, `th09_04.wav` uses game `th09` and track `th09_04`. A PC-98 score such as `ST02.M86` from `th04j.hdi` uses game `th04` and track `st02`, which also matches `ST02.M26`. For paired *Ten Desires* tracks, use the normal arrangement's filename stem. Identifiers are case-insensitive.
