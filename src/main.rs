//! A tiny AppImage integration daemon: puts AppImages in your app launcher.
//!
//! AppImages are never executed to inspect them; their metadata is read with `unsquashfs`.

mod appimage;
mod config;
mod desktop;

use notify::{EventKind, RecursiveMode, Watcher};
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

const HELP: &str = "appimaged-rs [--once] [--quiet]

  --once    scan, update menu entries, and exit
  --quiet   no desktop notifications";

/// How long a directory must be quiet before changes are processed.
const SETTLE: Duration = Duration::from_millis(500);

fn main() {
    let (mut once, mut quiet) = (false, false);
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--once" => once = true,
            "--quiet" => quiet = true,
            "-h" | "--help" => return println!("{HELP}"),
            other => {
                eprintln!("unknown argument: {other}\n{HELP}");
                std::process::exit(2);
            }
        }
    }

    let home = PathBuf::from(env::var_os("HOME").expect("HOME is not set"));
    let data = env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    let dirs = desktop::Dirs::new(&data);
    dirs.create().expect("cannot create data directories");

    let config = config::Config::load(&home).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let watched: Vec<PathBuf> = config
        .watch_dirs(&home)
        .into_iter()
        .filter(|d| d.is_dir())
        .collect();

    // Start watching before the first scan so nothing slips in between.
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(tx).expect("cannot create file watcher");
    if !once {
        for dir in &watched {
            if let Err(e) = watcher.watch(dir, RecursiveMode::NonRecursive) {
                eprintln!("cannot watch {}: {e}", dir.display());
            }
        }
    }

    let start = Instant::now();
    let found: Vec<PathBuf> = watched.iter().flat_map(|d| appimages_in(d)).collect();
    let total = found.len();
    let written = integrate_all(found, &dirs);
    let removed = dirs.remove_stale();
    if written + removed > 0 {
        dirs.refresh_database();
    }
    let summary = format!(
        "{total} AppImages in {} ms ({written} updated, {removed} removed)",
        start.elapsed().as_millis()
    );
    println!("{summary}");
    if !quiet {
        notify_user("appimaged-rs ready", &summary);
    }
    if once {
        return;
    }

    while let Ok(first) = rx.recv() {
        let mut changed = HashSet::new();
        let mut next = Some(first);
        while let Some(event) = next {
            match event {
                // Reading a file (including our own reads) is not a change.
                Ok(e) if !matches!(e.kind, EventKind::Access(_)) => {
                    changed.extend(e.paths.into_iter().filter(|p| has_appimage_name(p)));
                }
                Ok(_) => {}
                Err(e) => eprintln!("watch error: {e}"),
            }
            next = rx.recv_timeout(SETTLE).ok();
        }

        let mut added = false;
        for path in changed {
            if !path.is_file() {
                continue; // deleted or moved away: remove_stale handles it
            }
            match dirs.integrate(&path) {
                Ok(Some(name)) => {
                    added = true;
                    println!("added {name}");
                    if !quiet {
                        notify_user(&format!("Added {name}"), &path.display().to_string());
                    }
                }
                Ok(None) => {}
                Err(e) => eprintln!("{}: {e}", path.display()),
            }
        }
        let removed = dirs.remove_stale();
        if removed > 0 {
            println!("removed {removed} entries");
        }
        if added || removed > 0 {
            dirs.refresh_database();
        }
    }
}

fn has_appimage_name(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
}

fn appimages_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| has_appimage_name(p) && p.is_file())
        .collect()
}

/// Integrates in parallel and returns how many entries were (re)written.
fn integrate_all(paths: Vec<PathBuf>, dirs: &desktop::Dirs) -> usize {
    let queue = Mutex::new(VecDeque::from(paths));
    let written = AtomicUsize::new(0);
    let workers = thread::available_parallelism().map_or(4, |n| n.get());
    thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let Some(path) = queue.lock().unwrap().pop_front() else {
                        break;
                    };
                    match dirs.integrate(&path) {
                        Ok(Some(_)) => {
                            written.fetch_add(1, Ordering::Relaxed);
                        }
                        Ok(None) => {}
                        Err(e) => eprintln!("{}: {e}", path.display()),
                    }
                }
            });
        }
    });
    written.into_inner()
}

fn notify_user(title: &str, body: &str) {
    // Best effort: a missing notify-send is not an error.
    let _ = Command::new("notify-send")
        .args(["--app-name=appimaged-rs", "--", title, body])
        .status();
}
