//! Small jobs for the desktop: open links, ask questions, autostart, the command socket.
use crate::store::{self, paths};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

const LINKS: [&str; 10] = ["https", "http", "mailto", "steam", "spotify", "com.epicgames.launcher", "tidal", "itunes", "vrcx", "tg"];

/// Starts a program and forgets it, without leaving a zombie behind.
pub fn spawn(program: &str, args: &[&str]) -> bool {
    match Command::new(program).args(args).env_remove("LD_LIBRARY_PATH")
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            true
        }
        Err(e) => {
            eprintln!("[os] {program}: {e}");
            false
        }
    }
}

pub fn open_external(link: &str) -> bool {
    let Ok(u) = url::Url::parse(link) else { return false };
    LINKS.contains(&u.scheme()) && spawn("xdg-open", &[u.as_str()])
}

pub fn open_path(p: &Path) {
    spawn("xdg-open", &[&p.to_string_lossy()]);
}

/// A yes/no question in its own window, outside the page, so no plugin can press the button. Blocks.
pub fn ask(title: &str, text: &str, yes: &str) -> bool {
    let zenity = Command::new("zenity")
        .args(["--question", "--no-markup", "--default-cancel", "--width=460", "--title", title, "--text", text, "--ok-label", yes, "--cancel-label", "Cancel"])
        .status();
    match zenity {
        Ok(s) => s.success(),
        Err(_) => Command::new("kdialog").args(["--title", title, "--warningcontinuecancel", text]).status().is_ok_and(|s| s.success()),
    }
}

/// Chromium locks websites in with Linux "user namespaces". Some systems (Ubuntu 23.10 and newer) forbid those to
/// programs they don't know, and then the engine only crashes. So try the same steps first, in a copy of ourselves.
/// Call it before any thread starts.
pub fn sandbox_works() -> bool {
    // SAFETY: there is one thread, and the child leaves with _exit
    unsafe {
        let (uid, gid) = (libc::getuid(), libc::getgid());
        let child = libc::fork();
        if child == 0 {
            let ok = libc::unshare(libc::CLONE_NEWUSER) == 0
                && std::fs::write("/proc/self/setgroups", "deny").is_ok()
                && std::fs::write("/proc/self/uid_map", format!("{uid} {uid} 1")).is_ok()
                && std::fs::write("/proc/self/gid_map", format!("{gid} {gid} 1")).is_ok()
                && libc::unshare(libc::CLONE_NEWPID | libc::CLONE_NEWNET) == 0;
            libc::_exit(i32::from(!ok));
        }
        let mut status = 0;
        // can't tell: let the engine try
        child < 0 || libc::waitpid(child, &mut status, 0) != child || status == 0
    }
}

fn autostart_file() -> PathBuf {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    config.join("autostart/mephedrone.desktop")
}

pub fn autostart_on() -> bool {
    autostart_file().exists()
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let file = autostart_file();
    if !on {
        return std::fs::remove_file(file).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) });
    }
    // a wrapper script or package can say what to start instead of the bare program
    let exe = std::env::var("MEPH_LAUNCHER").ok().filter(|s| !s.is_empty())
        .unwrap_or(std::env::current_exe()?.to_string_lossy().into_owned());
    let quoted: String = exe.chars().flat_map(|c| if "\"`$\\".contains(c) { vec!['\\', c] } else if c == '%' { vec!['%', '%'] } else { vec![c] }).collect();
    let hidden = if store::app().on("autoStartMinimized") { " --start-minimized" } else { "" };
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(file, format!("[Desktop Entry]\nType=Application\nName=[MEPHEDRONE]\nComment=Start [MEPHEDRONE] with the computer\nExec=\"{quoted}\"{hidden}\nStartupNotify=false\nTerminal=false\nIcon=mephedrone\n"))
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

fn socket() -> PathBuf {
    // one per data folder, so a test copy never talks to the real one
    let sum = paths().data.to_string_lossy().bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ u32::from(b));
    runtime_dir().join(format!("mephedrone-{sum:08x}.sock"))
}

/// Hands a command to the copy that is already running. None: nothing is running.
pub fn tell_running(cmd: &Value) -> Option<String> {
    let mut s = UnixStream::connect(socket()).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    writeln!(s, "{cmd}").ok()?;
    let mut answer = String::new();
    BufReader::new(s).read_line(&mut answer).ok()?;
    Some(answer.trim_end().to_owned())
}

pub fn listen(on_command: impl Fn(Value, Box<dyn FnOnce(String) + Send>) + Send + Sync + 'static) {
    let path = socket();
    let _ = std::fs::remove_file(&path); // tell_running found nobody behind it
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => return eprintln!("[socket] {e}"),
    };
    let _ = std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
    let on_command = std::sync::Arc::new(on_command);
    let for_pipe = on_command.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            let Ok(reader) = stream.try_clone() else { continue };
            if BufReader::new(reader.take(64 * 1024)).read_line(&mut line).is_ok()
                && let Ok(cmd) = serde_json::from_str(&line)
            {
                on_command(cmd, Box::new(move |answer| _ = writeln!(&stream, "{answer}")));
            }
        }
    });
    if paths().data.file_name().is_some_and(|n| n == "mephedrone") && std::env::var_os("EQUICORD_USER_DATA_DIR").is_none() {
        std::thread::spawn(move || keybind_pipe(&*for_pipe));
    }
}

/// $XDG_RUNTIME_DIR/mephedrone-ipc: `echo VCD_TOGGLE_SELF_MUTE > …` from a window manager's shortcut.
fn keybind_pipe(on_command: &(impl Fn(Value, Box<dyn FnOnce(String) + Send>) + ?Sized)) {
    let path = runtime_dir().join("mephedrone-ipc");
    if let Ok(m) = std::fs::symlink_metadata(&path) {
        if m.uid() != unsafe { libc::getuid() } {
            return eprintln!("[keybinds] {} belongs to someone else", path.display());
        }
        let _ = std::fs::remove_file(&path);
    }
    let c = std::ffi::CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default();
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return;
    }
    // open for reading and writing: then reads wait for the next writer instead of ending
    let Ok(pipe) = std::fs::OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOFOLLOW).open(&path) else { return };
    for line in BufReader::new(pipe).lines().map_while(Result::ok) {
        let cmd = match line.trim() {
            "VCD_TOGGLE_SELF_MUTE" => "toggle-mic",
            "VCD_TOGGLE_SELF_DEAF" => "toggle-deafen",
            "VCD_TOGGLE_VAD" => "toggle-vad",
            _ => continue,
        };
        on_command(json!({ "cmd": cmd }), Box::new(|_| {}));
    }
}

pub fn clean_up() {
    let _ = std::fs::remove_file(socket());
}
