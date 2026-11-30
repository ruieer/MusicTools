//! Метаданные: MusicBrainz → Spotify → Deezer → Bandcamp → Last.fm → YouTube.
//!
//! Приоритет по полям тот же, что в Python-версии: первый источник, который дал
//! значение, побеждает; остальные только дополняют пустые поля. Кроме готового
//! сводного `Meta` отдаются отдельные кандидаты — для ручного выбора.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ureq::Agent;

pub const TITLE_MIN: f64 = 0.80;
pub const ARTIST_MIN: f64 = 0.75;
const USER_AGENT: &str = "MusicTools/0.2 (https://github.com/ruieer/MusicTools)";
const HTML_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
    (KHTML, like Gecko) Chrome/124.0 Safari/537.36";
const CACHE_FILE: &str = "meta_cache.json";
const CACHE_VERSION: u64 = 1;
const CACHE_TTL_SECONDS: u64 = 30 * 24 * 60 * 60;
const MAX_CACHE_ENTRIES: usize = 5_000;
const MAX_CACHE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_CACHED_CANDIDATES: usize = 3;

static CACHE_WRITE_LOCK: Mutex<()> = Mutex::new(());
static CACHE_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Ключи API; пустая строка — источник без ключей не опрашивается.
#[derive(Default, Clone)]
pub struct Keys {
    pub spotify_id: String,
    pub spotify_secret: String,
    pub lastfm: String,
}

/// Один найденный вариант от конкретного источника (для ручного выбора).
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub source: &'static str,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub cover_url: Option<String>,
}

impl Candidate {
    pub fn to_meta(&self) -> Meta {
        Meta {
            title: Some(self.title.clone()),
            artist: Some(self.artist.clone()),
            album: self.album.clone(),
            year: self.year.clone(),
            genre: self.genre.clone(),
            cover_url: self.cover_url.clone(),
            sources: Vec::new(),
        }
    }

    /// Строка для списка в интерфейсе.
    pub fn line(&self) -> String {
        let album = self
            .album
            .as_deref()
            .map(|album| format!(" — {album}"))
            .unwrap_or_default();
        let year = self
            .year
            .as_deref()
            .map(|year| format!(" ({year})"))
            .unwrap_or_default();
        format!(
            "[{}] {} — {}{album}{year}",
            self.source, self.artist, self.title
        )
    }

    fn score(&self) -> u8 {
        u8::from(self.year.is_some()) * 4
            + u8::from(self.album.is_some()) * 2
            + u8::from(self.cover_url.is_some())
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Meta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub cover_url: Option<String>,
    /// Какие источники что-то дали, в порядке приоритета.
    pub sources: Vec<&'static str>,
}

impl Meta {
    /// Дополняет пустые поля; приоритет — у того, что уже заполнено.
    pub fn fill_from(&mut self, source: &'static str, other: Meta) {
        let mut used = false;
        macro_rules! take {
            ($field:ident) => {
                if self.$field.is_none() {
                    if let Some(value) = other.$field {
                        if !value.trim().is_empty() {
                            self.$field = Some(value);
                            used = true;
                        }
                    }
                }
            };
        }
        take!(title);
        take!(artist);
        take!(album);
        take!(year);
        take!(genre);
        take!(cover_url);
        if used {
            self.sources.push(source);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.artist.is_none() && self.album.is_none()
    }

    /// Строка для лога: что нашлось.
    pub fn summary(&self) -> String {
        let parts = [
            self.title.as_ref().map(|v| format!("название: {v}")),
            self.artist.as_ref().map(|v| format!("исполнитель: {v}")),
            self.album.as_ref().map(|v| format!("альбом: {v}")),
            self.year.as_ref().map(|v| format!("год: {v}")),
            self.genre.as_ref().map(|v| format!("жанр: {v}")),
            self.cover_url.as_ref().map(|_| "обложка: есть".to_string()),
        ];
        parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

/// Кэш хранит только публичные метаданные. Ключи API, токены и URL запросов
/// (например, URL Last.fm с api_key) сюда не попадают.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct CachedCandidate {
    title: String,
    artist: String,
    album: Option<String>,
    year: Option<String>,
    genre: Option<String>,
    cover_url: Option<String>,
}

impl From<&Candidate> for CachedCandidate {
    fn from(candidate: &Candidate) -> Self {
        Self {
            title: candidate.title.clone(),
            artist: candidate.artist.clone(),
            album: candidate.album.clone(),
            year: candidate.year.clone(),
            genre: candidate.genre.clone(),
            cover_url: candidate.cover_url.clone(),
        }
    }
}

impl CachedCandidate {
    fn into_candidate(self, source: &'static str) -> Candidate {
        Candidate {
            source,
            title: self.title,
            artist: self.artist,
            album: self.album,
            year: self.year,
            genre: self.genre,
            cover_url: self.cover_url,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    saved_at: u64,
    candidates: Vec<CachedCandidate>,
}

#[derive(Debug, Serialize, Deserialize)]
struct MetaCache {
    version: u64,
    entries: BTreeMap<String, CacheEntry>,
    #[serde(skip)]
    dirty: bool,
}

impl MetaCache {
    fn new() -> Self {
        Self {
            version: CACHE_VERSION,
            entries: BTreeMap::new(),
            dirty: false,
        }
    }

    /// Повреждённый, чужой или слишком большой файл просто игнорируем.
    fn load(path: &Path) -> Self {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(_) => return Self::new(),
        };
        if file.metadata().map(|meta| meta.len()).unwrap_or(0) > MAX_CACHE_BYTES {
            return Self::new();
        }
        let mut text = String::new();
        if std::io::Read::take(file, MAX_CACHE_BYTES + 1)
            .read_to_string(&mut text)
            .is_err()
            || text.len() as u64 > MAX_CACHE_BYTES
        {
            return Self::new();
        }
        let mut cache: Self = match serde_json::from_str(&text) {
            Ok(cache) => cache,
            Err(_) => return Self::new(),
        };
        if cache.version != CACHE_VERSION {
            return Self::new();
        }
        cache.dirty = cache.prune(unix_timestamp());
        cache
    }

    fn prune(&mut self, now: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|_, entry| {
            entry.saved_at <= now
                && now - entry.saved_at <= CACHE_TTL_SECONDS
                && !entry.candidates.is_empty()
                && entry.candidates.len() <= MAX_CACHED_CANDIDATES
        });
        if self.entries.len() > MAX_CACHE_ENTRIES {
            let mut oldest: Vec<(u64, String)> = self
                .entries
                .iter()
                .map(|(key, entry)| (entry.saved_at, key.clone()))
                .collect();
            oldest.sort_unstable();
            for (_, key) in oldest
                .into_iter()
                .take(self.entries.len() - MAX_CACHE_ENTRIES)
            {
                self.entries.remove(&key);
            }
        }
        before != self.entries.len()
    }

    fn get(&mut self, key: &str, source: &'static str, now: u64) -> Option<Vec<Candidate>> {
        let entry = self.entries.get(key)?;
        if entry.saved_at > now || now - entry.saved_at > CACHE_TTL_SECONDS {
            self.entries.remove(key);
            self.dirty = true;
            return None;
        }
        Some(
            entry
                .candidates
                .iter()
                .cloned()
                .map(|candidate| candidate.into_candidate(source))
                .collect(),
        )
    }

    fn insert(&mut self, key: String, candidates: &[Candidate], now: u64) {
        if candidates.is_empty() {
            return;
        }
        self.entries.insert(
            key,
            CacheEntry {
                saved_at: now,
                candidates: candidates
                    .iter()
                    .take(MAX_CACHED_CANDIDATES)
                    .map(CachedCandidate::from)
                    .collect(),
            },
        );
        self.dirty = true;
        self.prune(now);
    }

    /// Merge с файлом на диске под блокировкой: параллельные потоки GUI не должны
    /// затирать результаты друг друга. Запись временного файла + rename атомарна.
    fn save(&mut self, path: &Path) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let _guard = CACHE_WRITE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = unix_timestamp();
        self.prune(now);
        let mut merged = Self::load(path);
        for (key, entry) in &self.entries {
            if merged
                .entries
                .get(key)
                .is_none_or(|existing| entry.saved_at >= existing.saved_at)
            {
                merged.entries.insert(key.clone(), entry.clone());
            }
        }
        merged.prune(now);
        let text = serde_json::to_string_pretty(&merged).map_err(|ex| ex.to_string())?;
        let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
        if let Some(parent) = parent {
            fs::create_dir_all(parent).map_err(|ex| ex.to_string())?;
        }
        let temp = path.with_file_name(format!(
            ".{}.{}.{}.tmp",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(CACHE_FILE),
            std::process::id(),
            CACHE_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| -> Result<(), String> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(|ex| ex.to_string())?;
            file.write_all(text.as_bytes())
                .map_err(|ex| ex.to_string())?;
            file.sync_all().map_err(|ex| ex.to_string())?;
            drop(file);
            fs::rename(&temp, path).map_err(|ex| ex.to_string())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        if result.is_ok() {
            self.entries = merged.entries;
            self.dirty = false;
        }
        result
    }
}

fn cache_path() -> PathBuf {
    crate::env::app_dir().join(CACHE_FILE)
}

fn cache_key(artist: &str, title: &str, source: &str) -> String {
    // normalise удаляет разделитель '|', поэтому три части не могут смешаться.
    format!(
        "{}|{}|{}",
        normalise(artist),
        normalise(title),
        normalise(source)
    )
}

fn unix_timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn save_cache(path: &Path, cache: &mut MetaCache, log: &mut dyn FnMut(String)) {
    if let Err(ex) = cache.save(path) {
        log(format!(
            "{}: {ex}",
            crate::i18n::t(
                "кэш метаданных: не удалось сохранить",
                "metadata cache: could not save"
            )
        ));
    }
}

/// Все кандидаты по всем источникам — для ручного выбора.
pub fn candidates(
    keys: &Keys,
    artist: &str,
    title: &str,
    log: &mut dyn FnMut(String),
) -> Vec<Candidate> {
    let agent = agent();
    let path = cache_path();
    let mut cache = MetaCache::load(&path);
    let mut found = Vec::new();
    for (name, result) in sources(&agent, keys, artist, title, &mut cache) {
        match result {
            Ok(list) => {
                log(format!(
                    "{name}: {} {}",
                    crate::i18n::t("вариантов", "matches"),
                    list.len()
                ));
                found.extend(list);
            }
            Err(ex) => log(format!("{name}: {ex}")),
        }
    }
    save_cache(&path, &mut cache, log);
    found
}

/// Сводные метаданные по приоритету источников.
pub fn lookup(keys: &Keys, artist: &str, title: &str, log: &mut dyn FnMut(String)) -> Meta {
    let agent = agent();
    let path = cache_path();
    let mut cache = MetaCache::load(&path);
    let mut meta = Meta::default();
    for (name, result) in sources(&agent, keys, artist, title, &mut cache) {
        match result {
            Ok(list) => match list.first() {
                Some(best) => {
                    log(format!("{name}: {}", best.to_meta().summary()));
                    meta.fill_from(name, best.to_meta());
                }
                None => log(format!(
                    "{name}: {}",
                    crate::i18n::t("нет подходящего совпадения", "no suitable match")
                )),
            },
            Err(ex) => log(format!("{name}: {ex}")),
        }
    }
    save_cache(&path, &mut cache, log);
    meta
}

type SourceResult = (&'static str, Result<Vec<Candidate>, String>);
const SOURCE_NAMES: [&str; 6] = [
    "MusicBrainz",
    "Spotify",
    "Deezer",
    "Bandcamp",
    "Last.fm",
    "YouTube",
];

fn cached_source<F>(
    cache: &mut MetaCache,
    source: &'static str,
    artist: &str,
    title: &str,
    fetch: F,
) -> SourceResult
where
    F: FnOnce() -> Result<Vec<Candidate>, String>,
{
    let key = cache_key(artist, title, source);
    let now = unix_timestamp();
    if let Some(candidates) = cache.get(&key, source, now) {
        return (source, Ok(candidates));
    }
    let result = fetch();
    if let Ok(candidates) = &result {
        cache.insert(key, candidates, unix_timestamp());
    }
    (source, result)
}

fn sources(
    agent: &Agent,
    keys: &Keys,
    artist: &str,
    title: &str,
    cache: &mut MetaCache,
) -> [SourceResult; 6] {
    [
        cached_source(cache, SOURCE_NAMES[0], artist, title, || {
            musicbrainz_candidates(agent, artist, title)
        }),
        cached_source(cache, SOURCE_NAMES[1], artist, title, || {
            spotify_candidates(agent, keys, artist, title)
        }),
        cached_source(cache, SOURCE_NAMES[2], artist, title, || {
            deezer_candidates(agent, artist, title)
        }),
        cached_source(cache, SOURCE_NAMES[3], artist, title, || {
            bandcamp_candidates(agent, artist, title)
        }),
        cached_source(cache, SOURCE_NAMES[4], artist, title, || {
            lastfm_candidates(agent, keys, artist, title)
        }),
        cached_source(cache, SOURCE_NAMES[5], artist, title, || {
            youtube_candidates(artist, title)
        }),
    ]
}

fn agent() -> Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .user_agent(USER_AGENT)
        .build()
}

/// Скачивает картинку обложки (не больше 8 МБ).
pub fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    let response = agent().get(url).call().map_err(|ex| ex.to_string())?;
    let mut data = Vec::new();
    response
        .into_reader()
        .take(8 * 1024 * 1024)
        .read_to_end(&mut data)
        .map_err(|ex| ex.to_string())?;
    if data.is_empty() {
        return Err("пустой ответ".to_string());
    }
    Ok(data)
}

fn get_json(agent: &Agent, url: &str) -> Result<Value, String> {
    let mut last_error = String::new();
    for attempt in 0..4u64 {
        match agent.get(url).call() {
            Ok(response) => {
                let text = response.into_string().map_err(|ex| ex.to_string())?;
                return serde_json::from_str(&text).map_err(|ex| format!("ответ не JSON: {ex}"));
            }
            // MusicBrainz отвечает 503 при троттлинге (1 запрос в секунду) — ждём и повторяем
            Err(ureq::Error::Status(code, _)) if code >= 500 && attempt < 3 => {
                last_error = format!("HTTP {code}");
                std::thread::sleep(Duration::from_secs(2 + attempt * 2));
            }
            Err(ex) => return Err(ex.to_string()),
        }
    }
    Err(last_error)
}

fn get_html(agent: &Agent, url: &str) -> Result<String, String> {
    let response = agent
        .get(url)
        .set("User-Agent", HTML_USER_AGENT)
        .set("Accept", "text/html,application/xhtml+xml")
        .call()
        .map_err(|ex| ex.to_string())?;
    response.into_string().map_err(|ex| ex.to_string())
}

/// Релиз записи: предпочитаем с датой, официальный и типа Album.
fn best_release(recording: &Value) -> Option<&Value> {
    let releases = recording["releases"].as_array()?;
    releases.iter().max_by_key(|release| {
        let has_date = u8::from(release["date"].as_str().is_some());
        let official = u8::from(release["status"].as_str() == Some("Official"));
        let album = u8::from(release["release-group"]["primary-type"].as_str() == Some("Album"));
        has_date * 4 + official * 2 + album
    })
}

fn musicbrainz_candidates(
    agent: &Agent,
    artist: &str,
    title: &str,
) -> Result<Vec<Candidate>, String> {
    let query = format!("recording:\"{title}\" AND artist:\"{artist}\"");
    let url = format!(
        "https://musicbrainz.org/ws/2/recording/?query={}&fmt=json&limit=5",
        encode(&query)
    );
    let json = get_json(agent, &url)?;
    let recordings = json["recordings"].as_array().ok_or("пустой ответ")?;
    let mut found: Vec<Candidate> = Vec::new();
    for recording in recordings {
        let name = recording["title"].as_str().unwrap_or_default();
        let credit = recording["artist-credit"][0]["name"]
            .as_str()
            .unwrap_or_default();
        if similarity(name, title) < TITLE_MIN || similarity(credit, artist) < ARTIST_MIN {
            continue;
        }
        let release = best_release(recording).unwrap_or(&Value::Null);
        found.push(Candidate {
            source: "MusicBrainz",
            title: name.to_string(),
            artist: credit.to_string(),
            album: release["title"].as_str().map(str::to_string),
            year: release["date"]
                .as_str()
                .map(|date| date.chars().take(4).collect::<String>()),
            genre: recording["genres"][0]["name"].as_str().map(str::to_string),
            cover_url: release["id"]
                .as_str()
                .map(|id| format!("https://coverartarchive.org/release/{id}/front-500")),
        });
    }
    if found.is_empty() {
        return Err("нет подходящего совпадения".to_string());
    }
    // лучшие варианты (с годом и альбомом) — первыми
    found.sort_by_key(|candidate| std::cmp::Reverse(candidate.score()));
    found.truncate(3);
    Ok(found)
}

fn spotify_candidates(
    agent: &Agent,
    keys: &Keys,
    artist: &str,
    title: &str,
) -> Result<Vec<Candidate>, String> {
    if keys.spotify_id.is_empty() || keys.spotify_secret.is_empty() {
        return spotify_keyless_candidates(agent, artist, title);
    }
    // Ошибочные ключи показываем как ошибку (как раньше), keyless — только когда
    // ключи отсутствуют; иначе опечатка в настройках скрылась бы за медленным поиском.
    let token = spotify_token(agent, keys)?;
    let query = format!("track:\"{title}\" artist:\"{artist}\"");
    let url = format!(
        "https://api.spotify.com/v1/search?q={}&type=track&limit=5",
        encode(&query)
    );
    let response = agent
        .get(&url)
        .set("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|ex| ex.to_string())?;
    let text = response.into_string().map_err(|ex| ex.to_string())?;
    let json: Value = serde_json::from_str(&text).map_err(|ex| ex.to_string())?;
    let items = json["tracks"]["items"].as_array().ok_or("пустой ответ")?;
    let mut found: Vec<Candidate> = Vec::new();
    for item in items {
        let name = item["name"].as_str().unwrap_or_default();
        let spotify_artist = item["artists"][0]["name"].as_str().unwrap_or_default();
        if similarity(name, title) < TITLE_MIN || similarity(spotify_artist, artist) < ARTIST_MIN {
            continue;
        }
        let album = &item["album"];
        found.push(Candidate {
            source: "Spotify",
            title: name.to_string(),
            artist: spotify_artist.to_string(),
            album: album["name"].as_str().map(str::to_string),
            year: album["release_date"]
                .as_str()
                .map(|date| date.chars().take(4).collect::<String>()),
            genre: None, // жанры в поиске треков Spotify не отдаёт
            cover_url: album["images"][0]["url"].as_str().map(str::to_string),
        });
    }
    if found.is_empty() {
        return Err("нет подходящего совпадения".to_string());
    }
    found.truncate(3);
    Ok(found)
}

/// Аналог Python spotify_lookup_keyless: DuckDuckGo находит публичную страницу
/// трека, а album/year/cover читаются из её Open Graph meta-тегов. Без новых crates.
fn spotify_keyless_candidates(
    agent: &Agent,
    artist: &str,
    title: &str,
) -> Result<Vec<Candidate>, String> {
    let query = format!("site:open.spotify.com/track {artist} {title}")
        .trim()
        .to_string();
    let response = agent
        .post("https://html.duckduckgo.com/html/")
        .set("User-Agent", HTML_USER_AGENT)
        .set("Accept", "text/html")
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string(&format!("q={}", encode(&query)))
        .map_err(|ex| ex.to_string())?;
    let search_page = response.into_string().map_err(|ex| ex.to_string())?;
    let ids = spotify_track_ids(&search_page);
    if ids.is_empty() {
        return Err("Spotify без ключей: ссылки не найдены".to_string());
    }

    let mut best: Option<(f64, String)> = None;
    for id in ids.into_iter().take(4) {
        let url = format!("https://open.spotify.com/track/{id}");
        let page = match get_html(agent, &url) {
            Ok(page) => page,
            Err(_) => continue,
        };
        if let Some((score, page)) = spotify_keyless_match(&page, artist, title)
            && best
                .as_ref()
                .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, page));
        }
    }
    let (_, page) = best.ok_or("Spotify без ключей: нет подходящего совпадения")?;
    let mut candidate = spotify_keyless_candidate(&page, artist, title)?;
    let album_url = open_graph(&page, "music:album");
    if (album_url.starts_with("https://") || album_url.starts_with("http://"))
        && let Ok(album_page) = get_html(agent, &album_url)
    {
        let album = open_graph(&album_page, "og:title");
        if !album.is_empty() {
            candidate.album = Some(album);
        }
    }
    Ok(vec![candidate])
}

fn spotify_keyless_match(page: &str, artist: &str, title: &str) -> Option<(f64, String)> {
    let candidate_title = open_graph(page, "og:title");
    if candidate_title.is_empty() {
        return None;
    }
    let description = open_graph(page, "og:description");
    let candidate_artist = description.split('·').next().unwrap_or_default().trim();
    let score = metadata_match(artist, title, &candidate_title, candidate_artist)?;
    Some((score, page.to_string()))
}

fn spotify_keyless_candidate(page: &str, artist: &str, title: &str) -> Result<Candidate, String> {
    let candidate_title = open_graph(page, "og:title");
    let description = open_graph(page, "og:description");
    let candidate_artist = description.split('·').next().unwrap_or_default().trim();
    metadata_match(artist, title, &candidate_title, candidate_artist)
        .ok_or("Spotify без ключей: нет подходящего совпадения")?;
    let year = leading_year(&open_graph(page, "music:release_date"))
        .or_else(|| description.split('·').next_back().and_then(trailing_year));
    let cover_url = open_graph(page, "og:image");
    Ok(Candidate {
        source: "Spotify",
        title: candidate_title,
        artist: candidate_artist.to_string(),
        album: None,
        year,
        genre: None,
        cover_url: (!cover_url.is_empty()).then_some(cover_url),
    })
}

/// Извлекает ID из обычных и percent-encoded ссылок DuckDuckGo, включая intl-xx.
fn spotify_track_ids(page: &str) -> Vec<String> {
    const HOST: &str = "open.spotify.com";
    let mut found = Vec::new();
    let mut offset = 0;
    while let Some(relative) = find_ascii_case_insensitive(&page[offset..], HOST) {
        let mut cursor = offset + relative + HOST.len();
        offset = cursor;
        let Some(after_host) = url_separator(page, cursor) else {
            continue;
        };
        cursor = after_host;
        if page[cursor..]
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("intl-"))
        {
            cursor += 5;
            while page
                .as_bytes()
                .get(cursor)
                .is_some_and(u8::is_ascii_alphanumeric)
            {
                cursor += 1;
            }
            let Some(after_locale) = url_separator(page, cursor) else {
                continue;
            };
            cursor = after_locale;
        }
        if !page[cursor..]
            .get(..5)
            .is_some_and(|part| part.eq_ignore_ascii_case("track"))
        {
            continue;
        }
        cursor += 5;
        let Some(after_track) = url_separator(page, cursor) else {
            continue;
        };
        cursor = after_track;
        let start = cursor;
        while page
            .as_bytes()
            .get(cursor)
            .is_some_and(u8::is_ascii_alphanumeric)
        {
            cursor += 1;
        }
        if cursor - start != 22 {
            continue;
        }
        let id = page[start..cursor].to_string();
        if !found.contains(&id) {
            found.push(id);
        }
    }
    found
}

fn url_separator(page: &str, cursor: usize) -> Option<usize> {
    if page.as_bytes().get(cursor) == Some(&b'/') {
        return Some(cursor + 1);
    }
    if page
        .get(cursor..cursor + 3)
        .is_some_and(|separator| separator.eq_ignore_ascii_case("%2f"))
    {
        return Some(cursor + 3);
    }
    None
}

fn spotify_token(agent: &Agent, keys: &Keys) -> Result<String, String> {
    let basic = base64_encode(format!("{}:{}", keys.spotify_id, keys.spotify_secret).as_bytes());
    let response = agent
        .post("https://accounts.spotify.com/api/token")
        .set("Authorization", &format!("Basic {basic}"))
        .set("Content-Type", "application/x-www-form-urlencoded")
        .send_string("grant_type=client_credentials")
        .map_err(|ex| ex.to_string())?;
    let text = response.into_string().map_err(|ex| ex.to_string())?;
    let json: Value = serde_json::from_str(&text).map_err(|ex| ex.to_string())?;
    json["access_token"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "в ответе нет access_token".to_string())
}

fn youtube_candidates(artist: &str, title: &str) -> Result<Vec<Candidate>, String> {
    let Some(exe) = crate::env::which("yt-dlp") else {
        return Err("yt-dlp не найден".to_string());
    };
    let query = format!("ytsearch1:{artist} {title}");
    let output = crate::env::command(exe)
        .args([
            "--dump-single-json",
            "--skip-download",
            "--no-playlist",
            "--no-warnings",
            &query,
        ])
        .output()
        .map_err(|ex| ex.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "yt-dlp: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let json: Value =
        serde_json::from_slice(&output.stdout).map_err(|ex| format!("yt-dlp JSON: {ex}"))?;
    let found_title = json["title"].as_str().ok_or("нет названия")?;
    let found_artist = json["artist"]
        .as_str()
        .or_else(|| json["uploader"].as_str())
        .unwrap_or_default();
    if similarity(found_title, title) < TITLE_MIN || similarity(found_artist, artist) < ARTIST_MIN {
        return Err("нет подходящего совпадения".to_string());
    }
    let year = json["release_year"]
        .as_u64()
        .map(|year| year.to_string())
        .or_else(|| json["upload_date"].as_str().and_then(leading_year));
    Ok(vec![Candidate {
        source: "YouTube",
        title: found_title.to_string(),
        artist: found_artist.to_string(),
        album: json["album"].as_str().map(str::to_string),
        year,
        genre: None,
        cover_url: json["thumbnail"].as_str().map(str::to_string),
    }])
}

fn deezer_candidates(agent: &Agent, artist: &str, title: &str) -> Result<Vec<Candidate>, String> {
    // Deezer не понимает поля artist:/track: — только обычный текстовый запрос
    let query = format!("{artist} {title}");
    let url = format!("https://api.deezer.com/search?q={}", encode(&query));
    let json = get_json(agent, &url)?;
    let items = json["data"].as_array().ok_or("пустой ответ")?;
    let mut found: Vec<Candidate> = Vec::new();
    for item in items {
        let name = item["title"].as_str().unwrap_or_default();
        let deezer_artist = item["artist"]["name"].as_str().unwrap_or_default();
        if similarity(name, title) < TITLE_MIN || similarity(deezer_artist, artist) < ARTIST_MIN {
            continue;
        }
        let album = &item["album"];
        found.push(Candidate {
            source: "Deezer",
            title: name.to_string(),
            artist: deezer_artist.to_string(),
            album: album["title"].as_str().map(str::to_string),
            year: None,
            genre: None,
            cover_url: album["cover_xl"]
                .as_str()
                .or_else(|| album["cover_big"].as_str())
                .map(str::to_string),
        });
    }
    if found.is_empty() {
        return Err("нет подходящего совпадения".to_string());
    }
    found.truncate(3);
    Ok(found)
}

fn bandcamp_candidates(agent: &Agent, artist: &str, title: &str) -> Result<Vec<Candidate>, String> {
    let query = format!("{artist} {title}").trim().to_string();
    let url = format!(
        "https://bandcamp.com/search?q={}&item_type=t",
        encode(&query)
    );
    let page = get_html(agent, &url)?;
    let link = best_bandcamp_link(&page, artist, title)
        .map(|(_, link)| link)
        .ok_or("Bandcamp: нет подходящего совпадения")?;
    let track_page = get_html(agent, &link.url)?;
    Ok(vec![bandcamp_candidate_from_json(&link, &track_page)?])
}

fn best_bandcamp_link(page: &str, artist: &str, title: &str) -> Option<(f64, BandcampLink)> {
    let mut best: Option<(f64, BandcampLink)> = None;
    for link in bandcamp_search_links(page) {
        let Some(score) = metadata_match(artist, title, &link.title, &link.artist) else {
            continue;
        };
        if best
            .as_ref()
            .is_none_or(|(best_score, _)| score > *best_score)
        {
            best = Some((score, link));
        }
    }
    best
}

fn bandcamp_candidate_from_json(link: &BandcampLink, page: &str) -> Result<Candidate, String> {
    let json = bandcamp_track_json(page)?;
    let album = json["inAlbum"]["name"]
        .as_str()
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let year = json["datePublished"].as_str().and_then(first_year);
    let genre = bandcamp_json_genre(&json);
    let image = match &json["image"] {
        Value::String(url) => Some(url.clone()),
        Value::Array(images) => images.first().and_then(Value::as_str).map(str::to_string),
        _ => None,
    }
    .filter(|url| !url.is_empty());
    Ok(Candidate {
        source: "Bandcamp",
        // Python проверяет совпадение по поисковой выдаче, а JSON-LD использует
        // только для дополнения метаданных.
        title: link.title.clone(),
        artist: link.artist.clone(),
        album,
        year,
        genre,
        cover_url: image,
    })
}

#[derive(Debug, Clone)]
struct BandcampLink {
    url: String,
    title: String,
    artist: String,
}

/// Порт разбора bandcamp.com/search из Python: первые пять searchresult,
/// heading > a и subhead с "by ...".
fn bandcamp_search_links(page: &str) -> Vec<BandcampLink> {
    let mut links = Vec::new();
    let mut cursor = 0;
    let mut blocks = 0;
    while blocks < 5 {
        let Some((start, opening_end)) = find_opening_tag(page, "li", cursor) else {
            break;
        };
        let opening = &page[start..opening_end];
        if !has_class(opening, "searchresult") {
            cursor = opening_end;
            continue;
        }
        blocks += 1;
        let Some((_, closing_end)) = find_closing_tag(page, "li", opening_end) else {
            break;
        };
        let block = &page[start..closing_end];
        cursor = closing_end;
        if let Some(link) = parse_bandcamp_search_result(block) {
            links.push(link);
        }
    }
    links
}

fn parse_bandcamp_search_result(block: &str) -> Option<BandcampLink> {
    let heading = find_class_element(block, "div", "heading")?;
    let (anchor_start, anchor_opening_end) = find_opening_tag(heading, "a", 0)?;
    let (_, anchor_end) = find_closing_tag(heading, "a", anchor_opening_end)?;
    let anchor_opening = &heading[anchor_start..anchor_opening_end];
    let url = html_unescape(attribute(anchor_opening, "href")?)
        .split('?')
        .next()
        .unwrap_or_default()
        .split('#')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    let title = strip_tags(&heading[anchor_opening_end..anchor_end]);
    if title.is_empty() {
        return None;
    }
    let subhead = find_class_element(block, "div", "subhead")
        .map(|element| strip_tags(element_inner(element, "div").unwrap_or_default()))
        .unwrap_or_default();
    let artist = bandcamp_subhead_artist(&subhead);
    Some(BandcampLink { url, title, artist })
}

fn bandcamp_subhead_artist(subhead: &str) -> String {
    for (offset, _) in subhead.match_indices("by") {
        let before = subhead[..offset].chars().next_back();
        let after = &subhead[offset + 2..];
        if before.is_some_and(|ch| ch.is_alphanumeric() || ch == '_') {
            continue;
        }
        if after.chars().next().is_some_and(char::is_whitespace) {
            let artist = after.trim();
            if !artist.is_empty() {
                return artist.to_string();
            }
        }
    }
    subhead.trim().to_string()
}

fn bandcamp_track_json(page: &str) -> Result<Value, String> {
    let mut cursor = 0;
    while let Some((start, opening_end)) = find_opening_tag(page, "script", cursor) {
        cursor = opening_end;
        let opening = &page[start..opening_end];
        if !attribute(opening, "type")
            .is_some_and(|kind| kind.eq_ignore_ascii_case("application/ld+json"))
        {
            continue;
        }
        let Some((closing_start, closing_end)) = find_closing_tag(page, "script", opening_end)
        else {
            break;
        };
        cursor = closing_end;
        let text = page[opening_end..closing_start].trim();
        if let Ok(json) = serde_json::from_str::<Value>(text) {
            match &json {
                Value::Object(_) => {
                    if let Some(track) = json["@graph"]
                        .as_array()
                        .and_then(|values| bandcamp_track_from_list(values))
                    {
                        return Ok(track);
                    }
                    return Ok(json);
                }
                Value::Array(values) => {
                    if let Some(track) = bandcamp_track_from_list(values) {
                        return Ok(track);
                    }
                }
                _ => {}
            }
        }
    }
    Err("Bandcamp: нет JSON-LD трека".to_string())
}

fn bandcamp_track_from_list(values: &[Value]) -> Option<Value> {
    values
        .iter()
        .find(|value| {
            value["@type"]
                .as_str()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("MusicRecording"))
        })
        .or_else(|| {
            values.iter().find(|value| {
                value["inAlbum"].is_object()
                    || value["byArtist"].is_object()
                    || value["datePublished"].is_string()
            })
        })
        .cloned()
}

fn bandcamp_json_genre(json: &Value) -> Option<String> {
    match &json["keywords"] {
        Value::String(keywords) => keywords
            .split(',')
            .map(str::trim)
            .find(|keyword| !keyword.is_empty())
            .map(str::to_string),
        Value::Array(keywords) => keywords
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .find(|keyword| !keyword.is_empty())
            .map(str::to_string),
        _ => None,
    }
}

fn lastfm_candidates(
    agent: &Agent,
    keys: &Keys,
    artist: &str,
    title: &str,
) -> Result<Vec<Candidate>, String> {
    if keys.lastfm.is_empty() {
        return Err("ключ не задан".to_string());
    }
    let url = format!(
        "https://ws.audioscrobbler.com/2.0/?method=track.getInfo&api_key={}&artist={}&track={}&format=json",
        encode(&keys.lastfm),
        encode(artist),
        encode(title)
    );
    let json = get_json(agent, &url)?;
    let track = &json["track"];
    let name = track["name"].as_str().ok_or("нет трека")?;
    let lastfm_artist = track["artist"]["name"].as_str().unwrap_or_default();
    if similarity(name, title) < TITLE_MIN || similarity(lastfm_artist, artist) < ARTIST_MIN {
        return Err("нет подходящего совпадения".to_string());
    }
    let images = track["album"]["image"].as_array();
    let cover_url = images
        .and_then(|list| {
            list.iter()
                .find(|image| image["size"].as_str() == Some("extralarge"))
                .or_else(|| list.last())
        })
        .and_then(|image| image["#text"].as_str())
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    Ok(vec![Candidate {
        source: "Last.fm",
        title: name.to_string(),
        artist: lastfm_artist.to_string(),
        album: track["album"]["title"].as_str().map(str::to_string),
        year: None,
        genre: track["toptags"]["tag"][0]["name"]
            .as_str()
            .map(str::to_string),
        cover_url,
    }])
}

/// Проверка из Python _match_ok: token-sort для названия и ratio/partial ratio
/// для исполнителя. Возвращает общий вес 0.6 * title + 0.4 * artist.
fn metadata_match(query_artist: &str, query_title: &str, title: &str, artist: &str) -> Option<f64> {
    let title_score = token_sort_similarity(query_title, title);
    let artist_score = if normalise(query_artist).is_empty() {
        1.0
    } else {
        let ratio = similarity(query_artist, artist);
        if normalise(query_artist).chars().count() >= 4 {
            ratio.max(partial_similarity(query_artist, artist))
        } else {
            ratio
        }
    };
    if title_score < TITLE_MIN || artist_score < ARTIST_MIN {
        return None;
    }
    Some(0.6 * title_score + 0.4 * artist_score)
}

fn token_sort_similarity(a: &str, b: &str) -> f64 {
    fn sorted(text: &str) -> String {
        let normalised = normalise(text);
        let mut words: Vec<&str> = normalised.split_whitespace().collect();
        words.sort_unstable();
        words.join(" ")
    }
    similarity(&sorted(a), &sorted(b))
}

/// Упрощённый partial_ratio: лучшее совпадение короткой строки с окном длинной.
fn partial_similarity(a: &str, b: &str) -> f64 {
    let left: Vec<char> = normalise(a).chars().collect();
    let right: Vec<char> = normalise(b).chars().collect();
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let (short, long) = if left.len() <= right.len() {
        (&left, &right)
    } else {
        (&right, &left)
    };
    if short.len() == long.len() {
        let left: String = short.iter().collect();
        let right: String = long.iter().collect();
        return similarity(&left, &right);
    }
    let mut best: f64 = 0.0;
    let needle: String = short.iter().collect();
    for start in 0..=long.len() - short.len() {
        let window: String = long[start..start + short.len()].iter().collect();
        best = best.max(similarity(&needle, &window));
    }
    best
}

fn first_year(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(3))
        .find(|&start| bytes[start..start + 4].iter().all(u8::is_ascii_digit))
        .map(|start| text[start..start + 4].to_string())
}

fn leading_year(text: &str) -> Option<String> {
    text.get(..4)
        .filter(|year| year.bytes().all(|byte| byte.is_ascii_digit()))
        .map(str::to_string)
}

fn trailing_year(text: &str) -> Option<String> {
    let text = text.trim();
    if text.len() < 4 {
        return None;
    }
    text.get(text.len() - 4..).and_then(leading_year)
}

fn open_graph(page: &str, property: &str) -> String {
    let mut cursor = 0;
    while let Some((start, end)) = find_opening_tag(page, "meta", cursor) {
        cursor = end;
        let opening = &page[start..end];
        let matches = ["property", "name"].iter().any(|attribute_name| {
            attribute(opening, attribute_name)
                .is_some_and(|value| value.eq_ignore_ascii_case(property))
        });
        if matches && let Some(content) = attribute(opening, "content") {
            return html_unescape(content).trim().to_string();
        }
    }
    String::new()
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack
        .as_bytes()
        .windows(needle.len())
        .position(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
}

fn tag_end(page: &str, start: usize) -> Option<usize> {
    let bytes = page.as_bytes();
    let mut quote = None;
    for (offset, byte) in bytes.iter().copied().enumerate().skip(start) {
        match byte {
            b'\'' | b'"' => {
                if quote == Some(byte) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(byte);
                }
            }
            b'>' if quote.is_none() => return Some(start + offset + 1),
            _ => {}
        }
    }
    None
}

fn find_opening_tag(page: &str, tag: &str, mut cursor: usize) -> Option<(usize, usize)> {
    let pattern = format!("<{tag}");
    while let Some(relative) = find_ascii_case_insensitive(&page[cursor..], &pattern) {
        let start = cursor + relative;
        let name_end = start + pattern.len();
        if (matches!(
            page.as_bytes().get(name_end),
            None | Some(b'>') | Some(b'/')
        ) || page
            .as_bytes()
            .get(name_end)
            .is_some_and(u8::is_ascii_whitespace))
            && let Some(end) = tag_end(page, start)
        {
            return Some((start, end));
        }
        cursor = name_end;
    }
    None
}

fn find_closing_tag(page: &str, tag: &str, cursor: usize) -> Option<(usize, usize)> {
    let pattern = format!("</{tag}");
    let relative = find_ascii_case_insensitive(&page[cursor..], &pattern)?;
    let start = cursor + relative;
    let name_end = start + pattern.len();
    if !matches!(page.as_bytes().get(name_end), None | Some(b'>'))
        && !page
            .as_bytes()
            .get(name_end)
            .is_some_and(u8::is_ascii_whitespace)
    {
        return None;
    }
    tag_end(page, start).map(|end| (start, end))
}

fn find_class_element<'a>(page: &'a str, tag: &str, class: &str) -> Option<&'a str> {
    let mut cursor = 0;
    while let Some((start, opening_end)) = find_opening_tag(page, tag, cursor) {
        cursor = opening_end;
        if has_class(&page[start..opening_end], class) {
            let (_, end) = find_closing_tag(page, tag, opening_end)?;
            return Some(&page[start..end]);
        }
    }
    None
}

fn element_inner<'a>(element: &'a str, tag: &str) -> Option<&'a str> {
    let (_, opening_end) = find_opening_tag(element, tag, 0)?;
    let (closing_start, _) = find_closing_tag(element, tag, opening_end)?;
    Some(&element[opening_end..closing_start])
}

fn attribute<'a>(opening: &'a str, wanted: &str) -> Option<&'a str> {
    let bytes = opening.as_bytes();
    let mut cursor = 1;
    while bytes
        .get(cursor)
        .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
    {
        cursor += 1;
    }
    loop {
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'/')
        {
            cursor += 1;
        }
        if matches!(bytes.get(cursor), None | Some(b'>')) {
            return None;
        }
        let name_start = cursor;
        while bytes
            .get(cursor)
            .is_some_and(|byte| !byte.is_ascii_whitespace() && !matches!(byte, b'=' | b'>' | b'/'))
        {
            cursor += 1;
        }
        if cursor == name_start {
            cursor += 1;
            continue;
        }
        let name = &opening[name_start..cursor];
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'=') {
            continue;
        }
        cursor += 1;
        while bytes
            .get(cursor)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            cursor += 1;
        }
        let value = match bytes.get(cursor).copied() {
            Some(quote @ (b'\'' | b'"')) => {
                cursor += 1;
                let start = cursor;
                while bytes.get(cursor).is_some_and(|byte| *byte != quote) {
                    cursor += 1;
                }
                let value = opening.get(start..cursor)?;
                cursor += 1;
                value
            }
            Some(_) => {
                let start = cursor;
                while bytes
                    .get(cursor)
                    .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                {
                    cursor += 1;
                }
                &opening[start..cursor]
            }
            None => return None,
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(value);
        }
    }
}

fn has_class(opening: &str, class: &str) -> bool {
    attribute(opening, "class")
        .is_some_and(|classes| classes.split_whitespace().any(|value| value == class))
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        out.push(' ');
        let Some(relative_end) = rest[start..].find('>') else {
            rest = "";
            break;
        };
        rest = &rest[start + relative_end + 1..];
    }
    out.push_str(rest);
    html_unescape(&out).trim().to_string()
}

fn html_unescape(text: &str) -> String {
    fn named(name: &str) -> Option<char> {
        match name {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "nbsp" => Some('\u{a0}'),
            "ndash" => Some('–'),
            "mdash" => Some('—'),
            "hellip" => Some('…'),
            "laquo" => Some('«'),
            "raquo" => Some('»'),
            "lsquo" => Some('‘'),
            "rsquo" => Some('’'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            "copy" => Some('©'),
            "reg" => Some('®'),
            "trade" => Some('™'),
            _ => None,
        }
    }

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while let Some(relative) = text[cursor..].find('&') {
        let start = cursor + relative;
        out.push_str(&text[cursor..start]);
        let tail = &text[start + 1..];
        let end = tail
            .char_indices()
            .take_while(|(offset, ch)| *offset < 32 && *ch != ';')
            .last()
            .map(|(offset, ch)| offset + ch.len_utf8());
        let Some(end) = end.filter(|&end| tail.as_bytes().get(end) == Some(&b';')) else {
            out.push('&');
            cursor = start + 1;
            continue;
        };
        let entity = &tail[..end];
        let decoded = if let Some(number) = entity.strip_prefix("#x") {
            u32::from_str_radix(number, 16)
                .ok()
                .and_then(char::from_u32)
        } else if let Some(number) = entity.strip_prefix('#') {
            number.parse::<u32>().ok().and_then(char::from_u32)
        } else {
            named(entity)
        };
        if let Some(ch) = decoded {
            out.push(ch);
            cursor = start + 1 + end + 1;
        } else {
            out.push('&');
            cursor = start + 1;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// Нормализованное расстояние Левенштейна в духе rapidfuzz: 1.0 — совпало полностью.
pub fn similarity(a: &str, b: &str) -> f64 {
    let left = normalise(a);
    let right = normalise(b);
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    let distance = levenshtein(&left, &right);
    let longest = left.chars().count().max(right.chars().count());
    1.0 - distance as f64 / longest as f64
}

fn normalise(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .chars()
        .filter(|ch| ch.is_alphanumeric() || *ch == '_' || ch.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn levenshtein(a: &str, b: &str) -> usize {
    let left: Vec<char> = a.chars().collect();
    let right: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0; right.len() + 1];
    for (i, lc) in left.iter().enumerate() {
        current[0] = i + 1;
        for (j, rc) in right.iter().enumerate() {
            let cost = usize::from(lc != rc);
            current[j + 1] = (prev[j] + cost).min(prev[j + 1] + 1).min(current[j] + 1);
        }
        std::mem::swap(&mut prev, &mut current);
    }
    prev[right.len()]
}

/// Процентное кодирование параметров запроса.
fn encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn base64_encode(input: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(ALPHABET[(n >> 18) as usize & 63] as char);
        out.push(ALPHABET[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_cache_round_trip_and_corruption_fallback() {
        let path = std::env::temp_dir().join(format!("mt_meta_cache_{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut cache = MetaCache::new();
        let candidate = Candidate {
            source: "Deezer",
            title: "Tender Sugar".into(),
            artist: "Akira Yamaoka".into(),
            album: Some("SILENT HILL4".into()),
            year: Some("2004".into()),
            genre: None,
            cover_url: Some("https://example.invalid/cover.jpg".into()),
        };
        cache.insert(
            cache_key("Akira Yamaoka", "Tender Sugar", "Deezer"),
            std::slice::from_ref(&candidate),
            unix_timestamp(),
        );
        cache.save(&path).unwrap();
        let mut loaded = MetaCache::load(&path);
        let found = loaded
            .get(
                &cache_key("Akira Yamaoka", "Tender Sugar", "Deezer"),
                "Deezer",
                unix_timestamp(),
            )
            .unwrap();
        assert_eq!(found, vec![candidate]);
        std::fs::write(&path, b"not json").unwrap();
        assert!(MetaCache::load(&path).entries.is_empty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn bandcamp_json_ld_and_spotify_links_are_parsed() {
        let page = r#"<script type="application/ld+json">{"@type":"MusicRecording","name":"Tender Sugar","inAlbum":{"name":"SILENT HILL4"},"datePublished":"2004-09-01","keywords":"ambient, horror","image":"https://example.invalid/cover.jpg"}</script>"#;
        let json = bandcamp_track_json(page).unwrap();
        let link = BandcampLink {
            url: "https://artist.bandcamp.com/track/tender-sugar".into(),
            title: "Tender Sugar".into(),
            artist: "Akira Yamaoka".into(),
        };
        let candidate = bandcamp_candidate_from_json(&link, page).unwrap();
        assert_eq!(candidate.album.as_deref(), Some("SILENT HILL4"));
        assert_eq!(candidate.year.as_deref(), Some("2004"));
        assert_eq!(candidate.genre.as_deref(), Some("ambient"));
        assert!(json["inAlbum"].is_object());
        let ids = spotify_track_ids(
            "https://open.spotify.com/intl-ru/track/abcdefghijklmnopqrstuv and https://open.spotify.com%2Ftrack%2Fabcdefghijklmnopqrstuv",
        );
        assert_eq!(ids, vec!["abcdefghijklmnopqrstuv"]);
    }

    #[test]
    fn similarity_ignores_case_and_punctuation() {
        assert_eq!(similarity("Tender Sugar", "tender  sugar!"), 1.0);
        assert!(similarity("Tender Sugar", "Tender Sugars") > 0.9);
        assert!(similarity("Tender Sugar", "A Real American") < 0.5);
    }

    #[test]
    fn encode_quotes_and_spaces() {
        assert_eq!(encode("a b\"c"), "a%20b%22c");
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64_encode(b"id:secret"), "aWQ6c2VjcmV0");
        assert_eq!(base64_encode(b"ab"), "YWI=");
    }

    #[test]
    fn fill_from_keeps_priority() {
        let mut meta = Meta::default();
        meta.fill_from(
            "MusicBrainz",
            Meta {
                title: Some("A".into()),
                album: None,
                ..Meta::default()
            },
        );
        meta.fill_from(
            "Deezer",
            Meta {
                title: Some("Z".into()),
                album: Some("Disk".into()),
                ..Meta::default()
            },
        );
        assert_eq!(meta.title.as_deref(), Some("A"), "первый источник важнее");
        assert_eq!(meta.album.as_deref(), Some("Disk"), "пустое поле дополнено");
        assert_eq!(meta.sources, vec!["MusicBrainz", "Deezer"]);
    }

    /// Сеть: запускать `cargo test -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn musicbrainz_finds_known_track() {
        let agent = agent();
        let list =
            musicbrainz_candidates(&agent, "Akira Yamaoka", "Tender Sugar").expect("нашлось");
        let best = list.first().expect("есть кандидат");
        assert!(best.album.is_some(), "альбом определён");
        assert!(best.year.is_some(), "год определён");
        assert!(best.cover_url.is_some(), "обложка есть");
    }

    #[test]
    #[ignore]
    fn deezer_finds_known_track() {
        let agent = agent();
        let list = deezer_candidates(&agent, "Akira Yamaoka", "Tender Sugar").expect("нашлось");
        let best = list.first().expect("есть кандидат");
        assert_eq!(best.title, "Tender Sugar");
        assert!(best.cover_url.is_some(), "обложка есть");
    }

    #[test]
    #[ignore]
    fn candidates_from_all_sources() {
        let mut lines = Vec::new();
        let found = candidates(
            &Keys::default(),
            "Akira Yamaoka",
            "Tender Sugar",
            &mut |line| lines.push(line),
        );
        assert!(
            found.len() >= 2,
            "кандидаты от нескольких источников: {lines:?}"
        );
        assert_eq!(found[0].source, "MusicBrainz", "порядок по приоритету");
    }

    #[test]
    #[ignore]
    fn spotify_reports_bad_keys() {
        let agent = agent();
        let keys = Keys {
            spotify_id: "bad".into(),
            spotify_secret: "bad".into(),
            lastfm: String::new(),
        };
        let error = spotify_candidates(&agent, &keys, "Akira Yamaoka", "Tender Sugar").unwrap_err();
        println!("Spotify ошибка: {error}");
        assert!(!error.is_empty(), "ошибка описана понятным текстом");
    }

    #[test]
    #[ignore]
    fn lastfm_requires_key() {
        let agent = agent();
        let keys = Keys::default();
        assert!(lastfm_candidates(&agent, &keys, "Akira Yamaoka", "Tender Sugar").is_err());
    }
}
