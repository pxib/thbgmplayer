# Touhou BGM Player

A Rust desktop and command-line player for Touhou ZWAV music archives. It streams tracks directly from the archive and uses the native loop points from the track index. The player also supports MP3, WAV, FLAC, and OGG files.

## Open a game

Use **Choose Library Folder** in the sidebar and select the folder containing your games. Click a game to browse its tracks while the current song keeps playing. Use **Refresh** or press **F5** to rescan the library and reload the open game.

Use the search box above the track list to find a track by title or filename across your library. Each result shows its game. Click a result to play it, or click **Clear** to return to the open game's track list.

Right-click a track in a game or search result to add it to **Favourites** or a custom playlist. To create a playlist, click **+** beside **Playlists** and enter a name. Each playlist can include tracks from multiple games. Use the menu beside a saved track to remove it or change its position in a custom playlist.

Saved tracks stay visible if their source goes missing. After moving a game, point the library at its new location and refresh. The player can reconnect when it finds a single folder with the original game folder name and the expected track files. Move any local track index override with the game. For a renamed installation, reopen the game and add its tracks from the new location.

The player remembers your library folder, volume, playback mode, last opened game, and selected track.

Run the desktop player, then click **Open Game Folder** or drop a Touhou game executable, game folder, or BGM archive onto the window. The player reads the track index from the game's data archive and shows Music Room titles when available. Click a track to play it.

~~~powershell
cargo run
~~~

Keep the game data archive (such as `th08.dat`) beside the BGM archive (such as `thbgm.dat`). The player reads the original files in place. Trial editions may use `thbgm_tr.dat`.

For a standalone BGM archive, you can still use a same-named `.fmt` file next to it, drop both files together, or use **Track index override**.

## PC-98 music

THBGM reads the FM tracks directly from Touhou 2–5 `.hdi` images. Select the collection with **Choose Library Folder** and pick an image in the sidebar, or drop an individual image onto the player. Tracks are listed by their original filenames, including alternate FM versions where present.

The track list fills in durations in the background when you open an image. For looping tracks, the duration covers the intro and one pass through the loop.

Playback on Windows requires C60’s [PMDWin 0.52](https://c60.la.coocan.jp/download.html). Put the matching `PMDWin.dll` next to the THBGM executable (`target\debug` for `cargo run`), or set `THBGM_PMDWIN_DLL` to its full path. Keep the collection’s `2608_*.WAV` rhythm samples beside the images. Playback starts as soon as the first audio buffer is ready. The seek bar and loop marker use PMDWin’s timing estimate while the audio renders. You can seek within the buffered portion as it grows.

Touhou 1 uses MDRV98. To play it in THBGM, open a folder of WAV recordings.

## Playback

Click a track or press **Play** to start. Previous and Next follow the game or saved playlist you started playing from. Use the seek bar during playback or while paused. The loop marker shows where playback returns at the end of the track.

- **Loop track** repeats the track indefinitely. Archive tracks with native loop points play the intro once, then repeat the loop section. Other tracks repeat from the start.
- **Play once** plays the selected track and stops.
- **Sequential** plays from the selected track to the end of the queue.
- **Shuffle** plays the selected track first, then plays the remaining tracks in random order once each. Previous follows that order in reverse.

| Shortcut | Action |
| --- | --- |
| **Space** | Play or pause |
| **Ctrl+Left / Ctrl+Right** | Previous or next track. Use **Command** on macOS. |
| **S** | Stop |
| **F5** | Refresh the library |

On Windows, system media controls support play, pause, stop, previous, and next during a playback session, including when another window has focus. You can also control the player from the Windows media panel.

## Command line

~~~powershell
cargo run -- gui "C:\Games\Touhou\th08.exe"
cargo run -- list "C:\Games\Touhou"
cargo run -- play "C:\Games\Touhou\thbgm.dat" --track 3
cargo run -- play "C:\Games\Touhou\thbgm.dat" --track 3 --once
cargo run -- list "C:\Games\Touhou\thbgm.dat" --fmt "C:\Indexes\thbgm.fmt"
cargo run -- play "C:\Music\track.flac"
cargo run -- play-all "C:\Music"
cargo run -- list "C:\Games\PC98\GAMES\th04e.hdi"
cargo run -- play "C:\Games\PC98\GAMES\th04e.hdi" --track 1
~~~

Track numbers start at 1. Omit `--track` to start with the first track. Press Ctrl+C to stop command-line playback.

Archive support covers ZWAV files with a 52-byte-record index and 16-bit PCM audio. Embedded indices can be read from PBG4, PBGZ, and THA1 game archives. Playback requires an audio output device.
