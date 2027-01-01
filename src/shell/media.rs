//! What is playing: Windows' "system media transport controls". Browsers
//! (Brave, Chrome, Edge, Firefox: YouTube Music, Spotify Web, …), Spotify and
//! most players report their track there, with cover art and position, and
//! accept play / pause / next / previous / shuffle / repeat / seek.
//!
//! A background thread polls once a second and runs the commands.

use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as Manager,
};
use windows::Media::MediaPlaybackAutoRepeatMode;
use windows::Storage::Streams::DataReader;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Repeat {
    #[default]
    Off,
    Track,
    List,
}

#[derive(Clone, Default)]
pub struct Track {
    /// The player's app id (AUMID), to find its window.
    pub source: String,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// Cover art (RGBA) and a number that changes with it.
    pub art: Option<Arc<(usize, usize, Vec<u8>)>>,
    pub art_gen: u64,
}

pub enum Cmd {
    TogglePlay,
    Stop,
    Next,
    Prev,
    Shuffle(bool),
    Repeat(Repeat),
}

pub struct Media {
    pub track: Arc<Mutex<Option<Track>>>,
    tx: Sender<Cmd>,
}

impl Media {
    pub fn start() -> Self {
        let track = Arc::new(Mutex::new(None));
        let (tx, rx) = channel();
        // `--snap` (pictures of the panel) always has something to show.
        if std::env::args().any(|a| a == "--snap") {
            *track.lock().unwrap_or_else(|p| p.into_inner()) = Some(Track {
                title: "A track with quite a long title, longer than its place".into(),
                artist: "Someone".into(),
                playing: true,
                repeat: Repeat::List,
                ..Default::default()
            });
            return Self { track, tx };
        }
        let t = track.clone();
        std::thread::Builder::new()
            .name("delfin-media".into())
            .spawn(move || worker(t, rx))
            .ok();
        Self { track, tx }
    }

    pub fn current(&self) -> Option<Track> {
        self.track.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    pub fn send(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }
}

fn read_art(session: &Session) -> Option<(usize, usize, Vec<u8>)> {
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let reference = props.Thumbnail().ok()?;
    let stream = reference.OpenReadAsync().ok()?.join().ok()?;
    let size = stream.Size().ok()? as u32;
    if size == 0 || size > 20_000_000 {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size).ok()?.join().ok()?;
    let mut buf = vec![0u8; size as usize];
    reader.ReadBytes(&mut buf).ok()?;
    let img = image::load_from_memory(&buf).ok()?;
    // Browsers often send a wide 16:9 frame with the cover in the middle;
    // crop to a centred square, then shrink to 256 px.
    let (w, h) = (img.width(), img.height());
    let side = w.min(h);
    let img = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let img = img.resize_exact(256, 256, image::imageops::FilterType::Triangle).to_rgba8();
    Some((256, 256, img.into_raw()))
}

fn snapshot(session: &Session, prev: Option<&Track>, gen: &mut u64) -> Option<Track> {
    let props = session.TryGetMediaPropertiesAsync().ok()?.join().ok()?;
    let title = props.Title().ok()?.to_string();
    if title.is_empty() {
        return None;
    }
    let artist = props.Artist().map(|s| s.to_string()).unwrap_or_default();
    let info = session.GetPlaybackInfo().ok()?;
    let status = info.PlaybackStatus().ok()?.0; // 4 = playing, 5 = paused
    let shuffle = info.IsShuffleActive().ok().and_then(|r| r.Value().ok()).unwrap_or(false);
    let repeat = match info.AutoRepeatMode().ok().and_then(|r| r.Value().ok()) {
        Some(MediaPlaybackAutoRepeatMode::Track) => Repeat::Track,
        Some(MediaPlaybackAutoRepeatMode::List) => Repeat::List,
        _ => Repeat::Off,
    };
    let playing = status == 4;
    let same_song = prev.is_some_and(|p| p.title == title && p.artist == artist);
    let (art, art_gen) = match prev {
        Some(p) if same_song && p.art.is_some() => (p.art.clone(), p.art_gen),
        _ => {
            *gen += 1;
            (read_art(session).map(Arc::new), *gen)
        }
    };
    Some(Track {
        source: session.SourceAppUserModelId().map(|s| s.to_string()).unwrap_or_default(),
        title,
        artist,
        playing,
        shuffle,
        repeat,
        art,
        art_gen,
    })
}

fn run(session: &Session, cmd: Cmd) {
    let ok = match cmd {
        Cmd::TogglePlay => session.TryTogglePlayPauseAsync().and_then(|op| op.join()),
        Cmd::Stop => session.TryStopAsync().and_then(|op| op.join()),
        Cmd::Next => session.TrySkipNextAsync().and_then(|op| op.join()),
        Cmd::Prev => session.TrySkipPreviousAsync().and_then(|op| op.join()),
        Cmd::Shuffle(on) => session.TryChangeShuffleActiveAsync(on).and_then(|op| op.join()),
        Cmd::Repeat(r) => {
            let m = match r {
                Repeat::Off => MediaPlaybackAutoRepeatMode::None,
                Repeat::Track => MediaPlaybackAutoRepeatMode::Track,
                Repeat::List => MediaPlaybackAutoRepeatMode::List,
            };
            session.TryChangeAutoRepeatModeAsync(m).and_then(|op| op.join())
        }
    };
    let _ = ok;
}

fn worker(out: Arc<Mutex<Option<Track>>>, rx: Receiver<Cmd>) {
    unsafe {
        windows_sys::Win32::System::Com::CoInitializeEx(std::ptr::null(), 0); // multithreaded
    }
    let mut manager: Option<Manager> = None;
    let mut gen = 0u64;
    let mut missing_since: Option<Instant> = None;
    loop {
        if manager.is_none() {
            manager = Manager::RequestAsync().ok().and_then(|op| op.join().ok());
        }
        let session = manager.as_ref().and_then(|m| m.GetCurrentSession().ok());
        // Commands first, so the next snapshot already shows their effect.
        let mut did = false;
        while let Ok(c) = rx.try_recv() {
            if let Some(s) = &session {
                run(s, c);
                did = true;
            }
        }
        if did {
            std::thread::sleep(Duration::from_millis(150));
        }
        let prev = out.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut now = session.as_ref().and_then(|s| snapshot(s, prev.as_ref(), &mut gen));
        // While a player changes tracks it briefly reports no title (or no
        // session at all). Keep showing the last track for a few seconds so
        // the panel element doesn't blink away and back.
        match (&now, &prev) {
            (None, Some(p)) => {
                let since = *missing_since.get_or_insert_with(Instant::now);
                if since.elapsed() < Duration::from_secs(4) {
                    now = Some(p.clone());
                }
            }
            _ => missing_since = None,
        }
        // Playing: check every second (position, next track). Paused or
        // nothing playing: every 3 s is enough. A command wakes it at once.
        let wait = if now.as_ref().is_some_and(|t| t.playing) { 1000 } else { 3000 };
        *out.lock().unwrap_or_else(|p| p.into_inner()) = now;
        if let Ok(c) = rx.recv_timeout(Duration::from_millis(wait)) {
            if let Some(s) = &session {
                run(s, c);
                std::thread::sleep(Duration::from_millis(150));
            }
        }
    }
}

