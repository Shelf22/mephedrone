//! Link safety: IP loggers, Discord/Steam lookalikes, QR-login scams, tracking parameters.
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    IpLogger,
    Phishing,
    QrLogin,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::IpLogger => "iplogger",
            Self::Phishing => "phishing",
            Self::QrLogin => "qrlogin",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub kind: Kind,
    pub host: String,
    pub why: &'static str,
}

/// Grabify / IPLogger and their many disguise domains (public lists)
const IP_LOGGERS: &[&str] = &[
    "grabify.link", "grabify.icu", "grabify.org", "iplogger.org", "iplogger.com", "iplogger.ru", "iplogger.co", "iplogger.info",
    "iplogger.cn", "2no.co", "yip.su", "iplis.ru", "ezstat.ru", "blasze.com", "blasze.tk", "ps3cfw.com", "lovebird.guru",
    "trulove.guru", "dateing.club", "otherhalf.life", "shrekis.life", "datasig.io", "datauth.io", "headshot.monster",
    "gaming-at-my.best", "progaming.monster", "yourmy.monster", "screenshare.host", "imageshare.best", "screenshot.best",
    "gamingfun.me", "catsnthing.com", "catsnthings.fun", "curiouscat.club", "joinmy.site", "fortnitechat.site",
    "fortnight.space", "freegiftcards.co", "stopify.co", "leancoding.co", "bmwforum.co", "crabrave.pw", "minecraftfan.club",
    "spottyfly.com", "ipgrabber.ru", "ipgraber.ru", "iplogger.click", "wl.gl", "bit-tracker.com", "grabify.world",
    "canarytokens.com", "canarytokens.org", "webresolver.nl", "iplocation.wtf",
];
const DISCORD: &[&str] = &[
    "discord.com", "discord.gg", "discord.gift", "discord.media", "discord.new", "discord.dev", "discord.co", "discord.design",
    "discord.store", "discord.tools", "discord.events", "discordapp.com", "discordapp.net", "discordstatus.com",
    "discord-activities.com", "dis.gd", "discordmerch.com", "discordpartygames.com",
];
const STEAM: &[&str] = &[
    "steamcommunity.com", "steampowered.com", "steamstatic.com", "steamgames.com", "steamusercontent.com", "steamchina.com",
    "valvesoftware.com", "steam.tv", "steamdeck.com",
];
const LURES: &[&str] = &[
    "nitro", "gift", "free", "promo", "claim", "verif", "login", "auth", "airdrop", "giveaway", "drop", "reward", "bonus",
    "trade", "event", "support", "security", "appeal", "staff",
];

fn on(host: &str, sites: &[&str]) -> bool {
    sites.iter().any(|s| host.strip_suffix(s).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}
fn lures(text: &str) -> bool {
    LURES.iter().any(|l| text.contains(l))
}
/// Undoes the usual letter swaps: dlscord, disc0rd, d1scord …
fn deconfuse(s: &str) -> String {
    s.replace('0', "o").replace(['1', 'l', '|'], "i").replace("rn", "m").replace("vv", "w")
}
fn edit_distance(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let best = (row[j + 1] + 1).min(row[j] + 1).min(diagonal + usize::from(x != y));
            diagonal = std::mem::replace(&mut row[j + 1], best);
        }
    }
    row[b.len()]
}
/// Misspellings ("dlscord", "dicsord") are always suspicious, the real word plus a lure ("discord-nitro-gift") too.
/// Plain other sites like discordbotlist.com are left alone.
fn imitates(host: &str, brand: &str) -> bool {
    let label = host.rsplit_once('.').map_or("", |x| x.0).replace('.', "-");
    let (plain, b) = (deconfuse(&label), deconfuse(brand));
    let near = |part: &str| {
        part != b
            && ((part.len() + 1 >= b.len() && part.len() <= b.len() + 2 && edit_distance(part.as_bytes(), b.as_bytes()) <= 2)
                || (part.contains(&b) && lures(&part.replacen(&b, "", 1))))
    };
    plain.split('-').any(near)
        || (plain.split('-').any(|p| p == b) && lures(&label.replace(brand, "")))
        || (plain.contains(&b) && !label.contains(brand))
}

pub fn check(raw: &str) -> Option<Verdict> {
    let u = Url::parse(raw).ok().filter(|u| matches!(u.scheme(), "http" | "https"))?;
    // "grabify.link." is the same site as "grabify.link"
    let host = u.host_str()?.trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    let bad = |kind, why| Some(Verdict { kind, host: host.into(), why });

    if on(host, IP_LOGGERS) {
        return bad(Kind::IpLogger, "This is an IP logger. Opening it shows the sender your IP address and rough location.");
    }
    if on(host, DISCORD) {
        return if u.path().starts_with("/ra/") {
            bad(Kind::QrLogin, "This is a Discord login QR link. Scanning or approving it logs someone else into YOUR account.")
        } else {
            None
        };
    }
    let steam_lure = host.split(['.', '-']).any(|p| p == "steam") && lures(host);
    if !on(host, STEAM) && (steam_lure || imitates(host, "steamcommunity") || imitates(host, "steampowered")) {
        return bad(Kind::Phishing, "This imitates Steam. Fake Steam sites steal your login and items.");
    }
    if imitates(host, "discord") || imitates(host, "discordapp") {
        return bad(Kind::Phishing, "This imitates Discord but isn't a Discord site. These pages steal accounts (often 'free Nitro').");
    }
    None
}

/// Where the links in a text are, as byte ranges
fn links(text: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let start = from + text[from..].bytes().position(|b| b.eq_ignore_ascii_case(&b'h'))?;
            from = start + 1;
            let rest = &text.as_bytes()[start..];
            let is = |p: &[u8]| rest.get(..p.len()).is_some_and(|r| r.eq_ignore_ascii_case(p));
            let scheme = if is(b"https://") { 8 } else if is(b"http://") { 7 } else { continue };
            let tail = &text[start + scheme..];
            let len = tail.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '"' | '\'' | '\u{feff}')).unwrap_or(tail.len());
            if len > 0 {
                from = start + scheme + len;
                return Some(start..from);
            }
        }
    })
}
/// Every bad site a text links to, once each
pub fn find_flagged(text: &str) -> Vec<Verdict> {
    let mut out: Vec<Verdict> = vec![];
    for v in links(text).filter_map(|r| check(&text[r])) {
        if !out.iter().any(|o| o.host == v.host) {
            out.push(v);
        }
    }
    out
}

const TRACKERS: &[&str] = &[
    "fbclid", "gclid", "gclsrc", "dclid", "msclkid", "igshid", "igsh", "ref_src", "ref_url", "s_cid", "_hsenc", "_hsmi", "mkt_tok",
    "yclid", "twclid", "ttclid", "li_fat_id", "wickedid",
];
/// Followed by at least one letter or `_`
const TRACKER_FAMILIES: &[&str] = &["utm_", "mc_", "oly_", "vero_"];
/// Trackers on these sites, but maybe needed elsewhere
const MEDIA_ONLY: &[&str] = &["si", "feature", "pp", "ab_channel", "spm", "scm", "__s"];
const MEDIA: &[&str] = &["youtube.com", "youtu.be", "spotify.com"];

fn is_tracker(key: &str, host: &str) -> bool {
    let key = key.to_ascii_lowercase();
    let family = |f: &&str| key.strip_prefix(*f).is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
    TRACKERS.contains(&&*key) || TRACKER_FAMILIES.iter().any(|f| family(&f)) || (MEDIA_ONLY.contains(&&*key) && on(host, MEDIA))
}
/// Takes tracking parameters out. Everything else stays exactly as it was written.
pub fn clean(raw: &str) -> String {
    let Some(u) = Url::parse(raw).ok().filter(|u| matches!(u.scheme(), "http" | "https")) else { return raw.into() };
    let host = u.host_str().unwrap_or_default().trim_end_matches('.');
    let (before, fragment) = raw.split_at(raw.find('#').unwrap_or(raw.len()));
    let Some((page, query)) = before.split_once('?') else { return raw.into() };
    let keep = |pair: &&str| !url::form_urlencoded::parse(pair.as_bytes()).next().is_some_and(|(k, _)| is_tracker(&k, host));
    let kept: Vec<&str> = query.split('&').filter(keep).collect();
    if kept.len() == query.split('&').count() {
        return raw.into();
    }
    let mark = if kept.is_empty() { "" } else { "?" };
    format!("{page}{mark}{}{fragment}", kept.join("&"))
}
/// `clean` for every link in a text
pub fn clean_text(text: &str) -> String {
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for r in links(text) {
        out.push_str(&text[at..r.start]);
        out.push_str(&clean(&text[r.clone()]));
        at = r.end;
    }
    out + &text[at..]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn kind(u: &str) -> Option<Kind> {
        check(u).map(|v| v.kind)
    }
    #[test]
    fn flags() {
        for u in ["https://grabify.link/ABC", "http://www.iplogger.org", "https://x.grabify.link/", "https://GRABIFY.link./A", "https://discord.com@grabify.link/", "https:\\\\grabify.link"] {
            assert_eq!(kind(u), Some(Kind::IpLogger), "{u}");
        }
        for u in ["https://dlscord.com", "https://disc0rd.gift/x", "https://discord-nitro.com", "https://dicsord.gg", "https://discorcl.com", "https://steamcomrnunity.com/id", "https://steam-trade.net", "https://discord.com.free-nitro.ru"] {
            assert_eq!(kind(u), Some(Kind::Phishing), "{u}");
        }
        assert_eq!(kind("https://discord.com/ra/abc"), Some(Kind::QrLogin));
        for u in ["https://discord.com/channels/1", "https://cdn.discordapp.com/a.png", "https://discordbotlist.com", "https://store.steampowered.com", "https://example.com", "http://[::1]/", "http://127.0.0.1/", "mailto:a@grabify.link", "nope", "https://", "http://x"] {
            assert_eq!(kind(u), None, "{u}");
        }
    }
    #[test]
    fn finds_in_text() {
        let f = find_flagged("hh hey (HTTPS://grabify.link/a) https://grabify.link/b é🐦https://dlscord.com/ http:// https");
        assert_eq!(f.iter().map(|v| &*v.host).collect::<Vec<_>>(), ["grabify.link", "dlscord.com"]);
    }
    #[test]
    fn cleans() {
        for (a, b) in [
            ("https://a.com/x?utm_source=1&id=a%20b+c&fbclid=3#top", "https://a.com/x?id=a%20b+c#top"),
            ("https://a.com/x?utm%5Fsource=1", "https://a.com/x"),
            ("https://youtu.be/abc?si=1&t=4", "https://youtu.be/abc?t=4"),
            ("https://a.com/?si=1&t=4", "https://a.com/?si=1&t=4"),
            ("https://a.com/?utm_=1&&b", "https://a.com/?utm_=1&&b"),
            ("https://a.com/#?utm_source=1", "https://a.com/#?utm_source=1"),
            ("nope?utm_source=1", "nope?utm_source=1"),
        ] {
            assert_eq!(clean(a), b);
        }
        assert_eq!(clean_text("é (https://a.com/?gclid=1) and <http://b.c/?igsh=2&x=1>!"), "é (https://a.com/) and <http://b.c/?x=1>!");
    }
}
