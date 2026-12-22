//! Settings files. Same files and format as the Electron app, so both can share one folder.
use serde_json::{Map, Value, json};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

pub struct Paths {
    pub data: PathBuf,
    pub settings_dir: PathBuf,
    pub themes: PathBuf,
    pub quick_css: PathBuf,
    pub assets: PathBuf,
    /// Chromium's own files (login, caches)
    pub profile: PathBuf,
    /// client/, app/ and static/ that ship with the program
    pub res: PathBuf,
}

/// Where the program and Chromium's files are. The AppImage brings its own system libraries and is started through
/// their loader, so there "the running program" is the loader and package.sh's start script says where we are.
pub fn program_dir() -> PathBuf {
    let from_package = std::env::var_os("MEPH_DIR").filter(|v| !v.is_empty()).map(PathBuf::from);
    from_package.or_else(|| std::env::current_exe().ok()?.parent().map(Path::to_path_buf)).unwrap_or_default()
}

pub fn paths() -> &'static Paths {
    static P: OnceLock<Paths> = OnceLock::new();
    P.get_or_init(|| {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let data = env("EQUICORD_USER_DATA_DIR")
            .unwrap_or_else(|| env("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("mephedrone"));
        let settings_dir = data.join("settings");
        let p = Paths {
            themes: data.join("themes"),
            quick_css: settings_dir.join("quickCss.css"),
            assets: data.join("userAssets"),
            profile: data.join("browser"),
            res: env("MEPH_RES").unwrap_or_else(|| program_dir().join("res")),
            settings_dir,
            data,
        };
        for d in [&p.settings_dir, &p.themes, &p.profile] {
            let _ = std::fs::create_dir_all(d);
        }
        p
    })
}

/// A crash or a full disk while writing leaves the old file whole.
pub fn write_safely(file: &Path, text: &[u8]) -> std::io::Result<()> {
    let tmp = file.with_extension("tmp-write");
    // only for the user: settings and the vault can hold secrets
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(text)?;
    f.sync_data()?;
    std::fs::rename(&tmp, file)
}

pub struct Store {
    file: PathBuf,
    data: Mutex<Value>,
}

impl Store {
    fn open(file: PathBuf, defaults: Value) -> Self {
        let mut data = match std::fs::read(&file) {
            Ok(b) => match serde_json::from_slice::<Value>(&b) {
                Ok(v @ Value::Object(_)) => v,
                _ => {
                    // keep the broken file around instead of overwriting it with an empty one
                    let _ = std::fs::rename(&file, file.with_extension("broken.json"));
                    eprintln!("[settings] {} is damaged, kept as .broken.json", file.display());
                    json!({})
                }
            },
            Err(_) => json!({}),
        };
        merge_defaults(&mut data, &defaults);
        Self { file, data: Mutex::new(data) }
    }

    pub fn lock(&self) -> MutexGuard<'_, Value> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn get(&self, key: &str) -> Value {
        self.lock().get(key).cloned().unwrap_or(Value::Null)
    }
    pub fn on(&self, key: &str) -> bool {
        self.lock().get(key).and_then(Value::as_bool).unwrap_or(false)
    }
    pub fn text(&self, key: &str) -> String {
        self.lock().get(key).and_then(Value::as_str).unwrap_or_default().to_owned()
    }
    pub fn set(&self, key: &str, value: Value) {
        if let Value::Object(m) = &mut *self.lock() {
            m.insert(key.into(), value);
        }
        self.save();
    }
    /// Replaces everything; returns what was there before.
    pub fn replace(&self, value: Value) -> Option<Value> {
        if !value.is_object() {
            return None;
        }
        let old = std::mem::replace(&mut *self.lock(), value);
        self.save();
        Some(old)
    }
    pub fn save(&self) {
        let mut out = Vec::new();
        let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
        let ok = serde::Serialize::serialize(&*self.lock(), &mut ser).is_ok();
        if !ok || write_safely(&self.file, &out).is_err() {
            eprintln!("[settings] could not write {}", self.file.display());
        }
    }
}

fn merge_defaults(v: &mut Value, d: &Value) {
    if let (Value::Object(v), Value::Object(d)) = (v, d) {
        for (k, dv) in d {
            match v.get_mut(k) {
                Some(have) => merge_defaults(have, dv),
                None => _ = v.insert(k.clone(), dv.clone()),
            }
        }
    }
}

macro_rules! store {
    ($name:ident, $path:expr, $defaults:expr) => {
        pub fn $name() -> &'static Store {
            static S: OnceLock<Store> = OnceLock::new();
            S.get_or_init(|| Store::open($path, $defaults))
        }
    };
}

store!(app, paths().data.join("settings.json"), json!({
    "discordBranch": "stable", "hardwareAcceleration": true, "hardwareVideoAcceleration": false,
    "hardwareVideoEncoding": false, "nativeTitleBar": true, "staticTitle": false, "enableMenu": false,
    "enableShadow": true, "enableRoundedCorners": true, "enableSplashScreen": true, "splashTheming": true,
    "splashProgress": false, "splashPixelated": false, "tray": true, "minimizeToTray": true,
    "clickTrayToShowHide": false, "disableMinSize": false, "disableSmoothScroll": false,
    "enableTaskbarFlashing": false, "arRPC": false, "openLinksWithElectron": false, "middleClickAutoscroll": false,
    "autoStartMinimized": false, "webRTCIPHandlingPolicy": "default", "appBadge": true,
    "badgeOnlyForMentions": false, "transparencyOption": "none"
}));
store!(client, paths().settings_dir.join("settings.json"), json!({}));
store!(state, paths().data.join("state.json"), json!({}));
store!(native, paths().settings_dir.join("native-settings.json"),
    json!({ "plugins": {}, "customCspRules": {}, "migratedThemeLinkCsp": false }));

pub fn object(v: &Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

/// Joins a file name from the page onto a folder; None when it tries to climb out.
pub fn safe_join(dir: &Path, name: &str) -> Option<PathBuf> {
    let ok = !name.is_empty()
        && !name.contains('\0')
        && Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    ok.then(|| dir.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_climbing_out() {
        let d = Path::new("/t");
        assert_eq!(safe_join(d, "a.css"), Some("/t/a.css".into()));
        for bad in ["../x", "a/../../x", "/etc/passwd", "", "a\0"] {
            assert_eq!(safe_join(d, bad), None, "{bad:?}");
        }
    }
    #[test]
    fn defaults_and_damage() {
        let dir = std::env::temp_dir().join(format!("meph-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("s.json");
        std::fs::write(&f, r#"{"b":{"x":1},"a":false}"#).unwrap();
        let s = Store::open(f.clone(), json!({"a": true, "b": {"x": 2, "y": 3}, "c": 1}));
        assert_eq!(*s.lock(), json!({"b":{"x":1,"y":3},"a":false,"c":1}));
        std::fs::write(&f, "{half").unwrap();
        let s = Store::open(f.clone(), json!({"a": 1}));
        assert_eq!(s.get("a"), 1);
        assert_eq!(std::fs::read_to_string(dir.join("s.broken.json")).unwrap(), "{half");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
