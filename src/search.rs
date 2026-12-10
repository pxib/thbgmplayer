use crate::bgm::{find_bgm_archive, game_label};
use crate::player::{archive_playlist, directory_playlist, PlaylistEntry};
use std::path::PathBuf;
use std::sync::Arc;

pub struct IndexedGame {
    pub folder: PathBuf,
    pub name: String,
    pub entries: Arc<[PlaylistEntry]>,
    game_key: String,
    keys: Vec<String>,
}

impl IndexedGame {
    fn new(folder: PathBuf, entries: Vec<PlaylistEntry>) -> Self {
        let name = game_label(&folder).into_owned();
        let original_name = folder
            .file_name()
            .unwrap_or(folder.as_os_str())
            .to_string_lossy();
        let keys = entries
            .iter()
            .map(|entry| {
                format!("{}\n{}", entry.name(), entry.filename().unwrap_or_default()).to_lowercase()
            })
            .collect();
        let game_key = format!("{name}\n{original_name}").to_lowercase();
        Self {
            folder,
            name,
            entries: entries.into(),
            game_key,
            keys,
        }
    }
}

#[derive(Default)]
pub struct TrackIndex {
    games: Vec<IndexedGame>,
    pub unavailable_games: usize,
}

impl TrackIndex {
    pub fn build(folders: Vec<PathBuf>) -> Self {
        let mut index = Self::default();
        for folder in folders {
            let playlist = find_bgm_archive(&folder).and_then(|archive| match archive {
                Some(archive) => archive_playlist(&archive, None),
                None => Ok(directory_playlist(&folder)),
            });
            match playlist {
                Ok(entries) if !entries.is_empty() => {
                    index.games.push(IndexedGame::new(folder, entries));
                }
                _ => index.unavailable_games += 1,
            }
        }
        index
    }

    pub fn game(&self, index: usize) -> &IndexedGame {
        &self.games[index]
    }

    pub fn matches(&self, query: &str) -> Vec<(usize, usize)> {
        let query = query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        if terms.is_empty() {
            return Vec::new();
        }
        self.games
            .iter()
            .enumerate()
            .flat_map(|(game_index, game)| {
                let track_terms: Vec<_> = terms
                    .iter()
                    .copied()
                    .filter(|term| !game.game_key.contains(term))
                    .collect();
                game.keys
                    .iter()
                    .enumerate()
                    .filter_map(move |(index, key)| {
                        track_terms
                            .iter()
                            .all(|term| key.contains(term))
                            .then_some((game_index, index))
                    })
            })
            .collect()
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
}
