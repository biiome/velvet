//! Titles known only by an IMDb id (`series:tt…`), as most Stremio catalogs
//! list them. Velvet keys details, episodes and progress by TMDb id, so such a
//! card takes its TMDb id as soon as one is known: from the local catalog when
//! a shelf loads, and from TMDb when the title is opened or, off the request
//! path, after its shelf was served.
//!
//! All of this needs a TMDb key. Without one the cards keep their IMDb id and
//! their episodes come from Cinemeta (see [`crate::series::ShowId`]).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::StreamExt;
use tokio::sync::Semaphore;
use tokio::time::Instant;
use velvet_db::imdb::{ImdbKind, valid_imdb_id};
use velvet_proto::{MediaItem, MediaKind};

use crate::{BrainState, TmdbFetchError};

/// Longest a title may wait for TMDb to name it.
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);
/// A title TMDb does not know is not asked about again for this long.
const MISS_TTL_SECS: u64 = 24 * 3600;
/// TMDb lookups per served shelf page.
const LOOKUPS_PER_PAGE: usize = 100;
/// Background lookups that run at once, over all shelves together.
const BACKGROUND_LOOKUPS: usize = 3;
/// Pause after an HTTP 429 that does not say how long, and the longest one.
const DEFAULT_PAUSE: Duration = Duration::from_secs(30);
const MAX_PAUSE: Duration = Duration::from_secs(10 * 60);

/// What background lookups may ask of TMDb. Opening a title is one request
/// somebody waits for, so it is not held back, but a 429 it gets counts too.
pub(crate) struct LookupBudget {
    permits: Semaphore,
    paused_until: Mutex<Option<Instant>>,
}

impl Default for LookupBudget {
    fn default() -> Self {
        Self {
            permits: Semaphore::new(BACKGROUND_LOOKUPS),
            paused_until: Mutex::default(),
        }
    }
}

impl LookupBudget {
    fn pause(&self, retry_after: Option<Duration>) {
        let pause = retry_after
            .unwrap_or(DEFAULT_PAUSE)
            .clamp(Duration::from_secs(1), MAX_PAUSE);
        let until = Instant::now() + pause;
        let mut paused = self.paused_until.lock().unwrap_or_else(|e| e.into_inner());
        *paused = (*paused).max(Some(until));
    }

    fn paused(&self) -> bool {
        let paused = self.paused_until.lock().unwrap_or_else(|e| e.into_inner());
        paused.is_some_and(|until| Instant::now() < until)
    }
}

/// The kind prefix and `tt…` id of a media id that names nothing but an IMDb
/// title.
pub(crate) fn parse_media_id(media_id: &str) -> Option<(&str, &str)> {
    let (prefix, imdb) = media_id.split_once(':')?;
    (matches!(prefix, "movie" | "series" | "anime" | "tv" | "show") && valid_imdb_id(imdb))
        .then_some((prefix, imdb))
}

/// The TMDb kinds a card may turn out to be. Anime catalogs list films too.
fn kinds(prefix: &str) -> &'static [ImdbKind] {
    match prefix {
        "movie" => &[ImdbKind::Movie],
        "anime" => &[ImdbKind::Show, ImdbKind::Movie],
        _ => &[ImdbKind::Show],
    }
}

fn tmdb_media_id(prefix: &str, kind: ImdbKind, tmdb: u64) -> String {
    match (kind, prefix) {
        (ImdbKind::Movie, _) => format!("movie:{tmdb}"),
        (ImdbKind::Show, "anime") => format!("anime:{tmdb}"),
        (ImdbKind::Show, _) => format!("series:{tmdb}"),
    }
}

/// The TMDb spelling of an IMDb-only `media_id`, from local data alone.
pub(crate) async fn known_media_id(state: &BrainState, media_id: &str) -> Option<String> {
    let (prefix, imdb) = parse_media_id(media_id)?;
    if !state.has_secret("tmdb") {
        return None;
    }
    let ids: Vec<_> = kinds(prefix).iter().map(|&kind| (kind, imdb)).collect();
    let known = state.db.tmdb_ids_for_imdb(&ids).await.ok()?;
    known
        .into_iter()
        .zip(ids)
        .find_map(|(tmdb, (kind, _))| Some(tmdb_media_id(prefix, kind, tmdb?)))
}

/// [`known_media_id`], else TMDb's own answer, which is then remembered.
pub(crate) async fn resolve_media_id(state: &BrainState, media_id: &str) -> Option<String> {
    let (prefix, imdb) = parse_media_id(media_id)?;
    if !state.has_secret("tmdb") {
        return None;
    }
    if let Some(known) = known_media_id(state, media_id).await {
        return Some(known);
    }
    let miss_key = format!("imdb-miss:{media_id}");
    if let Ok(Some((_, at))) = state.db.kv_get_with_updated_at(&miss_key).await
        && velvet_db::is_fresh(at, chrono::Utc::now(), MISS_TTL_SECS)
    {
        return None;
    }
    let path = format!("/find/{imdb}");
    let lookup = state.tmdb_get_text_checked(&path, &[("external_source", "imdb_id")]);
    let body = match tokio::time::timeout(LOOKUP_TIMEOUT, lookup).await {
        Ok(Ok(body)) => body,
        Ok(Err(err)) => {
            if let TmdbFetchError::RateLimited(retry_after) = err {
                state.imdb_lookups.pause(retry_after);
            }
            tracing::debug!(imdb, error = %err, "TMDb find failed");
            return None;
        }
        Err(_) => return None,
    };
    let found: serde_json::Value = serde_json::from_str(&body).ok()?;
    for &kind in kinds(prefix) {
        let list = match kind {
            ImdbKind::Movie => "movie_results",
            ImdbKind::Show => "tv_results",
        };
        if let Some(tmdb) = crate::throw::first_find_id(&found, list) {
            let id = tmdb_media_id(prefix, kind, tmdb);
            // Details, Saved and history read the row of the id a card shows,
            // so that one starts with what the addon said about the title.
            if let Ok(Some(mut card)) = state.db.get_catalog_item(media_id).await {
                card.saved = false;
                adopt(&mut card, id.clone());
                crate::series::prefer_stored_artwork(state, vec![&mut card]).await;
                let sources = crate::series::proxy_artwork([&mut card]);
                let now = chrono::Utc::now();
                let _ =
                    crate::series::store_addon_cards(state, &[card], &sources, now, &|| true).await;
            }
            let _ = state.db.remember_imdb_title(kind, imdb, tmdb).await;
            return Some(id);
        }
    }
    let _ = state.db.kv_set(&miss_key, "1").await;
    None
}

/// Give every IMDb-only card whose TMDb id is known locally that id. No
/// network, whatever the length of the shelf. Returns those cards.
pub(crate) async fn adopt_known_ids<'a>(
    state: &BrainState,
    items: &'a mut [MediaItem],
) -> Vec<&'a mut MediaItem> {
    let mut adopted = Vec::new();
    for item in items {
        if let Some(id) = known_media_id(state, &item.id).await {
            adopt(item, id);
            adopted.push(item);
        }
    }
    adopted
}

/// [`adopt_known_ids`] for cards of a cached page, which then also show the
/// artwork of the title they turned out to be instead of the addon's.
pub(crate) async fn adopt_known_titles(state: &BrainState, items: &mut [MediaItem]) {
    let mut adopted = adopt_known_ids(state, items).await;
    if adopted.is_empty() {
        return;
    }
    let cards = adopted.iter_mut().map(|item| &mut **item).collect();
    crate::series::prefer_stored_artwork(state, cards).await;
    let sources = crate::series::proxy_artwork(adopted);
    for source in &sources {
        state.defer_artwork(source);
    }
    state.persist_artwork_sources(&sources).await;
}

fn adopt(item: &mut MediaItem, id: String) {
    if id.starts_with("movie:") {
        item.kind = MediaKind::Movie;
    }
    item.ids.tmdb = velvet_db::parse_tmdb_media_id(&id);
    item.id = id;
}

/// Look up the cards of a served shelf page that are still IMDb-only, so the
/// next visit lists them under the ids progress and Saved use. One job per
/// page, all within one [`LookupBudget`]; opening a title never waits for it.
/// Once TMDb says it is asked too often, the rest of every page is left for
/// when its shelf is next fetched.
pub(crate) fn spawn_shelf_lookup(state: &Arc<BrainState>, cache_key: &str, items: &[MediaItem]) {
    if !state.has_secret("tmdb") || state.imdb_lookups.paused() {
        return;
    }
    let ids: Vec<String> = items
        .iter()
        .filter(|item| parse_media_id(&item.id).is_some())
        .take(LOOKUPS_PER_PAGE)
        .map(|item| item.id.clone())
        .collect();
    if ids.is_empty() {
        return;
    }
    let Some(job) = state.try_begin_job(&format!("imdb-ids:{cache_key}")) else {
        return;
    };
    let state = state.clone();
    tokio::spawn(async move {
        let _job = job;
        futures::stream::iter(ids)
            .for_each_concurrent(BACKGROUND_LOOKUPS, |id| {
                let state = &state;
                async move {
                    let budget = &state.imdb_lookups;
                    let Ok(_permit) = budget.permits.acquire().await else {
                        return;
                    };
                    if !budget.paused() {
                        resolve_media_id(state, &id).await;
                    }
                }
            })
            .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_rate_limit_pauses_for_as_long_as_it_says_within_bounds() {
        let budget = LookupBudget::default();
        assert!(!budget.paused());
        let secs = Duration::from_secs;
        for (retry_after, pause) in [
            (Some(secs(5)), secs(5)),
            (None, DEFAULT_PAUSE),
            (Some(secs(0)), secs(1)),
            (Some(secs(86_400)), MAX_PAUSE),
        ] {
            budget.pause(retry_after);
            tokio::time::advance(pause - Duration::from_millis(1)).await;
            assert!(budget.paused(), "{retry_after:?}");
            tokio::time::advance(Duration::from_millis(2)).await;
            assert!(!budget.paused(), "{retry_after:?}");
        }
        // A shorter one never cuts a longer one short.
        budget.pause(Some(secs(60)));
        budget.pause(Some(secs(1)));
        tokio::time::advance(secs(30)).await;
        assert!(budget.paused());
    }
}
