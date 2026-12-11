# Discord game artwork

Touhou Patch Center's [Game covers category](https://www.thpatch.net/wiki/Category:Game_covers) lists official game cover files for the asset keys recorded in `sources.csv`. Its category page exposes 52 files; this manifest selects entries whose filenames correspond to supported Touhou game IDs.

The category page is readable, but direct downloads from this environment are blocked by the site's Cloudflare JavaScript challenge. No image files have been downloaded or resized yet. The manifest records each listed file page as the source URL and marks its download status. The category listing includes cover artwork for all listed IDs in the manifest; it does not establish coverage for every possible archive/game ID the player can open.

The Rich Presence code selects the lower-case `thNN` / `thNNN` key inferred from the game file or track name, and uses `thbgmplayer` when no game ID is found. Upload matching image keys to the Discord application's Rich Presence artwork. These files remain separate and are not bundled with the application.
