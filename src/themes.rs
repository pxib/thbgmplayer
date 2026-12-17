use crate::player::PlaylistEntry;

pub struct Version {
    pub key: (&'static str, &'static str),
    pub title: &'static str,
    pub kind: &'static str,
}

const fn version(
    game: &'static str,
    track: &'static str,
    title: &'static str,
    kind: &'static str,
) -> Version {
    Version {
        key: (game, track),
        title,
        kind,
    }
}

// Relationships follow the Touhou Patch Center theme database. The archive
// member names for the Twilight Frontier ports come from tasofro/titles.rs.
// https://www.thpatch.net/wiki/Touhou_Patch_Center:List_of_music_themes/en
const FAMILIES: &[&[Version]] = &[
    &[
        version("th06", "th06_05", "Tomboyish Girl in Love", "Original"),
        version(
            "th09",
            "th09_07",
            "Adventure of the Lovestruck Tomboy",
            "Official arrangement",
        ),
        version(
            "th123",
            "st31",
            "Tomboyish Girl in Love",
            "Official arrangement",
        ),
    ],
    &[
        version("th06", "th06_11", "Lunar Clock ~ Luna Dial", "Original"),
        version(
            "th075",
            "02b",
            "Lunar Clock ~ Luna Dial",
            "Official arrangement",
        ),
    ],
    &[
        version(
            "th06",
            "th06_13",
            "Septette for a Dead Princess",
            "Original",
        ),
        version(
            "th075",
            "06a",
            "Septette for a Dead Princess",
            "Official arrangement",
        ),
        version(
            "th105",
            "st17",
            "Septette for a Dead Princess",
            "Official arrangement",
        ),
    ],
    &[
        version("th06", "th06_15", "U.N. Owen Was Her?", "Original"),
        version(
            "th175",
            "flandre1",
            "U.N. Owen Was Her?",
            "Official arrangement",
        ),
    ],
    &[
        version(
            "th08",
            "th08_12",
            "Lunatic Eyes ~ Invisible Full Moon",
            "Original",
        ),
        version(
            "th09",
            "th09_06",
            "Lunatic Eyes ~ Invisible Full Moon",
            "Reused theme",
        ),
        version(
            "th105",
            "st20",
            "Lunatic Eyes ~ Invisible Full Moon",
            "Official arrangement",
        ),
    ],
    &[
        version("th09", "th09_04", "Flowering Night", "Original"),
        version("th105", "st12", "Flowering Night", "Official arrangement"),
    ],
];

pub fn family(key: (&str, &str)) -> Option<&'static [Version]> {
    FAMILIES
        .iter()
        .copied()
        .find(|family| family.iter().any(|version| version.key == key))
}

pub fn version_for(key: (&str, &str)) -> Option<&'static Version> {
    FAMILIES
        .iter()
        .flat_map(|family| family.iter())
        .find(|version| version.key == key)
}

// Include both languages even when an installation supplies only one name.
// English names include the official New Classic names and common aliases.
pub fn aliases(key: (&str, &str)) -> &'static str {
    match key {
        ("th06", "th06_01") => "赤より紅い夢 A Dream More Scarlet than Red",
        ("th06", "th06_02") => "ほおずきみたいに紅い魂 A Soul as Red as a Husk Cherry A Soul as Scarlet as a Ground Cherry",
        ("th06", "th06_03") => "妖魔夜行 Apparitions Stalk the Night",
        ("th06", "th06_04") => "ルーネイトエルフ Lunate Elf",
        ("th06", "th06_05") | ("th123", "st31") => "おてんば恋娘 Lovestruck Tomboy Tomboyish Girl in Love Beloved Tomboyish Girl",
        ("th06", "th06_06") => "上海紅茶館 Shanghai Scarlet Teahouse Shanghai Teahouse Chinese Tea",
        ("th06", "th06_07") => "明治十七年の上海アリス Shanghai Alice of Meiji 17",
        ("th06", "th06_08") => "ヴワル魔法図書館 Voile the Magic Library",
        ("th06", "th06_09") => "ラクトガール 少女密室 Locked Girl The Girl's Sealed Room",
        ("th06", "th06_10") => "メイドと血の懐中時計 The Maid and the Pocket Watch of Blood",
        ("th06", "th06_11") | ("th075", "02b") => "月時計 ルナ・ダイアル Lunar Clock Luna Dial",
        ("th06", "th06_12") => "ツェペシュの幼き末裔 The Young Descendant of Tepes",
        ("th06", "th06_13") | ("th075", "06a") | ("th105", "st17") => "亡き王女の為のセプテット Septette for a Dead Princess",
        ("th06", "th06_14") => "魔法少女達の百年祭 The Centennial Festival for Magical Girls",
        ("th06", "th06_15") | ("th175", "flandre1") => "U.N.オーエンは彼女なのか？ U.N. Owen Was Her?",
        ("th06", "th06_16") => "紅より儚い永遠 An Eternity More Transient than Scarlet",
        ("th06", "th06_17") => "紅楼 Eastern Dream",
        ("th08", "th08_12") | ("th09", "th09_06") | ("th105", "st20") => "狂気の瞳 Lunatic Eyes Invisible Full Moon",
        ("th09", "th09_04") | ("th105", "st12") => "フラワリングナイト Flowering Night",
        ("th09", "th09_07") => "おてんば恋娘の冒険 Adventure of the Lovestruck Tomboy",
        _ => "",
    }
}

pub fn edition(entry: &PlaylistEntry) -> Option<&'static str> {
    if matches!(entry, PlaylistEntry::Archive { track, .. } if track.is_touhou_midi()) {
        return Some("MIDI soundtrack");
    }
    if !crate::new_classic::is_index(entry.path()) {
        return None;
    }
    let (bank, _) = entry.filename()?.split_once('/')?;
    match bank {
        "bgm" => Some("New Classic arrangement"),
        "bgm2" => Some("Classic soundtrack"),
        _ => None,
    }
}
