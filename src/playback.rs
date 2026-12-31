#[cfg(windows)]
use crate::media_controls::MediaControls;
use crate::player::{PlayOptions, Player, PlaylistEntry, SourceFinished, Timeline};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::num::NonZeroU32;
use std::sync::atomic::AtomicU64;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const OUTPUT_DRAIN_TIME: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackMode {
    #[default]
    Loop,
    Once,
    Sequential,
    Shuffle,
    ShuffleLibrary,
}

impl PlaybackMode {
    pub const ALL: [Self; 5] = [
        Self::Loop,
        Self::Once,
        Self::Sequential,
        Self::Shuffle,
        Self::ShuffleLibrary,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Loop => "Loop track",
            Self::Once => "Play once",
            Self::Sequential => "Sequential",
            Self::Shuffle => "Shuffle",
            Self::ShuffleLibrary => "Shuffle library",
        }
    }

    fn advances(self) -> bool {
        matches!(
            self,
            Self::Sequential | Self::Shuffle | Self::ShuffleLibrary
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopCount {
    #[default]
    ByMode,
    Infinite,
    Finite(NonZeroU32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum FadeOut {
    #[default]
    Disabled,
    Preset(u8),
    Custom(f64),
}

impl FadeOut {
    pub const PRESETS: [u8; 4] = [1, 3, 5, 10];

    pub fn seconds(self) -> f64 {
        match self {
            Self::Disabled => 0.0,
            Self::Preset(seconds) => f64::from(seconds),
            Self::Custom(seconds) => seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PlaybackSettings {
    pub pc98_renderer: crate::pmd::Renderer,
    pub loops: LoopCount,
    pub fade: FadeOut,
}

impl PlaybackSettings {
    fn options(self, mode: PlaybackMode) -> PlayOptions {
        let passes = match (mode, self.loops) {
            (PlaybackMode::Once, _) => PlayOptions::ONCE.passes,
            (_, LoopCount::Infinite) | (PlaybackMode::Loop, LoopCount::ByMode) => None,
            (_, LoopCount::Finite(passes)) => Some(passes),
            (_, LoopCount::ByMode) => PlayOptions::ONCE.passes,
        };
        PlayOptions {
            pc98_renderer: self.pc98_renderer,
            passes,
            fade_seconds: if passes.is_some() {
                self.fade.seconds()
            } else {
                0.0
            },
        }
    }
}

struct PlayingPlaylist {
    entries: Arc<[PlaylistEntry]>,
    index: usize,
    mode: PlaybackMode,
    finished: bool,
    shuffle_order: Vec<usize>,
}

impl PlayingPlaylist {
    fn new(entries: Arc<[PlaylistEntry]>, index: usize, mode: PlaybackMode) -> Self {
        let mut queue = Self {
            entries,
            index,
            mode,
            finished: false,
            shuffle_order: Vec::new(),
        };
        queue.set_mode(mode);
        queue
    }

    fn set_mode(&mut self, mode: PlaybackMode) {
        self.mode = mode;
        self.shuffle_order.clear();
        if matches!(mode, PlaybackMode::Shuffle | PlaybackMode::ShuffleLibrary) {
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
    pub mode: PlaybackMode,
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
    pub spirit_world: Option<bool>,
    pub notice: Option<String>,
}

pub enum Command {
    Start(Arc<[PlaylistEntry]>, usize),
    StartInMode(Arc<[PlaylistEntry]>, usize, PlaybackMode),
    Resume,
    Pause,
    Stop,
    Step(bool),
    Seek(f64),
    Volume(u8),
    Mode(PlaybackMode),
    Settings(PlaybackSettings),
    SpiritWorld(bool),
    OutputDevice(Option<String>),
    Shutdown,
}

type Reply = mpsc::SyncSender<Result<(), String>>;

struct Request {
    command: Command,
    reply: Option<Reply>,
}

enum Message {
    Request(Request),
    SourceFinished(Arc<AtomicU64>),
}

pub struct Transport {
    requests: mpsc::Sender<Message>,
    snapshot: Arc<Mutex<PlaybackSnapshot>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Transport {
    pub fn new(
        ctx: egui::Context,
        volume: u8,
        mode: PlaybackMode,
        settings: PlaybackSettings,
        output_device: Option<String>,
        #[cfg(windows)] window: Option<windows::Win32::Foundation::HWND>,
    ) -> io::Result<Self> {
        let (requests, receiver) = mpsc::channel();
        let playback_requests = requests.clone();
        let source_finished: SourceFinished = Arc::new(move |position| {
            let _ = playback_requests.send(Message::SourceFinished(Arc::clone(position)));
        });
        let snapshot = Arc::new(Mutex::new(PlaybackSnapshot::default()));
        let output = Arc::clone(&snapshot);
        #[cfg(windows)]
        let mut media_window = window.map(|window| (window, requests.clone()));
        let worker = std::thread::Builder::new()
            .name("playback".to_owned())
            .spawn(move || {
                let mut playback = Playback {
                    player: None,
                    source_finished,
                    queue: None,
                    finished_timeline: None,
                    release_audio_at: None,
                    volume,
                    mode,
                    settings,
                    output_device,
                    notice: None,
                };
                #[cfg(windows)]
                let mut media: Option<MediaControls> = None;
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
                    loop {
                        let message = if let Some(deadline) = playback.release_audio_at {
                            let timeout = deadline.saturating_duration_since(Instant::now());
                            if timeout.is_zero() {
                                playback.player = None;
                                playback.release_audio_at = None;
                                continue;
                            }
                            match receiver.recv_timeout(timeout) {
                                Ok(message) => message,
                                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            }
                        } else {
                            match receiver.recv() {
                                Ok(message) => message,
                                Err(_) => return,
                            }
                        };
                        let request = match message {
                            Message::Request(request) => request,
                            Message::SourceFinished(position) => {
                                if playback.advance_if_finished(&position) {
                                    break;
                                }
                                continue;
                            }
                        };
                        if matches!(request.command, Command::Shutdown) {
                            return;
                        }
                        // Bind media controls before the audio backend initializes COM.
                        #[cfg(windows)]
                        let media_error = media_window
                            .take_if(|_| {
                                matches!(
                                    &request.command,
                                    Command::Start(..) | Command::StartInMode(..)
                                )
                            })
                            .and_then(|(window, media_requests)| {
                                match MediaControls::new(window, move |command| {
                                    let _ = media_requests.send(Message::Request(Request {
                                        command,
                                        reply: None,
                                    }));
                                }) {
                                    Ok(controls) => {
                                        media = Some(controls);
                                        None
                                    }
                                    Err(error) => Some(error),
                                }
                            });
                        let result = playback.run(request.command);
                        #[cfg(windows)]
                        if let Some(error) = media_error {
                            playback.notice =
                                Some(format!("Windows media controls are unavailable: {error}"));
                        }
                        if let Some(reply) = request.reply {
                            pending_reply = Some((reply, result));
                        } else if let Err(error) = result {
                            playback.notice = Some(error);
                        }
                        break;
                    }
                }
            })?;
        Ok(Self {
            requests,
            snapshot,
            worker: Some(worker),
        })
    }

    pub fn send(&self, command: Command) -> Result<(), String> {
        self.send_async(command)?
            .recv()
            .map_err(|_| "The playback thread stopped.".to_owned())?
    }

    pub fn send_async(
        &self,
        command: Command,
    ) -> Result<mpsc::Receiver<Result<(), String>>, String> {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.requests
            .send(Message::Request(Request {
                command,
                reply: Some(sender),
            }))
            .map_err(|_| "The playback thread stopped.".to_owned())?;
        Ok(receiver)
    }

    pub fn snapshot_after(&self, revision: u64) -> Option<PlaybackSnapshot> {
        let snapshot = self.snapshot.lock();
        (snapshot.revision != revision).then(|| snapshot.clone())
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> PlaybackSnapshot {
        self.snapshot.lock().clone()
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        let _ = self.requests.send(Message::Request(Request {
            command: Command::Shutdown,
            reply: None,
        }));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Playback {
    player: Option<Player>,
    source_finished: SourceFinished,
    queue: Option<PlayingPlaylist>,
    finished_timeline: Option<Timeline>,
    release_audio_at: Option<Instant>,
    volume: u8,
    mode: PlaybackMode,
    settings: PlaybackSettings,
    output_device: Option<String>,
    notice: Option<String>,
}

impl Playback {
    fn snapshot(&mut self) -> PlaybackSnapshot {
        PlaybackSnapshot {
            revision: 0,
            playing: self.queue.as_ref().map(|queue| NowPlaying {
                entries: Arc::clone(&queue.entries),
                index: queue.index,
                mode: queue.mode,
                previous: queue.neighbor(queue.index, false).is_some(),
                next: queue.neighbor(queue.index, true).is_some(),
            }),
            timeline: self
                .player
                .as_ref()
                .and_then(Player::timeline)
                .or(self.finished_timeline.as_ref())
                .cloned(),
            active: self.active(),
            paused: self.paused(),
            spirit_world: self.player.as_ref().and_then(Player::spirit_world),
            notice: self.notice.take(),
        }
    }

    fn active(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_active)
    }

    fn paused(&self) -> bool {
        self.player.as_ref().is_some_and(Player::is_paused)
    }

    fn start_queue(
        &mut self,
        entries: Arc<[PlaylistEntry]>,
        index: usize,
        mode: PlaybackMode,
    ) -> Result<(), String> {
        self.start_track(entries.get(index).ok_or("No track selected.")?, mode)?;
        self.queue = Some(PlayingPlaylist::new(entries, index, mode));
        Ok(())
    }

    fn current_mode(&self) -> PlaybackMode {
        self.queue.as_ref().map_or(self.mode, |queue| queue.mode)
    }

    fn start_track(&mut self, entry: &PlaylistEntry, mode: PlaybackMode) -> Result<(), String> {
        let options = self.settings.options(mode);
        let play_error = |error| format!("Could not play {}: {error}", entry.name());
        if let Some(player) = &mut self.player {
            player.play(entry, options).map_err(play_error)?;
        } else {
            let mut player = Player::new_with_device(
                self.output_device.as_deref(),
                Arc::clone(&self.source_finished),
            )
            .map_err(|error| error.to_string())?;
            player.set_volume(f32::from(self.volume) / 100.0);
            player.play(entry, options).map_err(play_error)?;
            self.player = Some(player);
        }
        self.finished_timeline = None;
        self.release_audio_at = None;
        Ok(())
    }

    fn step(&mut self, forward: bool) -> Result<bool, String> {
        let Some(queue) = &self.queue else {
            return Ok(false);
        };
        let entries = Arc::clone(&queue.entries);
        let mode = queue.mode;
        let mut at = queue.index;
        let mut failed = 0;
        let mut last_error = None;
        while let Some(target) = self
            .queue
            .as_ref()
            .and_then(|queue| queue.neighbor(at, forward))
        {
            match self.start_track(&entries[target], mode) {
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

    fn advance_if_finished(&mut self, position: &Arc<AtomicU64>) -> bool {
        let timeline = self.player.as_ref().and_then(Player::timeline);
        if self.queue.as_ref().is_none_or(|queue| queue.finished)
            || self.active()
            || self.paused()
            || timeline.is_none_or(|timeline| !timeline.has_position(position))
        {
            return false;
        }
        if let Some(error) = timeline.and_then(Timeline::render_error) {
            self.notice = Some(format!("Could not finish rendering audio: {error}"));
        }
        if self.current_mode().advances() {
            match self.step(true) {
                Ok(true) => return true,
                Ok(false) => {}
                Err(error) => self.notice = Some(error),
            }
        }
        if let Some(queue) = &mut self.queue {
            queue.finished = true;
        }
        if let Some(player) = &self.player {
            self.finished_timeline = player.timeline().cloned();
            // The mixer may have handed the last samples to the device already.
            // Leave the stream open briefly so the device can play them.
            self.release_audio_at = Some(Instant::now() + OUTPUT_DRAIN_TIME);
        }
        true
    }

    fn run(&mut self, command: Command) -> Result<(), String> {
        self.notice = None;
        match command {
            Command::Start(entries, index) => {
                self.start_queue(entries, index, self.mode)?;
            }
            Command::StartInMode(entries, index, mode) => {
                self.start_queue(entries, index, mode)?;
            }
            Command::Resume => {
                if !self.active() {
                    if let Some(queue) = &self.queue {
                        let entry = queue.entries[queue.index].clone();
                        self.start_track(&entry, queue.mode)?;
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
                self.player = None;
                self.queue = None;
                self.finished_timeline = None;
                self.release_audio_at = None;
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
                if mode != self.current_mode() {
                    if let Some(player) = &mut self.player {
                        player
                            .set_options(self.settings.options(mode))
                            .map_err(|error| error.to_string())?;
                    }
                    if let Some(queue) = &mut self.queue {
                        queue.set_mode(mode);
                    }
                }
                self.mode = mode;
            }
            Command::Settings(settings) => {
                let mode = self.current_mode();
                if let Some(player) = &mut self.player {
                    player
                        .set_options(settings.options(mode))
                        .map_err(|error| error.to_string())?;
                }
                self.settings = settings;
            }
            Command::SpiritWorld(enabled) => {
                if let Some(player) = &self.player {
                    player.set_spirit_world(enabled);
                }
            }
            Command::OutputDevice(device) => {
                if device == self.output_device {
                    return Ok(());
                }
                if let Some(player) = self.player.as_mut().filter(|player| player.is_active()) {
                    player
                        .switch_output_device(device.as_deref())
                        .map_err(|error| error.to_string())?;
                } else {
                    self.player = None;
                    self.release_audio_at = None;
                }
                self.output_device = device;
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
    fn spirit_world_switch_keeps_the_live_ten_desires_timeline() {
        let root = std::path::PathBuf::from(std::env::var_os("THBGM_TEST_COLLECTION").unwrap());
        let entries: Arc<[PlaylistEntry]> = archive_playlist(
            &root.join("Touhou 13 - Ten Desires").join("thbgm.dat"),
            None,
        )
        .unwrap()
        .into();
        let index = entries
            .iter()
            .position(|entry| entry.filename() == Some("th13_01.wav"))
            .unwrap();
        assert!(!entries
            .iter()
            .any(|entry| entry.filename() == Some("th13_01b.wav")));
        let transport = Transport::new(
            egui::Context::default(),
            0,
            PlaybackMode::Loop,
            PlaybackSettings::default(),
            None,
            #[cfg(windows)]
            None,
        )
        .unwrap();
        transport.send(Command::Start(entries, index)).unwrap();
        transport.send(Command::Pause).unwrap();
        transport.send(Command::Seek(12.0)).unwrap();
        let paused = transport.snapshot();
        assert_eq!(paused.spirit_world, Some(false));

        transport.send(Command::SpiritWorld(true)).unwrap();
        let switched = transport.snapshot();
        assert!(switched.paused);
        assert_eq!(switched.playing.unwrap().index, index);
        assert_eq!(switched.spirit_world, Some(true));
        let timeline = switched.timeline.unwrap();
        assert!(timeline.shares_position_with(&paused.timeline.unwrap()));
        assert_eq!(timeline.position(), 12.0);

        transport.send(Command::Resume).unwrap();
        transport.send(Command::SpiritWorld(false)).unwrap();
        let live = transport.snapshot();
        assert!(!live.paused);
        assert_eq!(live.spirit_world, Some(false));
        assert!(timeline.shares_position_with(&live.timeline.unwrap()));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while timeline.position() <= 12.0 {
            assert!(
                std::time::Instant::now() < deadline,
                "Playback did not advance"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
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
            PlaybackSettings::default(),
            None,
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
        assert!(wait_until(0, false).timeline.is_some());
        std::thread::sleep(OUTPUT_DRAIN_TIME + Duration::from_millis(50));
        transport.send(Command::Resume).unwrap();
        wait_until(0, true);
        transport.send(Command::Stop).unwrap();
        let stopped = transport.snapshot();
        assert!(!stopped.active);
        assert!(stopped.timeline.is_none());
        transport
            .send(Command::Mode(PlaybackMode::Sequential))
            .unwrap();
        transport.send(Command::Start(entries, 0)).unwrap();
        transport.send(Command::Seek(duration)).unwrap();
        let state = wait_until(2, true);
        assert!(state.notice.unwrap().contains("Skipped 1"));
    }
}
