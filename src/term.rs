//! Dünne Schicht über das Linux-Terminal: Raw-Mode, Fenstergröße, Warten auf
//! Eingabe. Spricht direkt mit libc (termios, ioctl, poll) – ohne Crates.
//!
//! Dies ist das **einzige** Modul mit `unsafe`. Jeder Aufruf ist unten mit
//! seiner Begründung versehen.
#![allow(unsafe_code)]

use std::ffi::{c_int, c_short, c_uchar, c_uint, c_ulong, c_ushort};
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::{Mutex, Once, PoisonError};

#[cfg(not(target_os = "linux"))]
compile_error!("lumen unterstützt ausschließlich Linux.");

/// Alternativer Bildschirm, Cursor und Zeilenumbruch aus.
const ENTER: &str = "\x1b[?1049h\x1b[?25l\x1b[?7l";
/// Gegenstück zu [`ENTER`].
const LEAVE: &str = "\x1b[0m\x1b[?7h\x1b[?25h\x1b[?1049l";

const NCCS: usize = 32;
const TCSAFLUSH: c_int = 2;
const TIOCGWINSZ: c_ulong = 0x5413;
const POLLIN: c_short = 0x0001;

const IGNBRK: c_uint = 0o1;
const BRKINT: c_uint = 0o2;
const PARMRK: c_uint = 0o10;
const ISTRIP: c_uint = 0o40;
const INLCR: c_uint = 0o100;
const IGNCR: c_uint = 0o200;
const ICRNL: c_uint = 0o400;
const IXON: c_uint = 0o2000;
const OPOST: c_uint = 0o1;
const ISIG: c_uint = 0o1;
const ICANON: c_uint = 0o2;
const ECHO: c_uint = 0o10;
const ECHONL: c_uint = 0o100;
const IEXTEN: c_uint = 0o100_000;
const CSIZE: c_uint = 0o60;
const PARENB: c_uint = 0o400;
const CS8: c_uint = 0o60;
const VTIME: usize = 5;
const VMIN: usize = 6;

/// `struct termios` wie in glibc/musl auf Linux (x86, ARM, RISC-V).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct Termios {
    c_iflag: c_uint,
    c_oflag: c_uint,
    c_cflag: c_uint,
    c_lflag: c_uint,
    c_line: c_uchar,
    c_cc: [c_uchar; NCCS],
    c_ispeed: c_uint,
    c_ospeed: c_uint,
}

impl Termios {
    const ZERO: Self = Self {
        c_iflag: 0,
        c_oflag: 0,
        c_cflag: 0,
        c_lflag: 0,
        c_line: 0,
        c_cc: [0; NCCS],
        c_ispeed: 0,
        c_ospeed: 0,
    };
}

#[repr(C)]
struct Winsize {
    ws_row: c_ushort,
    ws_col: c_ushort,
    ws_xpixel: c_ushort,
    ws_ypixel: c_ushort,
}

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: c_short,
    revents: c_short,
}

unsafe extern "C" {
    fn tcgetattr(fd: c_int, termios: *mut Termios) -> c_int;
    fn tcsetattr(fd: c_int, optional_actions: c_int, termios: *const Termios) -> c_int;
    fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
}

/// Zustand, der beim Beenden (oder bei einer Panik) wiederhergestellt wird.
struct Saved {
    tty: File,
    orig: Termios,
}

static SAVED: Mutex<Option<Saved>> = Mutex::new(None);

fn get_attr(fd: RawFd) -> io::Result<Termios> {
    let mut termios = Termios::ZERO;
    // SAFETY: `termios` ist ein gültiger, beschreibbarer Speicherbereich in
    // der Größe von `struct termios`; `fd` bleibt für den Aufruf offen.
    let rc = unsafe { tcgetattr(fd, &raw mut termios) };
    if rc == 0 {
        Ok(termios)
    } else {
        Err(io::Error::last_os_error())
    }
}

fn set_attr(fd: RawFd, termios: &Termios) -> io::Result<()> {
    // SAFETY: `termios` zeigt auf eine vollständig initialisierte Struktur;
    // `fd` bleibt für den Aufruf offen.
    let rc = unsafe { tcsetattr(fd, TCSAFLUSH, termios) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Entspricht `cfmakeraw`: keine Zeilenpufferung, kein Echo, keine Signale.
fn make_raw(termios: &mut Termios) {
    termios.c_iflag &= !(IGNBRK | BRKINT | PARMRK | ISTRIP | INLCR | IGNCR | ICRNL | IXON);
    termios.c_oflag &= !OPOST;
    termios.c_lflag &= !(ECHO | ECHONL | ICANON | ISIG | IEXTEN);
    termios.c_cflag &= !(CSIZE | PARENB);
    termios.c_cflag |= CS8;
    termios.c_cc[VMIN] = 1;
    termios.c_cc[VTIME] = 0;
}

/// Stellt das Terminal wieder her. Mehrfaches Aufrufen ist unschädlich.
fn restore() {
    let saved = SAVED.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some(mut saved) = saved {
        // Best effort: Fehler beim Aufräumen lassen sich nicht sinnvoll behandeln.
        let _ = saved.tty.write_all(LEAVE.as_bytes());
        let _ = saved.tty.flush();
        let _ = set_attr(saved.tty.as_raw_fd(), &saved.orig);
    }
}

/// Sorgt dafür, dass eine Panik das Terminal vor der Meldung zurücksetzt.
fn install_panic_hook() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            previous(info);
        }));
    });
}

/// Das Terminal im Raw-Mode auf dem alternativen Bildschirm.
/// Beim Drop wird der ursprüngliche Zustand wiederhergestellt.
#[derive(Debug)]
pub struct Terminal {
    tty: File,
}

impl Terminal {
    /// Öffnet `/dev/tty` und schaltet in den Raw-Mode.
    pub fn enter() -> io::Result<Self> {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let fd = tty.as_raw_fd();
        let orig = get_attr(fd)?;
        let saved_tty = tty.try_clone()?;
        let terminal = Self { tty };
        *SAVED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Saved {
            tty: saved_tty,
            orig,
        });
        install_panic_hook();

        let mut raw = orig;
        make_raw(&mut raw);
        set_attr(fd, &raw)?;
        terminal.write(ENTER)?;
        Ok(terminal)
    }

    /// Größe als `(Spalten, Zeilen)`.
    pub fn size(&self) -> io::Result<(usize, usize)> {
        let mut size = Winsize {
            ws_row: 0,
            ws_col: 0,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: `TIOCGWINSZ` schreibt genau eine `struct winsize` in den
        // übergebenen Zeiger; `size` hat dieses Layout und ist beschreibbar.
        let rc = unsafe { ioctl(self.tty.as_raw_fd(), TIOCGWINSZ, &raw mut size) };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        if size.ws_col == 0 || size.ws_row == 0 {
            return Ok((80, 24));
        }
        Ok((usize::from(size.ws_col), usize::from(size.ws_row)))
    }

    /// Schreibt einen kompletten Frame in einem Rutsch.
    pub fn write(&self, data: &str) -> io::Result<()> {
        let mut tty = &self.tty;
        tty.write_all(data.as_bytes())?;
        tty.flush()
    }

    /// Wartet bis zu `timeout_ms` auf Eingabe; `true`, wenn Bytes bereitliegen.
    pub fn poll_input(&self, timeout_ms: i32) -> io::Result<bool> {
        let mut fds = PollFd {
            fd: self.tty.as_raw_fd(),
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: Wir übergeben genau einen gültigen `pollfd`, `nfds` ist 1.
        let ready = unsafe { poll(&raw mut fds, 1, timeout_ms) };
        if ready < 0 {
            let err = io::Error::last_os_error();
            return if err.kind() == io::ErrorKind::Interrupted {
                Ok(false)
            } else {
                Err(err)
            };
        }
        Ok(ready > 0)
    }

    /// Liest verfügbare Bytes (blockiert, wenn keine anliegen).
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut tty = &self.tty;
        tty.read(buf)
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termios_layout_matches_libc() {
        // glibc und musl: 4 × u32 + c_line + 32 × cc_t + 2 × speed_t, auf 4 ausgerichtet.
        assert_eq!(std::mem::size_of::<Termios>(), 60);
        assert_eq!(std::mem::size_of::<Winsize>(), 8);
    }

    #[test]
    fn raw_mode_clears_cooked_flags() {
        let mut termios = Termios::ZERO;
        termios.c_iflag = !0;
        termios.c_oflag = !0;
        termios.c_lflag = !0;
        termios.c_cflag = PARENB | CSIZE;
        make_raw(&mut termios);

        assert_eq!(
            termios.c_lflag & (ECHO | ICANON | ISIG | IEXTEN | ECHONL),
            0
        );
        assert_eq!(termios.c_iflag & (ICRNL | IXON | BRKINT | ISTRIP), 0);
        assert_eq!(termios.c_oflag & OPOST, 0);
        assert_eq!(termios.c_cflag & PARENB, 0);
        assert_eq!(termios.c_cflag & CSIZE, CS8);
        assert_eq!(termios.c_cc[VMIN], 1);
        assert_eq!(termios.c_cc[VTIME], 0);
    }
}
