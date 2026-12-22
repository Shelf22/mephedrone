//! Discord's Content-Security-Policy, opened up just enough for themes and plugins.
use crate::csp_hosts::HOSTS;
use crate::store;
use serde_json::{Value, json};
use url::Url;

const ASKABLE: [&str; 4] = ["connect-src", "img-src", "style-src", "font-src"];

pub fn patch(policy: &str, custom: &serde_json::Map<String, Value>) -> String {
    let mut csp: Vec<(String, Vec<String>)> = Vec::new();
    for d in policy.split(';') {
        let mut words = d.split_whitespace().map(str::to_owned);
        if let Some(key) = words.next()
            && !csp.iter().any(|(k, _)| *k == key)
        {
            csp.push((key, words.collect()));
        }
    }
    let mut push = |directive: &str, values: &[&str]| {
        let i = csp.iter().position(|(k, _)| k == directive).unwrap_or_else(|| {
            let base = csp.iter().find(|(k, _)| k == "default-src").map(|(_, v)| v.clone()).unwrap_or_default();
            csp.push((directive.into(), base));
            csp.len() - 1
        });
        let list = &mut csp[i].1;
        list.retain(|v| v != "'none'"); // 'none' next to other values makes the whole list invalid
        for v in values {
            if !list.iter().any(|h| h == v) {
                list.push((*v).into());
            }
        }
    };
    push("style-src", &["'unsafe-inline'"]);
    push("script-src", &["'unsafe-inline'", "'unsafe-eval'"]);
    for d in ["style-src", "connect-src", "img-src", "font-src", "media-src", "worker-src"] {
        push(d, &["blob:", "data:", "vencord:", "equibop:"]);
    }
    for (host, directives) in custom {
        for d in directives.as_array().into_iter().flatten().filter_map(Value::as_str) {
            if ASKABLE.contains(&d) {
                push(d, &[host]);
            }
        }
    }
    for (host, directives) in HOSTS {
        directives.split(' ').for_each(|d| push(d, &[host]));
    }
    let parts: Vec<_> = csp.iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| format!("{k} {}", v.join(" "))).collect();
    parts.join("; ")
}

pub fn patch_headers(headers: &mut Vec<(String, String)>) {
    headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-security-policy-report-only"));
    let custom = store::object(&store::native().get("customCspRules"));
    for (_, v) in headers.iter_mut().filter(|(k, _)| k.eq_ignore_ascii_case("content-security-policy")) {
        *v = patch(v, &custom);
    }
}

fn host_allowed(host: &str, directives: &[String]) -> bool {
    let custom = store::object(&store::native().get("customCspRules"));
    let matches = |source: &str| {
        source == host
            || source.strip_prefix('*').is_some_and(|s| s.starts_with('.') && host.ends_with(s))
            || source.strip_suffix('*').is_some_and(|s| s.ends_with(':') && host.starts_with(s))
    };
    HOSTS.iter().any(|(h, d)| matches(h) && directives.iter().all(|x| d.split(' ').any(|y| y == x)))
        || custom.iter().any(|(h, d)| {
            matches(h) && directives.iter().all(|x| d.as_array().is_some_and(|a| a.iter().any(|y| y == x.as_str())))
        })
}

fn host_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    let host = u.host_str()?;
    Some(u.port().map_or(host.to_owned(), |p| format!("{host}:{p}")))
}

pub fn is_domain_allowed(url: &str, directives: &[String]) -> bool {
    host_of(url).is_some_and(|h| host_allowed(&h, directives))
}

fn valid(url: &str, directives: &[String]) -> bool {
    let host_ok = host_of(url).is_some_and(|h| {
        let h = h.strip_prefix("*.").unwrap_or(&h);
        !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c)) && !h.contains("..") && !h.starts_with('.')
    });
    host_ok && !directives.is_empty() && directives.iter().all(|d| ASKABLE.contains(&d.as_str()))
}

/// Blocks while the question is on screen: call it off the UI thread.
pub fn request_override(urls: &[String], directives: &[String], caller: &str) -> &'static str {
    if urls.is_empty() || urls.iter().any(|u| !valid(u, directives)) {
        return "invalid";
    }
    let have = store::object(&store::native().get("customCspRules"));
    let mut domains: Vec<String> = urls.iter().filter_map(|u| host_of(u)).filter(|d| !have.contains_key(d)).collect();
    domains.sort();
    domains.dedup();
    if domains.is_empty() {
        return "conflict";
    }
    let list = domains.join(", ");
    let is_plugin = store::client().lock().pointer(&format!("/plugins/{}/enabled", caller.replace('/', ""))) == Some(&json!(true));
    let who = if is_plugin { format!("The {caller} plugin") } else { "An unknown source".into() };
    let kinds: Vec<_> = [("img-src", "images"), ("style-src", "CSS and themes"), ("font-src", "fonts"), ("connect-src", "connections")]
        .iter().filter(|(d, _)| directives.iter().any(|x| x == d)).map(|(_, n)| *n).collect();
    let text = format!("{who} wants to allow {} from {list}.\n\nOnly allow this if you know and fully trust {list}. It takes effect after a restart.", kinds.join(", "));
    if !crate::os::ask("[MEPHEDRONE] Host Permissions", &text, "I trust it, allow") {
        return "cancelled";
    }
    if let Some(rules) = store::native().lock().get_mut("customCspRules").and_then(Value::as_object_mut) {
        for d in domains {
            rules.insert(d, json!(directives));
        }
    }
    store::native().save();
    "ok"
}

pub fn remove_override(domain: &str) -> bool {
    let removed = store::native().lock().get_mut("customCspRules").and_then(Value::as_object_mut)
        .is_some_and(|r| r.shift_remove(domain).is_some());
    if removed {
        store::native().save();
    }
    removed
}

/// Online themes the user added before site permissions existed keep working.
pub fn migrate_theme_links() {
    if store::native().on("migratedThemeLinkCsp") {
        return;
    }
    let want: Vec<String> = ["style-src", "img-src", "font-src"].map(String::from).to_vec();
    let mut add = Vec::new();
    for key in ["themeLinks", "enabledThemeLinks"] {
        for link in store::client().get(key).as_array().into_iter().flatten().filter_map(Value::as_str) {
            let link = link.trim_start_matches("@light ").trim_start_matches("@dark ");
            if link.starts_with("https:") && let Some(h) = host_of(link) && !host_allowed(&h, &want[..1]) {
                add.push(h);
            }
        }
    }
    if let Some(rules) = store::native().lock().get_mut("customCspRules").and_then(Value::as_object_mut) {
        add.into_iter().for_each(|h| _ = rules.insert(h, json!(want)));
    }
    store::native().set("migratedThemeLinkCsp", json!(true));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opens_only_what_is_needed() {
        let custom = store::object(&json!({"my.host": ["style-src", "script-src"]}));
        let p = patch("default-src 'self'; script-src 'self' https://x; img-src 'none'; frame-src https://f; style-src 'self'", &custom);
        let get = |d: &str| p.split("; ").find(|x| x.starts_with(d)).unwrap().to_owned();
        assert!(get("script-src").contains("'unsafe-eval'") && !get("script-src").contains("my.host"));
        assert!(get("style-src").contains("my.host") && get("style-src").contains("fonts.googleapis.com"));
        assert!(get("connect-src").starts_with("connect-src 'self' blob:"));
        assert!(!get("img-src").contains("'none'"));
        assert!(get("frame-src").contains("https://f") && get("default-src") == "default-src 'self'");
    }
    #[test]
    fn override_input() {
        let d = |s: &str| vec![s.to_owned()];
        assert!(valid("https://a.b", &d("img-src")) && valid("https://a.b:80", &d("img-src")));
        assert!(!valid("https://a.b", &d("script-src")) && !valid("nope", &d("img-src")) && !valid("https://a.b", &[]));
        assert!(!valid("https://a;script-src", &d("img-src")));
    }
}
