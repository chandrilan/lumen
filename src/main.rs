//! lumen – ein moderner Terminal-Dateimanager für Linux.

mod app;
mod commands;
mod fs_ops;
mod image;
mod input;
mod intro;
mod preview;
mod render;
mod syntax;
mod term;
mod theme;
mod ui;
mod width;

#[cfg(test)]
mod testutil;

use std::env;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::SystemTime;

use app::{Action, App};
use input::UserInput;
use render::Screen;
use term::Terminal;

/// Eingabeintervall der Event-Schleife; in jedem Durchlauf wird auch die
/// Terminalgröße aktualisiert.
const POLL_MS: i32 = 50;

const USAGE: &str = "\
lumen – Terminal-Dateimanager

Verwendung: lumen [OPTIONEN] [ORDNER]

Optionen:
  -h, --help       Diese Hilfe
  -V, --version    Version anzeigen

Im Programm zeigt „?“ alle Befehle; tippen sucht, Enter führt aus.";

enum Cli {
    Run(PathBuf),
    Helper(Vec<OsString>),
    Done,
}

fn parse_args() -> io::Result<Cli> {
    let mut args = env::args_os().skip(1);
    let first = args.next();
    if first.as_deref() == Some(OsStr::new("--privileged-helper")) {
        return Ok(Cli::Helper(args.collect()));
    }
    let mut start: Option<PathBuf> = None;
    for arg in first.into_iter().chain(args) {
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

fn event_loop(term: &mut Terminal, app: &mut App) -> io::Result<()> {
    let (mut width, mut height) = term.size()?;
    let mut screen = Screen::new(width, height, ui::BASE_STYLE);
    let mut dirty = true;

    loop {
        if app.poll_tasks() | app.check_external_changes() {
            dirty = true;
        }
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

        if term.poll_input(POLL_MS)? {
            if let Some(input) = term.read_input()? {
                dirty = true;
                let action = match input {
                    UserInput::Key(key) => app.handle_key(key),
                    UserInput::Paste(text) => {
                        app.handle_paste(&text);
                        Action::Continue
                    }
                };
                match action {
                    Action::Quit => return Ok(()),
                    Action::Continue => {
                        if let Some(path) = app.take_pending_navigation() {
                            match term.authenticate_sudo() {
                                Ok(()) => {
                                    fs_ops::set_admin_session(true);
                                    app.retry_navigation(path);
                                }
                                Err(error) => app.privilege_error(&error),
                            }
                            screen.invalidate();
                        }
                    }
                    Action::Edit(path) => {
                        if let Err(error) = term.run_nano(&path, false) {
                            app.external_error(&error);
                        }
                        screen.invalidate();
                        app.refresh_after_external();
                    }
                    Action::View(path) => {
                        if let Err(error) = term.run_nano_view(&path) {
                            app.external_error(&error);
                        }
                        screen.invalidate();
                        app.refresh_after_external();
                    }
                    Action::EditNames(path) => {
                        let edited = term.run_nano_names(&path);
                        screen.invalidate();
                        app.finish_bulk_rename(edited);
                    }
                    Action::EditAsRoot(path) => {
                        match term.run_nano(&path, true) {
                            Ok(()) => fs_ops::set_admin_session(true),
                            Err(error) => app.privilege_error(&error),
                        }
                        screen.invalidate();
                        app.refresh_after_external();
                    }
                    Action::Authenticate => {
                        match term.authenticate_sudo() {
                            Ok(()) => {
                                fs_ops::set_admin_session(true);
                                app.privilege_result(true);
                            }
                            Err(error) => app.privilege_error(&error),
                        }
                        screen.invalidate();
                    }
                }
            }
        }
    }
}

fn run() -> io::Result<()> {
    let start = match parse_args()? {
        Cli::Run(path) => path,
        Cli::Helper(args) => return fs_ops::privileged_helper(&args),
        Cli::Done => return Ok(()),
    };
    let mut app = App::new(&start).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("{}: {}", start.display(), fs_ops::describe(&error)),
        )
    })?;
    app.welcome(app::intro_marker());
    let mut terminal = Terminal::enter()?;
    let result = event_loop(&mut terminal, &mut app);
    drop(terminal);
    if app.has_running_operation() {
        eprintln!("lumen: laufende Operation wird sauber abgebrochen …");
    }
    result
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
