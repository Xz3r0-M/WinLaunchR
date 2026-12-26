//! A thread-owned Windows hotkey. No keyboard hook and no idle polling.
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};

use cpui::{Key, KeyCode, Shortcut, Waker};
use windows::Win32::{
    Foundation::{LPARAM, WPARAM},
    System::Threading::GetCurrentThreadId,
    UI::{
        Input::KeyboardAndMouse::{
            HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
            RegisterHotKey, UnregisterHotKey,
        },
        WindowsAndMessaging::{
            GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_HOTKEY, WM_QUIT,
        },
    },
};

const ID: i32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    modifiers: u32,
    vk: u32,
    text: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            modifiers: (MOD_CONTROL | MOD_ALT).0,
            vk: 0x20,
            text: "ctrl-alt-space".into(),
        }
    }
}

impl Config {
    pub fn parse(input: &str) -> Option<Self> {
        let parts = input
            .trim()
            .replace('+', "-")
            .split('-')
            .filter(|part| !part.is_empty())
            .map(str::to_ascii_lowercase)
            .collect::<Vec<_>>();
        let key_name = parts.last()?;
        let key = Shortcut::parse(key_name)?.key;
        let vk = match key {
            KeyCode::Char(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u32,
            KeyCode::Named(key) => named_vk(key)?,
            _ => return None,
        };
        let mut modifiers = HOT_KEY_MODIFIERS(0);
        let mut names = Vec::new();
        for name in &parts[..parts.len().saturating_sub(1)] {
            match name.as_str() {
                "ctrl" | "control" | "mod" => {
                    modifiers |= MOD_CONTROL;
                    names.push("ctrl");
                }
                "alt" => {
                    modifiers |= MOD_ALT;
                    names.push("alt");
                }
                "shift" => {
                    modifiers |= MOD_SHIFT;
                    names.push("shift");
                }
                "win" | "windows" => {
                    modifiers |= MOD_WIN;
                    names.push("win");
                }
                _ => return None,
            }
        }
        let key_text = Shortcut::new(key).to_text()?;
        if names.is_empty() {
            return None;
        }
        names.push(key_text.as_str());
        Some(Self {
            modifiers: modifiers.0,
            vk,
            text: names.join("-"),
        })
    }

    pub fn label(&self) -> String {
        self.text
            .split('-')
            .map(|part| match part {
                "ctrl" => "Ctrl".into(),
                "alt" => "Alt".into(),
                "shift" => "Shift".into(),
                "win" => "Win".into(),
                key => {
                    let mut chars = key.chars();
                    chars
                        .next()
                        .map(|first| first.to_ascii_uppercase().to_string() + chars.as_str())
                        .unwrap_or_default()
                }
            })
            .collect::<Vec<_>>()
            .join("+")
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

fn named_vk(key: Key) -> Option<u32> {
    Some(match key {
        Key::Backspace => 0x08,
        Key::Delete => 0x2e,
        Key::Insert => 0x2d,
        Key::Left => 0x25,
        Key::Right => 0x27,
        Key::Up => 0x26,
        Key::Down => 0x28,
        Key::Home => 0x24,
        Key::End => 0x23,
        Key::Enter => 0x0d,
        Key::Tab => 0x09,
        Key::Space => 0x20,
        Key::Escape => 0x1b,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7a,
        Key::F12 => 0x7b,
        _ => return None,
    })
}

pub struct Hotkey {
    id: u32,
    events: Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl Hotkey {
    pub fn register(waker: Waker, config: &Config) -> Option<Self> {
        let (ready, startup) = mpsc::channel();
        let (send, events) = mpsc::channel();
        let modifiers = HOT_KEY_MODIFIERS(config.modifiers) | MOD_NOREPEAT;
        let vk = config.vk;
        let worker = thread::Builder::new()
            .name("hotkey".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: Create our own message queue before publishing the thread ID.
                // The registration belongs to this thread, not to a borrowed HWND.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    if RegisterHotKey(None, ID, modifiers, vk).is_err() {
                        let _ = ready.send(0);
                        return;
                    }
                    if ready.send(GetCurrentThreadId()).is_ok() {
                        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                            if msg.message == WM_HOTKEY && msg.wParam.0 == ID as usize {
                                if send.send(()).is_err() {
                                    break;
                                }
                                waker.wake();
                            }
                        }
                    }
                    let _ = UnregisterHotKey(None, ID);
                }
                drop(send);
                waker.wake();
            })
            .ok()?;
        let id = startup.recv().ok()?;
        if id == 0 {
            let _ = worker.join();
            return None;
        }
        Some(Self {
            id,
            events,
            worker: Some(worker),
        })
    }

    pub fn pressed(&self) -> Result<bool, mpsc::TryRecvError> {
        let mut pressed = false;
        loop {
            match self.events.try_recv() {
                Ok(()) => pressed = true,
                Err(mpsc::TryRecvError::Empty) => return Ok(pressed),
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Hotkey {
    fn drop(&mut self) {
        // SAFETY: Our listener created its queue before returning this ID. WM_QUIT
        // carries no pointers; the listener releases its registration on exit.
        let Some(worker) = self.worker.take() else {
            return;
        };
        if !worker.is_finished()
            && unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes_supported_shortcuts() {
        let config = Config::parse("Ctrl+Alt+Space").unwrap();
        assert_eq!(config, Config::default());
        assert_eq!(config.label(), "Ctrl+Alt+Space");
        assert_eq!(
            Config::parse("ctrl-shift-f8").unwrap().text(),
            "ctrl-shift-f8"
        );
    }

    #[test]
    fn rejects_unmodified_and_unsupported_shortcuts() {
        assert!(Config::parse("Space").is_none());
        assert!(Config::parse("Ctrl+Alt+NotAKey").is_none());
        assert_eq!(Config::parse("Win+Space").unwrap().text(), "win-space");
    }
}
