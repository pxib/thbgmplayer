use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;
use windows::Win32::System::Pipes::{PeekNamedPipe, SetNamedPipeHandleState, PIPE_NOWAIT};

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
const MAX_PAYLOAD: usize = 64 * 1024;
const FIRST_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(30);
const DEFAULT_APPLICATION_ID: &str = "1580876129378635839";

#[derive(Clone, PartialEq, Eq)]
pub struct Activity {
    title: String,
    game: Option<String>,
    image_key: String,
    timestamps: Option<(i64, i64)>,
}

impl Activity {
    pub fn new(
        title: &str,
        game: Option<&str>,
        image_key: Option<&str>,
        progress: Option<(f64, f64)>,
    ) -> Self {
        let title = title.trim();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|duration| duration.as_secs() as i64);
        let timestamps = progress.and_then(|(elapsed, total)| {
            let now = now?;
            (total.is_finite() && total > 0.0 && elapsed.is_finite())
                .then(|| {
                    let end = now.saturating_add((total - elapsed).max(0.0) as i64);
                    (end > now).then_some((now.saturating_sub(elapsed.max(0.0) as i64), end))
                })
                .flatten()
        });
        Self {
            title: if title.is_empty() {
                "Audio track".to_owned()
            } else {
                title.chars().take(128).collect()
            },
            game: game
                .map(str::trim)
                .filter(|game| !game.is_empty())
                .map(|game| game.chars().take(128).collect()),
            image_key: image_key.unwrap_or("thbgmplayer").to_owned(),
            timestamps,
        }
    }

    fn payload(&self) -> Value {
        let mut payload = json!({ "type": 2, "details": self.title });
        if let Some(game) = &self.game {
            payload["state"] = json!(game);
        }
        payload["assets"] = json!({ "large_image": self.image_key });
        if let Some((start, end)) = self.timestamps {
            payload["timestamps"] = json!({ "start": start, "end": end });
        }
        payload
    }
}

fn application_id() -> String {
    std::env::var("THBGM_DISCORD_APP_ID")
        .ok()
        .into_iter()
        .chain(option_env!("THBGM_DISCORD_APP_ID").map(str::to_owned))
        .find(|id| id.parse::<u64>().is_ok_and(|value| value > 0))
        .unwrap_or_else(|| DEFAULT_APPLICATION_ID.to_owned())
}

pub struct DiscordPresence {
    sender: Option<mpsc::Sender<Option<Activity>>>,
    worker: Option<JoinHandle<()>>,
}

impl DiscordPresence {
    pub fn start() -> io::Result<Self> {
        let (sender, receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("discord-presence".to_owned())
            .spawn(move || run(&application_id(), receiver))?;
        Ok(Self {
            sender: Some(sender),
            worker: Some(worker),
        })
    }

    pub fn update(&self, activity: Option<Activity>) {
        if let Some(sender) = &self.sender {
            let _ = sender.send(activity);
        }
    }
}

impl Drop for DiscordPresence {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(application_id: &str, receiver: mpsc::Receiver<Option<Activity>>) {
    let mut desired = None;
    let mut client: Option<Client> = None;
    let mut retry = FIRST_RETRY;
    let mut next_attempt = Instant::now();
    loop {
        let update = if let Some(client) = &client {
            receiver.recv_timeout(if client.ready {
                Duration::from_secs(2)
            } else {
                Duration::from_millis(25)
            })
        } else if desired.is_some() {
            receiver.recv_timeout(next_attempt.saturating_duration_since(Instant::now()))
        } else {
            receiver.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        match update {
            Ok(activity) => {
                desired = activity;
                // After a burst of playback changes, only the latest state matters.
                while let Ok(activity) = receiver.try_recv() {
                    desired = activity;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                clear(client);
                return;
            }
        }

        let Some(activity) = &desired else {
            clear(client.take());
            retry = FIRST_RETRY;
            next_attempt = Instant::now();
            continue;
        };

        if client.is_none() && Instant::now() >= next_attempt {
            client = Client::connect(application_id).ok();
            next_attempt = Instant::now() + retry;
            retry = (retry * 2).min(MAX_RETRY);
        }
        if let Some(connection) = &mut client {
            match connection.update(activity) {
                Ok(()) if connection.ready => retry = FIRST_RETRY,
                Ok(()) => {}
                Err(_) => client = None,
            }
        }
    }
}

fn clear(client: Option<Client>) {
    if let Some(mut client) = client.filter(|client| client.published.is_some()) {
        let _ = client.set_activity(None);
    }
}

struct Client {
    pipe: File,
    incoming: Vec<u8>,
    handshake_deadline: Instant,
    ready: bool,
    published: Option<Activity>,
    nonce: u64,
}

impl Client {
    fn connect(application_id: &str) -> io::Result<Self> {
        let pipe = (0..10)
            .find_map(|index| {
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .security_qos_flags(SECURITY_IDENTIFICATION.0)
                    .open(format!(r"\\?\pipe\discord-ipc-{index}"))
                    .ok()
            })
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        // Keep shutdown and playback independent of an unresponsive Discord client.
        unsafe {
            SetNamedPipeHandleState(
                HANDLE(pipe.as_raw_handle() as isize),
                Some(&PIPE_NOWAIT),
                None,
                None,
            )
        }?;
        let mut client = Self {
            pipe,
            incoming: Vec::new(),
            handshake_deadline: Instant::now() + Duration::from_secs(1),
            ready: false,
            published: None,
            nonce: 0,
        };
        client.write(
            HANDSHAKE,
            &serde_json::to_vec(&json!({
                "v": 1,
                "client_id": application_id,
            }))?,
        )?;
        Ok(client)
    }

    fn update(&mut self, activity: &Activity) -> io::Result<()> {
        // In nonblocking mode, File::read can report zero bytes on a live idle pipe.
        loop {
            let mut available = 0;
            unsafe {
                PeekNamedPipe(
                    HANDLE(self.pipe.as_raw_handle() as isize),
                    None,
                    0,
                    None,
                    Some(&mut available),
                    None,
                )
            }?;
            if available == 0 {
                break;
            }
            let mut buffer = [0; 4096];
            let capacity = buffer.len().min(available as usize);
            let count = self.pipe.read(&mut buffer[..capacity])?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            self.incoming.extend_from_slice(&buffer[..count]);
        }
        while self.incoming.len() >= 8 {
            let opcode = u32::from_le_bytes(self.incoming[..4].try_into().unwrap());
            let length = u32::from_le_bytes(self.incoming[4..8].try_into().unwrap()) as usize;
            if length > MAX_PAYLOAD {
                return Err(io::ErrorKind::InvalidData.into());
            }
            if self.incoming.len() < 8 + length {
                break;
            }
            let payload = self.incoming[8..8 + length].to_vec();
            self.incoming.drain(..8 + length);
            match opcode {
                FRAME => {
                    let message: Value = serde_json::from_slice(&payload)?;
                    match message["evt"].as_str() {
                        Some("READY") => self.ready = true,
                        Some("ERROR") => return Err(io::ErrorKind::InvalidData.into()),
                        _ => {}
                    }
                }
                CLOSE => return Err(io::ErrorKind::BrokenPipe.into()),
                PING => self.write(PONG, &payload)?,
                _ => {}
            }
        }

        if self.ready {
            if self.published.as_ref() != Some(activity) {
                self.set_activity(Some(activity))?;
                self.published = Some(activity.clone());
            }
        } else if Instant::now() >= self.handshake_deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }

    fn set_activity(&mut self, activity: Option<&Activity>) -> io::Result<()> {
        self.nonce += 1;
        let request = json!({
            "cmd": "SET_ACTIVITY",
            "nonce": self.nonce.to_string(),
            "args": {
                "pid": std::process::id(),
                "activity": activity.map(Activity::payload),
            },
        });
        self.write(FRAME, &serde_json::to_vec(&request)?)
    }

    fn write(&mut self, opcode: u32, payload: &[u8]) -> io::Result<()> {
        let mut bytes = Vec::with_capacity(8 + payload.len());
        bytes.extend_from_slice(&opcode.to_le_bytes());
        bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes.extend_from_slice(payload);
        self.pipe.write_all(&bytes)
    }
}
