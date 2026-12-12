use crate::bgm::{find_bgm_archive, game_label};
use crate::character_themes;
use crate::player::{archive_playlist, directory_playlist, PlaylistEntry};
use crate::themes::{self, Version};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn game_entries(folder: &Path) -> io::Result<Vec<PlaylistEntry>> {
    match find_bgm_archive(folder)? {
        Some(archive) => archive_playlist(&archive, None),
        None => Ok(directory_playlist(folder)),
    }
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
            queue.extend(entries);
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
}

impl IndexedGame {
    fn new(folder: PathBuf, entries: Vec<PlaylistEntry>) -> Self {
        let name = game_label(&folder).into_owned();
        let original_name = folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy();
        let mut versions = Vec::new();
        let keys = entries
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let theme = character_themes::subtitle(entry).unwrap_or_default();
                let aliases = entry.original_key().map_or("", |(game, track)| {
                    let key = (game.as_str(), track.as_str());
                    if let Some(version) = themes::version_for(key) {
                        versions.push((index, version));
                    }
                    themes::aliases(key)
                });
                format!(
                    "{}\n{}\n{theme}\n{aliases}",
                    entry.name(),
                    entry.filename().unwrap_or_default()
                )
                .to_lowercase()
            })
            .collect();
        let game_key = format!("{name}\n{original_name}").to_lowercase();
        Self {
            folder,
            name,
            entries: entries.into(),
            game_key,
            keys,
            versions,
        }
    }
}

#[derive(Default)]
pub struct TrackIndex {
    games: Vec<IndexedGame>,
    pub unavailable_games: usize,
}

impl TrackIndex {
    pub fn build(folders: Vec<PathBuf>, keep_going: impl Fn() -> bool) -> Option<Self> {
        let mut index = Self::default();
        for folder in folders {
            if !keep_going() {
                return None;
            }
            match game_entries(&folder) {
                Ok(entries) if !entries.is_empty() => {
                    index.games.push(IndexedGame::new(folder, entries));
                }
                _ => index.unavailable_games += 1,
            }
        }
        Some(index)
    }

    pub fn game(&self, index: usize) -> &IndexedGame {
        &self.games[index]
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
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        if terms.is_empty() {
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
                track_terms
                    .iter()
                    .all(|term| key.contains(term))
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
        let index = TrackIndex {
            games: vec![game],
            unavailable_games: 0,
        };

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
    fn bilingual_search_and_related_versions_share_track_ids() {
        let archive_entry = |path: &str, name: &str| PlaylistEntry::Archive {
            path: Arc::from(Path::new(path)),
            track: Arc::new(
                crate::bgm::Track::wave(name.to_owned(), 0, 4, 2, 44100, None).unwrap(),
            ),
            alternate: None,
        };
        let index = TrackIndex {
            games: vec![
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
            ],
            unavailable_games: 0,
        };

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
        let index = TrackIndex {
            games: vec![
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
            ],
            unavailable_games: 0,
        };

        assert_eq!(index.matches("FLANDRE Scarlet"), [(0, 0), (1, 0)]);
        assert_eq!(index.matches("th175 flandre"), [(1, 0)]);
        assert_eq!(index.matches("joon yorigami"), [(1, 1)]);
        assert_eq!(index.matches("shion yorigami"), [(1, 1)]);
    }
}
