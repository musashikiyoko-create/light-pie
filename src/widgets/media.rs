use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::{
    CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus, MediaPropertiesChangedEventArgs,
    PlaybackInfoChangedEventArgs,
};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_LEFT, VK_LMENU, VK_LSHIFT, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK, VK_N,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, PostMessageW,
};

use super::actions::send_chord_after_mouse_release;
use super::active_window::truncate_chars;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaState {
    pub active: bool,
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
}

impl MediaState {
    pub fn display_label(&self, max_len: usize) -> String {
        if !self.active {
            return String::new();
        }
        let raw = if !self.artist.is_empty() && !self.title.is_empty() {
            format!("{} - {}", self.title, self.artist)
        } else if !self.title.is_empty() {
            self.title.clone()
        } else {
            self.artist.clone()
        };
        truncate_chars(&raw, max_len)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum MediaCommand {
    TogglePlayPause,
    Next,
    Previous,
    Refresh,
}

pub struct MediaController {
    tx: Sender<MediaCommand>,
    pub state: Arc<Mutex<MediaState>>,
}

impl MediaController {
    pub fn spawn(hwnd_raw: isize, notify_msg: u32) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<MediaCommand>();
        let state = Arc::new(Mutex::new(MediaState::default()));
        let state_bg = Arc::clone(&state);
        let refresh_tx = cmd_tx.clone();

        std::thread::spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                .ok()
                .and_then(|op| op.join().ok());

            let Some(mgr) = manager else {
                unsafe {
                    CoUninitialize();
                }
                return;
            };

            // Subscribe to CurrentSessionChanged (fires when Spotify/YouTube/media starts/stops)
            {
                let tx = refresh_tx.clone();
                let handler = TypedEventHandler::<
                    GlobalSystemMediaTransportControlsSessionManager,
                    CurrentSessionChangedEventArgs,
                >::new(move |_, _| {
                    let _ = tx.send(MediaCommand::Refresh);
                    Ok(())
                });
                let _ = mgr.CurrentSessionChanged(&handler);
            }

            let mut bound_session: Option<GlobalSystemMediaTransportControlsSession> = None;
            let bind_session =
                |mgr: &GlobalSystemMediaTransportControlsSessionManager,
                 bound: &mut Option<GlobalSystemMediaTransportControlsSession>,
                 tx: &Sender<MediaCommand>| {
                    let cur = mgr.GetCurrentSession().ok();
                    let changed = match (&*bound, &cur) {
                        (None, None) => false,
                        (Some(a), Some(b)) => {
                            a.SourceAppUserModelId().ok() != b.SourceAppUserModelId().ok()
                        }
                        _ => true,
                    };
                    if changed {
                        *bound = cur;
                        if let Some(ref s) = *bound {
                            let tx1 = tx.clone();
                            let h1 = TypedEventHandler::<
                                GlobalSystemMediaTransportControlsSession,
                                MediaPropertiesChangedEventArgs,
                            >::new(move |_, _| {
                                let _ = tx1.send(MediaCommand::Refresh);
                                Ok(())
                            });
                            let _ = s.MediaPropertiesChanged(&h1);

                            let tx2 = tx.clone();
                            let h2 = TypedEventHandler::<
                                GlobalSystemMediaTransportControlsSession,
                                PlaybackInfoChangedEventArgs,
                            >::new(move |_, _| {
                                let _ = tx2.send(MediaCommand::Refresh);
                                Ok(())
                            });
                            let _ = s.PlaybackInfoChanged(&h2);
                        }
                    }
                };

            let mut last = MediaState::default();
            let push_state = |mgr: &GlobalSystemMediaTransportControlsSessionManager,
                              last: &mut MediaState| {
                let next = read_media_state(mgr);
                if next != *last {
                    *last = next.clone();
                    if let Ok(mut g) = state_bg.lock() {
                        *g = next;
                    }
                    unsafe {
                        let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
                        let _ = PostMessageW(Some(hwnd), notify_msg, WPARAM(0), LPARAM(0));
                    }
                }
            };

            bind_session(&mgr, &mut bound_session, &refresh_tx);
            push_state(&mgr, &mut last);

            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    MediaCommand::TogglePlayPause => {
                        if let Ok(session) = mgr.GetCurrentSession() {
                            let _ = session.TryTogglePlayPauseAsync().and_then(|o| o.join());
                        }
                    }
                    MediaCommand::Next => {
                        handle_skip(&mgr, true);
                    }
                    MediaCommand::Previous => {
                        handle_skip(&mgr, false);
                    }
                    MediaCommand::Refresh => {}
                }
                bind_session(&mgr, &mut bound_session, &refresh_tx);
                push_state(&mgr, &mut last);
            }

            unsafe {
                CoUninitialize();
            }
        });

        Self { tx: cmd_tx, state }
    }

    pub fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.send(cmd);
    }

    pub fn current(&self) -> MediaState {
        self.state.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

/// Tries SMTC skip first, falls back to YouTube shortcuts when focused, then +/-10s seek, then media keys.
fn handle_skip(mgr: &GlobalSystemMediaTransportControlsSessionManager, is_next: bool) {
    if let Ok(session) = mgr.GetCurrentSession() {
        let controls = session.GetPlaybackInfo().and_then(|i| i.Controls()).ok();
        let can_skip = controls
            .as_ref()
            .and_then(|c| {
                if is_next {
                    c.IsNextEnabled().ok()
                } else {
                    c.IsPreviousEnabled().ok()
                }
            })
            .unwrap_or(false);

        if can_skip {
            let ok = if is_next {
                session.TrySkipNextAsync().and_then(|o| o.join()).unwrap_or(false)
            } else {
                session.TrySkipPreviousAsync().and_then(|o| o.join()).unwrap_or(false)
            };
            if ok {
                return;
            }
        }

        // Tier 2: Standalone YouTube video in foreground browser (Shift+N = next video, Alt+Left = previous video)
        if is_youtube_foreground() {
            if is_next {
                send_chord_after_mouse_release(&[(VK_LSHIFT, false), (VK_N, false)]);
            } else {
                send_chord_after_mouse_release(&[(VK_LMENU, false), (VK_LEFT, true)]);
            }
            return;
        }

        // Tier 3: Background browser/player with seek enabled -> seek ±10s cleanly without stealing focus
        let can_seek = controls
            .as_ref()
            .and_then(|c| c.IsPlaybackPositionEnabled().ok())
            .unwrap_or(false);
        if can_seek && let Ok(tl) = session.GetTimelineProperties() {
            if let (Ok(pos), Ok(start), Ok(end)) = (tl.Position(), tl.StartTime(), tl.EndTime()) {
                let delta_100ns: i64 = if is_next { 100_000_000 } else { -100_000_000 }; // ±10s
                let target = (pos.Duration + delta_100ns).clamp(start.Duration, end.Duration.max(start.Duration));
                if session
                    .TryChangePlaybackPositionAsync(target)
                    .and_then(|o| o.join())
                    .unwrap_or(false)
                {
                    return;
                }
            }
        }
    }

    // Tier 4: Hardware media key fallback
    let vk = if is_next {
        VK_MEDIA_NEXT_TRACK
    } else {
        VK_MEDIA_PREV_TRACK
    };
    send_chord_after_mouse_release(&[(vk, true)]);
}

fn is_youtube_foreground() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return false;
        }
        let len = GetWindowTextLengthW(fg);
        if len <= 0 {
            return false;
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(fg, &mut buf);
        let title = String::from_utf16_lossy(&buf[..copied as usize]).to_lowercase();
        title.contains("youtube")
    }
}

fn read_media_state(mgr: &GlobalSystemMediaTransportControlsSessionManager) -> MediaState {
    let Ok(session) = mgr.GetCurrentSession() else {
        return MediaState::default();
    };
    let is_playing = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let (title, artist) = session
        .TryGetMediaPropertiesAsync()
        .ok()
        .and_then(|op| op.join().ok())
        .map(|props| {
            let t = props.Title().map(|h| h.to_string()).unwrap_or_default();
            let a = props.Artist().map(|h| h.to_string()).unwrap_or_default();
            (t.trim().to_string(), a.trim().to_string())
        })
        .unwrap_or_default();

    if title.is_empty() && artist.is_empty() {
        return MediaState::default();
    }

    MediaState {
        active: true,
        title,
        artist,
        is_playing,
    }
}
