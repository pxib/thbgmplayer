use crate::player::{Player, PlaylistEntry, Timeline};
use eframe::egui;
use parking_lot::Mutex;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::sync::{mpsc, Arc};
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlaybackMode {
    #[default]
    Loop,
    Once,
    Sequential,
    Shuffle,
}

impl PlaybackMode {
    pub const ALL: [Self; 4] = [Self::Loop, Self::Once, Self::Sequential, Self::Shuffle];

    pub fn label(self) -> &'static str {
        match self {
            Self::Loop => "Loop track",
            Self::Once => "Play once",
            Self::Sequential => "Sequential",
            Self::Shuffle => "Shuffle",
        }
    }

    fn advances(self) -> bool {
        matches!(self, Self::Sequential | Self::Shuffle)
    }
}

struct PlayingPlaylist {
    entries: Arc<[PlaylistEntry]>,
    index: usize,
    finished: bool,
    shuffle_order: Vec<usize>,
}

impl PlayingPlaylist {
    fn new(entries: Arc<[PlaylistEntry]>, index: usize, mode: PlaybackMode) -> Self {
        let mut queue = Self {
            entries,
            index,
            finished: false,
            shuffle_order: Vec::new(),
        };
        queue.set_mode(mode);
        queue
    }

    fn set_mode(&mut self, mode: PlaybackMode) {
        self.shuffle_order.clear();
        if mode == PlaybackMode::Shuffle {
            let random = RandomState::new();
            self.shuffle_order.extend(0..self.entries.len());
            self.shuffle_order
                .sort_by_cached_key(|&index| (index != self.index, random.hash_one(index)));
        }
    }

    fn neighbor(&self, index: usize, forward: bool) -> Option<usize> {
        let order = &self.shuffle_order;
        let position = if order.is_empty() {
            index
        } else {
            order.iter().position(|&track| track == index)?
        };
        let target = if forward {
            position + 1
        } else {
            position.checked_sub(1)?
        };
        if order.is_empty() {
            (target < self.entries.len()).then_some(target)
        } else {
            order.get(target).copied()
        }
    }
}

#[derive(Clone)]
pub struct NowPlaying {
    pub entries: Arc<[PlaylistEntry]>,
    pub index: usize,
    pub previous: bool,
    pub next: bool,
}

#[derive(Clone, Default)]
pub struct PlaybackSnapshot {
    pub revision: u64,
    pub playing: Option<NowPlaying>,
    pub timeline: Option<Timeline>,
    pub active: bool,
    pub paused: bool,
    pub notice: Option<String>,
}

pub enum Command {
    Start(Arc<[PlaylistEntry]>, usize),
    Resume,
    Pause,
    Stop,
    Step(bool),
    Seek(f64),
    Volume(u8),
    Mode(PlaybackMode),
    Shutdown,
}

type Reply = mpsc::SyncSender<Result<(), String>>;

struct Request {
    command: Command,
    reply: Option<Reply>,
}

pub struct Transport {
    requests: mpsc::Sender<Request>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
}

impl Transport {
    pub fn new(
        ctx: egui::Context,
        volume: u8,
        mode: PlaybackMode,
        #[cfg(windows)] window: Option<windows::Win32::Foundation::HWND>,
    ) -> io::Result<Self> {
        let (requests, receiver) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let output = Arc::clone(&snapshot);
        #[cfg(windows)]
        let media_requests = requests.clone();
        std::thread::Builder::new()
            .name("playback".to_owned())
            .spawn(move || {
                let mut playback = Playback {
                    player: None,
                    queue: None,
                    volume,
                    mode,
                    notice: None,
                };
                #[cfg(windows)]
                let mut media = window.and_then(|window| {
                    match crate::media_controls::MediaControls::new(window, move |command| {
                        let _ = media_requests.send(Request {
                            command,
                            reply: None,
                        });
                    }) {
                        Ok(media) => Some(media),
                        Err(error) => {
                            playback.notice =
                                Some(format!("Windows media controls are unavailable: {error}"));
                            None
                        }
                    }
                });
                let mut pending_reply: Option<(Reply, Result<(), String>)> = None;
                loop {
                    let mut state = playback.snapshot();
                    #[cfg(windows)]
                    if let Some(controls) = &mut media {
                        if let Err(error) = controls.update(&state) {
                            media = None;
                            state.notice =
                                Some(format!("Windows media controls are unavailable: {error}"));
                        }
                    }
                    {
                        let mut snapshot = output.lock();
                        state.revision = snapshot.revision + 1;
                        *snapshot = state;
                    }
                    if let Some((reply, result)) = pending_reply.take() {
                        let _ = reply.send(result);
                    }
                    ctx.request_repaint();
                    // A minimized window may receive no repaint events. Check for the
                    // end of the track on the playback thread while audio is running.
                    loop {
                        let request =
                            if playback.queue.as_ref().is_some_and(|queue| !queue.finished)
                                && !playback.paused()
                            {
                                match receiver.recv_timeout(Duration::from_millis(50)) {
                                    Ok(request) => request,
                                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                                    Err(mpsc::RecvTimeoutError::Timeout) => {
                                        if playback.advance_if_finished() {
                                            break;
                                        }
                                        continue;
                                    }
                                }
                            } else {
                                match receiver.recv() {
                                    Ok(request) => request,
                                    Err(_) => return,
                                }
                            };
                        if matches!(request.command, Command::Shutdown) {
                            return;
                        }
                        let result = playback.run(request.command);
                        if let Some(reply) = request.reply {
                            pending_reply = Some((reply, result));
                        } else if let Err(error) = result {
                            playback.notice = Some(error);
                        }
                        break;
                    }
                }
            })?;
        Ok(Self { requests, snapshot })
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        let (sender, receiver) = mpsc::sync_channel(1);
        let stopped = "The playback thread stopped.";
        self.requests
            .send(Request {
                command,
                reply: Some(sender),
            })
            .map_err(|_| stopped.to_owned())?;
        receiver.recv().map_err(|_| stopped.to_owned())?
    }

    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.snapshot.lock().clone()
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.requests.send(Request {
            command: Command::Shutdown,
            reply: None,
        });
    }
}

struct Playback {
    player: Option<Player>,
    queue: Option<PlayingPlaylist>,
    volume: u8,
    mode: PlaybackMode,
    notice: Option<String>,
}

impl Playback {
    fn snapshot(&mut self) -> PlaybackSnapshot {
        PlaybackSnapshot {
            revision: 0,
            playing: self.queue.as_ref().map(|queue| NowPlaying {
                entries: Arc::clone(&queue.entries),
                index: queue.index,
                previous: queue.neighbor(queue.index, false).is_some(),
                next: queue.neighbor(queue.index, true).is_some(),
            }),
            timeline: self.player.as_ref().and_then(Player::timeline).cloned(),
            active: self.active(),
            paused: self.paused(),
            notice: self.notice.take(),
        }
    }

    fn active(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_active)
    }

    fn paused(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_paused)
    }

    fn start_track(&mut self, entry: &PlaylistEntry) -> Result<(), String> {
        if self.player.is_none() {
            let mut player = Player::new().map_err(|error| error.to_string())?;
            player.set_volume(f32::from(self.volume) / 100.0);
            self.player = Some(player);
        }
        self.player
            .as_mut()
            .unwrap()
            .play(entry, self.mode == PlaybackMode::Loop)
            .map_err(|error| format!("Could not play {}: {error}", entry.name()))
    }

    fn step(&mut self, forward: bool) -> Result<bool, String> {
        let Some(queue) = &self.queue else {
            return Ok(false);
        };
        let entries = Arc::clone(&queue.entries);
        let mut at = queue.index;
        let mut failed = 0;
        let mut last_error = None;
        while let Some(target) = self
            .queue
            .as_ref()
            .and_then(|queue| queue.neighbor(at, forward))
        {
            match self.start_track(&entries[target]) {
                Ok(()) => {
                    let queue = self.queue.as_mut().unwrap();
                    queue.index = target;
                    queue.finished = false;
                    if failed > 0 {
                        self.notice =
                            Some(format!("Skipped {failed} tracks that could not be played."));
                    }
                    return Ok(true);
                }
                Err(error) => last_error = Some(error),
            }
            at = target;
            failed += 1;
        }
        last_error.map_or(Ok(false), Err)
    }

    fn advance_if_finished(&mut self) -> bool {
        if self.queue.as_ref().is_none_or(|queue| queue.finished) || self.active() {
            return false;
        }
        if self.mode.advances() {
            match self.step(true) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(error) => self.notice = Some(error),
            }
        }
        if let Some(queue) = &mut self.queue {
            queue.finished = true;
        }
        true
    }

    fn run(&mut self, command: Command) -> Result<(), String> {
        self.notice = None;
        match command {
            Command::Start(entries, index) => {
                self.start_track(entries.get(index).ok_or("No track selected.")?)?;
                self.queue = Some(PlayingPlaylist::new(entries, index, self.mode));
            }
            Command::Resume => {
                if !self.active() {
                    if let Some(queue) = &self.queue {
                        let entry = queue.entries[queue.index].clone();
                        self.start_track(&entry)?;
                        self.queue.as_mut().unwrap().finished = false;
                    }
                } else if let Some(player) = &self.player {
                    player.resume();
                }
            }
            Command::Pause => {
                if self.active() {
                    if let Some(player) = &self.player {
                        player.pause();
                    }
                }
            }
            Command::Stop => {
                if let Some(player) = &mut self.player {
                    player.stop();
                }
                self.queue = None;
            }
            Command::Step(forward) => {
                self.step(forward)?;
            }
            Command::Seek(seconds) => {
                if self.active() {
                    if let Some(player) = &mut self.player {
                        player.seek(seconds).map_err(|error| error.to_string())?;
                    }
                }
            }
            Command::Volume(volume) => {
                self.volume = volume;
                if let Some(player) = &mut self.player {
                    player.set_volume(f32::from(volume) / 100.0);
                }
            }
            Command::Mode(mode) => {
                if mode != self.mode {
                    if let Some(player) = &mut self.player {
                        player
                            .set_looping(mode == PlaybackMode::Loop)
                            .map_err(|error| error.to_string())?;
                    }
                    self.mode = mode;
                    if let Some(queue) = &mut self.queue {
                        queue.set_mode(mode);
                    }
                }
            }
            Command::Shutdown => unreachable!("handled by the playback thread"),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::archive_playlist;

    #[test]
    fn shuffle_visits_each_track_once_and_previous_follows_playback_order() {
        let entries = (0..8)
            .map(|i| PlaylistEntry::file(format!("{i}.wav").into()))
            .collect();
        let mut queue = PlayingPlaylist::new(entries, 3, PlaybackMode::Shuffle);
        let mut visited = vec![queue.index];
        while let Some(next) = queue.neighbor(queue.index, true) {
            assert_eq!(queue.neighbor(next, false), Some(queue.index));
            queue.index = next;
            visited.push(next);
        }
        visited.sort_unstable();
        assert_eq!(visited, (0..8).collect::<Vec<_>>());
        assert_eq!(queue.neighbor(3, false), None);
        queue.set_mode(PlaybackMode::Sequential);
        assert_eq!(queue.neighbor(3, true), Some(4));
        assert_eq!(queue.neighbor(7, true), None);
    }

    #[test]
    #[ignore = "requires the THBGM_TEST_COLLECTION folder and an audio device"]
    fn transport_advances_without_gui_frames_and_skips_a_missing_track() {
        let root = std::path::PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let load = |folder: &str| {
            archive_playlist(&root.join(folder).join("thbgm.dat"), None)
                .unwrap()
                .remove(0)
        };
        let entries: Arc<[PlaylistEntry]> = vec![
            load("Touhou 8 - Imperishable Night"),
            PlaylistEntry::file(root.join("missing-track.wav")),
            load("Touhou 9 - Phantasmagoria of Flower View"),
        ]
        .into();
        let duration = entries[0].duration().unwrap();
        let transport = Transport::new(
            egui::Context::default(),
            0,
            PlaybackMode::Once,
            #[cfg(windows)]
            None,
        )
        .unwrap();
        let wait_until = |expected: usize, active: bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(3);
            loop {
                let state = transport.snapshot();
                if state.active == active
                    && state
                        .playing
                        .as_ref()
                        .is_some_and(|queue| queue.index == expected)
                {
                    break state;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "Playback did not reach index {expected} with active={active}"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        transport
            .send(Command::Start(Arc::clone(&entries), 0))
            .unwrap();
        transport.send(Command::Seek(duration)).unwrap();
        wait_until(0, false);
        transport
            .send(Command::Mode(PlaybackMode::Sequential))
            .unwrap();
        transport.send(Command::Start(entries, 0)).unwrap();
        transport.send(Command::Seek(duration)).unwrap();
        let state = wait_until(2, true);
        assert!(state.notice.unwrap().contains("Skipped 1"));
    }
}
