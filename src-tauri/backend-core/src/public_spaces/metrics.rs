//! Metrics of a wiki's readers, for its Owner: unique readers, where they
//! read from, with what device, how many times they came back and how much
//! of the wiki they read. The Owner finds a reader by their tag (the start
//! of their id) or by the note the Owner gave them.
//!
//! A reader is the random id their browser keeps in `localStorage` the first
//! time they open the wiki; the server never sees who they are. Where they
//! read from comes from their browser's time zone, not from their address:
//! nothing is asked to a third party. A time zone names a country and, in
//! Argentina, a group of provinces; it is as precise as the reader's device.
//! The device comes from the browser's `User-Agent` (`devices.rs`).
//!
//! A visit starts when a reader opens a page after `VISIT_GAP_MS` without
//! reading any. The Owner, who reads the wiki from the computer that runs
//! Notia, is not counted (the server drops those requests).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::devices::{device_of, Device};

/// A reader who reads nothing for this long starts a new visit.
pub const VISIT_GAP_MS: i64 = 30 * 60 * 1000;
/// Readers kept; past it, the one who read longest ago gives its place
/// (one with a note, only when every reader has one).
pub const MAX_VISITORS: usize = 5_000;
/// Pages kept per reader.
pub const MAX_PAGES_PER_VISITOR: usize = 2_000;
/// Readers a view lists, the last to read first.
pub const MAX_LISTED_READERS: usize = 200;
/// Characters of a reader's note.
pub const MAX_NOTE_CHARS: usize = 500;
/// Characters of the id the Owner sees: the reader's tag.
pub const TAG_CHARS: usize = 8;
const MIN_ID_CHARS: usize = 16;
const MAX_ID_CHARS: usize = 64;
const MAX_TIME_ZONE_CHARS: usize = 64;
const MAX_USER_AGENT_CHARS: usize = 512;
const UNKNOWN: &str = "Sin datos";

/// IANA time zone → ISO 3166-1 country, with the older names browsers
/// still give (`America/Buenos_Aires`).
const TIME_ZONE_COUNTRIES: &str = include_str!("../defaults/time_zone_countries.tsv");

/// The provinces each time zone of Argentina covers (IANA `zone.tab`).
const ARGENTINE_REGIONS: &[(&str, &str)] = &[
    ("Buenos_Aires", "Buenos Aires o CABA"),
    ("Cordoba", "Córdoba, Santa Fe, Entre Ríos, Corrientes, Misiones, Chaco, Formosa o Santiago del Estero"),
    ("Salta", "Salta, La Pampa, Neuquén o Río Negro"),
    ("Jujuy", "Jujuy"),
    ("Tucuman", "Tucumán"),
    ("Catamarca", "Catamarca o Chubut"),
    ("La_Rioja", "La Rioja"),
    ("San_Juan", "San Juan"),
    ("Mendoza", "Mendoza"),
    ("San_Luis", "San Luis"),
    ("Rio_Gallegos", "Santa Cruz"),
    ("Ushuaia", "Tierra del Fuego"),
];

/// Where a reader reads from, as their time zone tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// ISO 3166-1 alpha-2.
    pub country: &'static str,
    /// The provinces the zone covers, where the zone tells them.
    pub region: Option<&'static str>,
}

fn countries() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        TIME_ZONE_COUNTRIES
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('\t'))
            .collect()
    })
}

/// The place of an IANA time zone (`America/Argentina/Cordoba`); `None`
/// for one that names no country (`UTC`, `Etc/GMT+3`) or is unknown.
pub fn place_of_time_zone(time_zone: &str) -> Option<Place> {
    let country = *countries().get(time_zone.trim())?;
    let city = time_zone.trim().rsplit('/').next().unwrap_or_default();
    let region = (country == "AR").then(|| ARGENTINE_REGIONS.iter().find(|(zone, _)| *zone == city).map(|(_, region)| *region)).flatten();
    Some(Place { country, region })
}

/// Whether `id` can be a reader's id: what the site writes is random hex.
pub fn is_visitor_id(id: &str) -> bool {
    (MIN_ID_CHARS..=MAX_ID_CHARS).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Visitor {
    /// Milliseconds since the epoch.
    first_seen: i64,
    last_seen: i64,
    visits: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    time_zone: Option<String>,
    /// The last device the reader read with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    device: Option<Device>,
    /// What the Owner wrote of the reader.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    /// The pages read, by path in lower case.
    #[serde(default)]
    pages: BTreeSet<String>,
}

/// What a wiki keeps of its readers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceMetrics {
    #[serde(default)]
    visitors: BTreeMap<String, Visitor>,
}

/// A reader opened a page.
#[derive(Debug, Clone, Copy)]
pub struct Reading<'a> {
    pub visitor: &'a str,
    /// The browser's IANA time zone.
    pub time_zone: Option<&'a str>,
    /// The browser's `User-Agent`.
    pub user_agent: Option<&'a str>,
    /// Whether the screen is touch.
    pub touch: bool,
    /// The page's note, when the site shows it.
    pub page: Option<&'a str>,
    /// Milliseconds since the epoch.
    pub at: i64,
}

/// Readers and visits of one row of a count.
#[derive(Default)]
struct Tally {
    visitors: usize,
    visits: u64,
}

/// Counts by a label, most readers first and the unknown last.
fn tallies<K: Ord + Clone>(rows: BTreeMap<K, Tally>, unknown: impl Fn(&K) -> bool) -> Vec<(K, Tally)> {
    let mut rows: Vec<(K, Tally)> = rows.into_iter().collect();
    rows.sort_by(|(left_key, left), (right_key, right)| {
        unknown(left_key).cmp(&unknown(right_key)).then(right.visitors.cmp(&left.visitors)).then(right.visits.cmp(&left.visits)).then(left_key.cmp(right_key))
    });
    rows
}

fn count<K: Ord>(rows: &mut BTreeMap<K, Tally>, key: K, visits: u32) {
    let tally = rows.entry(key).or_default();
    tally.visitors += 1;
    tally.visits += u64::from(visits);
}

fn labelled(rows: BTreeMap<String, Tally>) -> Vec<Value> {
    tallies(rows, |label| label == UNKNOWN).into_iter().map(|(label, tally)| json!({ "label": label, "visitors": tally.visitors, "visits": tally.visits })).collect()
}

impl SpaceMetrics {
    /// Counts `reading`. An id the site does not write is refused.
    pub fn record(&mut self, reading: Reading<'_>) -> Result<(), &'static str> {
        if !is_visitor_id(reading.visitor) {
            return Err("El lector no es válido.");
        }
        if !self.visitors.contains_key(reading.visitor) && self.visitors.len() >= MAX_VISITORS {
            let oldest = self.visitors.iter().min_by_key(|(_, visitor)| (visitor.note.is_some(), visitor.last_seen)).map(|(id, _)| id.clone());
            if let Some(oldest) = oldest {
                self.visitors.remove(&oldest);
            }
        }
        let visitor = self.visitors.entry(reading.visitor.to_string()).or_insert_with(|| Visitor { first_seen: reading.at, last_seen: reading.at, ..Visitor::default() });
        if visitor.visits == 0 || reading.at - visitor.last_seen >= VISIT_GAP_MS {
            visitor.visits = visitor.visits.saturating_add(1);
        }
        visitor.last_seen = visitor.last_seen.max(reading.at);
        // The latest zone and device win: a reader who travels or changes
        // device shows how they read now.
        if let Some(zone) = reading.time_zone.map(str::trim).filter(|zone| !zone.is_empty() && zone.len() <= MAX_TIME_ZONE_CHARS) {
            visitor.time_zone = Some(zone.to_string());
        }
        if let Some(user_agent) = reading.user_agent.filter(|agent| !agent.trim().is_empty() && agent.len() <= MAX_USER_AGENT_CHARS) {
            visitor.device = Some(device_of(user_agent, reading.touch));
        }
        if let Some(page) = reading.page {
            if visitor.pages.len() < MAX_PAGES_PER_VISITOR {
                visitor.pages.insert(page.to_lowercase());
            }
        }
        Ok(())
    }

    /// Writes the Owner's note of the reader `id`; an empty note removes it.
    pub fn set_note(&mut self, id: &str, note: &str) -> Result<(), &'static str> {
        let visitor = self.visitors.get_mut(id).ok_or("Ese lector ya no está en las métricas.")?;
        let note = note.trim();
        if note.chars().count() > MAX_NOTE_CHARS {
            return Err("La nota es demasiado larga (500 caracteres como máximo).");
        }
        visitor.note = (!note.is_empty()).then(|| note.to_string());
        Ok(())
    }

    /// What the Owner reads, over the pages `published` now (a page no
    /// longer published does not count as read). The totals count every
    /// reader; `readers` lists those whose tag or note holds `query`.
    pub fn view(&self, published: &[String], query: &str) -> Value {
        let published: HashSet<String> = published.iter().map(|path| path.to_lowercase()).collect();
        let coverage = |visitor: &Visitor| -> (usize, u32) {
            let read = visitor.pages.iter().filter(|page| published.contains(*page)).count();
            let percent = if published.is_empty() { 0 } else { ((read * 100) as f64 / published.len() as f64).round() as u32 };
            (read, percent)
        };
        let query = query.trim().to_lowercase();
        let matches = |id: &str, visitor: &Visitor| {
            query.is_empty() || id.to_lowercase().starts_with(&query) || visitor.note.as_deref().is_some_and(|note| note.to_lowercase().contains(&query))
        };

        let mut places: BTreeMap<(Option<&str>, Option<&str>), Tally> = BTreeMap::new();
        let (mut kinds, mut systems, mut browsers) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        let mut total_percent = 0_u64;
        let mut readers: Vec<(&String, &Visitor)> = Vec::new();
        for (id, visitor) in &self.visitors {
            let place = visitor.time_zone.as_deref().and_then(place_of_time_zone);
            count(&mut places, (place.map(|place| place.country), place.and_then(|place| place.region)), visitor.visits);
            let device = visitor.device.clone().unwrap_or_default();
            count(&mut kinds, device.kind.map_or(UNKNOWN, |kind| kind.label()).to_string(), visitor.visits);
            count(&mut systems, device.system.unwrap_or_else(|| UNKNOWN.into()), visitor.visits);
            count(&mut browsers, device.browser.unwrap_or_else(|| UNKNOWN.into()), visitor.visits);
            total_percent += u64::from(coverage(visitor).1);
            if matches(id, visitor) {
                readers.push((id, visitor));
            }
        }
        readers.sort_by(|(left_id, left), (right_id, right)| right.last_seen.cmp(&left.last_seen).then_with(|| left_id.cmp(right_id)));
        let matching = readers.len();
        let listed: Vec<Value> = readers
            .into_iter()
            .take(MAX_LISTED_READERS)
            .map(|(id, visitor)| {
                let place = visitor.time_zone.as_deref().and_then(place_of_time_zone);
                let device = visitor.device.clone().unwrap_or_default();
                let (read, percent) = coverage(visitor);
                json!({
                    "id": id,
                    "tag": id.chars().take(TAG_CHARS).collect::<String>(),
                    "note": visitor.note,
                    "country": place.map(|place| place.country),
                    "region": place.and_then(|place| place.region),
                    "device": device.kind.map(|kind| kind.label()),
                    "system": device.system,
                    "browser": device.browser,
                    "visits": visitor.visits,
                    "firstSeen": visitor.first_seen,
                    "lastSeen": visitor.last_seen,
                    "pagesRead": read,
                    "coverage": percent,
                })
            })
            .collect();
        let readers_count = self.visitors.len();
        json!({
            "visitors": readers_count,
            "visits": self.visitors.values().map(|visitor| u64::from(visitor.visits)).sum::<u64>(),
            "pageCount": published.len(),
            "averageCoverage": if readers_count == 0 { 0 } else { (total_percent as f64 / readers_count as f64).round() as u64 },
            "places": tallies(places, |key| key.0.is_none())
                .into_iter()
                .map(|((country, region), tally)| json!({ "country": country, "region": region, "visitors": tally.visitors, "visits": tally.visits }))
                .collect::<Vec<_>>(),
            "devices": { "kinds": labelled(kinds), "systems": labelled(systems), "browsers": labelled(browsers) },
            "readers": listed,
            "matching": matching,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANA: &str = "a1b2c3d4e5f60718293a4b5c";
    const LUIS: &str = "ffeeddccbbaa009988776655";
    const MINUTE: i64 = 60 * 1000;
    const ANDROID: &str = "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36";

    fn reading<'a>(visitor: &'a str, zone: &'a str, page: Option<&'a str>, at: i64) -> Reading<'a> {
        Reading { visitor, time_zone: Some(zone), user_agent: None, touch: false, page, at }
    }

    fn read(metrics: &mut SpaceMetrics, visitor: &str, zone: &str, page: Option<&str>, at: i64) {
        metrics.record(reading(visitor, zone, page, at)).expect("recorded");
    }

    #[test]
    fn a_time_zone_tells_the_country_and_the_argentine_provinces() {
        assert_eq!(place_of_time_zone("America/Argentina/Cordoba").map(|place| place.country), Some("AR"));
        assert_eq!(place_of_time_zone("America/Argentina/Mendoza").and_then(|place| place.region), Some("Mendoza"));
        // Chrome still says the older name.
        assert_eq!(place_of_time_zone("America/Buenos_Aires"), Some(Place { country: "AR", region: Some("Buenos Aires o CABA") }));
        assert_eq!(place_of_time_zone("Europe/Madrid"), Some(Place { country: "ES", region: None }));
        assert_eq!(place_of_time_zone("Asia/Calcutta").map(|place| place.country), Some("IN"));
        assert_eq!(place_of_time_zone("UTC"), None);
        assert_eq!(place_of_time_zone("Marte/Olympus"), None);
    }

    #[test]
    fn a_reader_who_comes_back_later_counts_another_visit() {
        let mut metrics = SpaceMetrics::default();
        read(&mut metrics, ANA, "America/Argentina/Buenos_Aires", Some("Wiki/Uno.md"), 0);
        read(&mut metrics, ANA, "America/Argentina/Buenos_Aires", Some("Wiki/dos.md"), 10 * MINUTE);
        read(&mut metrics, ANA, "America/Argentina/Buenos_Aires", Some("wiki/uno.md"), 50 * MINUTE);
        read(&mut metrics, LUIS, "Europe/Madrid", Some("Wiki/uno.md"), 5 * MINUTE);
        let view = metrics.view(&["Wiki/uno.md".into(), "Wiki/dos.md".into(), "Wiki/tres.md".into(), "Wiki/cuatro.md".into()], "");
        assert_eq!(view["visitors"], 2);
        assert_eq!(view["visits"], 3);
        assert_eq!(view["pageCount"], 4);
        // Ana read 2 of 4 pages; Luis 1 of 4.
        assert_eq!(view["readers"][0]["id"], ANA);
        assert_eq!(view["readers"][0]["tag"], "a1b2c3d4");
        assert_eq!(view["readers"][0]["visits"], 2);
        assert_eq!(view["readers"][0]["pagesRead"], 2);
        assert_eq!(view["readers"][0]["coverage"], 50);
        assert_eq!(view["readers"][1]["coverage"], 25);
        assert_eq!(view["averageCoverage"], 38);
        assert_eq!(view["places"][0], json!({ "country": "AR", "region": "Buenos Aires o CABA", "visitors": 1, "visits": 2 }));
        assert_eq!(view["places"][1]["country"], "ES");
    }

    #[test]
    fn the_devices_are_counted_by_kind_system_and_browser() {
        let mut metrics = SpaceMetrics::default();
        metrics.record(Reading { user_agent: Some(ANDROID), touch: true, ..reading(ANA, "UTC", None, 0) }).expect("recorded");
        metrics.record(Reading { user_agent: Some(ANDROID), touch: true, ..reading(LUIS, "UTC", None, 0) }).expect("recorded");
        metrics.record(reading("0123456789abcdef0123", "UTC", None, 0)).expect("recorded");
        let view = metrics.view(&[], "");
        assert_eq!(view["devices"]["kinds"], json!([{ "label": "Teléfono", "visitors": 2, "visits": 2 }, { "label": "Sin datos", "visitors": 1, "visits": 1 }]));
        assert_eq!(view["devices"]["systems"][0]["label"], "Android");
        assert_eq!(view["devices"]["browsers"][0]["label"], "Chrome");
        let ana = view["readers"].as_array().expect("readers").iter().find(|reader| reader["id"] == ANA).cloned().expect("Ana");
        assert_eq!((ana["device"].clone(), ana["system"].clone(), ana["browser"].clone()), (json!("Teléfono"), json!("Android"), json!("Chrome")));
    }

    #[test]
    fn the_owner_finds_a_reader_by_tag_or_by_note() {
        let mut metrics = SpaceMetrics::default();
        read(&mut metrics, ANA, "UTC", None, 0);
        read(&mut metrics, LUIS, "UTC", None, MINUTE);
        metrics.set_note(ANA, "  Ana, del curso de C  ").expect("note");
        let listed = |query: &str| {
            let view = metrics.view(&[], query);
            assert_eq!(view["visitors"], 2, "the totals count everyone");
            view["readers"].as_array().expect("readers").iter().map(|reader| reader["tag"].as_str().unwrap_or_default().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(listed(""), ["ffeeddcc", "a1b2c3d4"]);
        assert_eq!(listed("A1B2"), ["a1b2c3d4"]);
        assert_eq!(listed("curso"), ["a1b2c3d4"]);
        assert!(listed("zzz").is_empty());
        assert_eq!(metrics.view(&[], "")["readers"][1]["note"], "Ana, del curso de C");
        // An empty note removes it; a long one or an unknown reader is refused.
        metrics.set_note(ANA, " ").expect("removed");
        assert_eq!(metrics.view(&[], "")["readers"][1]["note"], Value::Null);
        assert!(metrics.set_note(ANA, &"x".repeat(MAX_NOTE_CHARS + 1)).is_err());
        assert!(metrics.set_note("0123456789abcdef0123", "nota").is_err());
    }

    #[test]
    fn a_page_no_longer_published_is_not_counted_as_read() {
        let mut metrics = SpaceMetrics::default();
        read(&mut metrics, ANA, "UTC", Some("Wiki/borrada.md"), 0);
        read(&mut metrics, ANA, "UTC", None, MINUTE);
        let view = metrics.view(&["Wiki/uno.md".into()], "");
        assert_eq!(view["readers"][0]["pagesRead"], 0);
        assert_eq!(view["readers"][0]["visits"], 1);
        // A zone without a country is an unknown place.
        assert_eq!(view["places"][0], json!({ "country": null, "region": null, "visitors": 1, "visits": 1 }));
        assert_eq!(SpaceMetrics::default().view(&[], "")["averageCoverage"], 0);
    }

    #[test]
    fn only_the_ids_the_site_writes_count() {
        let mut metrics = SpaceMetrics::default();
        for id in ["", "corto", "con espacios 1234567890", "../../../../etc/passwd00", &"x".repeat(65)] {
            assert!(metrics.record(reading(id, "UTC", None, 0)).is_err(), "{id}");
        }
        assert_eq!(metrics.view(&[], "")["visitors"], 0);
    }

    #[test]
    fn past_the_limit_the_reader_who_read_longest_ago_gives_its_place_unless_noted() {
        let mut metrics = SpaceMetrics::default();
        for index in 0..MAX_VISITORS {
            read(&mut metrics, &format!("{index:024}"), "UTC", None, index as i64 + 1);
        }
        metrics.set_note(&format!("{:024}", 0), "Profesora").expect("note");
        read(&mut metrics, ANA, "UTC", None, MAX_VISITORS as i64 + 10);
        assert_eq!(metrics.visitors.len(), MAX_VISITORS);
        assert!(metrics.visitors.contains_key(&format!("{:024}", 0)), "the noted reader stays");
        assert!(!metrics.visitors.contains_key(&format!("{:024}", 1)));
        assert!(metrics.visitors.contains_key(ANA));
        // The list stops at its limit; `matching` says how many there are.
        let view = metrics.view(&[], "");
        assert_eq!(view["readers"].as_array().map(Vec::len), Some(MAX_LISTED_READERS));
        assert_eq!(view["matching"], MAX_VISITORS);
    }
}
