# [MEPHEDRONE] in Rust

The desktop app without Electron. Discord's page and the plugins are still JavaScript (Discord is a web page); everything around them is Rust:

| File | What it does |
|---|---|
| `engine.rs`, `page.rs`, `relay.rs` | window, what the page may load and open, the bridge between page and app |
| `vault.rs` | chat keys, encryption and the lock PIN; the page can use them but not read them |
| `ipc.rs`, `bridge.js` | the list of things the page may ask for |
| `csp.rs`, `themes.rs`, `store.rs` | security header, themes, settings files |
| `share.rs`, `audio.rs` | screen sharing with sound (PipeWire) |
| `rpc.rs`, `games.rs` | game status |
| `tray.rs`, `os.rs` | tray icon, links, autostart, keybind commands |

Chromium comes from [CEF](https://bitbucket.org/chromiumembedded/cef) through the [`cef`](https://github.com/tauri-apps/cef-rs) crate, pinned to 156.0.28.

```sh
tools/build-aside.sh          # the client
native/dev.sh release         # the app, in ~/.cache/meph-cef/run
native/try.sh                 # start it with its own folder and login
cd native && cargo test       # needs CEF_PATH, see dev.sh
```

Linux only for now. Plugins that need their own native helper don't work yet; they say so when used.
Traps in the `cef` crate: handler functions you leave out answer "no" (also `can_resize`, `can_maximize`, `can_download`),
and an owned string written into something the engine passed in arrives empty (use `given()` or `try_set`).

Lines that must stay as they are: `disable-sync` turns off spellcheck, and Chromium reads the security header before
its DevTools protocol can change it (that's why `relay.rs` loads the page itself).
