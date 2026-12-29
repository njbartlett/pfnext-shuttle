//! Finding places, for choosing where a session is held: searching by name,
//! and naming the place at a point on the map, with OpenStreetMap's Nominatim
//! (https://nominatim.org, data © OpenStreetMap contributors under the ODbL).
//!
//! The website never asks Nominatim itself, so that its usage policy
//! (https://operations.osmfoundation.org/policies/nominatim/) is kept in one
//! place:
//!  - At most one request a second for the whole site (min_interval), and
//!    each answer is cached in memory for a day (cache_ttl).
//!  - Requests name the app and the website in their User-Agent.
//!  - Searches are made only when asked for (the editor has a Find button),
//!    never as the user types, which the policy forbids.
//!
//! Only admins and trainers, who edit sessions, can ask.
//!
//! With PLACES_FAKE=true in the environment, places are made up here instead
//! (fake_fetcher), for the end-to-end tests; Nominatim is never contacted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::future::BoxFuture;
use rocket::http::Status;
use rocket::serde::json::Json;
use rocket::{Route, State};
use rocket::serde::json::serde_json;
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use crate::apierror::ApiError;
use crate::config::Config;
use crate::loginsession::LoginSession;

const API_URL: &str = "https://nominatim.openstreetmap.org";
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
/// The most search results given
const SEARCH_LIMIT: u8 = 5;
const MAX_QUERY_CHARS: usize = 200;
/// Cached answers kept before the cache is emptied, to bound its memory
const MAX_CACHED: usize = 1000;

fn min_interval() -> Duration { Duration::from_secs(1) }
fn cache_ttl() -> Duration { Duration::from_secs(24 * 60 * 60) }

pub fn routes() -> Vec<Route> {
    routes![search_places, reverse_place]
}

/// A place found by search or at a point on the map
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Place {
    /// A short name, e.g. "Trent Park"
    pub name: String,
    /// The full name, from the place out to the country
    pub address: String,
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaceRequest {
    /// Places matching the text, best first
    Search(String),
    /// The place at a point, in units of 1e-5 degrees (about a metre)
    Reverse(i32, i32),
}

impl PlaceRequest {
    fn reverse(latitude: f64, longitude: f64) -> Self {
        PlaceRequest::Reverse((latitude * 1e5).round() as i32, (longitude * 1e5).round() as i32)
    }
}

// Nominatim's "jsonv2" format, as far as we use it

#[derive(Deserialize, Debug)]
struct NominatimPlace {
    lat: String,
    lon: String,
    #[serde(default)]
    name: Option<String>,
    display_name: String,
}

impl NominatimPlace {
    fn to_place(self) -> Option<Place> {
        let name = match self.name {
            Some(name) if !name.trim().is_empty() => name.trim().to_string(),
            // Unnamed, such as a house: the first part of its address
            _ => self.display_name.split(',').next().unwrap_or_default().trim().to_string(),
        };
        Some(Place { name, address: self.display_name, latitude: self.lat.parse().ok()?, longitude: self.lon.parse().ok()? })
    }
}

fn parse_search(json: &str) -> Result<Vec<Place>, String> {
    let places: Vec<NominatimPlace> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(places.into_iter().filter_map(NominatimPlace::to_place).collect())
}

/// Nominatim answers a point with nothing there with {"error": ...}
fn parse_reverse(json: &str) -> Result<Vec<Place>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    if value.get("error").is_some() {
        return Ok(vec![]);
    }
    let place: NominatimPlace = serde_json::from_value(value).map_err(|e| e.to_string())?;
    Ok(place.to_place().into_iter().collect())
}

// Fetching from Nominatim

type Fetcher = Arc<dyn Fn(PlaceRequest) -> BoxFuture<'static, Result<Vec<Place>, String>> + Send + Sync>;

fn nominatim_fetcher(user_agent: String) -> Fetcher {
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .gzip(true)
        .timeout(FETCH_TIMEOUT)
        .build()
        .expect("Failed to build HTTP client");
    Arc::new(move |request| {
        let client = client.clone();
        Box::pin(async move { fetch_from_nominatim(&client, request).await })
    })
}

async fn fetch_from_nominatim(client: &reqwest::Client, request: PlaceRequest) -> Result<Vec<Place>, String> {
    let builder = match &request {
        PlaceRequest::Search(text) => client.get(format!("{API_URL}/search")).query(&[
            ("q", text.as_str()), ("format", "jsonv2"), ("limit", &SEARCH_LIMIT.to_string()),
        ]),
        PlaceRequest::Reverse(latitude, longitude) => client.get(format!("{API_URL}/reverse")).query(&[
            ("lat", format!("{:.5}", *latitude as f64 / 1e5)), ("lon", format!("{:.5}", *longitude as f64 / 1e5)),
            ("format", "jsonv2".to_string()), ("zoom", "18".to_string()),
        ]),
    };
    let response = builder.header(reqwest::header::ACCEPT_LANGUAGE, "en-GB,en")
        .send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP status {}", response.status()));
    }
    let body = response.text().await.map_err(|e| e.to_string())?;
    match request {
        PlaceRequest::Search(_) => parse_search(&body),
        PlaceRequest::Reverse(..) => parse_reverse(&body),
    }
}

/// Made-up places: two for any search, and one at any point
fn fake_fetcher() -> Fetcher {
    Arc::new(|request| Box::pin(async move {
        Ok(match request {
            PlaceRequest::Search(text) => vec![
                Place { name: text.clone(), address: format!("{text}, Fakeham, London, United Kingdom"), latitude: 51.5007, longitude: -0.1246 },
                Place { name: format!("{text} North"), address: format!("{text} North, Fakeley, Manchester, United Kingdom"), latitude: 53.4794, longitude: -2.2453 },
            ],
            PlaceRequest::Reverse(latitude, longitude) => {
                let (latitude, longitude) = (latitude as f64 / 1e5, longitude as f64 / 1e5);
                vec![Place { name: "Fake Field".to_string(), address: "Fake Field, Fakeham, London, United Kingdom".to_string(), latitude, longitude }]
            }
        })
    }))
}

// The cache and the rate limit

#[derive(Clone)]
pub struct Places {
    fetcher: Fetcher,
    min_interval: Duration,
    cache: Arc<Mutex<HashMap<PlaceRequest, (Instant, Vec<Place>)>>>,
    /// When the last request to Nominatim was made. Held while one is made,
    /// so that requests go one at a time.
    last_fetch: Arc<tokio::sync::Mutex<Option<Instant>>>,
}

impl Places {
    /// Places from Nominatim, or made-up ones if `fake`
    pub fn new(config: &Config, fake: bool) -> Self {
        if fake {
            info!("Using fake places");
            return Self::with_fetcher(fake_fetcher(), min_interval());
        }
        let user_agent = format!("pfnext/{} {}", env!("CARGO_PKG_VERSION"), config.site_url);
        Self::with_fetcher(nominatim_fetcher(user_agent), min_interval())
    }

    fn with_fetcher(fetcher: Fetcher, min_interval: Duration) -> Self {
        Self { fetcher, min_interval, cache: Default::default(), last_fetch: Default::default() }
    }

    fn cached(&self, request: &PlaceRequest) -> Option<Vec<Place>> {
        let cache = self.cache.lock().unwrap();
        cache.get(request).filter(|(at, _)| at.elapsed() < cache_ttl()).map(|(_, places)| places.clone())
    }

    pub async fn find(&self, request: PlaceRequest) -> Result<Vec<Place>, String> {
        if let Some(places) = self.cached(&request) {
            return Ok(places);
        }
        let mut last_fetch = self.last_fetch.lock().await;
        // Another request may have fetched it while this one waited
        if let Some(places) = self.cached(&request) {
            return Ok(places);
        }
        if let Some(last) = *last_fetch {
            tokio::time::sleep_until(last + self.min_interval).await;
        }
        *last_fetch = Some(Instant::now());
        let places = (self.fetcher)(request.clone()).await
            .inspect_err(|e| warn!("Failed to find places for {request:?}: {e}"))?;
        let mut cache = self.cache.lock().unwrap();
        if cache.len() >= MAX_CACHED {
            cache.clear();
        }
        cache.insert(request, (Instant::now(), places.clone()));
        Ok(places)
    }
}

fn require_editor(login: &LoginSession) -> Result<(), ApiError> {
    if login.is_admin() || login.has_role("trainer") {
        Ok(())
    } else {
        Err(ApiError::new(Status::Forbidden, "only admins and trainers can find places".to_string()))
    }
}

fn unavailable(_: String) -> ApiError {
    ApiError::new(Status::ServiceUnavailable, "place search unavailable".to_string())
}

/// Places whose names match `q`, best first, at most SEARCH_LIMIT
#[get("/places/search?<q>")]
async fn search_places(login: LoginSession, places: &State<Places>, q: &str) -> Result<Json<Vec<Place>>, ApiError> {
    require_editor(&login)?;
    let text = q.trim();
    if text.is_empty() || text.chars().count() > MAX_QUERY_CHARS {
        return Err(ApiError::new(Status::UnprocessableEntity, format!("q must have 1 to {MAX_QUERY_CHARS} characters")));
    }
    // Searches differing only in case or spacing share a cache entry
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    places.find(PlaceRequest::Search(text)).await.map(Json).map_err(unavailable)
}

/// The place at a point, or null if there is nothing there
#[get("/places/reverse?<lat>&<lon>")]
async fn reverse_place(login: LoginSession, places: &State<Places>, lat: f64, lon: f64) -> Result<Json<Option<Place>>, ApiError> {
    require_editor(&login)?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return Err(ApiError::new(Status::UnprocessableEntity, "lat must be from -90 to 90 and lon from -180 to 180".to_string()));
    }
    places.find(PlaceRequest::reverse(lat, lon)).await
        .map(|found| Json(found.into_iter().next()))
        .map_err(unavailable)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::{Days, Utc};
    use rocket::http::Status;
    use rocket::State;

    use super::*;
    use crate::loginsession::Roles;

    struct FakeNominatim {
        requests: Arc<Mutex<Vec<PlaceRequest>>>,
        fail: Arc<Mutex<bool>>,
    }

    impl FakeNominatim {
        fn new() -> Self {
            Self { requests: Default::default(), fail: Default::default() }
        }

        fn places(&self, min_interval: Duration) -> Places {
            let requests = self.requests.clone();
            let fail = self.fail.clone();
            let fake = fake_fetcher();
            Places::with_fetcher(Arc::new(move |request| {
                requests.lock().unwrap().push(request.clone());
                let fail = *fail.lock().unwrap();
                let found = fake(request);
                Box::pin(async move { if fail { Err("HTTP status 503".to_string()) } else { found.await } })
            }), min_interval)
        }

        fn requests(&self) -> Vec<PlaceRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    fn login(role: &str) -> LoginSession {
        LoginSession {
            sessionid: "xxx".to_string(),
            uid: 1,
            name: role.to_string(),
            email: format!("{role}@example.org"),
            roles: Roles::parse(role),
            status: None,
            loggedin: None,
            loggedin_from: None,
            expiry: Utc::now().checked_add_days(Days::new(1)).unwrap().fixed_offset()
        }
    }

    #[test]
    fn test_parse_search() {
        let json = r#"[
            {"place_id": 1, "lat": "51.6582", "lon": "-0.1459", "category": "leisure", "type": "park",
             "name": "Trent Park", "display_name": "Trent Park, Cockfosters, London Borough of Enfield, London, England, EN4 0PS, United Kingdom"},
            {"place_id": 2, "lat": "51.5", "lon": "-0.1", "name": "", "display_name": "12, High Street, London, United Kingdom"},
            {"place_id": 3, "lat": "not a number", "lon": "0", "name": "Nowhere", "display_name": "Nowhere"}
        ]"#;
        assert_eq!(vec![
            Place { name: "Trent Park".to_string(), address: "Trent Park, Cockfosters, London Borough of Enfield, London, England, EN4 0PS, United Kingdom".to_string(), latitude: 51.6582, longitude: -0.1459 },
            Place { name: "12".to_string(), address: "12, High Street, London, United Kingdom".to_string(), latitude: 51.5, longitude: -0.1 },
        ], parse_search(json).unwrap());
        assert!(parse_search("{").is_err());
    }

    #[test]
    fn test_parse_reverse() {
        let json = r#"{"place_id": 1, "lat": "51.6384", "lon": "-0.1561", "name": "Oak Hill Park",
            "display_name": "Oak Hill Park, East Barnet, London, United Kingdom", "address": {"park": "Oak Hill Park"}}"#;
        assert_eq!(vec![Place { name: "Oak Hill Park".to_string(), address: "Oak Hill Park, East Barnet, London, United Kingdom".to_string(), latitude: 51.6384, longitude: -0.1561 }],
            parse_reverse(json).unwrap());
        assert_eq!(Vec::<Place>::new(), parse_reverse(r#"{"error": "Unable to geocode"}"#).unwrap());
    }

    #[tokio::test]
    async fn test_search_and_reverse() {
        let nominatim = FakeNominatim::new();
        let places = nominatim.places(Duration::ZERO);

        let found = search_places(login("trainer"), State::from(&places), "  Victoria   PARK ").await.unwrap().0;
        assert_eq!(vec!["victoria park", "victoria park North"], found.iter().map(|p| p.name.as_str()).collect::<Vec<_>>());
        let found = reverse_place(login("admin"), State::from(&places), 51.123456, -0.5).await.unwrap().0.unwrap();
        assert_eq!((51.12346, -0.5), (found.latitude, found.longitude));
        assert_eq!(vec![PlaceRequest::Search("victoria park".to_string()), PlaceRequest::Reverse(5112346, -50000)], nominatim.requests());

        // Answers are cached
        search_places(login("admin"), State::from(&places), "victoria park").await.unwrap();
        reverse_place(login("admin"), State::from(&places), 51.123459, -0.500001).await.unwrap();
        assert_eq!(2, nominatim.requests().len());

        // Only for admins and trainers
        let err = search_places(login("member"), State::from(&places), "x").await.unwrap_err();
        assert_eq!(Status::Forbidden, err.0);
        let err = reverse_place(login("member"), State::from(&places), 0.0, 0.0).await.unwrap_err();
        assert_eq!(Status::Forbidden, err.0);

        // Bad requests
        for q in ["", "   ", &"x".repeat(MAX_QUERY_CHARS + 1)] {
            assert_eq!(Status::UnprocessableEntity, search_places(login("admin"), State::from(&places), q).await.unwrap_err().0);
        }
        for (lat, lon) in [(91.0, 0.0), (0.0, -181.0), (f64::NAN, 0.0)] {
            assert_eq!(Status::UnprocessableEntity, reverse_place(login("admin"), State::from(&places), lat, lon).await.unwrap_err().0);
        }

        // Failures are not cached
        *nominatim.fail.lock().unwrap() = true;
        let err = search_places(login("admin"), State::from(&places), "elsewhere").await.unwrap_err();
        assert_eq!((Status::ServiceUnavailable, "place search unavailable".to_string()), (err.0, err.1.message));
        *nominatim.fail.lock().unwrap() = false;
        search_places(login("admin"), State::from(&places), "elsewhere").await.unwrap();
        assert_eq!(4, nominatim.requests().len());
    }

    #[tokio::test]
    async fn test_one_request_per_interval() {
        let nominatim = FakeNominatim::new();
        let places = nominatim.places(Duration::from_millis(200));
        let start = Instant::now();
        let (a, b, c) = tokio::join!(
            places.find(PlaceRequest::Search("a".to_string())),
            places.find(PlaceRequest::Search("b".to_string())),
            places.find(PlaceRequest::Search("a".to_string())),
        );
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        // Two fetches, the second no sooner than the interval after the first;
        // the repeated search waits for the first and takes its answer
        assert_eq!(2, nominatim.requests().len());
        let elapsed = start.elapsed();
        assert!(elapsed >= Duration::from_millis(200) && elapsed < Duration::from_millis(400), "{elapsed:?}");
    }
}
