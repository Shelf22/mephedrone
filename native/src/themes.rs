//! Themes in the themes folder and their headers.
use crate::store::paths;
use serde_json::{Map, Value, json};

pub fn list() -> Value {
    let mut out: Vec<(String, Value)> = std::fs::read_dir(&paths().themes)
        .into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".css"))
        .filter_map(|n| std::fs::read_to_string(paths().themes.join(&n)).ok().map(|css| (n.clone(), info(&css, &n))))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Value::Array(out.into_iter().map(|x| x.1).collect())
}

pub fn info(css: &str, file: &str) -> Value {
    let mut head: Map<String, Value> = Map::new();
    if let Some(block) = css.split_once("/**").and_then(|x| x.1.split_once("*/")).map(|x| x.0) {
        let (mut field, mut text) = (String::new(), String::new());
        for line in block.lines().map(|l| {
            let l = l.trim_start();
            l.strip_prefix('*').map_or(l, |r| r.strip_prefix(' ').unwrap_or(r))
        }) {
            if line.starts_with('@') && !line.starts_with("@ ") {
                head.insert(std::mem::take(&mut field), json!(text.trim()));
                let (f, rest) = line[1..].split_once(char::is_whitespace).unwrap_or((&line[1..], ""));
                (field, text) = (f.into(), rest.into());
            } else if !line.is_empty() {
                text.push(' ');
                text.push_str(&line.replace("\\n", "\n").replacen("\\@", "@", usize::from(line.starts_with("\\@"))));
            }
        }
        head.insert(field, json!(text.trim()));
    }
    let mut out = json!({
        "fileName": file,
        "name": head.get("name").cloned().unwrap_or_else(|| json!(file.trim_end_matches(".css"))),
        "author": head.get("author").cloned().unwrap_or_else(|| json!("Unknown Author")),
        "description": head.get("description").cloned().unwrap_or_else(|| json!("A Discord Theme.")),
    });
    for k in ["version", "license", "source", "website", "invite"] {
        if let Some(v) = head.get(k) {
            out[k] = v.clone();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn header() {
        let i = super::info("/**\n * @name My Theme\n * @author me\n * @description one\n *   two\n */ a{}", "x.css");
        assert_eq!((i["name"].as_str(), i["author"].as_str()), (Some("My Theme"), Some("me")));
        assert!(i["description"].as_str().unwrap().starts_with("one") && i["description"].as_str().unwrap().ends_with("two"));
        assert_eq!(super::info("a{}", "cool.css")["name"], "cool");
    }
}
