//! Sichere Terminalintegration über Crossterm statt handgeschriebenem libc-FFI.

use std::io::{self, IsTerminal, Stdout, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Once, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers,
};
use crossterm::execute;
use crossterm::style::ResetColor;
use crossterm::terminal::{
    self, DisableLineWrap, EnableLineWrap, EnterAlternateScreen, LeaveAlternateScreen,
};

use crate::input::{Key, UserInput};

#[cfg(not(target_os = "linux"))]
compile_error!("lumen unterstützt ausschließlich Linux.");

fn map_key(event: KeyEvent) -> Key {
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    match event.code {
        KeyCode::Char(c) if control => Key::Ctrl(c.to_ascii_lowercase()),
        KeyCode::Char(c) => Key::Char(c),
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab | KeyCode::BackTab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Esc => Key::Esc,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::F(number) => Key::F(number),
        _ => Key::Unknown,
    }
}

/// Stellt das Terminal auch bei einer Panik vor der Panic-Ausgabe wieder her.
fn install_panic_hook() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Bricht nur ein Hintergrund-Thread ab, läuft die Oberfläche weiter
            // und meldet den Fehler selbst.
            if thread::current().name() != Some("main") {
                return;
            }
            let _ = terminal::disable_raw_mode();
            let mut stdout = io::stdout();
            let _ = execute!(
                stdout,
                ResetColor,
                DisableBracketedPaste,
                EnableLineWrap,
                Show,
                LeaveAlternateScreen
            );
            previous(info);
        }));
    });
}

#[derive(Debug)]
struct SudoKeepalive {
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for SudoKeepalive {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Terminal im Raw-Mode und auf dem alternativen Bildschirm.
#[derive(Debug)]
pub struct Terminal {
    stdout: Stdout,
    sudo_keepalive: Option<SudoKeepalive>,
}

impl Terminal {
    /// Aktiviert Raw-Mode und den alternativen Bildschirm.
    pub fn enter() -> io::Result<Self> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "lumen benötigt ein interaktives Terminal auf stdin und stdout",
            ));
        }
        terminal::enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(error) = execute!(
            stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            Hide,
            DisableLineWrap,
            ResetColor
        ) {
            let _ = execute!(
                stdout,
                ResetColor,
                DisableBracketedPaste,
                EnableLineWrap,
                Show,
                LeaveAlternateScreen
            );
            let _ = terminal::disable_raw_mode();
            return Err(error);
        }
        install_panic_hook();
        Ok(Self {
            stdout,
            sudo_keepalive: None,
        })
    }

    /// Größe als (Spalten, Zeilen).
    pub fn size(&self) -> io::Result<(usize, usize)> {
        let (width, height) = terminal::size()?;
        Ok((usize::from(width).max(1), usize::from(height).max(1)))
    }

    /// Schreibt einen kompletten Frame und leert den Ausgabepuffer.
    pub fn write(&self, data: &str) -> io::Result<()> {
        let mut stdout = &self.stdout;
        stdout.write_all(data.as_bytes())?;
        stdout.flush()
    }

    fn start_sudo_keepalive(&mut self) {
        if self.sudo_keepalive.is_some() {
            return;
        }
        let (stop, stopped) = mpsc::channel();
        let worker = thread::spawn(move || {
            loop {
                match stopped.recv_timeout(Duration::from_secs(60)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        let _ = Command::new("sudo")
                            .args(["-n", "-v"])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    }
                }
            }
        });
        self.sudo_keepalive = Some(SudoKeepalive {
            stop,
            worker: Some(worker),
        });
    }

    /// Aktiviert eine sitzungsweite sudo-Ticket-Erneuerung, ohne das TUI-Terminal
    /// während der Passwortabfrage im Raw-Mode oder Alternate-Screen zu belassen.
    pub fn authenticate_sudo(&mut self) -> io::Result<()> {
        terminal::disable_raw_mode()?;
        if let Err(error) = execute!(
            self.stdout,
            ResetColor,
            DisableBracketedPaste,
            EnableLineWrap,
            Show,
            LeaveAlternateScreen
        ) {
            let _ = terminal::enable_raw_mode();
            return Err(error);
        }
        let authentication = Command::new("sudo").arg("-v").status();
        let screen_restore = execute!(
            self.stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            Hide,
            DisableLineWrap,
            ResetColor
        );
        let raw_restore = terminal::enable_raw_mode();
        match (authentication, screen_restore.and(raw_restore)) {
            (Ok(status), Ok(())) if status.success() => {
                self.start_sudo_keepalive();
                Ok(())
            }
            (Ok(_), Ok(())) => Err(io::Error::other("sudo-Authentifizierung abgebrochen")),
            (Err(error), Ok(())) => Err(error),
            (_, Err(error)) => Err(error),
        }
    }

    pub fn run_nano(&mut self, path: &Path, elevated: bool) -> io::Result<()> {
        self.run_nano_mode(path, elevated, &[])
    }

    /// Bearbeitet eine Namensliste: nano darf darin weder lange Zeilen umbrechen
    /// noch Zeilenenden umwandeln.
    pub fn run_nano_names(&mut self, path: &Path) -> io::Result<()> {
        self.run_nano_mode(path, false, &["--nowrap", "--noconvert"])
    }

    pub fn run_nano_view(&mut self, path: &Path) -> io::Result<()> {
        self.run_nano_mode(path, false, &["-v"])
    }

    fn run_nano_mode(&mut self, path: &Path, elevated: bool, options: &[&str]) -> io::Result<()> {
        terminal::disable_raw_mode()?;
        if let Err(error) = execute!(
            self.stdout,
            ResetColor,
            DisableBracketedPaste,
            EnableLineWrap,
            Show,
            LeaveAlternateScreen
        ) {
            let _ = terminal::enable_raw_mode();
            return Err(error);
        }
        let result = if elevated {
            Command::new("sudo").arg("-v").status().and_then(|status| {
                if !status.success() {
                    return Err(io::Error::other("sudo-Authentifizierung abgebrochen"));
                }
                self.start_sudo_keepalive();
                Command::new("sudo")
                    .arg("-n")
                    .arg("nano")
                    .arg(path)
                    .status()
            })
        } else {
            Command::new("nano").args(options).arg(path).status()
        };
        let screen_restore = execute!(
            self.stdout,
            EnterAlternateScreen,
            EnableBracketedPaste,
            Hide,
            DisableLineWrap,
            ResetColor
        );
        let raw_restore = terminal::enable_raw_mode();
        let restore = screen_restore.and(raw_restore);
        match (result, restore) {
            (Ok(status), Ok(())) if status.success() => Ok(()),
            (Ok(status), Ok(())) => {
                Err(io::Error::other(format!("nano wurde mit {status} beendet")))
            }
            (Err(error), Ok(())) => Err(error),
            (_, Err(error)) => Err(error),
        }
    }

    /// Wartet bis zu `timeout_ms` auf ein Terminalereignis.
    pub fn poll_input(&self, timeout_ms: i32) -> io::Result<bool> {
        event::poll(Duration::from_millis(timeout_ms.max(0) as u64))
    }

    /// Liest das nächste Ereignis; Loslassen von Tasten u. Ä. wird ignoriert.
    pub fn read_input(&self) -> io::Result<Option<UserInput>> {
        Ok(match event::read()? {
            Event::Key(event) if event.kind != KeyEventKind::Release => {
                Some(UserInput::Key(map_key(event)))
            }
            Event::Paste(text) => Some(UserInput::Paste(text)),
            _ => None,
        })
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = execute!(
            self.stdout,
            ResetColor,
            DisableBracketedPaste,
            EnableLineWrap,
            Show,
            LeaveAlternateScreen
        );
        let _ = terminal::disable_raw_mode();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crossterm_maps_navigation_and_control_keys() {
        let cases = [
            (KeyCode::Char('q'), KeyModifiers::NONE, Key::Char('q')),
            (KeyCode::Char('c'), KeyModifiers::CONTROL, Key::Ctrl('c')),
            (KeyCode::Enter, KeyModifiers::NONE, Key::Enter),
            (KeyCode::Backspace, KeyModifiers::NONE, Key::Backspace),
            (KeyCode::PageDown, KeyModifiers::NONE, Key::PageDown),
            (KeyCode::F(5), KeyModifiers::NONE, Key::F(5)),
        ];
        for (code, modifiers, expected) in cases {
            assert_eq!(map_key(KeyEvent::new(code, modifiers)), expected);
        }
    }
}
