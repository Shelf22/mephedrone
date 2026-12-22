//! Which games are running, from Discord's public game list.
use crate::store::paths;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const LIST: &str = "https://discord.com/api/v9/applications/detectable";
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Deserialize)]
struct Game {
    id: String,
    name: String,
    #[serde(default)]
    executables: Vec<Exe>,
}
#[derive(Deserialize)]
struct Exe {
    name: String,
    os: String,
    #[serde(default)]
    is_launcher: bool,
}

/// file name → (path the program must end with, is it a Windows program, game)
#[derive(Default)]
pub struct Index {
    games: Vec<(Box<str>, Box<str>)>,
    by_file: HashMap<Box<str>, Vec<(Box<str>, bool, u32)>>,
}

impl Index {
    fn new(list: Vec<Game>) -> Self {
        let mut ix = Self::default();
        for g in list {
            let n = ix.games.len() as u32;
            let mut used = false;
            for e in g.executables.into_iter().filter(|e| !e.is_launcher && e.os != "darwin") {
                let full = e.name.trim_start_matches('>').to_lowercase().replace('\\', "/");
                let file = full.rsplit('/').next().unwrap_or_default().to_owned();
                if !file.is_empty() {
                    ix.by_file.entry(file.into()).or_default().push((full.into(), e.os == "win32", n));
                    used = true;
                }
            }
            if used {
                ix.games.push((g.id.into(), g.name.into()));
            }
        }
        ix
    }

    pub fn find(&self, path: &str) -> Option<(&str, &str)> {
        let path = path.to_lowercase().replace('\\', "/");
        let windows = path.ends_with(".exe");
        // game-x64.exe and game64.exe are the same game as game.exe
        let mut tries = vec![path.clone()];
        if let Some(stem) = path.strip_suffix(".exe") {
            tries.extend(["-x64", "_x64", ".x64", "x64", "_64", "64"].iter().filter_map(|s| stem.strip_suffix(s)).map(|s| format!("{s}.exe")));
        }
        tries.iter().find_map(|p| {
            self.by_file.get(p.rsplit('/').next()?)?.iter()
                .filter(|(full, win, _)| *win == windows && (p == &**full || p.strip_suffix(&**full).is_some_and(|r| r.ends_with('/'))))
                .max_by_key(|(full, ..)| full.len())
                .map(|&(_, _, g)| (&*self.games[g as usize].0, &*self.games[g as usize].1))
        })
    }
}

fn load() -> Option<Index> {
    let cache = paths().data.join("game-list.json");
    let age = std::fs::metadata(&cache).ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
    if age.is_none_or(|a| a > DAY) {
        let got = ureq::get(LIST).header("User-Agent", "Mozilla/5.0").call().ok()
            .and_then(|mut r| r.body_mut().with_config().limit(64 << 20).read_to_vec().ok());
        match got {
            Some(b) if serde_json::from_slice::<Vec<Game>>(&b).is_ok() => _ = crate::store::write_safely(&cache, &b),
            _ => eprintln!("[games] couldn't refresh the game list"),
        }
    }
    let file = std::io::BufReader::new(std::fs::File::open(&cache).ok()?);
    let list = serde_json::from_reader(file).map_err(|e| eprintln!("[games] {e}")).ok()?;
    Some(Index::new(list))
}

fn running(ix: &Index) -> HashMap<String, Value> {
    let mut found = HashMap::new();
    for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let cmd = std::fs::read(e.path().join("cmdline")).unwrap_or_default();
        if cmd.is_empty() {
            continue; // kernel threads
        }
        // Wine and Proton keep the Windows path in the command line; native games are their own file
        let args: Vec<_> = cmd.split(|b| *b == 0).take(3).map(String::from_utf8_lossy).collect();
        let path = match args.iter().find(|a| a.to_lowercase().ends_with(".exe")) {
            Some(a) => a.replace('\\', "/"),
            None => match std::fs::read_link(e.path().join("exe")) {
                Ok(p) => p.to_string_lossy().into_owned(),
                Err(_) => continue,
            },
        };
        if path.ends_with("/obs") || path.ends_with("/obs64.exe") {
            found.insert("STREAMERMODE".into(), json!({ "id": "STREAMERMODE", "name": "OBS", "pid": pid, "path": path }));
        } else if let Some((id, name)) = ix.find(&path) {
            found.entry(id.to_owned()).or_insert_with(|| json!({ "id": id, "name": name, "pid": pid, "path": path }));
        }
    }
    found
}

pub struct Watcher {
    stop: Arc<AtomicBool>,
    pub now: Arc<Mutex<HashMap<String, Value>>>,
}

impl Watcher {
    pub fn start(on_change: impl Fn(&Value, bool) + Send + 'static) -> Self {
        let w = Self { stop: Arc::default(), now: Arc::default() };
        let (stop, now) = (w.stop.clone(), w.now.clone());
        std::thread::spawn(move || {
            let Some(ix) = load() else { return };
            while !stop.load(Ordering::Relaxed) {
                let found = running(&ix);
                let old = std::mem::replace(&mut *now.lock().unwrap(), found.clone());
                found.iter().filter(|(k, _)| !old.contains_key(*k)).for_each(|(_, g)| on_change(g, true));
                old.iter().filter(|(k, _)| !found.contains_key(*k)).for_each(|(_, g)| on_change(g, false));
                std::thread::sleep(Duration::from_secs(10));
            }
        });
        w
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_games() {
        let list = serde_json::from_value(json!([
            {"id": "1", "name": "Mac only", "executables": [{"name": "a.app", "os": "darwin"}]},
            {"id": "2", "name": "Shooter", "executables": [{"name": "shooter/bin/game.exe", "os": "win32"}, {"name": "launcher.exe", "os": "win32", "is_launcher": true}]},
            {"id": "3", "name": "Other", "executables": [{"name": "game.exe", "os": "win32"}]},
            {"id": "4", "name": "Native", "executables": [{"name": "Native_Game", "os": "linux"}]}
        ])).unwrap();
        let ix = Index::new(list);
        assert_eq!(ix.find("Z:\\Games\\Shooter\\bin\\game-x64.exe"), Some(("2", "Shooter")));
        assert_eq!(ix.find("C:/x/game.exe"), Some(("3", "Other")));
        assert_eq!(ix.find("/opt/native_game"), Some(("4", "Native")));
        for none in ["/x/launcher.exe", "/opt/notnative_game", "/opt/game", "/x/a.app"] {
            assert_eq!(ix.find(none), None, "{none}");
        }
    }
}
