//! Pictures for an answer about something worth seeing: the lead picture of its Wikipedia article,
//! then free photos from Openverse (it leaves out the adult ones by itself). No key is needed.

use serde_json::Value;
use std::time::Duration;

pub struct Pic {
    pub title: String,
    /// where the picture comes from
    pub page: String,
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

const SHOWN: usize = 4;
/// Wikipedia refuses requests without a name.
const AGENT: &str = "desktop-assistant/1.0";

fn get(url: &str, query: &[(&str, &str)]) -> Option<ureq::Response> {
    let mut r = crate::llm::http().get(url).set("user-agent", AGENT).timeout(Duration::from_secs(8));
    for (k, v) in query {
        r = r.query(k, v);
    }
    r.call().ok()
}

/// (title, page, small picture) from the answers of the two services.
type Found = Vec<(String, String, String)>;

fn from_wikipedia(j: &Value) -> Found {
    let mut pages: Vec<&Value> = j["query"]["pages"].as_object().map(|p| p.values().collect()).unwrap_or_default();
    pages.sort_by_key(|p| p["index"].as_i64().unwrap_or(99));
    pages.into_iter().filter_map(|p| Some((p["title"].as_str()?.into(), p["fullurl"].as_str()?.into(), p["thumbnail"]["source"].as_str()?.into()))).collect()
}

fn from_openverse(j: &Value) -> Found {
    let list = j["results"].as_array().cloned().unwrap_or_default();
    let mut found: Found = Vec::new();
    for p in &list {
        let (Some(page), Some(small)) = (p["foreign_landing_url"].as_str(), p["thumbnail"].as_str()) else { continue };
        let title = p["title"].as_str().unwrap_or("").to_string();
        // a series of nearly the same shots: one of them
        if !found.iter().any(|f| f.0.eq_ignore_ascii_case(&title)) {
            found.push((title, page.into(), small.into()));
        }
    }
    found
}

fn load((title, page, small): (String, String, String)) -> Option<Pic> {
    use std::io::Read;
    if !small.starts_with("https://") || !page.starts_with("http") {
        return None;
    }
    let mut bytes = Vec::new();
    get(&small, &[])?.into_reader().take(4 << 20).read_to_end(&mut bytes).ok()?;
    let img = image::load_from_memory(&bytes).ok()?.thumbnail(320, 320).to_rgba8();
    Some(Pic { title, page, w: img.width(), h: img.height(), rgba: img.into_raw() })
}

/// `en`: what to look for in English; `local`: the same in the language of the answer.
/// Blocks for a second or two: call from a helper thread.
pub fn find(en: &str, local: &str) -> Vec<Pic> {
    let wiki = if crate::i18n::is_en() { "en" } else { "ru" };
    let (wiki_q, wiki_url) = (if wiki == "en" { en } else { local }.to_string(), format!("https://{wiki}.wikipedia.org/w/api.php"));
    let article = std::thread::spawn(move || {
        let q = [("action", "query"), ("format", "json"), ("generator", "search"), ("gsrsearch", &wiki_q), ("gsrlimit", "3"), ("prop", "pageimages|info"), ("inprop", "url"), ("piprop", "thumbnail"), ("pithumbsize", "320")];
        get(&wiki_url, &q).and_then(|r| r.into_json::<Value>().ok()).map(|j| from_wikipedia(&j)).unwrap_or_default()
    });
    let photos = get("https://api.openverse.org/v1/images/", &[("q", en), ("page_size", "10"), ("mature", "false")]).and_then(|r| r.into_json::<Value>().ok()).map(|j| from_openverse(&j)).unwrap_or_default();
    let mut articles = article.join().unwrap_or_default().into_iter();
    // the article itself first; the ones after it are about something near, only when there is nothing else
    let mut all: Found = articles.next().into_iter().chain(photos).collect();
    all.extend(articles);
    all.truncate(SHOWN);
    let loading: Vec<_> = all.into_iter().map(|f| std::thread::spawn(move || load(f))).collect();
    loading.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
}

/// The rest of the pictures: Google's own search in the browser.
pub fn google(q: &str) -> String {
    ureq::get("https://www.google.com/search").query("udm", "2").query("q", q).request_url().map(|u| u.as_url().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_answers_of_the_services() {
        let w = json!({"query":{"pages":{"7":{"index":2,"title":"Панда","fullurl":"https://b","thumbnail":{"source":"https://b.jpg"}},"5":{"index":1,"title":"Малая панда","fullurl":"https://a","thumbnail":{"source":"https://a.jpg"}},"9":{"index":3,"title":"Без картинки","fullurl":"https://c"}}}});
        assert_eq!(from_wikipedia(&w).iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["Малая панда", "Панда"]);
        let o = json!({"results":[{"title":"Red Panda","foreign_landing_url":"https://x","thumbnail":"https://x/t"},{"title":"red panda","foreign_landing_url":"https://y","thumbnail":"https://y/t"},{"title":"broken"}]});
        assert_eq!(from_openverse(&o).len(), 1);
        assert!(from_wikipedia(&json!({})).is_empty() && from_openverse(&json!({"detail":"limit"})).is_empty());
        assert_eq!(google("малая панда&x"), "https://www.google.com/search?udm=2&q=%D0%BC%D0%B0%D0%BB%D0%B0%D1%8F+%D0%BF%D0%B0%D0%BD%D0%B4%D0%B0%26x");
    }

    #[test]
    #[ignore]
    fn pictures_live() {
        let t = std::time::Instant::now();
        let p = find("Red panda", "Красная панда");
        println!("{} pictures in {:.1} s: {:?}", p.len(), t.elapsed().as_secs_f32(), p.iter().map(|p| (&p.title, p.w, p.h)).collect::<Vec<_>>());
        assert!(p.len() >= 3);
    }
}
