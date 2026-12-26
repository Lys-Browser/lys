//! Reads what live folders show: RSS and Atom feeds, and public GitHub repositories.
use crate::http;
use roxmltree::{Document, Node};

/// Older entries are not shown.
const MAX_ENTRIES: usize = 12;

#[derive(Debug, PartialEq)]
pub struct Entry {
    pub url: String,
    pub title: String,
}
pub struct Feed {
    pub title: String,
    pub entries: Vec<Entry>,
}

/// Blocks until the answer comes. Any address of a site works if its page names a feed.
pub fn read(url: &str) -> Option<Feed> {
    if let Some((repository, list)) = github(url) {
        return match list {
            "releases" | "commits" => read_feed(&format!("https://github.com/{repository}/{list}.atom")),
            _ => {
                let api = format!("https://api.github.com/repos/{repository}/{list}?per_page=30");
                parse_github(&repository, &download(&api)?)
            }
        };
    }
    read_feed(url).or_else(|| read_feed(&find_feed(url, &download(url)?)?))
}

fn read_feed(url: &str) -> Option<Feed> {
    parse(url, &download(url)?)
}
/// Reads an RSS or an Atom feed.
fn parse(url: &str, text: &str) -> Option<Feed> {
    let doc = Document::parse_with_options(text.trim_start_matches('\u{feff}').trim_start(), {
        roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() }
    })
    .ok()?;
    let root = doc.root_element();
    if !matches!(root.tag_name().name(), "rss" | "feed" | "RDF") {
        return None;
    }
    fn child<'a, 'b>(n: Node<'a, 'b>, name: &str) -> Option<Node<'a, 'b>> {
        n.children().find(|c| c.tag_name().name() == name)
    }
    let text = |n: Option<Node>| -> String {
        n.map(|n| n.descendants().filter(Node::is_text).filter_map(|t| t.text()).collect()).unwrap_or_default()
    };
    let base = url::Url::parse(url).ok()?;
    let link = |item: Node| {
        let mut links = item.children().filter(|c| c.tag_name().name() == "link");
        let found = links.find_map(|l| match l.attribute("href") {
            Some(h) => matches!(l.attribute("rel"), None | Some("alternate")).then(|| h.to_string()),
            None => Some(text(Some(l))).filter(|t| !t.trim().is_empty()),
        });
        let found = found.or_else(|| child(item, "guid").map(|g| text(Some(g))))?;
        base.join(found.trim()).ok().map(String::from).filter(|u| u.starts_with("http"))
    };
    let items = root.descendants().filter(|n| matches!(n.tag_name().name(), "item" | "entry"));
    let entries = items.filter_map(|n| Some(Entry { url: link(n)?, title: clean(&text(child(n, "title"))) }));
    let head = child(root, "channel").unwrap_or(root);
    Some(Feed { title: clean(&text(child(head, "title"))), entries: entries.take(MAX_ENTRIES).collect() })
}
pub fn download(url: &str) -> Option<String> {
    let a = http::get(url)?;
    // Old feeds can use the letters of western Europe only.
    let head = String::from_utf8_lossy(&a.body[..a.body.len().min(200)]).to_lowercase();
    Some(match String::from_utf8(a.body) {
        Ok(s) => s,
        Err(e) if head.contains("iso-8859-1") || head.contains("windows-1252") => {
            e.as_bytes().iter().map(|b| *b as char).collect()
        }
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// Repository and list that an address of GitHub shows.
fn github(url: &str) -> Option<(String, &'static str)> {
    let path = url.split_once("://")?.1.strip_prefix("github.com/")?;
    let mut parts = path.split(['/', '?', '#']).filter(|p| !p.is_empty());
    let repository = format!("{}/{}", parts.next()?, parts.next()?);
    let list = match parts.next() {
        None | Some("pulls") => "pulls",
        Some("issues") => "issues",
        Some("releases") => "releases",
        Some("commits") => "commits",
        _ => return None,
    };
    Some((repository, list))
}
fn parse_github(repository: &str, json: &str) -> Option<Feed> {
    let list: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    // The list of issues also has the pull requests.
    let entries = list.iter().filter(|x| !x["pull_request"].is_object()).take(MAX_ENTRIES).filter_map(|x| {
        let title = format!("#{} {}", x["number"], x["title"].as_str()?);
        Some(Entry { url: x["html_url"].as_str().filter(|u| u.starts_with("https://"))?.into(), title })
    });
    Some(Feed { title: repository.into(), entries: entries.collect() })
}

/// Address of the first feed that a page announces.
fn find_feed(page: &str, html: &str) -> Option<String> {
    for tag in html.split('<').filter(|x| x.get(..5).is_some_and(|n| n.eq_ignore_ascii_case("link "))) {
        let tag = tag.split('>').next()?;
        if !tag.contains("application/rss+xml") && !tag.contains("application/atom+xml") {
            continue;
        }
        let Some(value) = tag.split_once("href=").map(|x| x.1) else { continue };
        let quote = value.chars().next()?;
        let address = if quote == '"' || quote == '\'' {
            value[1..].split(quote).next()?
        } else {
            value.split_whitespace().next()?
        };
        return url::Url::parse(page).ok()?.join(&address.replace("&amp;", "&")).ok().map(String::from);
    }
    None
}
fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_github_lists() {
        assert_eq!(github("https://github.com/a/b"), Some(("a/b".into(), "pulls")));
        assert_eq!(github("https://github.com/a/b/issues?q=x"), Some(("a/b".into(), "issues")));
        assert_eq!(github("https://github.com/a/b/blob/main/x"), None);
        assert_eq!(github("https://example.com/a/b"), None);
        let json = r#"[{"number":2,"title":"x","html_url":"https://github.com/a/b/issues/2"},
            {"number":1,"title":"y","html_url":"https://github.com/a/b/pull/1","pull_request":{}}]"#;
        let entry = Entry { url: "https://github.com/a/b/issues/2".into(), title: "#2 x".into() };
        assert_eq!(parse_github("a/b", json).unwrap().entries, [entry]);
        assert!(parse_github("a/b", r#"{"message":"Not Found"}"#).is_none());
    }
    #[test]
    fn finds_the_feed_of_a_page() {
        let html = r#"<LINK rel="icon" href="/i.png"><link type="application/rss+xml" href="/feed?a=1&amp;b=2" />"#;
        assert_eq!(find_feed("https://a.fr/news/", html).as_deref(), Some("https://a.fr/feed?a=1&b=2"));
        assert_eq!(find_feed("https://a.fr/", "<p>é</p>"), None);
    }
    #[test]
    fn reads_feeds() {
        let rss = "<?xml version='1.0'?><rss><channel><title> News\n of Lys</title><link>https://a.fr/</link>
            <item><title><![CDATA[One & two]]></title><link>/one</link></item>
            <item><title>No link</title></item></channel></rss>";
        let f = parse("https://a.fr/feed", rss).unwrap();
        assert_eq!((f.title.as_str(), f.entries.len()), ("News of Lys", 1));
        assert_eq!(f.entries[0], Entry { url: "https://a.fr/one".into(), title: "One & two".into() });
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title><entry><title>Hi</title>
            <link rel="self" href="https://b.fr/x.atom"/><link href="https://b.fr/x"/></entry></feed>"#;
        assert_eq!(parse("https://b.fr/", atom).unwrap().entries[0].url, "https://b.fr/x");
        assert!(parse("https://b.fr/", "<html><head></head></html>").is_none());
    }
}
