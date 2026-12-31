use crate::player::{archive_playlist, PlaylistEntry};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Collections {
    pub favourites: Vec<SavedTrack>,
    pub playlists: Vec<CustomPlaylist>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CustomPlaylist {
    pub name: String,
    pub tracks: Vec<SavedTrack>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTrack {
    pub title: String,
    path: PathBuf,
    archive_track: String,
    index: Option<PathBuf>,
    game: Option<PathBuf>,
}

impl SavedTrack {
    pub fn new(entry: &PlaylistEntry, game: Option<&Path>, index: Option<&Path>) -> Self {
        let (archive_track, index) = match entry {
            PlaylistEntry::Archive { track, .. } => (track.name.clone(), index.map(Path::to_owned)),
            PlaylistEntry::Pc98 { score, .. } => (score.name.clone(), None),
            PlaylistEntry::File { .. } => (String::new(), None),
        };
        Self {
            title: entry.name().replace('\0', ""),
            path: entry.path().to_owned(),
            archive_track,
            index,
            game: game.map(Path::to_owned),
        }
    }

    pub fn location(&self) -> &Path {
        self.game.as_deref().unwrap_or(&self.path)
    }

    pub fn matches(&self, entry: &PlaylistEntry, games: &[PathBuf]) -> bool {
        let japanese = crate::pc98::japanese_counterpart_name(&self.path);
        let same_path = self.path == entry.path()
            || japanese.as_ref().is_some_and(|name| {
                self.path.parent() == entry.path().parent()
                    && entry
                        .path()
                        .file_name()
                        .is_some_and(|file| file.eq_ignore_ascii_case(name))
            })
            || self.game.as_deref().is_some_and(|old| {
                (!self.path.exists() || japanese.is_some())
                    && relocated_game(old, games).is_some_and(|new| {
                        relocated_path(&self.path, old, new).as_deref() == Some(entry.path())
                    })
            });
        same_path
            && match entry {
                PlaylistEntry::Archive { .. } => self.matches_archive_track(entry),
                PlaylistEntry::Pc98 { score, .. } => self.archive_track == score.name,
                PlaylistEntry::File { .. } => self.archive_track.is_empty(),
            }
    }

    fn matches_archive_track(&self, entry: &PlaylistEntry) -> bool {
        let PlaylistEntry::Archive {
            track, alternate, ..
        } = entry
        else {
            return false;
        };
        self.archive_track == track.name
            || alternate
                .as_ref()
                .is_some_and(|alternate| self.archive_track.eq_ignore_ascii_case(&alternate.name))
    }
}

// When an installation moves, preserve the path relative to the game directory.
// Leave ambiguous matches unavailable until the user chooses a narrower library.
pub fn relocated_game<'a>(old: &Path, games: &'a [PathBuf]) -> Option<&'a Path> {
    let name = old.file_name()?;
    let japanese = crate::pc98::japanese_counterpart_name(old);
    let mut matches = games.iter().filter(|game| {
        game.file_name().is_some_and(|file| {
            japanese
                .as_ref()
                .map_or(file == name, |name| file.eq_ignore_ascii_case(name))
        })
    });
    let game = matches.next()?;
    matches.next().is_none().then_some(game.as_path())
}

pub fn relocated_path(path: &Path, old: &Path, new: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(old).ok()?;
    Some(if relative.as_os_str().is_empty() {
        new.to_owned()
    } else {
        new.join(relative)
    })
}

type ArchiveCache = HashMap<(PathBuf, Option<PathBuf>), Vec<PlaylistEntry>>;

pub fn resolve_tracks(tracks: &[SavedTrack], games: &[PathBuf]) -> Vec<Option<PlaylistEntry>> {
    let mut archives = HashMap::new();
    tracks
        .iter()
        .map(|track| {
            resolve_track(track, &track.path, track.index.as_deref(), &mut archives).or_else(|| {
                let old = track.game.as_deref()?;
                let new = relocated_game(old, games)?;
                let path = relocated_path(&track.path, old, new)?;
                let index = track.index.as_ref().map(|index| {
                    index
                        .strip_prefix(old)
                        .map_or_else(|_| index.clone(), |relative| new.join(relative))
                });
                resolve_track(track, &path, index.as_deref(), &mut archives)
            })
        })
        .collect()
}

fn resolve_track(
    track: &SavedTrack,
    path: &Path,
    index: Option<&Path>,
    archives: &mut ArchiveCache,
) -> Option<PlaylistEntry> {
    if track.archive_track.is_empty() {
        return path.is_file().then(|| {
            let mut entry = PlaylistEntry::file(path.to_owned());
            if let PlaylistEntry::File { title, .. } = &mut entry {
                *title = Some(track.title.clone());
            }
            entry
        });
    }
    archives
        .entry((path.to_owned(), index.map(Path::to_owned)))
        .or_insert_with(|| archive_playlist(path, index).unwrap_or_default())
        .iter()
        .find(|entry| match entry {
            PlaylistEntry::Archive { .. } => track.matches_archive_track(entry),
            PlaylistEntry::Pc98 { score, .. } => {
                score.name.eq_ignore_ascii_case(&track.archive_track)
            }
            PlaylistEntry::File { .. } => false,
        })
        .cloned()
}

impl Collections {
    pub fn load(path: &Path) -> io::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map_err(|error| io::Error::new(ErrorKind::InvalidData, error)),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let legacy = path.with_extension("dat");
                match std::fs::read_to_string(&legacy) {
                    Ok(contents) => Self::decode(&contents).ok_or_else(|| {
                        io::Error::new(ErrorKind::InvalidData, "Invalid saved playlists")
                    }),
                    Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string_pretty(self)
            .map_err(|error| io::Error::new(ErrorKind::InvalidData, error))?;
        atomic_write(path, json.as_bytes())
    }

    #[cfg(test)]
    fn encode(&self) -> String {
        // NUL delimits fields so filenames and playlist names can contain newlines.
        let mut contents = String::from("THBGM collections 1\0");
        let mut push = |field: &str| {
            contents.push_str(field);
            contents.push('\0');
        };
        let mut section = |name: Option<&str>, tracks: &[SavedTrack]| {
            if let Some(name) = name {
                push("playlist");
                push(name);
            }
            for track in tracks {
                push("track");
                push(&track.title);
                push(&track.path.to_string_lossy());
                push(&track.archive_track);
                for path in [&track.index, &track.game] {
                    push(
                        &path
                            .as_deref()
                            .map(Path::to_string_lossy)
                            .unwrap_or_default(),
                    );
                }
            }
        };
        section(None, &self.favourites);
        for playlist in &self.playlists {
            section(Some(&playlist.name), &playlist.tracks);
        }
        contents
    }

    fn decode(contents: &str) -> Option<Self> {
        let mut fields = contents.strip_suffix('\0')?.split('\0');
        if fields.next()? != "THBGM collections 1" {
            return None;
        }
        let mut result = Self::default();
        while let Some(tag) = fields.next() {
            match tag {
                "playlist" => result.playlists.push(CustomPlaylist {
                    name: fields.next()?.to_owned(),
                    tracks: Vec::new(),
                }),
                "track" => {
                    let optional_path =
                        |path: &str| (!path.is_empty()).then(|| PathBuf::from(path));
                    let track = SavedTrack {
                        title: fields.next()?.to_owned(),
                        path: PathBuf::from(fields.next()?),
                        archive_track: fields.next()?.to_owned(),
                        index: optional_path(fields.next()?),
                        game: optional_path(fields.next()?),
                    };
                    result
                        .playlists
                        .last_mut()
                        .map_or(&mut result.favourites, |p| &mut p.tracks)
                        .push(track);
                }
                _ => return None,
            }
        }
        Some(result)
    }
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, bytes)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        let _ = std::fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(())
}

pub(crate) fn config_dir() -> io::Result<PathBuf> {
    let exe_dir = std::env::current_exe()?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| io::Error::other("Missing executable directory"))?;
    let portable = [
        "player-settings.json",
        "player-settings.txt",
        "collections.json",
        "collections.dat",
        "library-folder.txt",
    ]
    .iter()
    .any(|name| exe_dir.join(name).exists());
    if portable {
        return Ok(exe_dir);
    }
    #[cfg(windows)]
    if let Some(app_data) = std::env::var_os("APPDATA") {
        if !app_data.is_empty() {
            return Ok(PathBuf::from(app_data).join("THBGM"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
            if !xdg.is_empty() {
                return Ok(PathBuf::from(xdg).join("thbgm"));
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return Ok(PathBuf::from(home).join(".config").join("thbgm"));
            }
        }
    }
    Ok(exe_dir)
}

pub fn settings_path() -> io::Result<PathBuf> {
    Ok(config_dir()?.join("collections.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_playlist_order_and_titles_across_reload() {
        let a = SavedTrack::new(&PlaylistEntry::file("Game A/track.wav".into()), None, None);
        let b = SavedTrack::new(&PlaylistEntry::file("Game B/track.wav".into()), None, None);
        let collections = Collections {
            favourites: vec![b.clone()],
            playlists: vec![CustomPlaylist {
                name: "夜\nMix".to_owned(),
                tracks: vec![a.clone(), b.clone()],
            }],
        };
        let encoded = collections.encode();
        let decoded = Collections::decode(&encoded).unwrap();
        assert_eq!(decoded.favourites, std::slice::from_ref(&b));
        assert_eq!(decoded.playlists[0].name, "夜\nMix");
        assert_eq!(decoded.playlists[0].tracks, [a, b]);
        assert!(Collections::decode(&encoded[..encoded.len() - 1]).is_none());

        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("thbgm-col-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let json_path = dir.join("collections.json");
        let dat_path = dir.join("collections.dat");
        std::fs::write(&dat_path, &encoded).unwrap();
        let migrated = Collections::load(&json_path).unwrap();
        assert_eq!(migrated.favourites, collections.favourites);
        collections.save(&json_path).unwrap();
        let reloaded = Collections::load(&json_path).unwrap();
        assert_eq!(reloaded.playlists[0].name, "夜\nMix");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_relocates_unambiguous_game_directories() {
        let old = Path::new("old/Game");
        let games = ["new/Game".into(), "new/Other".into()];
        assert_eq!(relocated_game(old, &games), Some(Path::new("new/Game")));
        let games = ["new/Game".into(), "other/Game".into()];
        assert_eq!(relocated_game(old, &games), None);
    }

    #[test]
    fn saved_spirit_world_members_resolve_to_the_paired_track() {
        let path = Path::new("Ten Desires/thbgm.dat");
        let track = |name: &str| {
            crate::bgm::Track::wave(name.to_owned(), 0, 8, 2, 44_100, None)
                .unwrap()
                .into()
        };
        let legacy_entry = PlaylistEntry::Archive {
            path: path.into(),
            track: track("th13_01b.wav"),
            alternate: None,
        };
        let saved = SavedTrack::new(&legacy_entry, None, None);
        let paired_entry = PlaylistEntry::Archive {
            path: path.into(),
            track: track("th13_01.wav"),
            alternate: Some(track("th13_01b.wav")),
        };
        assert!(saved.matches(&paired_entry, &[]));

        let mut archives = ArchiveCache::from([((path.to_owned(), None), vec![paired_entry])]);
        let resolved = resolve_track(&saved, path, None, &mut archives).unwrap();
        assert_eq!(resolved.filename(), Some("th13_01.wav"));
    }
}
