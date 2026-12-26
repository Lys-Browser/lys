//! Addresses completed while typing, links without trackers, and suggestions from search engines.
use crate::store::{Favorite, SearchEngine, Visit, display_url, encode, host, origin};
use std::collections::HashMap;

/// Lower case without accents, to compare what is typed with names.
pub fn fold(s: &str) -> String {
    let plain = |c: char| match c {
        '\u{e0}'..='\u{e5}' | '\u{105}' => 'a',
        '\u{e7}' | '\u{107}' => 'c',
        '\u{e8}'..='\u{eb}' | '\u{119}' => 'e',
        '\u{ec}'..='\u{ef}' => 'i',
        '\u{142}' => 'l',
        '\u{f1}' | '\u{144}' => 'n',
        '\u{f2}'..='\u{f6}' => 'o',
        '\u{15b}' => 's',
        '\u{f9}'..='\u{fc}' => 'u',
        '\u{17a}' | '\u{17c}' => 'z',
        c => c,
    };
    s.chars().flat_map(char::to_lowercase).map(plain).collect()
}

/// What follows `typed` in the address the user most likely wants, and that address.
pub fn complete(typed: &str, history: &[Visit], favorites: &[Favorite]) -> Option<(String, String)> {
    let t = typed.strip_prefix("https://").unwrap_or(typed);
    let t = t.strip_prefix("www.").unwrap_or(t).to_ascii_lowercase();
    if t.is_empty() || t.contains(char::is_whitespace) {
        return None;
    }
    let visited = history.iter().map(|x| (x.url.as_str(), x.count as u64));
    let known = visited.chain(favorites.iter().map(|f| (f.url.as_str(), 3))).filter(|x| x.0.starts_with("http"));
    // First the site alone, then its pages once a slash is typed.
    let whole = t.contains('/');
    let mut found: HashMap<&str, (u64, &str)> = HashMap::new();
    for (url, count) in known {
        let name = if whole { display_url(url) } else { host(url) };
        let starts = name.get(..t.len()).is_some_and(|s| s.eq_ignore_ascii_case(&t));
        if starts && name.len() > t.len() && !name.starts_with("http") {
            let best = found.entry(name).or_insert((0, url));
            best.0 += count;
        }
    }
    let better =
        |a: &(&str, (u64, &str)), b: &(&str, (u64, &str))| (a.1.0, b.0.len(), b.0).cmp(&(b.1.0, a.0.len(), a.0));
    let (name, (_, url)) = found.into_iter().max_by(better)?;
    let url = if whole { url.to_string() } else { format!("{}/", origin(url)) };
    Some((name[t.len()..].into(), url))
}

/// Added to links to follow people from one site to the next.
const TRACKERS: [&str; 46] = [
    "fbclid",
    "gclid",
    "gclsrc",
    "dclid",
    "gbraid",
    "wbraid",
    "gad_source",
    "gad_campaignid",
    "msclkid",
    "yclid",
    "ysclid",
    "twclid",
    "ttclid",
    "li_fat_id",
    "igshid",
    "igsh",
    "epik",
    "srsltid",
    "mc_cid",
    "mc_eid",
    "mkt_tok",
    "vero_id",
    "vero_conv",
    "wickedid",
    "oly_anon_id",
    "oly_enc_id",
    "rb_clickid",
    "s_cid",
    "ml_subscriber",
    "ml_subscriber_hash",
    "_hsenc",
    "_hsmi",
    "__hssc",
    "__hstc",
    "__hsfp",
    "hsctatracking",
    "_openstat",
    "_ga",
    "_gl",
    "guccounter",
    "guce_referrer",
    "guce_referrer_sig",
    "ref_src",
    "ref_url",
    "spm",
    "cmpid",
];
/// Names that are only trackers on these sites.
const SITE_TRACKERS: [(&str, &[&str]); 8] = [
    ("youtube.com", &["si", "feature", "pp", "ab_channel"]),
    ("youtu.be", &["si", "feature"]),
    ("spotify.com", &["si", "context", "nd", "_branch_match_id"]),
    ("x.com", &["s", "t"]),
    ("twitter.com", &["s", "t"]),
    ("tiktok.com", &["_r", "_t", "is_from_webapp", "sender_device", "is_copy_url"]),
    ("reddit.com", &["share_id", "rdt"]),
    ("linkedin.com", &["trk", "trackingid", "lipi", "rcm"]),
];
const AMAZON: [&str; 14] = [
    "ref",
    "ref_",
    "qid",
    "sr",
    "crid",
    "sprefix",
    "dib",
    "dib_tag",
    "content-id",
    "psc",
    "smid",
    "linkcode",
    "ascsubtag",
    "_encoding",
];

/// The same link without what is only there to follow the user.
pub fn clean(url: &str) -> String {
    let h = host(url).to_string();
    let on = |site: &str| h == site || h.ends_with(&format!(".{site}"));
    let shop = h.split('.').any(|p| p == "amazon");
    let (rest, fragment) = url.split_once('#').map_or((url, None), |(a, b)| (a, Some(b)));
    let (path, query) = rest.split_once('?').map_or((rest, None), |(a, b)| (a, Some(b)));
    let tracker = |part: &&str| {
        let name = part.split('=').next().unwrap_or("").to_ascii_lowercase();
        let of_site = || SITE_TRACKERS.iter().any(|(site, names)| on(site) && names.contains(&name.as_str()));
        let of_shop = || AMAZON.contains(&name.as_str()) || name.starts_with("pd_rd_") || name.starts_with("pf_rd_");
        name.starts_with("utm_") || TRACKERS.contains(&name.as_str()) || of_site() || shop && of_shop()
    };
    let path = if shop { path.split("/ref=").next().unwrap_or(path) } else { path };
    let left: Vec<&str> =
        query.into_iter().flat_map(|q| q.split('&')).filter(|p| !p.is_empty() && !tracker(p)).collect();
    let mut out = path.to_string();
    if !left.is_empty() {
        out = format!("{out}?{}", left.join("&"));
    }
    // The part after `#` can hold the place in the page, but also the same trackers.
    if let Some(f) = fragment.filter(|f| !f.is_empty() && !f.split('&').all(|p| tracker(&p))) {
        out = format!("{out}#{f}");
    }
    out
}

/// The address without the trackers known on every site, if it has some. What only one site uses stays,
/// because it may need it.
pub fn without_trackers(url: &str) -> Option<String> {
    let (rest, fragment) = url.split_once('#').map_or((url, None), |(a, b)| (a, Some(b)));
    let (path, query) = rest.split_once('?')?;
    let tracker = |part: &str| {
        let name = part.split('=').next().unwrap_or("").to_ascii_lowercase();
        // Some sites need these to work.
        let kept = ["_ga", "_gl", "guccounter", "guce_referrer", "guce_referrer_sig", "spm"];
        name.starts_with("utm_") || TRACKERS.contains(&name.as_str()) && !kept.contains(&name.as_str())
    };
    if !url.starts_with("http") || !query.split('&').any(tracker) {
        return None;
    }
    let left: Vec<&str> = query.split('&').filter(|p| !tracker(p)).collect();
    let mut out = path.to_string();
    if !left.is_empty() {
        out = format!("{out}?{}", left.join("&"));
    }
    Some(fragment.map_or(out.clone(), |f| format!("{out}#{f}")))
}

/// Where an engine gives its suggestions. All of these answer with `["typed", ["suggestion", …]]`.
fn suggestions_url(engine: &SearchEngine, text: &str) -> Option<String> {
    let base = match host(&engine.url) {
        "google.com" => "https://suggestqueries.google.com/complete/search?client=firefox&ie=utf-8&oe=utf-8&q=",
        "duckduckgo.com" => "https://duckduckgo.com/ac/?type=list&q=",
        "bing.com" => "https://api.bing.com/osjson.aspx?query=",
        "search.brave.com" => "https://search.brave.com/api/suggest?q=",
        "qwant.com" => "https://api.qwant.com/v3/suggest?client=opensearch&q=",
        "ecosia.org" => "https://ac.ecosia.org/autocomplete?type=list&q=",
        "youtube.com" => "https://suggestqueries.google.com/complete/search?client=firefox&ds=yt&ie=utf-8&oe=utf-8&q=",
        _ => return None,
    };
    Some(format!("{base}{}", encode(text)))
}
/// Blocks until the engine answers.
pub fn suggestions(engine: &SearchEngine, text: &str) -> Vec<String> {
    let Some(url) = suggestions_url(engine, text) else { return vec![] };
    crate::feeds::download(&url).map_or(vec![], |answer| read_suggestions(&answer, text))
}
fn read_suggestions(answer: &str, text: &str) -> Vec<String> {
    let j: serde_json::Value = serde_json::from_str(answer).unwrap_or_default();
    let list = j[1].as_array().into_iter().flatten().filter_map(|x| x.as_str());
    list.filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(text)).map(|s| s.chars().take(200).collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn completes_addresses() {
        let visit = |url: &str, count| Visit { url: url.into(), count, title: String::new(), time: 0 };
        let h = [
            visit("https://www.youtube.com/watch?v=1", 2),
            visit("https://www.youtube.com/", 3),
            visit("https://you.example/", 4),
            visit("http://old.site/page", 1),
            visit("https://github.com/rust-lang/rust", 2),
        ];
        let c = |s: &str| complete(s, &h, &[]).map(|(a, b)| format!("{a} {b}"));
        assert_eq!(c("you").as_deref(), Some("tube.com https://www.youtube.com/"));
        assert_eq!(c("YOUT").as_deref(), Some("ube.com https://www.youtube.com/"));
        assert_eq!(c("www.you.").as_deref(), Some("example https://you.example/"));
        assert_eq!(c("old").as_deref(), Some(".site http://old.site/"));
        assert_eq!(c("github.com/r").as_deref(), Some("ust-lang/rust https://github.com/rust-lang/rust"));
        assert_eq!(c("youtube.com"), None);
        assert_eq!(c("you tube"), None);
        assert_eq!(c("tube"), None);
        assert_eq!(c("\u{e9}"), None);
    }
    #[test]
    fn cleans_links() {
        for (a, b) in [
            ("https://a.fr/x?utm_source=n&id=3&fbclid=z", "https://a.fr/x?id=3"),
            ("https://a.fr/x?utm_source=n#part", "https://a.fr/x#part"),
            ("https://a.fr/x#utm_source=n", "https://a.fr/x"),
            ("https://youtu.be/abc?si=k&t=30", "https://youtu.be/abc?t=30"),
            ("https://www.youtube.com/watch?v=1&pp=x&t=4s", "https://www.youtube.com/watch?v=1&t=4s"),
            ("https://x.com/a/status/1?s=20&t=ab", "https://x.com/a/status/1"),
            ("https://a.fr/?s=20&t=ab", "https://a.fr/?s=20&t=ab"),
            ("https://www.amazon.fr/dp/B0/ref=sr_1_1?qid=1&th=1", "https://www.amazon.fr/dp/B0?th=1"),
            ("https://a.fr/?a=1&a=2&b", "https://a.fr/?a=1&a=2&b"),
            ("https://a.fr/", "https://a.fr/"),
        ] {
            assert_eq!(clean(a), b);
        }
    }
    #[test]
    fn opens_links_without_trackers() {
        assert_eq!(
            without_trackers("https://a.fr/x?utm_source=n&id=3&fbclid=z#p").as_deref(),
            Some("https://a.fr/x?id=3#p")
        );
        assert_eq!(without_trackers("https://a.fr/?gclid=1").as_deref(), Some("https://a.fr/"));
        assert_eq!(without_trackers("https://youtu.be/abc?si=k"), None);
        assert_eq!(without_trackers("https://a.fr/?a=1&a=2&b"), None);
    }
    #[test]
    fn reads_suggestions() {
        assert_eq!(read_suggestions(r#"["ch",["chat","ch","chien"],[],{}]"#, "ch"), ["chat", "chien"]);
        assert!(read_suggestions("<html>", "ch").is_empty());
        assert_eq!(fold("Thème SOMBRE"), "theme sombre");
    }
}
