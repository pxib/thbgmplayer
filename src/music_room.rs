use crate::{player::PlaylistEntry, themes};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleLanguage {
    #[default]
    Japanese,
    English,
    Both,
}

impl TitleLanguage {
    pub const ALL: [Self; 3] = [Self::Japanese, Self::English, Self::Both];

    pub fn label(self) -> &'static str {
        match self {
            Self::Japanese => "Japanese",
            Self::English => "English",
            Self::Both => "Both",
        }
    }
}

#[derive(Default, Deserialize)]
struct Translation {
    japanese_title: Option<String>,
    english_title: Option<String>,
    english_commentary: Option<String>,
}

type PatchComments = HashMap<String, Vec<Option<String>>>;

#[derive(Deserialize)]
struct PatchData {
    titles: HashMap<String, String>,
    comments: HashMap<String, PatchComments>,
}

#[derive(Deserialize)]
struct SpinoffTitle {
    japanese: String,
    source: Option<String>,
}

const BUNDLED_ENGLISH: &str = include_str!("../music-room-data/en.json");
const SPINOFF_TITLES: &str = include_str!("../music-room-data/spinoff-titles.json");

#[derive(Default)]
pub struct MusicRoom {
    patch: HashMap<String, Translation>,
    local: HashMap<String, HashMap<String, Translation>>,
    spinoff_titles: HashMap<String, Vec<(String, String)>>,
}

impl MusicRoom {
    fn bundled() -> Self {
        let mut room = Self::default();
        let bundled: PatchData =
            serde_json::from_str(BUNDLED_ENGLISH).expect("bundled Music Room data must be valid");
        room.add_titles(bundled.titles);
        for (game, comments) in bundled.comments {
            room.add_comments(&game, comments);
        }
        room.add_spinoff_titles();
        room
    }

    pub fn load(patch: Option<&Path>, local: &Path) -> (Self, Vec<String>) {
        let mut room = Self::bundled();
        let mut warnings = Vec::new();
        if let Some(folder) = patch {
            let path = folder.join("themes.js");
            match read_json::<HashMap<String, String>>(&path) {
                Ok(titles) => room.add_titles(titles),
                Err(error) => warnings.push(error),
            }
            match fs::read_dir(folder) {
                Ok(children) => {
                    for child in children.flatten() {
                        let game = child.file_name();
                        let Some(game) = game.to_str().filter(|name| game_directory(name)) else {
                            continue;
                        };
                        let path = child.path().join("musiccmt.js");
                        if path.is_file() {
                            match read_json::<PatchComments>(&path) {
                                Ok(comments) => room.add_comments(game, comments),
                                Err(error) => warnings.push(error),
                            }
                        }
                    }
                }
                Err(error) => warnings.push(format!("{}: {error}", folder.display())),
            }
        }
        match local.try_exists() {
            Ok(true) => match read_json(local) {
                Ok(translations) => room.local = translations,
                Err(error) => warnings.push(error),
            },
            Ok(false) => {}
            Err(error) => warnings.push(format!("{}: {error}", local.display())),
        }
        (room, warnings)
    }

    pub fn translation_count(&self) -> usize {
        self.patch.len()
    }

    fn add_titles(&mut self, titles: HashMap<String, String>) {
        for (id, title) in titles {
            if !title.trim().is_empty() {
                self.patch.entry(id).or_default().english_title = Some(title);
            }
        }
    }

    fn add_spinoff_titles(&mut self) {
        let games: HashMap<String, HashMap<String, SpinoffTitle>> =
            serde_json::from_str(SPINOFF_TITLES).expect("bundled spinoff titles must be valid");
        for (game, titles) in games {
            let mut named_tracks = Vec::with_capacity(titles.len());
            for (id, title) in titles {
                if let Some(source) = title.source {
                    let source_title = self
                        .patch
                        .get(&source)
                        .and_then(|text| text.english_title.clone());
                    if let Some(source_title) = source_title {
                        self.patch
                            .entry(id.clone())
                            .or_default()
                            .english_title
                            .get_or_insert(source_title);
                    }
                }
                named_tracks.push((normalize_title(&title.japanese), id));
            }
            self.spinoff_titles.insert(game, named_tracks);
        }
    }

    fn add_comments(&mut self, game: &str, comments: PatchComments) {
        for (number, lines) in comments {
            let Ok(number) = number.parse::<u16>() else {
                continue;
            };
            let body = lines
                .iter()
                .map(|line| line.as_deref().unwrap_or(""))
                .filter(|line| line.trim() != "@")
                .collect::<Vec<_>>()
                .join("\n");
            if !body.trim().is_empty() {
                self.patch
                    .entry(format!("{game}_{number:02}"))
                    .or_default()
                    .english_commentary = Some(body.trim_matches('\n').to_owned());
            }
        }
    }

    fn local(&self, game: &str, track: &str) -> Option<&Translation> {
        self.local.get(game)?.get(track)
    }

    fn patch(&self, entry: &PlaylistEntry, game: &str, track: &str) -> Option<&Translation> {
        if self.patch.is_empty() {
            return None;
        }
        if let Some(id) = patch_id(entry, game, track) {
            return self.patch.get(&id);
        }
        self.patch.get(self.spinoff_id(game, entry.name())?)
    }

    fn spinoff_id(&self, game: &str, title: &str) -> Option<&str> {
        let titles = self.spinoff_titles.get(game)?;
        let title = normalize_title(title);
        let mut exact = titles.iter().filter(|(name, _)| *name == title);
        if let Some((_, id)) = exact.next() {
            return exact.next().is_none().then_some(id);
        }
        // Certain archives omit the subtitle. Constrain fallback to one title
        // within the game, and require one side to be the complete main title.
        let title_main = main_title(&title);
        let mut matches = titles
            .iter()
            .filter(|(name, _)| main_title(name) == title_main);
        let (name, id) = matches.next()?;
        (matches.next().is_none() && (name == title_main || title == title_main)).then_some(id)
    }

    pub fn titles<'a>(
        &'a self,
        entry: &PlaylistEntry,
        game: &str,
        track: &str,
    ) -> [Option<&'a str>; 2] {
        let local = self.local(game, track);
        let patch = self.patch(entry, game, track);
        let classic = th06_slot(game, track);
        [
            local
                .and_then(|text| nonempty(text.japanese_title.as_deref()))
                .or_else(|| classic.map(|index| TH06[index].0)),
            local
                .and_then(|text| nonempty(text.english_title.as_deref()))
                .or_else(|| patch.and_then(|text| nonempty(text.english_title.as_deref())))
                .or_else(|| classic.map(|index| TH06[index].1))
                .or_else(|| {
                    let (game, track) = entry.music_room_key()?;
                    themes::version_for((&game, &track)).map(|version| version.title)
                }),
        ]
    }

    pub fn english_commentary(&self, entry: &PlaylistEntry) -> Option<&str> {
        let (game, track) = entry.original_key()?;
        self.local(&game, &track)
            .and_then(|text| nonempty(text.english_commentary.as_deref()))
            .or_else(|| {
                self.patch(entry, &game, &track)
                    .and_then(|text| nonempty(text.english_commentary.as_deref()))
            })
    }

    pub fn display_title<'a>(
        &'a self,
        entry: &'a PlaylistEntry,
        language: TitleLanguage,
    ) -> Cow<'a, str> {
        let original = entry.name();
        let new_classic = crate::new_classic::is_index(entry.path());
        let has_native_title = entry.filename() != Some(original);
        if language == TitleLanguage::Japanese
            && self.local.is_empty()
            && !new_classic
            && has_native_title
        {
            return Cow::Borrowed(original);
        }
        let Some((game, track)) = entry.original_key() else {
            return Cow::Borrowed(original);
        };
        let [japanese, english] = self.titles(entry, &game, &track);
        let suffix = title_suffix(entry);
        let original_title = original.strip_suffix(suffix).unwrap_or(original);
        let japanese = if new_classic || entry.filename() == Some(original_title) {
            japanese.unwrap_or(original_title)
        } else {
            self.local(&game, &track)
                .and_then(|text| nonempty(text.japanese_title.as_deref()))
                .unwrap_or(original_title)
        };
        // The New Classic games already supply official English titles.
        let english = if new_classic {
            original_title
        } else {
            english.unwrap_or(japanese)
        };
        let title = match language {
            TitleLanguage::Japanese => japanese,
            TitleLanguage::English => english,
            TitleLanguage::Both if japanese != english && entry.filename() != Some(japanese) => {
                return Cow::Owned(format!("{japanese} / {english}{suffix}"));
            }
            TitleLanguage::Both => english,
        };
        if title == original_title {
            return Cow::Borrowed(original);
        }
        match suffix {
            "" => Cow::Borrowed(title),
            _ => Cow::Owned(format!("{title}{suffix}")),
        }
    }
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let error = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let contents = fs::read_to_string(path).map_err(|err| error(&err))?;
    serde_json::from_str(contents.trim_start_matches('\u{feff}')).map_err(|err| error(&err))
}

fn game_directory(name: &str) -> bool {
    name == "alcostg"
        || name.strip_prefix("th").is_some_and(|digits| {
            (2..=3).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn patch_id(entry: &PlaylistEntry, game: &str, track: &str) -> Option<String> {
    // thcrap uses Music Room slots, which can differ from archive member numbers.
    if let PlaylistEntry::Archive { track, .. } = entry {
        if let Some(number) = track.music_room_number.filter(|&number| number != 0) {
            return Some(format!("{game}_{number:02}"));
        }
    }
    let (game, number) = match (game, track) {
        ("alcostg", track) => (
            "alcostg",
            track.strip_prefix("alcostg")?.parse::<u16>().ok()?,
        ),
        ("th10", "th10_17") if entry.name().starts_with("プレイヤーズスコア") => {
            ("th10", 18)
        }
        ("th128", "th128_08") if entry.name().starts_with("プレイヤーズスコア") => {
            ("th128", 10)
        }
        ("th128", track) if track.starts_with("th12.8_") => {
            ("th128", track.strip_prefix("th12.8_")?.parse::<u16>().ok()?)
        }
        (game, track) => {
            let (prefix, number) = track.split_once('_')?;
            if prefix != game {
                return None;
            }
            (game, number.parse().ok()?)
        }
    };
    Some(format!("{game}_{number:02}"))
}

fn nonempty(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.trim().is_empty())
}

fn normalize_title(title: &str) -> String {
    title
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| match ch {
            '〜' => '~',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch),
            _ => ch,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

fn main_title(title: &str) -> &str {
    title.split_once('~').map_or(title, |(main, _)| main)
}

fn title_suffix(entry: &PlaylistEntry) -> &str {
    let title = entry.name();
    if matches!(entry, PlaylistEntry::Pc98 { .. }) {
        return title.rfind(" [").map_or("", |start| &title[start..]);
    }
    [" (Spirit World)", " (New Classic)", " (Classic)"]
        .into_iter()
        .find(|suffix| title.ends_with(suffix))
        .unwrap_or("")
}

fn th06_slot(game: &str, track: &str) -> Option<usize> {
    if let ("th06", Some(number)) = (game, track.strip_prefix("th06_")) {
        let index = number.parse::<usize>().ok()?.checked_sub(1)?;
        return (index < TH06.len()).then_some(index);
    }
    None
}

const TH06: [(&str, &str); 17] = [
    ("赤より紅い夢", "A Dream More Scarlet than Red"),
    ("ほおずきみたいに紅い魂", "A Soul as Red as a Husk Cherry"),
    ("妖魔夜行", "Apparitions Stalk the Night"),
    ("ルーネイトエルフ", "Lunate Elf"),
    ("おてんば恋娘", "Tomboyish Girl in Love"),
    (
        "上海紅茶館　～ Chinese Tea",
        "Shanghai Scarlet Teahouse ~ Chinese Tea",
    ),
    ("明治十七年の上海アリス", "Shanghai Alice of Meiji 17"),
    ("ヴワル魔法図書館", "Voile, the Magic Library"),
    (
        "ラクトガール　～ 少女密室",
        "Locked Girl ~ The Girl's Sealed Room",
    ),
    (
        "メイドと血の懐中時計",
        "The Maid and the Pocket Watch of Blood",
    ),
    ("月時計　～ ルナ・ダイアル", "Lunar Clock ~ Luna Dial"),
    ("ツェペシュの幼き末裔", "The Young Descendant of Tepes"),
    ("亡き王女の為のセプテット", "Septette for a Dead Princess"),
    (
        "魔法少女達の百年祭",
        "The Centennial Festival for Magical Girls",
    ),
    ("U.N.オーエンは彼女なのか？", "U.N. Owen Was Her?"),
    ("紅より儚い永遠", "An Eternity More Transient than Scarlet"),
    (
        "紅楼　～ Eastern Dream...",
        "Crimson Belvedere ~ Eastern Dream...",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::TrackIndex;
    use std::path::PathBuf;
    use std::sync::Arc;

    #[test]
    fn bundled_catalog_supports_title_search_and_commentary_without_a_patch() {
        let room = MusicRoom::bundled();
        let entry = PlaylistEntry::file(PathBuf::from("th20_02.wav"));
        let english = room.display_title(&entry, TitleLanguage::English);
        assert_ne!(english.as_ref(), entry.name());
        assert!(room.english_commentary(&entry).is_some());
        let title = english.into_owned();
        let index = TrackIndex::for_game(PathBuf::from("th20"), vec![entry].into(), &room);
        assert_eq!(index.matches(&title), vec![(0, 0)]);
    }

    #[test]
    fn bundled_catalog_matches_spinoff_archive_members_by_music_room_title() {
        let room = MusicRoom::bundled();
        let cases = [
            (
                "th075bgm.dat",
                "02b.wav",
                "月時計〜ルナ・ダイアル",
                "Lunar Clock",
                true,
            ),
            (
                "th105b.dat",
                "st12.ogg",
                "フラワリングナイト",
                "Flowering Night",
                false,
            ),
            (
                "th123b.dat",
                "st31.ogg",
                "おてんば恋娘",
                "Tomboyish Girl",
                false,
            ),
            (
                "th135.pak",
                "reimu1.ogg",
                "春色小径 ～ Colorful Path",
                "Spring Lane",
                true,
            ),
            (
                "th145.pak",
                "kasen1.ogg",
                "華狭間のバトルフィールド",
                "Battlefield",
                false,
            ),
            (
                "th155.pak",
                "reimu1.ogg",
                "二色蓮花蝶 ～ Red And White",
                "Lotus Butterfly",
                false,
            ),
            (
                "data.cga",
                "op.ogg",
                "水没した沈愁地獄",
                "Submerged Hell",
                false,
            ),
            (
                "albgm.dat",
                "alcostg06.wav",
                "呑んべぇのレムリア",
                "Lemuria",
                false,
            ),
        ];
        for (archive, member, japanese, english_query, has_commentary) in cases {
            let mut track =
                crate::bgm::Track::wave(member.to_owned(), 0, 16, 2, 44_100, None).unwrap();
            track.title = Some(japanese.to_owned());
            let entry = PlaylistEntry::Archive {
                path: Arc::from(Path::new(archive)),
                track: Arc::new(track),
                alternate: None,
            };
            assert_eq!(
                room.english_commentary(&entry).is_some(),
                has_commentary,
                "{archive}"
            );
            let index = TrackIndex::for_game(PathBuf::from(archive), vec![entry].into(), &room);
            assert_eq!(index.matches(english_query), vec![(0, 0)], "{archive}");
        }
    }

    #[test]
    fn loads_patch_and_local_translations_for_titles_search_and_commentary() {
        let root = std::env::temp_dir().join(format!(
            "thbgm-music-room-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let patch = root.join("lang_en");
        fs::create_dir_all(patch.join("th08")).unwrap();
        fs::write(
            patch.join("themes.js"),
            "\u{feff}{\"th08_03\":\"A Firefly at Night\"}",
        )
        .unwrap();
        fs::write(
            patch.join("th08/musiccmt.js"),
            r#"{"3":["","@","First paragraph.","","Second paragraph.",""]}"#,
        )
        .unwrap();
        let local = root.join("music-room.local.json");
        fs::write(
            &local,
            r#"{"th08":{"th08_03":{"japanese_title":"蛍のテーマ"}}}"#,
        )
        .unwrap();
        let (room, warnings) = MusicRoom::load(Some(&patch), &local);
        fs::remove_file(&local).unwrap();
        fs::remove_file(patch.join("th08/musiccmt.js")).unwrap();
        fs::remove_file(patch.join("themes.js")).unwrap();
        fs::remove_dir(patch.join("th08")).unwrap();
        fs::remove_dir(&patch).unwrap();
        fs::remove_dir(&root).unwrap();

        assert!(warnings.is_empty(), "{warnings:?}");
        let entry = PlaylistEntry::File {
            path: PathBuf::from("th08_03.wav"),
            title: Some("蠢々秋月".to_owned()),
            commentary: Some(Arc::from("原文")),
        };
        assert_eq!(
            room.display_title(&entry, TitleLanguage::Japanese),
            "蛍のテーマ"
        );
        assert_eq!(
            room.display_title(&entry, TitleLanguage::English),
            "A Firefly at Night"
        );
        assert_eq!(
            room.display_title(&entry, TitleLanguage::Both),
            "蛍のテーマ / A Firefly at Night"
        );
        assert_eq!(
            room.english_commentary(&entry),
            Some("First paragraph.\n\nSecond paragraph.")
        );
        assert_eq!(entry.commentary().map(AsRef::as_ref), Some("原文"));
        let index = TrackIndex::for_game(PathBuf::from("th08"), vec![entry].into(), &room);
        for query in ["Firefly", "蠢々秋月", "蛍のテーマ"] {
            assert_eq!(index.matches(query), vec![(0, 0)]);
        }
    }
}
