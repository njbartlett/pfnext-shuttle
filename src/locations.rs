//! The location table: the places sessions are usually held, which the
//! session editor offers to choose from. Anyone can list them; admins add,
//! change and delete them.
//!
//! Each session keeps its own copy of its location's details (see
//! schema.sql), so changing or deleting a location leaves sessions as they
//! were, unless an update is asked to change the upcoming sessions there too.

use rocket::http::Status;
use rocket::response::status::{Created, NoContent};
use rocket::serde::json::Json;
use rocket::{Route, State};
use serde::{Deserialize, Serialize};
use sqlx::{query, query_as, AssertSqlSafe, FromRow, PgPool};

use crate::apierror::ApiError;
use crate::common::to_internal_server_err;
use crate::loginsession::LoginSession;
use crate::transaction_log::append_log;

pub fn routes() -> Vec<Route> {
    routes![list_locations, list_location_usage, create_location, update_location, delete_location]
}

/// A location in the location table: one of the places sessions are usually
/// held, for choosing a session's location from
#[derive(FromRow, Serialize, Clone, Debug, PartialEq)]
pub struct LocationPreset {
    pub id: i32,
    pub name: String,
    pub address: String,
    pub url: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// IANA time zone name, e.g. "Europe/London"
    pub timezone: String
}

/// The columns of a LocationPreset, from the location table aliased `l`
const PRESET_COLUMNS: &str = "l.id, l.name, COALESCE(l.address, '') AS address, l.url, l.latitude, l.longitude, l.timezone";

/// A location's details, as given to save a location, or a session held
/// somewhere not in the location table
#[derive(Deserialize, Debug, Clone)]
pub struct LocationDetails {
    pub name: String,
    #[serde(default)]
    pub address: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    /// IANA time zone name, e.g. "Europe/London"
    pub timezone: String
}

const MAX_NAME_CHARS: usize = 255;
const MAX_ADDRESS_CHARS: usize = 1023;

impl LocationDetails {
    /// With text trimmed, and blank optional text left out
    pub fn normalized(&self) -> Self {
        let optional = |text: &Option<String>| text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        LocationDetails {
            name: self.name.trim().to_string(),
            address: optional(&self.address),
            url: optional(&self.url),
            timezone: self.timezone.trim().to_string(),
            ..*self
        }
    }

    /// Why the details cannot be saved, if they cannot
    pub fn validate(&self) -> Result<(), String> {
        let location = self.normalized();
        if location.name.is_empty() || location.name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("The location's name must have 1 to {MAX_NAME_CHARS} characters."));
        }
        if location.address.is_some_and(|a| a.chars().count() > MAX_ADDRESS_CHARS) {
            return Err(format!("The location's address must have at most {MAX_ADDRESS_CHARS} characters."));
        }
        if let Some(url) = &location.url {
            if !reqwest::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) {
                return Err(format!("The location's link must be a web address starting http:// or https://, not '{url}'."));
            }
        }
        if !(-90.0..=90.0).contains(&location.latitude) || !(-180.0..=180.0).contains(&location.longitude) {
            return Err("The location's latitude must be from -90 to 90, and its longitude from -180 to 180.".to_string());
        }
        if location.timezone.parse::<chrono_tz::Tz>().is_err() {
            return Err(format!("Unknown time zone '{}'.", location.timezone));
        }
        Ok(())
    }

    fn describe(&self) -> String {
        format!("name={}, address={}, url={}, latitude={}, longitude={}, timezone={}", self.name,
            self.address.as_deref().unwrap_or(""), self.url.as_deref().unwrap_or(""), self.latitude, self.longitude, self.timezone)
    }
}

/// How many sessions are held at a location, in all and from now on
#[derive(FromRow, Serialize, Clone, Debug, PartialEq)]
pub struct LocationUsage {
    pub id: i32,
    pub sessions: i64,
    pub upcoming_sessions: i64
}

/// A location as updated, and how many upcoming sessions were changed with it
#[derive(Serialize, Debug, PartialEq)]
pub struct LocationUpdate {
    pub location: LocationPreset,
    pub sessions_updated: u64
}

fn require_admin(login: &LoginSession) -> Result<(), ApiError> {
    if login.is_admin() {
        Ok(())
    } else {
        Err(ApiError::new(Status::Forbidden, "only admins can manage locations".to_string()))
    }
}

fn validated(details: &LocationDetails) -> Result<LocationDetails, ApiError> {
    details.validate().map_err(|e| ApiError::new(Status::BadRequest, e))?;
    Ok(details.normalized())
}

/// A location's name must be unique
fn save_error(details: &LocationDetails) -> impl FnOnce(sqlx::Error) -> ApiError + '_ {
    move |e| match e.as_database_error() {
        Some(db) if db.is_unique_violation() =>
            ApiError::new(Status::Conflict, format!("There is already a location called '{}'.", details.name)),
        _ => to_internal_server_err(e)
    }
}

/// All the locations, by name
#[get("/locations")]
async fn list_locations(pool: &State<PgPool>) -> Result<Json<Vec<LocationPreset>>, ApiError> {
    query_as(AssertSqlSafe(format!("SELECT {PRESET_COLUMNS} FROM location AS l ORDER BY l.name")))
        .fetch_all(pool.inner())
        .await
        .map_err(to_internal_server_err)
        .map(Json)
}

/// How many sessions each location has. Admins only.
#[get("/locations/usage")]
async fn list_location_usage(pool: &State<PgPool>, login: LoginSession) -> Result<Json<Vec<LocationUsage>>, ApiError> {
    require_admin(&login)?;
    query_as("SELECT l.id, COUNT(s.id) AS sessions, COUNT(s.id) FILTER (WHERE s.datetime >= now()) AS upcoming_sessions
            FROM location AS l LEFT JOIN session AS s ON s.location = l.id
            GROUP BY l.id ORDER BY l.id")
        .fetch_all(pool.inner())
        .await
        .map_err(to_internal_server_err)
        .map(Json)
}

#[post("/locations", data = "<details>")]
async fn create_location(pool: &State<PgPool>, login: LoginSession, details: Json<LocationDetails>) -> Result<Created<Json<LocationPreset>>, ApiError> {
    require_admin(&login)?;
    let details = validated(&details)?;
    let location: LocationPreset = query_as(AssertSqlSafe(format!("INSERT INTO location AS l (name, address, url, latitude, longitude, timezone)
            VALUES ($1, $2, $3, $4, $5, $6) RETURNING {PRESET_COLUMNS}")))
        .bind(&details.name).bind(&details.address).bind(&details.url)
        .bind(details.latitude).bind(details.longitude).bind(&details.timezone)
        .fetch_one(pool.inner())
        .await
        .map_err(save_error(&details))?;
    append_log(pool, &Some(login.email), "CREATED LOCATION", &format!("id={}, {}", location.id, details.describe())).await?;
    Ok(Created::new(format!("/locations/{}", location.id)).body(Json(location)))
}

/// Changes a location. With update_sessions, the upcoming sessions held
/// there get its new details too; past sessions always keep theirs.
#[put("/locations/<location_id>?<update_sessions>", data = "<details>")]
async fn update_location(
    pool: &State<PgPool>, login: LoginSession, location_id: i32, update_sessions: bool, details: Json<LocationDetails>
) -> Result<Json<LocationUpdate>, ApiError> {
    require_admin(&login)?;
    let details = validated(&details)?;
    let mut tx = pool.begin().await.map_err(to_internal_server_err)?;
    let location: LocationPreset = query_as(AssertSqlSafe(format!("UPDATE location AS l
            SET name = $1, address = $2, url = $3, latitude = $4, longitude = $5, timezone = $6
            WHERE l.id = $7 RETURNING {PRESET_COLUMNS}")))
        .bind(&details.name).bind(&details.address).bind(&details.url)
        .bind(details.latitude).bind(details.longitude).bind(&details.timezone)
        .bind(location_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(save_error(&details))?
        .ok_or_else(|| ApiError::new(Status::NotFound, format!("location id {location_id} not found")))?;
    let sessions_updated = if update_sessions {
        query("UPDATE session SET location_name = l.name, location_address = l.address, location_url = l.url,
                location_latitude = l.latitude, location_longitude = l.longitude, location_timezone = l.timezone
                FROM location AS l
                WHERE l.id = $1 AND session.location = l.id AND session.datetime >= now()")
            .bind(location_id)
            .execute(&mut *tx)
            .await
            .map_err(to_internal_server_err)?
            .rows_affected()
    } else {
        0
    };
    tx.commit().await.map_err(to_internal_server_err)?;
    append_log(pool, &Some(login.email), "UPDATED LOCATION",
        &format!("id={location_id}, {}, upcoming_sessions_updated={sessions_updated}", details.describe())).await?;
    Ok(Json(LocationUpdate { location, sessions_updated }))
}

/// Deletes a location. Sessions held there keep their copy of its details.
#[delete("/locations/<location_id>")]
async fn delete_location(pool: &State<PgPool>, login: LoginSession, location_id: i32) -> Result<NoContent, ApiError> {
    require_admin(&login)?;
    let name: String = sqlx::query_scalar("DELETE FROM location WHERE id = $1 RETURNING name")
        .bind(location_id)
        .fetch_optional(pool.inner())
        .await
        .map_err(to_internal_server_err)?
        .ok_or_else(|| ApiError::new(Status::NotFound, format!("location id {location_id} not found")))?;
    append_log(pool, &Some(login.email), "DELETED LOCATION", &format!("id={location_id}, name={name}")).await?;
    Ok(NoContent)
}

#[cfg(test)]
mod tests {
    use chrono::{Days, Utc};
    use rocket::http::Status;
    use rocket::serde::json::Json;
    use rocket::State;
    use sqlx::{query, query_as, query_scalar, PgPool};

    use super::*;
    use crate::loginsession::Roles;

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

    fn gardens() -> LocationDetails {
        LocationDetails {
            name: " Piccadilly Gardens ".to_string(),
            address: Some("Piccadilly Gardens, Manchester".to_string()),
            url: Some("".to_string()),
            latitude: 53.4809,
            longitude: -2.2369,
            timezone: "Europe/London".to_string(),
        }
    }

    async fn names(pool: &PgPool) -> Vec<String> {
        list_locations(State::from(pool)).await.unwrap().0.into_iter().map(|l| l.name).collect()
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn create_list_and_delete(pool: PgPool) {
        assert_eq!(vec!["Oak Hill Park", "Trent Park"], names(&pool).await);

        create_location(State::from(&pool), login("admin"), Json(gardens())).await.unwrap();
        let location = list_locations(State::from(&pool)).await.unwrap().0.into_iter().find(|l| l.name == "Piccadilly Gardens").unwrap();
        assert_eq!(LocationPreset {
            id: location.id,
            name: "Piccadilly Gardens".to_string(),
            address: "Piccadilly Gardens, Manchester".to_string(),
            url: None,
            latitude: Some(53.4809),
            longitude: Some(-2.2369),
            timezone: "Europe/London".to_string(),
        }, location);
        assert_eq!(vec!["Oak Hill Park", "Piccadilly Gardens", "Trent Park"], names(&pool).await);

        // Names are unique
        let err = create_location(State::from(&pool), login("admin"), Json(gardens())).await.unwrap_err();
        assert_eq!((Status::Conflict, "There is already a location called 'Piccadilly Gardens'.".to_string()), (err.0, err.1.message));

        // Details are checked
        let err = create_location(State::from(&pool), login("admin"), Json(LocationDetails { timezone: "Mars/Olympus".to_string(), ..gardens() })).await.unwrap_err();
        assert_eq!((Status::BadRequest, "Unknown time zone 'Mars/Olympus'.".to_string()), (err.0, err.1.message));

        delete_location(State::from(&pool), login("admin"), location.id).await.unwrap();
        assert_eq!(vec!["Oak Hill Park", "Trent Park"], names(&pool).await);
        assert_eq!(Status::NotFound, delete_location(State::from(&pool), login("admin"), location.id).await.unwrap_err().0);

        let logged: Vec<String> = query_scalar("SELECT type FROM eventlog ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!(vec!["CREATED LOCATION", "DELETED LOCATION"], logged);
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn only_admins_manage_locations(pool: PgPool) {
        let oak_hill: i32 = query_scalar("SELECT id FROM location WHERE name = 'Oak Hill Park'").fetch_one(&pool).await.unwrap();
        for role in ["trainer", "member"] {
            assert_eq!(Status::Forbidden, create_location(State::from(&pool), login(role), Json(gardens())).await.unwrap_err().0);
            assert_eq!(Status::Forbidden, update_location(State::from(&pool), login(role), oak_hill, false, Json(gardens())).await.unwrap_err().0);
            assert_eq!(Status::Forbidden, delete_location(State::from(&pool), login(role), oak_hill).await.unwrap_err().0);
            assert_eq!(Status::Forbidden, list_location_usage(State::from(&pool), login(role)).await.unwrap_err().0);
        }
        assert_eq!(vec!["Oak Hill Park", "Trent Park"], names(&pool).await);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn update_and_its_upcoming_sessions(pool: PgPool) {
        let oak_hill: i32 = query_scalar("SELECT id FROM location WHERE name = 'Oak Hill Park'").fetch_one(&pool).await.unwrap();
        // A past and an upcoming session at Oak Hill Park, and an upcoming one at Trent Park
        for (datetime, location) in [("2020-01-01T09:00:00Z", "Oak Hill Park"), ("2999-01-01T09:00:00Z", "Oak Hill Park"), ("2999-01-01T09:00:00Z", "Trent Park")] {
            query("INSERT INTO session (datetime, duration_mins, session_type, location, location_name, location_address, location_latitude, location_longitude, location_timezone)
                    SELECT $1::timestamptz, 60, 1, l.id, l.name, l.address, l.latitude, l.longitude, l.timezone FROM location AS l WHERE l.name = $2")
                .bind(datetime).bind(location).execute(&pool).await.unwrap();
        }
        let session_locations = || {
            let pool = pool.clone();
            async move {
                query_as::<_, (String, Option<String>, Option<f64>)>("SELECT location_name, location_address, location_latitude FROM session ORDER BY id")
                    .fetch_all(&pool).await.unwrap()
            }
        };
        let usage = list_location_usage(State::from(&pool), login("admin")).await.unwrap().0;
        assert_eq!(vec![
            LocationUsage { id: oak_hill, sessions: 2, upcoming_sessions: 1 },
            LocationUsage { id: oak_hill + 1, sessions: 1, upcoming_sessions: 1 },
        ], usage);

        // Without update_sessions, sessions keep their details
        let renamed = LocationDetails { name: "Oak Hill".to_string(), address: None, latitude: 51.64, longitude: -0.156, ..gardens() };
        let update = update_location(State::from(&pool), login("admin"), oak_hill, false, Json(renamed.clone())).await.unwrap().0;
        assert_eq!(("Oak Hill", "", 0), (update.location.name.as_str(), update.location.address.as_str(), update.sessions_updated));
        assert_eq!("Oak Hill Park", session_locations().await[1].0);

        // With it, the upcoming session there changes, and the past one does not
        let update = update_location(State::from(&pool), login("admin"), oak_hill, true, Json(renamed)).await.unwrap().0;
        assert_eq!(1, update.sessions_updated);
        let sessions = session_locations().await;
        assert_eq!(("Oak Hill Park".to_string(), Some(51.6384)), (sessions[0].0.clone(), sessions[0].2));
        assert_eq!(("Oak Hill".to_string(), None, Some(51.64)), sessions[1]);
        assert_eq!("Trent Park", sessions[2].0);

        // Another location's name is taken; a missing location is not found
        let err = update_location(State::from(&pool), login("admin"), oak_hill, true, Json(LocationDetails { name: "Trent Park".to_string(), ..gardens() })).await.unwrap_err();
        assert_eq!(Status::Conflict, err.0);
        assert_eq!(Status::NotFound, update_location(State::from(&pool), login("admin"), -1, true, Json(gardens())).await.unwrap_err().0);

        // Deleted, its sessions keep their details
        delete_location(State::from(&pool), login("admin"), oak_hill).await.unwrap();
        let kept: Vec<(Option<i32>, String)> = query_as("SELECT location, location_name FROM session ORDER BY id").fetch_all(&pool).await.unwrap();
        assert_eq!((None, "Oak Hill".to_string()), kept[1]);
    }
}
