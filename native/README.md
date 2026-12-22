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

The privacy code itself has no app around it, so the same Rust runs in three places:

| Folder | What it is |
|---|---|
| `core/` | encryption, PIN, link checks, photo cleaning |
| `web/` | links and photos for Discord's page, as WebAssembly (`src/plugins/mephPrivacy/core.wasm`, made by `tools/build-core-wasm.sh`) |
| `phoenix/` | a [Sunbird](https://github.com/sunbird-tools/sunbird) plugin for Discord Phoenix, see its README |

Chromium comes from [CEF](https://bitbucket.org/chromiumembedded/cef) through the [`cef`](https://github.com/tauri-apps/cef-rs) crate, pinned to 156.0.28.

```sh
tools/build-aside.sh          # the client
native/dev.sh release         # the app, in ~/.cache/meph-cef/run
native/package.sh             # the AppImage for everyone, in ~/.cache/meph-cef/out (needs Arch or CachyOS)
native/try.sh                 # start it with its own folder and login
cd native && cargo test       # needs CEF_PATH, see dev.sh
cd native/core && cargo test  # needs nothing
native/phoenix/test.sh        # the Phoenix plugin, in a stand-in for Discord
```

Linux only for now. Plugins that need their own native helper don't work yet; they say so when used.
Traps in the `cef` crate: handler functions you leave out answer "no" (also `can_resize`, `can_maximize`, `can_download`),
and an owned string written into something the engine passed in arrives empty (use `given()` or `try_set`).

Lines that must stay as they are: `disable-sync` turns off spellcheck, and Chromium reads the security header before
its DevTools protocol can change it (that's why `relay.rs` loads the page itself).
