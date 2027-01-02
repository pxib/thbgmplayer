use crate::bgm::{find_bgm_archive, game_label};
use crate::character_themes;
use crate::music_context::{self, ImperishableRoute, Role};
use crate::music_room::MusicRoom;
use crate::player::{archive_playlist, directory_playlist, PlaylistEntry};
use crate::themes::{self, Version};
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BrowseFilter {
    #[default]
    All,
    Stage(Option<u8>),
    Boss(Option<u8>),
    ExtraBoss,
    Character(Option<&'static str>),
    Route(ImperishableRoute),
}

impl BrowseFilter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All tracks",
            Self::Stage(_) => "Stage themes",
            Self::Boss(_) => "Boss themes",
            Self::ExtraBoss => "Extra boss themes",
            Self::Character(_) => "Character themes",
            Self::Route(_) => "Imperishable Night route",
        }
    }

    fn includes(self, music: &MusicContext) -> bool {
        match (self, music.role) {
            (Self::All, _) => true,
            (Self::Stage(filter), Some(Role::Stage(stage)))
            | (Self::Boss(filter), Some(Role::Boss(stage))) => {
                filter.is_none_or(|value| value == stage)
            }
            (Self::Boss(None | Some(1 | 2)), Some(Role::FirstTwoBosses)) => true,
            (Self::Boss(None | Some(6)), Some(Role::FinalSpell)) => true,
            (Self::ExtraBoss, Some(Role::Boss(music_context::EXTRA))) => true,
            (Self::Character(filter), _) => music.character.is_some_and(|credit| {
                filter.is_none_or(|character| {
                    character_themes::members(credit).any(|member| member == character)
                })
            }),
            _ => false,
        }
    }
}

#[derive(Default)]
struct MusicContext {
    role: Option<Role>,
    character: Option<&'static str>,
    th08_number: Option<u8>,
}

fn game_entries(folder: &Path) -> io::Result<Vec<PlaylistEntry>> {
    match find_bgm_archive(folder)? {
        Some(archive) => archive_playlist(&archive, None),
        None => Ok(directory_playlist(folder)),
    }
}

fn midi_entries(folder: &Path, entries: &[PlaylistEntry]) -> Vec<PlaylistEntry> {
    let Some(entry) = entries.first() else {
        return Vec::new();
    };
    if matches!(entry, PlaylistEntry::Archive { track, .. } if track.is_touhou_midi())
        || crate::new_classic::is_index(entry.path())
        || !entry
            .original_key()
            .is_some_and(|(game, _)| matches!(game.as_str(), "th06" | "th07" | "th08" | "th09"))
    {
        return Vec::new();
    }
    crate::bgm::midi_archive(folder)
        .and_then(|path| archive_playlist(&path, None).ok())
        .unwrap_or_default()
}

pub fn library_queue(
    folders: Vec<PathBuf>,
    keep_going: impl Fn() -> bool,
) -> Option<Vec<PlaylistEntry>> {
    let mut queue = Vec::new();
    for folder in folders {
        if !keep_going() {
            return None;
        }
        if let Ok(entries) = game_entries(&folder) {
            let midi = midi_entries(&folder, &entries);
            queue.extend(entries);
            queue.extend(midi);
        }
    }
    Some(queue)
}

pub struct IndexedGame {
    pub folder: PathBuf,
    pub name: String,
    pub entries: Arc<[PlaylistEntry]>,
    game_key: String,
    keys: Vec<String>,
    versions: Vec<(usize, &'static Version)>,
    music: Vec<MusicContext>,
}

impl IndexedGame {
    #[cfg(test)]
    fn new(folder: PathBuf, entries: impl Into<Arc<[PlaylistEntry]>>) -> Self {
        Self::with_music_room(folder, entries, &MusicRoom::default())
    }

    fn with_music_room(
        folder: PathBuf,
        entries: impl Into<Arc<[PlaylistEntry]>>,
        music_room: &MusicRoom,
    ) -> Self {
        let entries = entries.into();
        let mut name = game_label(&folder).into_owned();
        if matches!(entries.first(), Some(PlaylistEntry::Archive { track, .. }) if track.is_touhou_midi())
        {
            name.push_str(" · MIDI");
        }
        let original_name = folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy();
        let mut versions = Vec::new();
        let mut music = Vec::with_capacity(entries.len());
        let keys = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let mut context = MusicContext::default();
                let mut translated_titles = [None; 2];
                let aliases = entry.original_key().map_or("", |(game, track)| {
                    let key = (game.as_str(), track.as_str());
                    if let Some(version) = themes::version_for(key) {
                        versions.push((index, version));
                    }
                    // Early Windows archives use internal filenames that do not
                    // always match the Music Room's stage order.
                    let slot = match entry {
                        PlaylistEntry::Archive { track, .. }
                            if matches!(game.as_str(), "th07" | "th08") =>
                        {
                            track.music_room_number
                        }
                        _ => None,
                    };
                    let role_track = slot.map(|number| format!("{game}_{number:02}"));
                    context.role =
                        music_context::role(&game, role_track.as_deref().unwrap_or(&track));
                    context.character = character_themes::for_track(&game, &track, entry.name());
                    if game == "th08" {
                        context.th08_number = slot
                            .and_then(|number| u8::try_from(number).ok())
                            .or_else(|| {
                                track
                                    .strip_prefix("th08_")
                                    .and_then(|slot| slot.parse().ok())
                            });
                    }
                    translated_titles = music_room.titles(entry, &game, &track);
                    themes::aliases(key)
                });
                let theme = context.character.map_or_else(String::new, |credit| {
                    let members = character_themes::members(credit)
                        .collect::<Vec<_>>()
                        .join(" ");
                    format!("{credit}’s theme\n{members}")
                });
                music.push(context);
                format!(
                    "{}\n{}\n{theme}\n{aliases}\n{}\n{}",
                    entry.name(),
                    entry.filename().unwrap_or_default(),
                    translated_titles[0].unwrap_or_default(),
                    translated_titles[1].unwrap_or_default()
                )
                .to_lowercase()
            })
            .collect();
        let game_key = format!("{name}\n{original_name}").to_lowercase();
        Self {
            folder,
            name,
            entries,
            game_key,
            keys,
            versions,
            music,
        }
    }

    pub fn role(&self, track: usize) -> Option<Role> {
        self.music[track].role
    }
}

#[derive(Default)]
pub struct TrackIndex {
    games: Vec<IndexedGame>,
    characters: Vec<&'static str>,
    pub unavailable_games: usize,
}

fn collect_characters(games: &[IndexedGame]) -> Vec<&'static str> {
    games
        .iter()
        .flat_map(|game| &game.music)
        .filter_map(|music| music.character)
        .flat_map(character_themes::members)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl TrackIndex {
    #[cfg(test)]
    fn from_games(games: Vec<IndexedGame>) -> Self {
        let characters = collect_characters(&games);
        Self {
            games,
            characters,
            unavailable_games: 0,
        }
    }

    pub fn for_game(
        folder: PathBuf,
        entries: Arc<[PlaylistEntry]>,
        music_room: &MusicRoom,
    ) -> Self {
        let games = vec![IndexedGame::with_music_room(folder, entries, music_room)];
        let characters = collect_characters(&games);
        Self {
            games,
            characters,
            unavailable_games: 0,
        }
    }

    pub fn build(
        folders: Vec<PathBuf>,
        music_room: &MusicRoom,
        keep_going: impl Fn() -> bool,
    ) -> Option<Self> {
        let mut index = Self::default();
        for folder in folders {
            if !keep_going() {
                return None;
            }
            match game_entries(&folder) {
                Ok(entries) if !entries.is_empty() => {
                    let midi = midi_entries(&folder, &entries);
                    index.games.push(IndexedGame::with_music_room(
                        folder.clone(),
                        entries,
                        music_room,
                    ));
                    if !midi.is_empty() {
                        index
                            .games
                            .push(IndexedGame::with_music_room(folder, midi, music_room));
                    }
                }
                _ => index.unavailable_games += 1,
            }
        }
        index.characters = collect_characters(&index.games);
        Some(index)
    }

    pub fn game(&self, index: usize) -> &IndexedGame {
        &self.games[index]
    }

    pub fn all_entries(&self) -> Vec<PlaylistEntry> {
        self.games
            .iter()
            .flat_map(|game| game.entries.iter().cloned())
            .collect()
    }

    pub fn versions(&self, version: &Version) -> impl Iterator<Item = (&IndexedGame, usize)> {
        let key = version.key;
        self.games.iter().flat_map(move |game| {
            game.versions.iter().filter_map(move |&(index, candidate)| {
                (candidate.key == key).then_some((game, index))
            })
        })
    }

    pub fn matches(&self, query: &str) -> Vec<(usize, usize)> {
        self.browse(query, BrowseFilter::All)
    }

    pub fn characters(&self) -> &[&'static str] {
        &self.characters
    }

    fn route(&self, route: ImperishableRoute) -> Vec<(usize, usize)> {
        let numbers = route.numbers();
        let mut best = Vec::new();
        for (game_index, game) in self.games.iter().enumerate() {
            let rows: Vec<_> = numbers
                .iter()
                .filter_map(|&number| {
                    game.music
                        .iter()
                        .position(|music| music.th08_number == Some(number))
                        .map(|track| (game_index, track))
                })
                .collect();
            if rows.len() > best.len() {
                best = rows;
            }
            if best.len() == numbers.len() {
                break;
            }
        }
        best
    }

    pub fn browse(&self, query: &str, filter: BrowseFilter) -> Vec<(usize, usize)> {
        if let BrowseFilter::Route(route) = filter {
            return self.route(route);
        }
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        if terms.is_empty() && filter == BrowseFilter::All {
            return Vec::new();
        }
        let mut rows = Vec::new();
        let mut track_terms = Vec::with_capacity(terms.len());
        for (game_index, game) in self.games.iter().enumerate() {
            track_terms.clear();
            track_terms.extend(
                terms
                    .iter()
                    .copied()
                    .filter(|term| !game.game_key.contains(term)),
            );
            rows.extend(game.keys.iter().enumerate().filter_map(|(index, key)| {
                let music = &game.music[index];
                (filter.includes(music) && track_terms.iter().all(|term| key.contains(term)))
                    .then_some((game_index, index))
            }));
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_titles_filenames_and_game_names() {
        let game = IndexedGame::new(
            PathBuf::from("Imperishable Night"),
            vec![
                PlaylistEntry::File {
                    commentary: None,
                    path: PathBuf::from("th08_01.wav"),
                    title: Some("永夜抄 ～ Eastern Night".to_owned()),
                },
                PlaylistEntry::file(PathBuf::from("th08_02.wav")),
            ],
        );
        let index = TrackIndex::from_games(vec![game]);

        for query in ["EASTERN", "永夜", "TH08_01.WAV", "imperishable eastern"] {
            let results = index.matches(query);
            assert_eq!(results.len(), 1, "{query}");
            assert_eq!(results[0].1, 0);
        }
        assert_eq!(index.matches("imperishable").len(), 2);
        assert!(index.matches("spring").is_empty());
        assert!(index.matches("  ").is_empty());
    }

    #[test]
    fn imperishable_routes_follow_the_selected_fights_and_one_installation() {
        let index = TrackIndex::from_games(vec![
                IndexedGame::new(
                    "Trial".into(),
                    vec![PlaylistEntry::file("th08_02.wav".into())],
                ),
                IndexedGame::new(
                    "Imperishable Night".into(),
                    (1..=21)
                        .rev()
                        .map(|number| PlaylistEntry::file(format!("th08_{number:02}.wav").into()))
                        .collect::<Vec<_>>(),
                ),
            ]);
        for (powerful, final_b, fourth, finale) in [
            (false, false, 9, 14),
            (false, true, 9, 15),
            (true, false, 10, 14),
            (true, true, 10, 15),
        ] {
            let filter = BrowseFilter::Route(ImperishableRoute { powerful, final_b });
            let rows = index.browse("an unrelated search", filter);
            assert!(rows.iter().all(|&(game, _)| game == 1));
            let numbers: Vec<_> = rows
                .into_iter()
                .map(|(game, track)| index.game(game).music[track].th08_number.unwrap())
                .collect();
            assert_eq!(
                numbers,
                [2, 3, 4, 5, 6, 7, 8, fourth, 11, 12, 13, finale, 16, 19, 20]
            );
        }
    }

    #[test]
    fn theme_filters_distinguish_extra_phantasm_and_shared_character_credits() {
        let archive_entry = |path: &str, name: &str, title: Option<&str>| {
            let mut track = crate::bgm::Track::wave(name.to_owned(), 0, 4, 2, 44100, None).unwrap();
            track.title = title.map(str::to_owned);
            PlaylistEntry::Archive {
                path: Arc::from(Path::new(path)),
                track: Arc::new(track),
                alternate: None,
            }
        };
        let index = TrackIndex::from_games(vec![
                IndexedGame::new(
                    "Perfect Cherry Blossom".into(),
                    ["th07_09.wav", "th07_15.wav", "th07_16.wav", "th07_18.wav"]
                        .into_iter()
                        .map(|name| PlaylistEntry::file(name.into()))
                        .collect::<Vec<_>>(),
                ),
                IndexedGame::new(
                    "Fairy Wars".into(),
                    ["th12.8_08.wav", "th128_08.wav", "th12.8_03.wav"]
                        .into_iter()
                        .map(|name| PlaylistEntry::file(name.into()))
                        .collect::<Vec<_>>(),
                ),
                IndexedGame::new(
                    "Antinomy of Common Flowers".into(),
                    vec![archive_entry(
                        "th155.pak",
                        "theme.ogg",
                        Some("今宵は飄逸なエゴイスト(Live ver) ～ Egoistic Flowers."),
                    )],
                ),
            ]);
        assert_eq!(index.browse("", BrowseFilter::ExtraBoss), [(0, 2), (1, 0)]);
        assert_eq!(
            index.browse("", BrowseFilter::Stage(Some(music_context::EXTRA))),
            [(0, 1)]
        );
        assert_eq!(
            index.browse("", BrowseFilter::Boss(Some(music_context::PHANTASM))),
            [(0, 3)]
        );
        assert_eq!(index.browse("", BrowseFilter::Boss(Some(2))), [(1, 2)]);
        assert!(index.characters().contains(&"Lunasa Prismriver"));
        assert_eq!(
            index.browse("", BrowseFilter::Character(Some("Lunasa Prismriver"))),
            [(0, 0)]
        );
        assert_eq!(
            index.browse("", BrowseFilter::Character(Some("Shion Yorigami"))),
            [(2, 0)]
        );
    }

    #[test]
    fn bilingual_search_and_related_versions_share_track_ids() {
        let archive_entry = |path: &str, name: &str| PlaylistEntry::Archive {
            path: Arc::from(Path::new(path)),
            track: Arc::new(
                crate::bgm::Track::wave(name.to_owned(), 0, 4, 2, 44100, None).unwrap(),
            ),
            alternate: None,
        };
        let index = TrackIndex::from_games(vec![
                IndexedGame::new(
                    "TH06".into(),
                    vec![PlaylistEntry::file("th06_05.wav".into())],
                ),
                IndexedGame::new(
                    "New Classic".into(),
                    vec![
                        archive_entry("data/th06MD.dat", "bgm/th06_05.opus"),
                        archive_entry("data/th06MD.dat", "bgm2/th06_05.opus"),
                    ],
                ),
                IndexedGame::new(
                    "Hisoutensoku".into(),
                    vec![archive_entry("th123b.dat", "st31.ogg")],
                ),
                IndexedGame::new(
                    "TH09".into(),
                    vec![PlaylistEntry::file("th09_07.wav".into())],
                ),
            ]);

        for title in [
            "Tomboyish Girl in Love",
            "おてんば恋娘",
            "Lovestruck Tomboy",
        ] {
            let matches = index.matches(title);
            assert!(matches.contains(&(0, 0)), "{title}");
            assert!(matches.contains(&(1, 0)), "{title}");
            assert!(matches.contains(&(2, 0)), "{title}");
        }
        let family = themes::family(("th123", "st31")).unwrap();
        assert_eq!(index.versions(&family[0]).count(), 3);
        assert_eq!(
            index.versions(&family[1]).next().unwrap().0.folder,
            Path::new("TH09")
        );
        assert_eq!(
            themes::edition(&index.game(1).entries[0]),
            Some("New Classic arrangement")
        );
        assert_eq!(
            themes::edition(&index.game(1).entries[1]),
            Some("Classic soundtrack")
        );
    }

    #[test]
    fn searches_character_themes_across_games_and_matches_either_shared_credit() {
        let archive_entry = |name: &str| PlaylistEntry::Archive {
            path: Arc::from(std::path::Path::new("data.cga")),
            track: Arc::new(
                crate::bgm::Track::wave(name.to_owned(), 0, 4, 2, 44100, None).unwrap(),
            ),
            alternate: None,
        };
        let index = TrackIndex::from_games(vec![
                IndexedGame::new(
                    PathBuf::from("th06"),
                    vec![
                        PlaylistEntry::file("TH06_15.WAV".into()),
                        PlaylistEntry::file("th06_14.wav".into()),
                    ],
                ),
                IndexedGame::new(
                    PathBuf::from("th175"),
                    vec![archive_entry("flandre1.ogg"), archive_entry("jyoon1.ogg")],
                ),
            ]);

        assert_eq!(index.matches("FLANDRE Scarlet"), [(0, 0), (1, 0)]);
        assert_eq!(index.matches("th175 flandre"), [(1, 0)]);
        assert_eq!(index.matches("joon yorigami"), [(1, 1)]);
        assert_eq!(index.matches("shion yorigami"), [(1, 1)]);
    }
}
