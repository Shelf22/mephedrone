//! [MEPHEDRONE] for the desktop.
mod audio;
mod csp;
mod csp_hosts;
mod engine;
mod games;
mod ipc;
mod os;
mod page;
mod relay;
mod rpc;
mod share;
mod store;
mod themes;
mod tray;
mod vault;

use serde_json::json;

const HELP: &str = "[MEPHEDRONE], a private Discord client

Usage: mephedrone [options] [discord://link]

  -m, --start-minimized      Start in the tray
      --toggle-mic           Mute or unmute in the running app
      --toggle-deafen        Deafen or undeafen in the running app
      --toggle-vad           Switch between voice activity and push to talk
      --is-in-call           Say whether you are in a call
      --get-voice-channel-name
      --get-call-duration
      --vanilla              Start without any changes to Discord
      --devtools             Allow the developer tools (never paste code there that someone sent you)
  -v, --version
  -h, --help";

/// Things that don't need the browser. Some(code): done.
fn quick_jobs(args: &[String]) -> Option<i32> {
    let has = |long: &str, short: &str| args.iter().any(|a| a == long || a == short);
    if has("--help", "-h") {
        println!("{HELP}");
        return Some(0);
    }
    if has("--version", "-v") {
        println!("[MEPHEDRONE] {}", env!("CARGO_PKG_VERSION"));
        return Some(0);
    }
    for (flag, ask) in [("--toggle-mic", false), ("--toggle-deafen", false), ("--toggle-vad", false),
        ("--is-in-call", true), ("--get-voice-channel-name", true), ("--get-call-duration", true)]
    {
        if has(flag, flag) {
            let answer = os::tell_running(&json!({ "cmd": &flag[2..] }));
            match &answer {
                Some(a) if ask => println!("{a}"),
                Some(_) => {}
                None => eprintln!("[MEPHEDRONE] is not running"),
            }
            return Some(i32::from(answer.is_none()));
        }
    }
    let link = args.iter().find(|a| a.starts_with("discord://"));
    os::tell_running(&json!({ "cmd": "open", "link": link })).map(|_| 0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Chromium starts this same program again for its helper processes
    if !args.iter().any(|a| a.starts_with("--type="))
        && let Some(code) = quick_jobs(&args)
    {
        std::process::exit(code);
    }
    std::process::exit(engine::run(args));
}
