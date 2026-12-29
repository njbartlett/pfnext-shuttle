//! Weather forecasts for session locations, from MET Norway's Locationforecast
//! 2.0 API (https://api.met.no, data under CC BY 4.0).
//!
//! The website asks for a location's forecast separately from its sessions, so
//! a slow or failed forecast never holds up the session list. Forecasts are
//! kept in memory only, never in the database. MET Norway's terms of service
//! set how often we may ask:
//!  - Each location is fetched no sooner than its `Expires` header allows, and
//!    no more than once every 3 hours (min_refresh), the minimum MET gives for
//!    places outside the Nordic region under "Update intervals" in
//!    https://api.met.no/weatherapi/locationforecast/2.0/documentation
//!  - A refresh sends `If-Modified-Since` with the last `Last-Modified`.
//!  - Requests name the app and the website in their User-Agent, ask for gzip,
//!    and give coordinates to at most 4 decimal places.
//!
//! Only one fetch per location runs at a time; other requests for the same
//! location wait for it. After a failed fetch the last good forecast is still
//! served, for up to max_staleness, and the fetch is not retried for
//! failure_retry.
//!
//! With WEATHER_FAKE=true in the environment, forecasts are made up here
//! instead (fake_fetcher), for local development and the end-to-end tests;
//! MET is never contacted.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Duration, DurationRound, Timelike};
#[cfg(not(test))]
use chrono::Utc;
use futures::future::BoxFuture;
use rand::Rng;
use rocket::http::{Header, Status};
use rocket::serde::json::Json;
use rocket::{Route, State};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use crate::apierror::ApiError;
use crate::config::Config;
#[cfg(test)]
use crate::mock_chrono::Utc;

const API_URL: &str = "https://api.met.no/weatherapi/locationforecast/2.0/compact";
const FETCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long the browser may reuse a forecast response
const BROWSER_MAX_AGE_SECS: u32 = 10 * 60;

/// MET's minimum for places outside the Nordic region (see the module comment)
fn min_refresh() -> Duration { Duration::hours(3) }
/// Spreads refreshes out, as MET asks, so they do not all fall on the hour
fn max_jitter() -> Duration { Duration::minutes(10) }
fn failure_retry() -> Duration { Duration::minutes(10) }
fn max_staleness() -> Duration { Duration::hours(24) }

pub fn routes() -> Vec<Route> {
    routes![location_forecast, session_forecast]
}

/// A location's forecast, from now until the end of MET's forecast (about 9
/// days ahead)
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Forecast {
    /// When MET's forecast was made
    pub updated_at: Option<DateTime<chrono::Utc>>,
    /// When we last got it, or confirmed it was current, from MET
    pub fetched_at: DateTime<chrono::Utc>,
    /// Consecutive, non-overlapping periods: hourly for the next two or three
    /// days, then six-hourly
    pub periods: Vec<ForecastPeriod>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ForecastPeriod {
    pub start: DateTime<chrono::Utc>,
    /// 1 or 6
    pub hours: u8,
    /// MET's weather symbol for the period, e.g. "lightrain" or
    /// "partlycloudy_day" (https://api.met.no/weatherapi/weathericon/2.0/documentation)
    pub symbol_code: String,
    /// At the start of the period, in °C
    pub air_temperature: Option<f64>,
    /// At the start of the period, in m/s
    pub wind_speed: Option<f64>,
    /// Over the period, in mm
    pub precipitation_amount: Option<f64>,
}

impl ForecastPeriod {
    fn end(&self) -> DateTime<chrono::Utc> {
        self.start + Duration::hours(self.hours as i64)
    }
}

/// The forecast with the periods that have ended removed
fn current_periods(forecast: &Forecast, now: DateTime<chrono::Utc>) -> Forecast {
    Forecast {
        periods: forecast.periods.iter().filter(|p| p.end() > now).cloned().collect(),
        ..forecast.clone()
    }
}

// MET's "compact" GeoJSON response, as far as we use it

#[derive(Deserialize, Debug)]
pub struct MetForecast {
    properties: MetProperties,
}

#[derive(Deserialize, Debug)]
struct MetProperties {
    meta: MetMeta,
    timeseries: Vec<MetTimestep>,
}

#[derive(Deserialize, Debug)]
struct MetMeta {
    updated_at: Option<DateTime<chrono::Utc>>,
}

#[derive(Deserialize, Debug)]
struct MetTimestep {
    time: DateTime<chrono::Utc>,
    data: MetData,
}

#[derive(Deserialize, Debug)]
struct MetData {
    instant: MetInstant,
    next_1_hours: Option<MetPeriod>,
    next_6_hours: Option<MetPeriod>,
}

#[derive(Deserialize, Debug)]
struct MetInstant {
    details: MetInstantDetails,
}

#[derive(Deserialize, Debug)]
struct MetInstantDetails {
    air_temperature: Option<f64>,
    wind_speed: Option<f64>,
}

#[derive(Deserialize, Debug)]
struct MetPeriod {
    summary: MetSummary,
    details: Option<MetPeriodDetails>,
}

#[derive(Deserialize, Debug)]
struct MetSummary {
    symbol_code: String,
}

#[derive(Deserialize, Debug)]
struct MetPeriodDetails {
    precipitation_amount: Option<f64>,
}

/// Turns MET's time steps into consecutive periods. Each step covers the next
/// hour if MET gives one, otherwise the next six hours; a step that would
/// overlap the previous period is skipped (around the switch from hourly to
/// six-hourly steps), as is one with no period at all (the last).
fn to_forecast(met: MetForecast, fetched_at: DateTime<chrono::Utc>) -> Forecast {
    let mut periods: Vec<ForecastPeriod> = Vec::new();
    for step in met.properties.timeseries {
        let (hours, period) = match (step.data.next_1_hours, step.data.next_6_hours) {
            (Some(period), _) => (1, period),
            (None, Some(period)) => (6, period),
            (None, None) => continue,
        };
        if periods.last().is_some_and(|last| step.time < last.end()) {
            continue;
        }
        periods.push(ForecastPeriod {
            start: step.time,
            hours,
            symbol_code: period.summary.symbol_code,
            air_temperature: step.data.instant.details.air_temperature,
            wind_speed: step.data.instant.details.wind_speed,
            precipitation_amount: period.details.and_then(|d| d.precipitation_amount),
        });
    }
    Forecast { updated_at: met.properties.meta.updated_at, fetched_at, periods }
}

// Fetching from MET

#[derive(Debug, Clone, PartialEq)]
pub struct FetchRequest {
    pub latitude: f64,
    pub longitude: f64,
    /// The `Last-Modified` of the forecast we hold, if any
    pub if_modified_since: Option<String>,
}

#[derive(Debug)]
pub enum FetchResponse {
    Modified { forecast: MetForecast, last_modified: Option<String>, expires: Option<DateTime<chrono::Utc>> },
    NotModified { expires: Option<DateTime<chrono::Utc>> },
}

type Fetcher = Arc<dyn Fn(FetchRequest) -> BoxFuture<'static, Result<FetchResponse, String>> + Send + Sync>;

fn met_fetcher(user_agent: String) -> Fetcher {
    let client = reqwest::Client::builder()
        .user_agent(user_agent)
        .gzip(true)
        .timeout(FETCH_TIMEOUT)
        .build()
        .expect("Failed to build HTTP client");
    Arc::new(move |request| {
        let client = client.clone();
        Box::pin(async move { fetch_from_met(&client, request).await })
    })
}

async fn fetch_from_met(client: &reqwest::Client, request: FetchRequest) -> Result<FetchResponse, String> {
    let mut builder = client.get(API_URL).query(&[
        ("lat", format!("{:.4}", request.latitude)),
        ("lon", format!("{:.4}", request.longitude)),
    ]);
    if let Some(since) = &request.if_modified_since {
        builder = builder.header(reqwest::header::IF_MODIFIED_SINCE, since);
    }
    let response = builder.send().await.map_err(|e| e.to_string())?;
    let header = |name| response.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let expires = header(reqwest::header::EXPIRES).and_then(|v| parse_http_date(&v));
    let last_modified = header(reqwest::header::LAST_MODIFIED);
    match response.status() {
        reqwest::StatusCode::NOT_MODIFIED => Ok(FetchResponse::NotModified { expires }),
        status if status.is_success() => {
            if status == reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION {
                warn!("MET Norway reports that {API_URL} is deprecated");
            }
            let forecast = response.json().await.map_err(|e| e.to_string())?;
            Ok(FetchResponse::Modified { forecast, last_modified, expires })
        }
        status => Err(format!("HTTP status {status}")),
    }
}

/// An HTTP date, e.g. "Tue, 15 Dec 2026 20:34:24 GMT"
fn parse_http_date(value: &str) -> Option<DateTime<chrono::Utc>> {
    DateTime::parse_from_rfc2822(value).ok().map(|d| d.to_utc())
}

// Made-up forecasts

/// Symbols the fake forecast cycles through, covering each kind of icon
const FAKE_SYMBOLS: [&str; 12] = [
    "clearsky", "fair", "partlycloudy", "cloudy", "lightrain", "rainshowers",
    "rain", "heavyrain", "fog", "sleet", "snow", "rainandthunder",
];

fn fake_fetcher() -> Fetcher {
    Arc::new(|_| {
        let forecast = fake_forecast(Utc::now());
        Box::pin(async move { Ok(FetchResponse::Modified { forecast, last_modified: None, expires: None }) })
    })
}

/// A forecast shaped like MET's from `now`: hourly for 60 hours or a little
/// more, to a six-hour boundary, then six-hourly to 9 days ahead. The weather
/// changes every three hours, the same for any location, and is cold enough
/// for the snow and sleet it shows.
fn fake_forecast(now: DateTime<chrono::Utc>) -> MetForecast {
    let start = now.duration_trunc(Duration::hours(1)).unwrap_or(now);
    let six_hours = Duration::hours(6);
    let hourly_end = (start + Duration::hours(60)).duration_trunc(six_hours).map(|t| t + six_hours).unwrap_or(start);
    let end = start + Duration::days(9);
    let mut timeseries = Vec::new();
    let mut time = start;
    while time < end {
        let hourly = time < hourly_end;
        let base = FAKE_SYMBOLS[(time.timestamp() / 3600 / 3) as usize % FAKE_SYMBOLS.len()];
        let symbol_code = match base {
            "clearsky" | "fair" | "partlycloudy" | "rainshowers" => {
                format!("{base}_{}", if (6..18).contains(&time.hour()) { "day" } else { "night" })
            }
            _ => base.to_string(),
        };
        let frozen = base == "snow" || base == "sleet";
        let daily_swing = 5.0 * ((time.hour() as f64 - 9.0) / 24.0 * std::f64::consts::TAU).sin();
        let air_temperature = if frozen { 0.5 } else { 9.0 + daily_swing };
        let wet = ["rain", "sleet", "snow", "thunder"].iter().any(|w| base.contains(w));
        let period = |hours: f64| MetPeriod {
            summary: MetSummary { symbol_code: symbol_code.clone() },
            details: Some(MetPeriodDetails { precipitation_amount: Some(if wet { 0.4 * hours } else { 0.0 }) }),
        };
        timeseries.push(MetTimestep {
            time,
            data: MetData {
                instant: MetInstant { details: MetInstantDetails {
                    air_temperature: Some((air_temperature * 10.0).round() / 10.0),
                    wind_speed: Some(3.0),
                } },
                next_1_hours: hourly.then(|| period(1.0)),
                next_6_hours: Some(period(6.0)),
            },
        });
        time += if hourly { Duration::hours(1) } else { six_hours };
    }
    MetForecast { properties: MetProperties { meta: MetMeta { updated_at: Some(start) }, timeseries } }
}

// The cache

/// Coordinates in units of 1e-4 degrees: MET's precision, and the cache key
type Position = (i32, i32);

fn position(latitude: f64, longitude: f64) -> Position {
    ((latitude * 1e4).round() as i32, (longitude * 1e4).round() as i32)
}

#[derive(Default)]
struct Slot {
    forecast: Option<Forecast>,
    last_modified: Option<String>,
    /// No fetch before this; None before the first
    next_fetch: Option<DateTime<chrono::Utc>>,
}

#[derive(Clone)]
pub struct Weather {
    fetcher: Fetcher,
    slots: Arc<Mutex<HashMap<Position, Arc<tokio::sync::Mutex<Slot>>>>>,
}

impl Weather {
    /// Forecasts from MET Norway, or made-up ones if `fake`
    pub fn new(config: &Config, fake: bool) -> Self {
        if fake {
            info!("Using fake weather forecasts");
            return Self::with_fetcher(fake_fetcher());
        }
        // MET's terms ask for the app's name and a way to contact its owner
        let user_agent = format!("pfnext/{} {}", env!("CARGO_PKG_VERSION"), config.site_url);
        Self::with_fetcher(met_fetcher(user_agent))
    }

    fn with_fetcher(fetcher: Fetcher) -> Self {
        Self { fetcher, slots: Default::default() }
    }

    /// The forecast for a place, from the cache or from MET; None if there is
    /// none to give
    pub async fn forecast(&self, latitude: f64, longitude: f64) -> Option<Forecast> {
        let key = position(latitude, longitude);
        let slot = self.slots.lock().unwrap_or_else(|e| e.into_inner())
            .entry(key).or_default().clone();
        let mut slot = slot.lock().await;

        let now = Utc::now();
        if slot.next_fetch.is_none_or(|next| now >= next) {
            let request = FetchRequest {
                latitude: key.0 as f64 / 1e4,
                longitude: key.1 as f64 / 1e4,
                if_modified_since: slot.forecast.as_ref().and(slot.last_modified.clone()),
            };
            match (self.fetcher)(request).await {
                Ok(FetchResponse::Modified { forecast, last_modified, expires }) => {
                    slot.forecast = Some(to_forecast(forecast, now));
                    slot.last_modified = last_modified;
                    slot.next_fetch = Some(next_refresh(now, expires));
                }
                Ok(FetchResponse::NotModified { expires }) => {
                    if let Some(forecast) = slot.forecast.as_mut() {
                        forecast.fetched_at = now;
                    }
                    slot.next_fetch = Some(next_refresh(now, expires));
                }
                Err(e) => {
                    warn!("Failed to fetch weather forecast for {latitude:.4},{longitude:.4}: {e}");
                    slot.next_fetch = Some(now + failure_retry());
                }
            }
        }

        slot.forecast.as_ref()
            .filter(|forecast| now - forecast.fetched_at < max_staleness())
            .map(|forecast| current_periods(forecast, now))
    }
}

/// When to fetch again after a successful fetch at `now`
fn next_refresh(now: DateTime<chrono::Utc>, expires: Option<DateTime<chrono::Utc>>) -> DateTime<chrono::Utc> {
    let jitter = Duration::seconds(rand::thread_rng().gen_range(0..max_jitter().num_seconds()));
    let earliest = now + min_refresh() + jitter;
    expires.map_or(earliest, |expires| expires.max(earliest))
}

// The API

#[derive(Responder)]
pub struct Cacheable<R> {
    inner: R,
    cache_control: Header<'static>,
}

/// The weather forecast for a location in the location table. 404 if the
/// location does not exist or has no coordinates, 503 if no forecast is to be
/// had just now. Kept for older clients: the website asks by session
/// (session_forecast), which also covers sessions whose location is not in the
/// table.
#[get("/locations/<location_id>/forecast")]
async fn location_forecast(
    pool: &State<PgPool>, weather: &State<Weather>, location_id: i32
) -> Result<Cacheable<Json<Forecast>>, ApiError> {
    let coordinates: Option<(Option<f64>, Option<f64>)> = sqlx::query_as("SELECT latitude, longitude FROM location WHERE id = $1")
        .bind(location_id)
        .fetch_optional(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    let (latitude, longitude) = match coordinates {
        None => return Err(ApiError::new(Status::NotFound, format!("location id {location_id} not found"))),
        Some((Some(latitude), Some(longitude))) => (latitude, longitude),
        Some(_) => return Err(ApiError::new(Status::NotFound, format!("location id {location_id} has no coordinates"))),
    };
    forecast_response(weather, latitude, longitude).await
}

/// The weather forecast for where a session is held, from the coordinates the
/// session keeps for its location; sessions at the same place share one
/// forecast. Anyone can ask, as anyone can view a session. 404 if the session
/// does not exist or its location has no coordinates, 503 if no forecast is to
/// be had just now.
#[get("/sessions/<session_id>/forecast")]
async fn session_forecast(
    pool: &State<PgPool>, weather: &State<Weather>, session_id: i64
) -> Result<Cacheable<Json<Forecast>>, ApiError> {
    let coordinates: Option<(Option<f64>, Option<f64>)> =
        sqlx::query_as("SELECT location_latitude, location_longitude FROM session WHERE id = $1")
            .bind(session_id)
            .fetch_optional(pool.inner())
            .await
            .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    let (latitude, longitude) = match coordinates {
        None => return Err(ApiError::new(Status::NotFound, format!("session id {session_id} not found"))),
        Some((Some(latitude), Some(longitude))) => (latitude, longitude),
        Some(_) => return Err(ApiError::new(Status::NotFound, format!("session id {session_id} has no location coordinates"))),
    };
    forecast_response(weather, latitude, longitude).await
}

async fn forecast_response(weather: &Weather, latitude: f64, longitude: f64) -> Result<Cacheable<Json<Forecast>>, ApiError> {
    let forecast = weather.forecast(latitude, longitude).await
        .ok_or_else(|| ApiError::new(Status::ServiceUnavailable, "weather forecast unavailable"))?;
    Ok(Cacheable {
        inner: Json(forecast),
        cache_control: Header::new("Cache-Control", format!("public, max-age={BROWSER_MAX_AGE_SECS}")),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use chrono::{DateTime, Duration};
    use rocket::http::Status;
    use rocket::State;
    use rocket::serde::json::serde_json::{self, json};
    use sqlx::PgPool;

    use super::*;
    use crate::mock_chrono::{set_timestamp_datetime, set_timestamp_rfc3339};

    fn time(s: &str) -> DateTime<chrono::Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().to_utc()
    }

    fn step(time: &str, next_1: Option<&str>, next_6: Option<&str>) -> serde_json::Value {
        let mut data = json!({"instant": {"details": {"air_temperature": 7.5, "wind_speed": 3.2}}});
        if let Some(symbol) = next_1 {
            data["next_1_hours"] = json!({"summary": {"symbol_code": symbol}, "details": {"precipitation_amount": 0.1}});
        }
        if let Some(symbol) = next_6 {
            data["next_6_hours"] = json!({"summary": {"symbol_code": symbol}, "details": {"precipitation_amount": 0.6}});
        }
        json!({"time": time, "data": data})
    }

    /// Hourly steps, one with only a six-hour period that overlaps the
    /// six-hourly steps that follow, and a last step with no period
    fn met_forecast() -> MetForecast {
        serde_json::from_value(json!({
            "type": "Feature",
            "geometry": {"type": "Point", "coordinates": [-0.1561, 51.6384, 60]},
            "properties": {
                "meta": {"updated_at": "2026-12-15T09:00:00Z", "units": {}},
                "timeseries": [
                    step("2026-12-15T10:00:00Z", Some("cloudy"), Some("lightrain")),
                    step("2026-12-15T11:00:00Z", Some("fair_day"), Some("lightrain")),
                    step("2026-12-15T12:00:00Z", None, Some("rain")),
                    step("2026-12-15T13:00:00Z", Some("cloudy"), None),
                    step("2026-12-15T18:00:00Z", None, Some("clearsky_night")),
                    step("2026-12-16T00:00:00Z", None, None),
                ]
            }
        })).unwrap()
    }

    fn period(start: &str, hours: u8, symbol: &str, precipitation: f64) -> ForecastPeriod {
        ForecastPeriod {
            start: time(start), hours, symbol_code: symbol.to_string(),
            air_temperature: Some(7.5), wind_speed: Some(3.2), precipitation_amount: Some(precipitation),
        }
    }

    #[test]
    fn test_to_forecast() {
        let fetched_at = time("2026-12-15T10:05:00Z");
        assert_eq!(Forecast {
            updated_at: Some(time("2026-12-15T09:00:00Z")),
            fetched_at,
            periods: vec![
                period("2026-12-15T10:00:00Z", 1, "cloudy", 0.1),
                period("2026-12-15T11:00:00Z", 1, "fair_day", 0.1),
                period("2026-12-15T12:00:00Z", 6, "rain", 0.6),
                period("2026-12-15T18:00:00Z", 6, "clearsky_night", 0.6),
            ],
        }, to_forecast(met_forecast(), fetched_at));
    }

    #[test]
    fn test_parses_a_real_met_response() {
        // Trimmed from a real compact response
        let met: MetForecast = serde_json::from_str(r#"{"type":"Feature","geometry":{"type":"Point","coordinates":[-0.1561,51.6384,62]},"properties":{"meta":{"updated_at":"2026-12-15T19:19:44Z","units":{"air_temperature":"celsius","precipitation_amount":"mm","wind_speed":"m/s"}},"timeseries":[{"time":"2026-12-15T20:00:00Z","data":{"instant":{"details":{"air_pressure_at_sea_level":1019.6,"air_temperature":11.7,"cloud_area_fraction":91.4,"relative_humidity":89.7,"wind_from_direction":216.3,"wind_speed":5.3}},"next_12_hours":{"summary":{"symbol_code":"cloudy"},"details":{}},"next_1_hours":{"summary":{"symbol_code":"cloudy"},"details":{"precipitation_amount":0.0}},"next_6_hours":{"summary":{"symbol_code":"cloudy"},"details":{"precipitation_amount":0.0}}}},{"time":"2026-12-25T00:00:00Z","data":{"instant":{"details":{"air_temperature":4.1}}}}]}}"#).unwrap();
        let forecast = to_forecast(met, time("2026-12-15T20:03:02Z"));
        assert_eq!(Some(time("2026-12-15T19:19:44Z")), forecast.updated_at);
        assert_eq!(vec![ForecastPeriod {
            start: time("2026-12-15T20:00:00Z"), hours: 1, symbol_code: "cloudy".to_string(),
            air_temperature: Some(11.7), wind_speed: Some(5.3), precipitation_amount: Some(0.0),
        }], forecast.periods);
    }

    #[test]
    fn test_parse_http_date() {
        assert_eq!(Some(time("2026-12-15T20:34:24Z")), parse_http_date("Tue, 15 Dec 2026 20:34:24 GMT"));
        assert_eq!(None, parse_http_date("soon"));
    }

    /// A fetcher that records its requests and gives the queued responses in
    /// turn
    struct FakeMet {
        requests: Arc<Mutex<Vec<FetchRequest>>>,
        responses: Arc<Mutex<Vec<Result<FetchResponse, String>>>>,
    }

    impl FakeMet {
        fn new() -> Self {
            Self { requests: Default::default(), responses: Default::default() }
        }

        fn respond(&self, response: Result<FetchResponse, String>) {
            self.responses.lock().unwrap().push(response);
        }

        fn requests(&self) -> Vec<FetchRequest> {
            self.requests.lock().unwrap().clone()
        }

        fn weather(&self) -> Weather {
            let requests = self.requests.clone();
            let responses = self.responses.clone();
            Weather::with_fetcher(Arc::new(move |request| {
                requests.lock().unwrap().push(request);
                let response = responses.lock().unwrap().remove(0);
                Box::pin(async move { response })
            }))
        }
    }

    fn modified(last_modified: &str, expires: &str) -> Result<FetchResponse, String> {
        Ok(FetchResponse::Modified {
            forecast: met_forecast(),
            last_modified: Some(last_modified.to_string()),
            expires: Some(time(expires)),
        })
    }

    fn request(if_modified_since: Option<&str>) -> FetchRequest {
        FetchRequest { latitude: 51.6384, longitude: -0.1561, if_modified_since: if_modified_since.map(str::to_string) }
    }

    #[tokio::test]
    async fn test_caches_for_at_least_three_hours() {
        let met = FakeMet::new();
        let weather = met.weather();
        met.respond(modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T10:30:00Z"));

        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        let first = weather.forecast(51.6384, -0.1561).await.unwrap();
        assert_eq!(time("2026-12-15T10:00:00Z"), first.fetched_at);
        assert_eq!(4, first.periods.len());

        // Past Expires, but within three hours; coordinates to more than 4
        // decimal places are the same place
        set_timestamp_rfc3339("2026-12-15T12:59:00Z");
        let later = weather.forecast(51.63841, -0.15612).await.unwrap();
        assert_eq!(time("2026-12-15T10:00:00Z"), later.fetched_at);
        // The periods that have ended are gone
        assert_eq!(vec![time("2026-12-15T12:00:00Z"), time("2026-12-15T18:00:00Z")],
            later.periods.iter().map(|p| p.start).collect::<Vec<_>>());
        assert_eq!(vec![request(None)], met.requests());

        // After three hours (and the jitter), a conditional refresh
        met.respond(Ok(FetchResponse::NotModified { expires: Some(time("2026-12-15T13:40:00Z")) }));
        set_timestamp_rfc3339("2026-12-15T13:10:00Z");
        let refreshed = weather.forecast(51.6384, -0.1561).await.unwrap();
        assert_eq!(time("2026-12-15T13:10:00Z"), refreshed.fetched_at);
        assert_eq!(vec![request(None), request(Some("Tue, 15 Dec 2026 10:00:00 GMT"))], met.requests());
    }

    #[tokio::test]
    async fn test_waits_for_a_later_expires() {
        let met = FakeMet::new();
        let weather = met.weather();
        met.respond(modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T15:00:00Z"));
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        weather.forecast(51.6384, -0.1561).await.unwrap();

        set_timestamp_rfc3339("2026-12-15T14:59:00Z");
        weather.forecast(51.6384, -0.1561).await.unwrap();
        assert_eq!(1, met.requests().len());
    }

    #[tokio::test]
    async fn test_failures_serve_the_last_forecast_for_a_day() {
        let met = FakeMet::new();
        let weather = met.weather();
        met.respond(modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T10:30:00Z"));
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        weather.forecast(51.6384, -0.1561).await.unwrap();

        // A failed refresh still gives the forecast we have...
        met.respond(Err("HTTP status 500".to_string()));
        set_timestamp_rfc3339("2026-12-15T13:10:00Z");
        assert_eq!(time("2026-12-15T10:00:00Z"), weather.forecast(51.6384, -0.1561).await.unwrap().fetched_at);
        // ...and is not retried for ten minutes
        set_timestamp_rfc3339("2026-12-15T13:19:00Z");
        weather.forecast(51.6384, -0.1561).await.unwrap();
        assert_eq!(2, met.requests().len());

        // A day after the last good fetch, there is no forecast to give
        met.respond(Err("HTTP status 500".to_string()));
        set_timestamp_datetime(&time("2026-12-16T10:00:00Z"));
        assert_eq!(None, weather.forecast(51.6384, -0.1561).await);
    }

    #[tokio::test]
    async fn test_first_failure_gives_nothing() {
        let met = FakeMet::new();
        let weather = met.weather();
        met.respond(Err("timed out".to_string()));
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        assert_eq!(None, weather.forecast(51.6384, -0.1561).await);
        // Not retried at once
        assert_eq!(None, weather.forecast(51.6384, -0.1561).await);
        assert_eq!(vec![request(None)], met.requests());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_one_fetch_at_a_time() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        let weather = Weather::with_fetcher(Arc::new(move |_| {
            counted.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                tokio::task::yield_now().await;
                modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T10:30:00Z")
            })
        }));
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        let (a, b) = tokio::join!(weather.forecast(51.6384, -0.1561), weather.forecast(51.6384, -0.1561));
        assert!(a.is_some() && b.is_some());
        assert_eq!(1, calls.load(Ordering::SeqCst));
    }

    #[test]
    fn test_fake_forecast() {
        let forecast = to_forecast(fake_forecast(time("2026-12-15T10:20:00Z")), time("2026-12-15T10:20:00Z"));
        let periods = &forecast.periods;
        assert_eq!(time("2026-12-15T10:00:00Z"), periods[0].start);
        // Consecutive: hourly to the six-hour boundary after 60 hours, then
        // six-hourly to nine days ahead
        assert!(periods.windows(2).all(|pair| pair[0].end() == pair[1].start));
        assert_eq!(62, periods.iter().filter(|p| p.hours == 1).count());
        assert_eq!(time("2026-12-18T00:00:00Z"), periods[62].start);
        assert_eq!(time("2026-12-24T12:00:00Z"), periods.last().unwrap().end());
        // Every kind of weather turns up
        for base in FAKE_SYMBOLS {
            assert!(periods.iter().any(|p| p.symbol_code.starts_with(base)), "{base}");
        }
    }

    #[test]
    fn test_next_refresh() {
        let now = time("2026-12-15T10:00:00Z");
        let soon = next_refresh(now, Some(time("2026-12-15T10:30:00Z")));
        assert!(soon >= now + Duration::hours(3) && soon < now + Duration::hours(3) + max_jitter());
        assert_eq!(time("2026-12-15T16:00:00Z"), next_refresh(now, Some(time("2026-12-15T16:00:00Z"))));
        assert!(next_refresh(now, None) >= now + Duration::hours(3));
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn test_location_forecast(pool: PgPool) {
        let met = FakeMet::new();
        let weather = met.weather();
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        let location_id = |name: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i32>("SELECT id FROM location WHERE name = $1").bind(name).fetch_one(&pool).await.unwrap()
            }
        };
        let oak_hill = location_id("Oak Hill Park").await;

        met.respond(modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T10:30:00Z"));
        let response = location_forecast(State::from(&pool), State::from(&weather), oak_hill).await.unwrap();
        assert_eq!(4, response.inner.periods.len());
        assert_eq!("public, max-age=600", response.cache_control.value());
        assert_eq!(vec![request(None)], met.requests());

        // No coordinates
        sqlx::query("UPDATE location SET latitude = NULL WHERE id = $1").bind(oak_hill).execute(&pool).await.unwrap();
        let err = location_forecast(State::from(&pool), State::from(&weather), oak_hill).await.err().unwrap();
        assert_eq!(Status::NotFound, err.0);

        // No such location
        let err = location_forecast(State::from(&pool), State::from(&weather), -1).await.err().unwrap();
        assert_eq!(Status::NotFound, err.0);

        // No forecast to be had
        met.respond(Err("HTTP status 503".to_string()));
        let trent_park = location_id("Trent Park").await;
        let err = location_forecast(State::from(&pool), State::from(&weather), trent_park).await.err().unwrap();
        assert_eq!(Status::ServiceUnavailable, err.0);
        assert_eq!(FetchRequest { latitude: 51.6582, longitude: -0.1459, if_modified_since: None }, met.requests()[1]);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn test_session_forecast(pool: PgPool) {
        let met = FakeMet::new();
        let weather = met.weather();
        set_timestamp_rfc3339("2026-12-15T10:00:00Z");
        let session_id: i64 = sqlx::query_scalar("SELECT id FROM session").fetch_one(&pool).await.unwrap();
        let set_position = |latitude: Option<f64>, longitude: Option<f64>| {
            let pool = pool.clone();
            async move {
                sqlx::query("UPDATE session SET location_latitude = $1, location_longitude = $2 WHERE id = $3")
                    .bind(latitude).bind(longitude).bind(session_id).execute(&pool).await.unwrap();
            }
        };

        // The session's own coordinates are used, not its location's
        sqlx::query("UPDATE location SET latitude = 0, longitude = 0").execute(&pool).await.unwrap();
        met.respond(modified("Tue, 15 Dec 2026 10:00:00 GMT", "2026-12-15T10:30:00Z"));
        let response = session_forecast(State::from(&pool), State::from(&weather), session_id).await.unwrap();
        assert_eq!(4, response.inner.periods.len());
        assert_eq!("public, max-age=600", response.cache_control.value());
        assert_eq!(vec![request(None)], met.requests());

        // Somewhere not in the location table
        set_position(Some(53.4794), Some(-2.2453)).await;
        sqlx::query("UPDATE session SET location = NULL, location_name = 'Piccadilly Gardens' WHERE id = $1")
            .bind(session_id).execute(&pool).await.unwrap();
        met.respond(Err("HTTP status 503".to_string()));
        let err = session_forecast(State::from(&pool), State::from(&weather), session_id).await.err().unwrap();
        assert_eq!(Status::ServiceUnavailable, err.0);
        assert_eq!(FetchRequest { latitude: 53.4794, longitude: -2.2453, if_modified_since: None }, met.requests()[1]);

        // No coordinates
        set_position(None, None).await;
        let err = session_forecast(State::from(&pool), State::from(&weather), session_id).await.err().unwrap();
        assert_eq!((Status::NotFound, format!("session id {session_id} has no location coordinates")), (err.0, err.1.message));

        // No such session
        let err = session_forecast(State::from(&pool), State::from(&weather), session_id + 1).await.err().unwrap();
        assert_eq!(Status::NotFound, err.0);
        assert_eq!(2, met.requests().len());
    }
}
