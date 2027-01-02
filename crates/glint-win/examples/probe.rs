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

fn launchers() -> String {
    let mut lines = Vec::new();
    for process in glint_win::process::running().unwrap() {
        if process.exe_file.to_string_lossy().eq_ignore_ascii_case("explorer.exe") {
            lines.push(format!("{} of {}: {:?}", process.id, process.parent_id, glint_win::process::command_line(process.id)));
        }
    }
    lines.join(" ;; ")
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
        while start.elapsed() < Duration::from_secs(4) && window.is_window() {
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
    let local = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
    let make = |name: &str| {
        let folder = local.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["a first.txt", "\u{1EA2}nh Zalo.txt", "m mid.txt", "z last.txt"] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        folder
    };
    let run = |what: &str, args: String, fade: bool| {
        use std::os::windows::process::CommandExt;
        println!("==== {what}: {args}, faded: {fade}");
        FADE.store(fade, Ordering::Relaxed);
        *SINCE.lock().unwrap() = Some(Instant::now());
        std::thread::spawn(|| {
            let mut last = String::new();
            let start = Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
                let now = launchers();
                if now != last {
                    println!("{:>6} explorers: {now}", at());
                    last = now;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Command::new("explorer.exe").raw_arg(args).spawn().unwrap();
        std::thread::sleep(Duration::from_secs(6));
    };
    let select = |file: &std::path::Path| format!("/select,\"{}\"", file.display());
    let old = make("made before");
    let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
    run("warm up", format!("\"{}\"", windows.join("Web").display()), false);
    run("old folder of Windows, first", select(&windows.join("System32\\drivers\\etc\\hosts")), false);
    run("the same again", select(&windows.join("System32\\drivers\\etc\\hosts")), false);
    run("made 18 s ago, first", select(&old.join("m mid.txt")), false);
    run("the same again", select(&old.join("z last.txt")), false);
    let new = make("made now");
    run("made now, first", select(&new.join("m mid.txt")), false);
    run("the same again", select(&new.join("z last.txt")), true);
    let new = make("made now too");
    run("made now, first", select(&new.join("z last.txt")), true);
    run("the same again", select(&new.join("m mid.txt")), true);
    run("the same again, a new letter", select(&new.join("\u{1EA2}nh Zalo.txt")), true);
}
