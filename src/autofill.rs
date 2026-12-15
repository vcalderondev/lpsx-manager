//! Bulk autocomplete: only certain matches fill empty fields and missing covers.
//! Everything else is left for the user to review one game at a time.

use crate::{
    images::ArtKind,
    library::{Game, Library, Metadata, System},
    ops,
    services::{self, SearchResult},
};
use std::collections::BTreeSet;

#[derive(Clone, Debug)]
pub struct Outcome {
    pub title: String,
    pub filled: Vec<String>,
    pub note: String,
    pub needs_review: bool,
}

fn normalize(text: &str) -> String {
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

/// A result certain enough to apply without asking: the serial matched, or the title
/// matches exactly and does not identify two different games.
pub fn certain_match<'a>(results: &'a [SearchResult], game: &Game) -> Option<&'a SearchResult> {
    if results.is_empty() {
        return None;
    }
    if let Some(result) = results.iter().find(|result| result.score >= 1.9) {
        return Some(result);
    }
    let target = normalize(&game.metadata.title);
    let same = results
        .iter()
        .filter(|result| {
            (result.source == "catalog" && result.score == 1.0)
                || ((result.source == "catalog" || result.source == "libretro")
                    && result.score >= 1.0
                    && normalize(&result.title) == target)
        })
        .collect::<Vec<_>>();
    if same.is_empty() {
        return None;
    }
    let titles = same
        .iter()
        .map(|result| {
            format!(
                "{}|{}",
                normalize(&result.title),
                result.developer.as_deref().unwrap_or("")
            )
        })
        .collect::<BTreeSet<_>>();
    (titles.len() == 1).then(|| same[0])
}

/// What a game is still missing, matching the browser manager's gap list.
pub fn gaps(game: &Game) -> Vec<&'static str> {
    let mut out = Vec::new();
    if game.cover.is_none() {
        out.push("cover");
    }
    if game.has_ini
        && (game.metadata.year.trim().is_empty()
            || game.metadata.publisher.trim().is_empty()
            || game.metadata.description.trim().is_empty())
    {
        out.push("info");
    }
    if game.logo.is_none() {
        out.push("logo");
    }
    if game.background.is_none() {
        out.push("background");
    }
    if game.missing_content {
        out.push("disc");
    }
    out
}

/// Copy the empty metadata fields from a result; existing information is never replaced.
pub fn fill_empty(meta: &mut Metadata, result: &SearchResult) -> Vec<String> {
    let mut filled = Vec::new();
    let mut take = |name: &str, target: &mut String, value: Option<&str>| {
        if target.trim().is_empty()
            && let Some(value) = value.map(str::trim).filter(|value| !value.is_empty())
        {
            *target = value.to_owned();
            filled.push(name.to_owned());
        }
    };
    take(
        "publisher",
        &mut meta.publisher,
        result.publisher.as_deref(),
    );
    take(
        "developer",
        &mut meta.developer,
        result.developer.as_deref(),
    );
    take(
        "year",
        &mut meta.year,
        result
            .year
            .as_deref()
            .map(str::trim)
            .filter(|year| year.len() == 4 && year.bytes().all(|byte| byte.is_ascii_digit())),
    );
    take(
        "players",
        &mut meta.players,
        result
            .players
            .as_deref()
            .map(str::trim)
            .filter(|players| matches!(*players, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8")),
    );
    take("genre", &mut meta.genre, result.genre.as_deref());
    take(
        "description",
        &mut meta.description,
        result.description.as_deref(),
    );
    filled
}

fn scrape_system(id: &str) -> String {
    let id = id.strip_prefix("roms-").unwrap_or(id);
    if matches!(id, "eris" | "ps1" | "playstation" | "psxstock") {
        "psx".into()
    } else {
        id.to_owned()
    }
}

fn run_game(library: &Library, system: &System, game: &Game) -> Option<Outcome> {
    let needs_info = game.metadata.year.trim().is_empty()
        || game.metadata.publisher.trim().is_empty()
        || game.metadata.description.trim().is_empty();
    let needs_cover = game.cover.is_none();
    if !needs_info && !needs_cover {
        return None;
    }
    let query = if game.metadata.title.trim().is_empty() {
        game.serial.clone()
    } else {
        game.metadata.title.clone()
    };
    let system_id = scrape_system(&system.id);
    let results = match services::search(&system_id, &query, &game.serial) {
        Ok(results) => results,
        Err(error) => {
            return Some(Outcome {
                title: game.metadata.title.clone(),
                filled: Vec::new(),
                note: format!("Search failed: {error}"),
                needs_review: false,
            });
        }
    };
    let Some(result) = certain_match(&results.results, game) else {
        return Some(Outcome {
            title: game.metadata.title.clone(),
            filled: Vec::new(),
            note: "No certain match: review it one game at a time.".into(),
            needs_review: true,
        });
    };
    let mut notes = Vec::new();
    let mut filled = Vec::new();
    let mut metadata = game.metadata.clone();
    let fields = fill_empty(&mut metadata, result);
    if metadata != game.metadata {
        match library.save_metadata(game, &metadata) {
            Ok(()) => {
                filled.extend(fields);
                notes.push("information saved".to_owned());
            }
            Err(error) => notes.push(format!("metadata not saved: {error}")),
        }
    }
    if needs_cover && let Some(url) = result.cover_url(&system_id) {
        let art = services::fetch_art(&url)
            .map_err(|error| error.to_string())
            .and_then(|bytes| ops::set_art(library, system, game, ArtKind::Cover, &bytes));
        match art {
            Ok(_) => {
                filled.push("cover".into());
                notes.push("cover saved".into());
            }
            Err(error) => notes.push(format!("cover not saved: {error}")),
        }
    }
    Some(Outcome {
        title: game.metadata.title.clone(),
        filled,
        note: if notes.is_empty() {
            "Matched, but there was nothing empty to fill.".into()
        } else {
            notes.join("; ")
        },
        needs_review: false,
    })
}

/// Run the bulk operation over every game that is missing information or a cover.
pub fn autocomplete(library: &Library) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    for system in &library.systems {
        for game in &system.games {
            if let Some(outcome) = run_game(library, system, game) {
                outcomes.push(outcome);
            }
        }
    }
    outcomes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Layout;

    fn result(json: &str) -> SearchResult {
        serde_json::from_str(json).unwrap()
    }

    fn game(title: &str) -> Game {
        Game {
            key: "psx:1".into(),
            system: "psx".into(),
            metadata: Metadata {
                title: title.into(),
                ..Metadata::default()
            },
            cover: None,
            cover_target: None,
            background: None,
            media_art: None,
            logo: None,
            dir: "games/1".into(),
            ini: "games/1/Game.ini".into(),
            has_ini: true,
            description: "games/1/description.txt".into(),
            content: Vec::new(),
            discs: Vec::new(),
            folder: Some("1".into()),
            stem: None,
            exec: None,
            serial: String::new(),
            missing_content: false,
            native: false,
            layout: Layout::PlayStation,
        }
    }

    #[test]
    fn gap_list_reports_art_information_and_content() {
        let mut game = game("Bloody Roar II");
        assert_eq!(gaps(&game), vec!["cover", "info", "logo", "background"]);
        game.cover = Some("cover.png".into());
        game.has_ini = false;
        game.missing_content = true;
        assert_eq!(gaps(&game), vec!["logo", "background", "disc"]);
    }

    #[test]
    fn matches_serial_and_exact_titles_and_fills_only_empty_fields() {
        let by_serial = result(
            r#"{"id":"1","source":"catalog","title":"Other","score":1.95,"publisher":"Studio"}"#,
        );
        let target = game("Game");
        assert!(certain_match(&[by_serial], &target).is_some());

        let exact = result(
            r#"{"id":"2","source":"catalog","title":"Game","score":1.0,"publisher":"Studio","year":"2001"}"#,
        );
        let mut metadata = Metadata {
            title: "Game".into(),
            publisher: "Existing".into(),
            ..Metadata::default()
        };
        let filled = fill_empty(&mut metadata, &exact);
        assert_eq!(metadata.publisher, "Existing");
        assert_eq!(metadata.year, "2001");
        assert!(filled.contains(&"year".to_owned()));
        assert!(!filled.contains(&"publisher".to_owned()));
    }
}
