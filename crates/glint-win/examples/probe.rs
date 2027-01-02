//! A probe: when File Explorer says what.
#![allow(missing_docs, clippy::all, clippy::pedantic, unused_qualifications)]
use glint_win::com::Sta;
use glint_win::message;
use glint_win::shell_windows::ExplorerView;
use glint_win::window::{Hwnd, OpenedHook};
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

static SINCE: Mutex<Option<Instant>> = Mutex::new(None);
static FADE: AtomicBool = AtomicBool::new(false);

fn at() -> u128 {
    SINCE.lock().unwrap().map_or(0, |s| s.elapsed().as_millis())
}

fn opened(window: Hwnd) {
    println!("{:>6} window {window:?} class {:?}", at(), window.class_name());
    if !window.class_name().to_string_lossy().contains("CabinetWClass") {
        return;
    }
    if FADE.load(Ordering::Relaxed) {
        println!("{:>6} faded {:?}", at(), window.set_faded(true).is_ok());
    }
    std::thread::spawn(move || {
        let _sta = Sta::enter().unwrap();
        let start = Instant::now();
        let mut last = String::new();
        while start.elapsed() < Duration::from_secs(7) && window.is_window() {
            let said = match ExplorerView::of(window) {
                Ok(Some(view)) => format!("{:?} | {}", view.place().map(|p| p.name), view.said()),
                Ok(None) => "no view".to_string(),
                Err(error) => format!("{error}"),
            };
            if said != last {
                println!("{:>6} {said}", at());
                last = said;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        println!("{:>6} closing {:?}", at(), window.close().is_ok());
    });
}

fn main() {
    std::thread::spawn(|| {
        let _hook = OpenedHook::new(opened).unwrap();
        message::run();
    });
    std::thread::sleep(Duration::from_millis(500));
    let folder = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap()).join("glint-trial shown");
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["a first.txt", "\u{1EA2}nh Zalo.txt", "z last.txt"] {
        std::fs::write(folder.join(name), "x").unwrap();
    }
    for (name, fade) in [("\u{1EA2}nh Zalo.txt", false), ("z last.txt", false), ("\u{1EA2}nh Zalo.txt", true), ("z last.txt", true)] {
        use std::os::windows::process::CommandExt;
        println!("==== {name}, faded: {fade}");
        FADE.store(fade, Ordering::Relaxed);
        *SINCE.lock().unwrap() = Some(Instant::now());
        let mut command = Command::new("explorer.exe");
        command.raw_arg(format!("/select,\"{}\"", folder.join(name).display()));
        command.spawn().unwrap();
        std::thread::sleep(Duration::from_secs(10));
    }
}
