# English Music Room translations

The English translations in [en.json](en.json) are by Touhou Patch Center contributors and are distributed under [Creative Commons Attribution-ShareAlike 4.0 International](https://creativecommons.org/licenses/by-sa/4.0/). The [Touhou Patch Center server notice](https://www.thpatch.net/wiki/Touhou_Patch_Center:Servers/en) identifies the license for its hosted translation data.

The snapshot was retrieved on December 12, 2026. It combines [the upstream title table](https://srv.thpatch.net/lang_en/themes.js) and the Music Room commentary files listed in [the English patch manifest](https://srv.thpatch.net/lang_en/files.js). The files were combined into one JSON catalog with their translation strings preserved. THBGM removes Music Room title placeholders and joins the lines of commentary when displaying them.

The [music theme database](https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en) links to the source entries. Individual game Music Room pages, such as [Imperishable Night](https://www.thpatch.net/wiki/Th08/Music/en) and [Fossilized Wonders](https://www.thpatch.net/wiki/Th20/Music/en), provide the commentary and its translation history.

[spinoff-titles.json](spinoff-titles.json) matches Twilight Frontier's Japanese archive titles to the IDs used by the English catalog. It uses the [original title table](https://github.com/thpatch/TouhouThemeDB/blob/master/resources/themedb-ja.json) and [title redirects](https://github.com/thpatch/TouhouThemeDB/blob/master/includes/Title.php) from Touhou Patch Center's [TouhouThemeDB](https://github.com/thpatch/TouhouThemeDB). Alternate versions with an identical Music Room title use the same translation when the match is unambiguous.

THBGM's application code is distributed under its [MIT license](../LICENSE).
