//! Blocking clients for the public LPSX services. Call from a worker, never the UI thread.
use reqwest::blocking::{Client, Response};
use serde::{Deserialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    io::Read,
    sync::OnceLock,
    time::Duration,
};
use url::Url;

pub type ServiceError = Box<dyn Error + Send + Sync>;
type Result<T> = std::result::Result<T, ServiceError>;

const SITE: &str = "https://lpsx.dev";
const MEDIA: &str = "https://media.lpsx.dev";
const MIB: usize = 1024 * 1024;
const CHUNK_SIZE: usize = 3 * MIB;

fn client() -> Result<&'static Client> {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    let client = Client::builder()
        .user_agent(concat!("LPSX-Manager/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    Ok(CLIENT.get_or_init(|| client))
}

fn body(response: Response, limit: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    response
        .error_for_status()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err("The service response exceeded its size limit.".into());
    }
    Ok(bytes)
}

fn json<T: DeserializeOwned>(url: Url, limit: usize) -> Result<T> {
    let response = client()?.get(url).send()?;
    Ok(serde_json::from_slice(&body(response, limit)?)?)
}

fn service_url(endpoint: &str, query: &[(&str, &str)]) -> Url {
    let mut url = Url::parse(SITE).expect("LPSX service origin is a valid URL");
    url.set_path(endpoint);
    url.query_pairs_mut().extend_pairs(query.iter().copied());
    url
}

#[derive(Clone, Debug, Deserialize)]
struct CatalogArt {
    system: String,
    id: String,
    media: CatalogMedia,
}

#[derive(Clone, Debug, Default, Deserialize)]
struct CatalogMedia {
    #[serde(default)]
    cover: bool,
    #[serde(default)]
    logo: bool,
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    art: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SearchResult {
    pub id: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub name: String,
    pub title: String,
    pub serial: Option<String>,
    pub publisher: Option<String>,
    pub developer: Option<String>,
    pub year: Option<String>,
    pub players: Option<String>,
    pub genre: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub score: f64,
    #[serde(default)]
    pub boxart: Option<String>,
    #[serde(default, rename = "titleScreen")]
    pub title_screen: Option<String>,
    #[serde(default)]
    pub snap: Option<String>,
    #[serde(default)]
    pub logo: Option<String>,
    catalog: Option<CatalogArt>,
}

impl SearchResult {
    pub fn cover_url(&self, system: &str) -> Option<Url> {
        if let Some(catalog) = &self.catalog {
            return catalog
                .media
                .cover
                .then(|| media_url(&[&catalog.system, &catalog.id, "cover.webp"]));
        }
        let boxart = self.boxart.as_deref()?;
        match self.source.as_str() {
            "thegamesdb" => Some(service_url(
                "/services/thumb",
                &[("src", "tgdb"), ("path", boxart), ("size", "original")],
            )),
            "libretro" => Some(service_url(
                "/services/thumb",
                &[("system", system), ("kind", "boxart"), ("name", boxart)],
            )),
            _ => None,
        }
    }

    pub fn logo_url(&self, system: &str) -> Option<Url> {
        if let Some(catalog) = &self.catalog {
            if catalog.media.logo {
                return Some(media_url(&[&catalog.system, &catalog.id, "logo.webp"]));
            }
        }
        if self.source == "libretro" {
            return self.logo.as_deref().map(|name| {
                service_url(
                    "/services/thumb",
                    &[("system", system), ("kind", "logo"), ("name", name)],
                )
            });
        }
        None
    }

    pub fn background_urls(&self, _system: &str) -> Vec<(String, Url)> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if catalog.media.background.is_some() {
            out.push((
                "Title screen".to_owned(),
                media_url(&[&catalog.system, &catalog.id, "background.jpg"]),
            ));
        }
        if catalog.media.art {
            out.push((
                "Official art".to_owned(),
                media_url(&[&catalog.system, &catalog.id, "art.jpg"]),
            ));
        }
        out
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct SearchResults {
    pub results: Vec<SearchResult>,
    #[serde(default, rename = "errors")]
    pub warnings: Vec<String>,
}

#[derive(Deserialize)]
struct CatalogIndex {
    games: Vec<CatalogGame>,
}

#[derive(Deserialize)]
struct CatalogGame {
    #[serde(flatten)]
    result: SearchResult,
    #[serde(default)]
    alt: Vec<String>,
    #[serde(default)]
    releases: Vec<CatalogRelease>,
    #[serde(default)]
    media: CatalogMedia,
}

#[derive(Deserialize)]
struct CatalogRelease {
    name: String,
    serials: Vec<String>,
}

fn media_url(path: &[&str]) -> Url {
    let mut url = Url::parse(MEDIA).expect("LPSX media origin is a valid URL");
    url.path_segments_mut()
        .expect("LPSX media URL can hold paths")
        .pop_if_empty()
        .extend(path);
    url
}

fn normalized_title(text: &str) -> String {
    let mut normalized = String::new();
    let mut annotation = false;
    for ch in text.chars().flat_map(char::to_lowercase) {
        match ch {
            '(' | '[' => annotation = true,
            ')' | ']' => annotation = false,
            _ if annotation => {}
            '&' => normalized.push_str(" and "),
            '\'' | '’' => {}
            _ if ch.is_alphanumeric() => normalized.push(ch),
            _ => normalized.push(' '),
        }
    }
    normalized
        .split_whitespace()
        .filter(|word| !matches!(*word, "the" | "a" | "an" | "disneys"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn comparison_serial(text: &str) -> String {
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|ch| ch.to_ascii_uppercase())
        .collect()
}

fn title_score(query: &str, candidate: &str) -> f64 {
    let candidate = normalized_title(candidate);
    if query.is_empty() || candidate.is_empty() {
        return 0.0;
    }
    if query == candidate {
        return 1.0;
    }
    let terms = query.split_whitespace().collect::<BTreeSet<_>>();
    let other = candidate.split_whitespace().collect::<BTreeSet<_>>();
    let shared = terms.intersection(&other).count() as f64;
    let score =
        0.55 * shared / terms.len() as f64 + 0.45 * shared / terms.union(&other).count() as f64;
    if query.starts_with(&candidate) || candidate.starts_with(query) {
        return score.max(0.8).min(0.99);
    }
    score.min(0.99)
}

fn search_catalog(system: &str, query: &str, serial: &str) -> Result<Vec<SearchResult>> {
    let system = if system == "psxstock" { "psx" } else { system };
    let catalog: CatalogIndex = json(media_url(&[system, "index.json"]), 32 * MIB)?;
    let query = normalized_title(query);
    let serial = comparison_serial(serial);
    let mut matches = catalog
        .games
        .into_iter()
        .filter_map(|game| {
            let mut result = game.result;
            let exact_release = game.releases.iter().find(|release| {
                !serial.is_empty()
                    && release
                        .serials
                        .iter()
                        .any(|s| comparison_serial(s) == serial)
            });
            let mut score = title_score(&query, &result.title);
            for title in &game.alt {
                score = score.max(title_score(&query, title));
            }
            if exact_release.is_some() {
                score = 2.0;
            } else if score < 0.45 {
                return None;
            }
            if let Some(release) = exact_release.or_else(|| game.releases.first()) {
                result.name = release.name.clone();
                result.serial = release.serials.first().cloned();
            } else {
                result.name = result.title.clone();
            }
            result.score = score;
            result.source = "catalog".into();
            result.catalog = Some(CatalogArt {
                system: system.into(),
                id: result.id.clone(),
                media: game.media,
            });
            result.id = format!("catalog:{}", result.id);
            Some(result)
        })
        .collect::<Vec<_>>();
    matches.sort_by(|a, b| b.score.total_cmp(&a.score));
    matches.truncate(6);
    Ok(matches)
}

pub fn search(system: &str, query: &str, serial: &str) -> Result<SearchResults> {
    if query.trim().is_empty() && serial.trim().is_empty() {
        return Err("Enter a game title or serial number.".into());
    }
    let url = service_url(
        "/services/scrape",
        &[
            ("system", system),
            ("q", query.trim()),
            ("serial", serial.trim()),
        ],
    );
    let (remote, catalog) = std::thread::scope(|scope| {
        let catalog = scope.spawn(|| search_catalog(system, query, serial).unwrap_or_default());
        let remote = json::<SearchResults>(url, 2 * MIB);
        (remote, catalog.join().unwrap_or_default())
    });
    let mut remote = match remote {
        Ok(remote) => remote,
        Err(error) if catalog.is_empty() => return Err(error),
        Err(error) => SearchResults {
            results: Vec::new(),
            warnings: vec![error.to_string()],
        },
    };
    remote.results.retain(|result| {
        result.source != "libretro" || !catalog.iter().any(|entry| {
            normalized_title(&entry.title) == normalized_title(&result.title) ||
                matches!((&entry.serial, &result.serial), (Some(a), Some(b)) if comparison_serial(a) == comparison_serial(b))
        })
    });
    remote.results.splice(0..0, catalog);
    remote.results.sort_by(|a, b| b.score.total_cmp(&a.score));
    Ok(remote)
}

pub fn fetch_art(url: &Url) -> Result<Vec<u8>> {
    if url.scheme() != "https"
        || !matches!(url.host_str(), Some("lpsx.dev" | "media.lpsx.dev"))
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err("The artwork URL is outside the LPSX service origins.".into());
    }
    let response = client()?.get(url.clone()).send()?.error_for_status()?;
    if !response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("image/"))
    {
        return Err("The server did not return an image.".into());
    }
    body(response, 16 * MIB)
}

#[derive(Clone, Debug, Deserialize)]
pub struct ReleaseAsset {
    pub id: String,
    pub name: String,
    pub size: u64,
    pub tag: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub tag: String,
    pub version: String,
    pub name: String,
    pub html_url: String,
    pub asset: Option<ReleaseAsset>,
    pub sha256: Option<String>,
    pub manifest: Option<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseResponse {
    release: Option<Release>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct SceneIndex {
    #[serde(default)]
    pub scenes: Vec<Scene>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Scene {
    pub id: String,
    #[serde(default)]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub games: Vec<SceneGame>,
    #[serde(default)]
    pub music: bool,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub files: Vec<SceneFile>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SceneGame {
    pub system: String,
    pub title: String,
    #[serde(default)]
    pub serials: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SceneFile {
    pub path: String,
    pub size: u64,
    pub sha256: String,
}

pub fn scenes() -> Result<SceneIndex> {
    json(service_url("/services/scenes", &[]), 8 * MIB)
}

pub fn scene_file(scene: &str, path: &str) -> Result<Vec<u8>> {
    let url = service_url("/services/scenes", &[("scene", scene), ("file", path)]);
    body(client()?.get(url).send()?, MIB)
}

pub fn latest_release() -> Result<Option<Release>> {
    let response: ReleaseResponse = json(
        service_url("/services/releases", &[("home", "lpsx")]),
        2 * MIB,
    )?;
    Ok(response.release)
}

#[derive(Debug, PartialEq, Eq)]
pub struct ManifestFile {
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Default)]
pub struct ReleaseManifest {
    pub title: String,
    pub directories: BTreeSet<String>,
    pub files: BTreeMap<String, ManifestFile>,
}

pub(crate) fn manifest_path(path: &str) -> Result<String> {
    let path = path.trim_end_matches('/');
    if path.is_empty()
        || path.contains(['\\', ':', '\0'])
        || path
            .split('/')
            .any(|part| part.is_empty() || matches!(part, "." | ".."))
    {
        return Err("The release manifest contains an unsafe path.".into());
    }
    Ok(if path == "lumen" {
        "lpsx".into()
    } else if let Some(relative) = path.strip_prefix("lumen/") {
        format!("lpsx/{relative}")
    } else {
        path.into()
    })
}

fn is_sha256(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(crate) fn parse_manifest(text: &str) -> Result<ReleaseManifest> {
    let mut manifest = ReleaseManifest::default();
    for line in text.lines() {
        if let Some(title) = line.strip_prefix('#') {
            if manifest.title.is_empty() {
                manifest.title = title.trim().into();
            }
        } else if let Some(path) = line.strip_prefix("d ") {
            manifest.directories.insert(manifest_path(path)?);
        } else if let Some(file) = line.strip_prefix("f ") {
            let mut parts = file.splitn(3, ' ');
            let sha256 = parts
                .next()
                .filter(|part| is_sha256(part))
                .ok_or("Invalid manifest digest.")?;
            let size = parts.next().ok_or("Missing manifest file size.")?.parse()?;
            let path = manifest_path(parts.next().ok_or("Missing manifest file path.")?)?;
            let entry = ManifestFile {
                sha256: sha256.to_ascii_lowercase(),
                size,
            };
            if manifest.files.insert(path, entry).is_some() {
                return Err("The release manifest lists a file twice.".into());
            }
        } else if !line.is_empty() {
            return Err("Unsupported release manifest entry.".into());
        }
    }
    if manifest.files.is_empty() {
        return Err("The release manifest contains no files.".into());
    }
    Ok(manifest)
}

pub fn fetch_manifest(release: &Release) -> Result<Option<ReleaseManifest>> {
    let Some(asset) = &release.manifest else {
        return Ok(None);
    };
    let digest = asset
        .sha256
        .as_deref()
        .filter(|digest| is_sha256(digest))
        .ok_or("The release did not publish a manifest checksum.")?;
    let size = usize::try_from(asset.size)?;
    if size == 0 || size > 16 * MIB {
        return Err("The release manifest exceeds the supported size limit.".into());
    }
    let mut data = Vec::with_capacity(size);
    let tag = asset.tag.as_deref().unwrap_or(&release.tag);
    for start in (0..size).step_by(CHUNK_SIZE) {
        let end = (start + CHUNK_SIZE).min(size) - 1;
        let url = service_url(
            "/services/download",
            &[
                ("asset", &asset.id),
                ("tag", tag),
                ("name", &asset.name),
                ("start", &start.to_string()),
                ("end", &end.to_string()),
            ],
        );
        let expected = end - start + 1;
        let chunk = body(client()?.get(url).send()?, expected)?;
        if chunk.len() != expected {
            return Err("The release manifest download was incomplete.".into());
        }
        data.extend(chunk);
    }
    if !format!("{:x}", Sha256::digest(&data)).eq_ignore_ascii_case(digest) {
        return Err("The release manifest checksum did not match.".into());
    }
    parse_manifest(std::str::from_utf8(&data)?).map(Some)
}

/// Download a whole release asset through the public range endpoint.
pub fn download_asset(
    asset: &ReleaseAsset,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<Vec<u8>> {
    let size = usize::try_from(asset.size)?;
    if size == 0 {
        return Err("The release asset is empty.".into());
    }
    let mut data = Vec::with_capacity(size);
    let mut start = 0;
    while start < size {
        let end = (start + CHUNK_SIZE).min(size) - 1;
        let mut url = service_url(
            "/services/download",
            &[
                ("asset", &asset.id),
                ("start", &start.to_string()),
                ("end", &end.to_string()),
            ],
        );
        if let Some(tag) = asset.tag.as_deref() {
            url.query_pairs_mut()
                .append_pair("tag", tag)
                .append_pair("name", &asset.name);
        }
        let expected = end - start + 1;
        let chunk = body(client()?.get(url).send()?, expected)?;
        if chunk.len() != expected {
            return Err("The release download was incomplete.".into());
        }
        data.extend(chunk);
        on_progress(data.len() as u64, asset.size);
        start += expected;
    }
    Ok(data)
}

pub fn format_manifest(manifest: &ReleaseManifest) -> String {
    let mut lines = vec![format!(
        "# {}",
        if manifest.title.is_empty() {
            "LPSX manifest 1"
        } else {
            &manifest.title
        }
    )];
    lines.extend(manifest.directories.iter().map(|dir| format!("d {dir}")));
    lines.extend(
        manifest
            .files
            .iter()
            .map(|(path, file)| format!("f {} {} {path}", file.sha256, file.size)),
    );
    lines.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_legacy_manifest_paths_and_refuses_escapes_or_conflicts() {
        let digest = "a".repeat(64);
        let manifest = parse_manifest(&format!(
            "# LPSX manifest 1\nd lumen/\nf {digest} 17 lumen/test file\n"
        ))
        .unwrap();
        assert!(manifest.directories.contains("lpsx"));
        assert_eq!(manifest.files["lpsx/test file"].size, 17);
        assert!(parse_manifest(&format!("f {digest} 1 lpsx/../outside")).is_err());
        assert!(parse_manifest(&format!("f {digest} 1 lumen/a\nf {digest} 1 lpsx/a")).is_err());
    }

    #[test]
    fn routes_art_to_the_correct_origin_and_encodes_the_path() {
        let libretro: SearchResult = serde_json::from_str(r#"{"source":"libretro","id":"1","name":"Test","title":"Test","boxart":"Test & Other"}"#).unwrap();
        let url = libretro.cover_url("psx").unwrap();
        assert_eq!(url.host_str(), Some("lpsx.dev"));
        assert_eq!(
            url.query_pairs().find(|(k, _)| k == "name").unwrap().1,
            "Test & Other"
        );
        assert!(fetch_art(&Url::parse("https://example.org/image.png").unwrap()).is_err());
    }

    #[test]
    fn exposes_catalog_logo_and_background_candidates() {
        let catalog: SearchResult = serde_json::from_str(
            r#"{"source":"catalog","id":"catalog:1","name":"Test","title":"Test","catalog":{"system":"psx","id":"game","media":{"cover":true,"logo":true,"background":"frame","art":true}}}"#,
        )
        .unwrap();
        assert!(catalog.logo_url("psx").is_some());
        assert_eq!(catalog.background_urls("psx").len(), 2);
    }
}
