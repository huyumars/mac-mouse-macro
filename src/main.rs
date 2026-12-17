mod config;
mod engine;
mod keys;
mod platform;

use config::Config;
use std::{
    io::{self, Read},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};

static STOP: AtomicBool = AtomicBool::new(false);
extern "C" fn stop_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// Private protocol used by the app; there is no standalone terminal mode.
#[derive(Debug, PartialEq)]
enum Command {
    Decode,
    Encode,
    Permissions(Option<&'static str>),
    Play(PathBuf),
}
impl Command {
    fn parse(args: &[String]) -> Result<Self, String> {
        match args {
            [mode] if mode == "--ui-decode" => Ok(Self::Decode),
            [mode] if mode == "--ui-encode" => Ok(Self::Encode),
            [mode] if mode == "--permissions" => Ok(Self::Permissions(None)),
            [mode, kind] if mode == "--request-permission" && kind == "keyboard" => {
                Ok(Self::Permissions(Some("keyboard")))
            }
            [mode, kind] if mode == "--request-permission" && kind == "input" => {
                Ok(Self::Permissions(Some("input")))
            }
            [mode, path] if mode == "--play" && !path.is_empty() && !path.starts_with("--") => {
                Ok(Self::Play(PathBuf::from(path)))
            }
            _ => Err("This is an internal mouseHelper backend. Open mouseHelper.app.".into()),
        }
    }
}

fn read_input() -> Result<String, String> {
    let mut text = String::new();
    io::stdin()
        .take(4 * 1024 * 1024 + 1)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > 4 * 1024 * 1024 {
        return Err("Configuration exceeds 4 MB".into());
    }
    Ok(text)
}

fn run() -> Result<(), String> {
    let command = Command::parse(&std::env::args().skip(1).collect::<Vec<_>>())?;
    match command {
        Command::Decode => println!(
            "{}",
            serde_json::to_string(&Config::parse(&read_input()?)?).map_err(|e| e.to_string())?
        ),
        Command::Encode => {
            let config: Config = serde_json::from_str(&read_input()?).map_err(|e| e.to_string())?;
            config.resolve()?;
            println!(
                "{}",
                toml::to_string_pretty(&config).map_err(|e| e.to_string())?
            );
        }
        Command::Permissions(request) => println!(
            "{}",
            serde_json::to_string(&platform::permissions(request)).map_err(|e| e.to_string())?
        ),
        Command::Play(path) => play(Config::load_bindings(&path)?)?,
    }
    Ok(())
}

fn play(bindings: Vec<config::ResolvedBinding>) -> Result<(), String> {
    if bindings.is_empty() {
        return Err("No bindings configured".into());
    }
    platform::check_playback_permission()?;
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, stop_signal as *const () as libc::sighandler_t);
        libc::signal(
            libc::SIGTERM,
            stop_signal as *const () as libc::sighandler_t,
        );
    }
    // The UI owns the write end. Closing it, quitting, or crashing stops playback.
    let (tx, rx) = mpsc::channel();
    let wake = tx.clone();
    thread::spawn(move || {
        let _ = io::stdin().read(&mut [0]);
        STOP.store(true, Ordering::Relaxed);
        let _ = wake.send(platform::MouseInput::Reset);
    });
    let listener_finished = Arc::new(AtomicBool::new(false));
    let finished = Arc::clone(&listener_finished);
    let worker = thread::spawn(move || {
        let mut engine = engine::Engine::new(bindings, Instant::now());
        let mut output = platform::simulate_key;
        let result = (|| -> Result<(), String> {
            while !STOP.load(Ordering::Relaxed) {
                // Signals only set STOP. Bound their latency even when idle.
                let max_wait = Duration::from_millis(100);
                let wait = engine.next_deadline().map_or(max_wait, |due| {
                    due.saturating_duration_since(Instant::now()).min(max_wait)
                });
                let input = rx.recv_timeout(wait);
                if STOP.load(Ordering::Relaxed) {
                    break;
                }
                match input {
                    Ok(platform::MouseInput::Button { button, down }) => {
                        engine.button(button, down, Instant::now(), &mut output)?
                    }
                    Ok(platform::MouseInput::Reset) => engine.stop(&mut output)?,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                engine.tick(Instant::now(), &mut output)?;
            }
            Ok(())
        })();
        let result = result.and(engine.stop(&mut output));
        if finished.load(Ordering::Relaxed) || (result.is_ok() && !STOP.load(Ordering::Relaxed)) {
            // The listener returned: let the main thread join after keys are released.
            return result;
        }
        if let Err(e) = &result {
            eprintln!("Playback error: {e}");
        }
        // The event listener owns the OS run loop. Exit only after releasing keys.
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    });
    let listener = platform::listen(move |input| {
        let _ = tx.send(input);
    });
    listener_finished.store(true, Ordering::Relaxed);
    STOP.store(true, Ordering::Relaxed);
    let playback = worker
        .join()
        .map_err(|_| "Playback worker panicked".to_string())?;
    listener.and(playback)
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(args: &[&str]) -> Result<Command, String> {
        Command::parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }
    #[test]
    fn app_protocol_requires_one_explicit_command() {
        assert_eq!(command(&["--ui-decode"]), Ok(Command::Decode));
        assert_eq!(command(&["--ui-encode"]), Ok(Command::Encode));
        assert_eq!(command(&["--permissions"]), Ok(Command::Permissions(None)));
        assert_eq!(
            command(&["--request-permission", "input"]),
            Ok(Command::Permissions(Some("input")))
        );
        assert_eq!(
            command(&["--request-permission", "keyboard"]),
            Ok(Command::Permissions(Some("keyboard")))
        );
        assert_eq!(
            command(&["--play", "/tmp/config.toml"]),
            Ok(Command::Play(PathBuf::from("/tmp/config.toml")))
        );
        for args in [
            vec![],
            vec!["--play"],
            vec!["--play", ""],
            vec!["--play", "--permissions"],
            vec!["--ui-decode", "--ui-encode"],
            vec!["--request-permission", "other"],
            vec!["--permissions", "extra"],
            vec!["--identify"],
            vec!["--print-config"],
            vec!["--check-config"],
            vec!["--config", "/tmp/config.toml", "--controlled"],
        ] {
            assert!(command(&args).is_err(), "{args:?}");
        }
    }
}
