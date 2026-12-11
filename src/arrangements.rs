use crate::{pc98, player::PlaylistEntry};
use serde::Deserialize;
use std::collections::HashMap;
use std::io;
use std::path::Path;

const BUNDLED: &str = include_str!("../arrangements.json");
const LOCAL_FILENAME: &str = "arrangements.local.json";

#[derive(Deserialize)]
struct Original {
    game: String,
    track: String,
}

#[derive(Deserialize)]
pub struct Arrangement {
    pub title: String,
    pub artist: String,
    pub release: Option<String>,
    source_url: Option<String>,
    originals: Vec<Original>,
}

impl Arrangement {
    pub fn source_url(&self) -> Option<&str> {
        self.source_url
            .as_deref()
            .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
    }
}

#[derive(Default)]
pub struct Catalog {
    entries: Vec<Arrangement>,
    by_original: HashMap<(String, String), Vec<usize>>,
}

impl Catalog {
    pub fn load() -> (Self, Option<String>) {
        let mut catalog = Self::default();
        catalog
            .extend(BUNDLED)
            .expect("bundled arrangements.json must be valid");
        let local = std::env::current_exe()
            .map(|path| path.with_file_name(LOCAL_FILENAME))
            .and_then(|path| catalog.extend_local(&path));
        let warning = local
            .err()
            .map(|error| format!("Could not load {LOCAL_FILENAME}: {error}"));
        (catalog, warning)
    }

    fn extend_local(&mut self, path: &Path) -> io::Result<()> {
        match std::fs::read_to_string(path) {
            Ok(contents) => self.extend(contents.trim_start_matches('\u{feff}')),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn extend(&mut self, json: &str) -> io::Result<()> {
        let entries = serde_json::from_str::<Vec<Arrangement>>(json)?;
        for (index, entry) in entries.iter().enumerate() {
            if entry.title.trim().is_empty()
                || entry.artist.trim().is_empty()
                || entry.originals.is_empty()
                || entry.originals.iter().any(|original| {
                    original.game.trim().is_empty() || original.track.trim().is_empty()
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "Entry {} needs a title, artist, and at least one game and track pair",
                        index + 1
                    ),
                ));
            }
        }
        for entry in entries {
            let index = self.entries.len();
            for original in &entry.originals {
                let matches = self
                    .by_original
                    .entry((
                        original.game.to_ascii_lowercase(),
                        original.track.to_ascii_lowercase(),
                    ))
                    .or_default();
                if matches.last() != Some(&index) {
                    matches.push(index);
                }
            }
            self.entries.push(entry);
        }
        Ok(())
    }

    pub fn for_track(&self, entry: &PlaylistEntry) -> impl ExactSizeIterator<Item = &Arrangement> {
        let matches = original_key(entry).and_then(|key| self.by_original.get(&key));
        matches
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .map(|&index| &self.entries[index])
    }
}

fn original_key(entry: &PlaylistEntry) -> Option<(String, String)> {
    let mut stem = Path::new(entry.filename()?)
        .file_stem()?
        .to_str()?
        .to_ascii_lowercase();
    if let PlaylistEntry::Pc98 { path, .. } = entry {
        return Some((format!("th{:02}", pc98::game_number(path)?), stem));
    }
    if let PlaylistEntry::Archive { path, .. } = entry {
        if let Some(game) = crate::tasofro::Game::from_archive(path) {
            return Some((game.code().to_owned(), stem));
        }
    }
    // Use one composition ID for the normal and Spirit World versions.
    if matches!(
        entry,
        PlaylistEntry::Archive {
            alternate: Some(_),
            ..
        }
    ) && stem.ends_with('b')
    {
        stem.pop();
    }
    let (game, _) = stem.split_once('_')?;
    let number = game.strip_prefix("th")?;
    if number.len() < 2 || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some((game.to_owned(), stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_record_matches_both_originals() {
        let mut catalog = Catalog::default();
        catalog.extend(BUNDLED).unwrap();
        for filename in ["TH09_04.wav", "th06_11.flac"] {
            let entry = PlaylistEntry::file(filename.into());
            assert!(catalog
                .for_track(&entry)
                .any(|record| record.title == "Night of Nights"));
        }
        let unrelated = PlaylistEntry::file("th08_04.wav".into());
        assert_eq!(catalog.for_track(&unrelated).len(), 0);
    }

    #[test]
    fn accepts_local_entries_with_optional_fields_omitted() {
        let mut catalog = Catalog::default();
        catalog.extend(BUNDLED).unwrap();
        catalog
            .extend(
                r#"[
            {"title":"Another arrangement","artist":"A circle","originals":[
                {"game":"TH06","track":"TH06_05"},
                {"game":"th06","track":"th06_05"}
            ]}
        ]"#,
            )
            .unwrap();
        let entry = PlaylistEntry::file("th06_05.wav".into());
        let matches: Vec<_> = catalog.for_track(&entry).collect();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[1].title, "Another arrangement");
        assert!(matches[1].release.is_none());
        assert!(matches[1].source_url().is_none());

        assert!(catalog
            .extend(r#"[{"title":"Broken","artist":"A circle","originals":[]}]"#)
            .is_err());
        assert_eq!(catalog.for_track(&entry).len(), 2);
    }

    #[test]
    fn pc98_fm_variants_share_an_original() {
        let mut catalog = Catalog::default();
        catalog.extend(BUNDLED).unwrap();
        for name in ["ST02.M26", "ST02.M86"] {
            let entry = PlaylistEntry::Pc98 {
                path: "th04j.hdi".into(),
                score: pc98::Score {
                    name: name.to_owned(),
                    title: None,
                    commentary: None,
                    data: Default::default(),
                    preview: Default::default(),
                },
            };
            assert_eq!(
                catalog.for_track(&entry).next().unwrap().title,
                "Bad Apple!! feat. nomico"
            );
        }
    }
}
