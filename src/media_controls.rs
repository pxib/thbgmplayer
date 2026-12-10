use crate::playback::{Command, PlaybackSnapshot};
use windows::{
    core::{Result, HSTRING},
    Foundation::{EventRegistrationToken, TypedEventHandler},
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
        SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsButtonPressedEventArgs,
    },
    Win32::{
        Foundation::HWND,
        System::WinRT::{
            ISystemMediaTransportControlsInterop, RoGetActivationFactory, RoInitialize,
            RoUninitialize, RO_INIT_MULTITHREADED,
        },
    },
};

pub struct MediaControls {
    controls: SystemMediaTransportControls,
    token: EventRegistrationToken,
    title: Option<String>,
    status: MediaPlaybackStatus,
    previous: bool,
    next: bool,
    _apartment: Apartment,
}

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // Balances RoInitialize on the playback thread after releasing the controls.
        unsafe { RoUninitialize() };
    }
}

impl MediaControls {
    pub fn new(window: HWND, mut send: impl FnMut(Command) + Send + 'static) -> Result<Self> {
        // The activation factory binds the transport controls to this desktop window.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        let apartment = Apartment;
        let controls: SystemMediaTransportControls = unsafe {
            let factory: ISystemMediaTransportControlsInterop = RoGetActivationFactory(
                &HSTRING::from("Windows.Media.SystemMediaTransportControls"),
            )?;
            factory.GetForWindow(window)?
        };
        controls.SetIsEnabled(false)?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        let token = controls.ButtonPressed(&TypedEventHandler::<
            SystemMediaTransportControls,
            SystemMediaTransportControlsButtonPressedEventArgs,
        >::new(move |_, args| {
            let Some(args) = args else { return Ok(()) };
            let command = match args.Button()? {
                Button::Play => Command::Resume,
                Button::Pause => Command::Pause,
                Button::Stop => Command::Stop,
                Button::Previous => Command::Step(false),
                Button::Next => Command::Step(true),
                _ => return Ok(()),
            };
            send(command);
            Ok(())
        }))?;
        Ok(Self {
            controls,
            token,
            title: None,
            status: MediaPlaybackStatus::Closed,
            previous: false,
            next: false,
            _apartment: apartment,
        })
    }

    pub fn update(&mut self, snapshot: &PlaybackSnapshot) -> Result<()> {
        let title = snapshot
            .playing
            .as_ref()
            .map(|playing| playing.entries[playing.index].name());
        let previous = snapshot
            .playing
            .as_ref()
            .is_some_and(|playing| playing.previous);
        let next = snapshot
            .playing
            .as_ref()
            .is_some_and(|playing| playing.next);
        let status = match (title, snapshot.active, snapshot.paused) {
            (None, _, _) => MediaPlaybackStatus::Closed,
            (_, false, _) => MediaPlaybackStatus::Stopped,
            (_, _, true) => MediaPlaybackStatus::Paused,
            _ => MediaPlaybackStatus::Playing,
        };
        if title != self.title.as_deref() {
            if let Some(title) = title {
                let display = self.controls.DisplayUpdater()?;
                display.SetType(MediaPlaybackType::Music)?;
                display.MusicProperties()?.SetTitle(&HSTRING::from(title))?;
                display.Update()?;
            }
            if title.is_some() != self.title.is_some() {
                self.controls.SetIsEnabled(title.is_some())?;
            }
            self.title = title.map(str::to_owned);
        }
        if status != self.status {
            self.controls.SetPlaybackStatus(status)?;
            self.status = status;
        }
        if previous != self.previous {
            self.controls.SetIsPreviousEnabled(previous)?;
            self.previous = previous;
        }
        if next != self.next {
            self.controls.SetIsNextEnabled(next)?;
            self.next = next;
        }
        Ok(())
    }
}

impl Drop for MediaControls {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.token);
        let _ = self.controls.SetIsEnabled(false);
    }
}
