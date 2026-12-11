//! lumen – ein moderner Terminal-Dateimanager für Linux, nur mit der Standardbibliothek.

mod app;
mod fs_ops;
mod input;
mod preview;
mod render;
mod term;
mod theme;
mod ui;
mod width;

#[cfg(test)]
mod testutil;

use std::env;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use app::{Action, App};
use input::Parser;
use render::Screen;
use term::Terminal;

/// So lange wartet die Schleife auf Eingabe, bevor sie die Fenstergröße prüft
/// und ein einzelnes ESC als Escape-Taste wertet.
const POLL_MS: i32 = 50;

const USAGE: &str = "\
lumen – Terminal-Dateimanager

Verwendung: lumen [OPTIONEN] [ORDNER]

Optionen:
  -h, --help       Diese Hilfe
  -V, --version    Version anzeigen

Im Programm zeigt „?“ alle Tastenkürzel.";

enum Cli {
    Run(PathBuf),
    Done,
}

fn parse_args() -> io::Result<Cli> {
    let mut start: Option<PathBuf> = None;
    for arg in env::args_os().skip(1) {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{USAGE}");
                return Ok(Cli::Done);
            }
            Some("-V" | "--version") => {
                println!("lumen {}", env!("CARGO_PKG_VERSION"));
                return Ok(Cli::Done);
            }
            Some(option) if option.starts_with('-') => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("unbekannte Option „{option}“"),
                ));
            }
            _ if start.is_some() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "es kann nur ein Ordner angegeben werden",
                ));
            }
            _ => start = Some(PathBuf::from(arg)),
        }
    }
    Ok(Cli::Run(start.map_or_else(env::current_dir, Ok)?))
}

fn event_loop(term: &Terminal, app: &mut App) -> io::Result<()> {
    let (mut width, mut height) = term.size()?;
    let mut screen = Screen::new(width, height, ui::BASE_STYLE);
    let mut parser = Parser::default();
    let mut buf = [0u8; 256];
    let mut dirty = true;

    loop {
        let size = term.size()?;
        if size != (width, height) {
            (width, height) = size;
            screen.resize(width, height, ui::BASE_STYLE);
            dirty = true;
        }
        if dirty {
            app.set_rows(ui::visible_rows(height));
            ui::draw(app, screen.back_mut(), SystemTime::now());
            let frame = screen.flush();
            if !frame.is_empty() {
                term.write(&frame)?;
            }
            dirty = false;
        }

        let ready = term.poll_input(POLL_MS)?;
        if ready {
            let read = term.read(&mut buf)?;
            if read == 0 {
                return Ok(());
            }
            parser.feed(buf.get(..read).unwrap_or_default());
        }
        // Nach einer Pause werden unvollständige Sequenzen aufgelöst (einzelnes ESC).
        while let Some(key) = parser.next_key(!ready) {
            dirty = true;
            if app.handle_key(key) == Action::Quit {
                return Ok(());
            }
        }
    }
}

fn run() -> io::Result<()> {
    let start = match parse_args()? {
        Cli::Run(path) => path,
        Cli::Done => return Ok(()),
    };
    let mut app = App::new(&start).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("{}: {}", start.display(), fs_ops::describe(&error)),
        )
    })?;
    let terminal = Terminal::enter()?;
    event_loop(&terminal, &mut app)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("lumen: {error}");
            ExitCode::FAILURE
        }
    }
}
