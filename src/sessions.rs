use chrono::{DateTime, Duration, FixedOffset, Utc};
use rocket::http::Status;
use rocket::response::status::{Created, NoContent};
use crate::apierror::ApiError;
use rocket::serde::json::Json;
use rocket::serde::Deserialize;
use rocket::{Route, State};
use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{query, query_as, query_scalar, Error, FromRow, PgPool, Postgres, QueryBuilder, Row};

use crate::common::{parse_opt_date, to_internal_server_err};
use crate::loginsession::LoginSession;
use crate::transaction_log::append_log;

pub fn routes() -> Vec<Route> {
    routes![
        list_sessions,
        get_session,
        create_session,
        create_sessions_batch,
        delete_session,
        list_locations,
        list_session_types,
        update_session,
    ]
}

#[derive(FromRow, Serialize, Clone, Debug, PartialEq)]
pub struct SessionType {
    pub id: i32,
    pub name: String,
    pub requires_trainer: bool,
    pub cost: i16,
    pub deprecated: bool
}

impl SessionType {
    async fn find_by_id(pool: &PgPool, id: i32) -> Result<Option<Self>, String> {
        query_as("SELECT * FROM session_type WHERE id = $1")
            .bind(id)
            .fetch_optional(pool)
            .await
            .map_err(|e| e.to_string())
    }
}

/// A session's trainer. The email address is for logged-in members only,
/// and is left out for anonymous visitors.
#[derive(Serialize, Clone, Debug)]
struct SessionTrainer {
    id: i64,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    url: Option<String>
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

/// Where a session is held. The session keeps its own copy of these details
/// (see schema.sql), copied from the location table when it is saved.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct SessionLocation {
    /// The location the details were copied from; None once it is deleted
    pub id: Option<i32>,
    pub name: String,
    pub address: String,
    pub url: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    /// IANA time zone name, e.g. "Europe/London"
    pub timezone: String
}

impl SessionLocation {
    /// The SELECT list for a session's location, from the session table
    /// aliased `s`, with each column named with `prefix`; read it back with
    /// from_row
    pub fn select_columns(prefix: &str) -> String {
        format!("s.location AS {prefix}id, s.location_name AS {prefix}name, s.location_address AS {prefix}address, \
            s.location_url AS {prefix}url, s.location_latitude AS {prefix}latitude, s.location_longitude AS {prefix}longitude, \
            s.location_timezone AS {prefix}timezone")
    }

    /// The location selected by select_columns(prefix), or None if the
    /// session has none
    pub fn from_row(row: &PgRow, prefix: &str) -> Result<Option<Self>, Error> {
        let column = |name: &str| format!("{prefix}{name}");
        let Some(name) = row.try_get::<Option<String>, _>(column("name").as_str())? else {
            return Ok(None);
        };
        Ok(Some(SessionLocation {
            id: row.try_get(column("id").as_str())?,
            name,
            address: row.try_get::<Option<String>, _>(column("address").as_str())?.unwrap_or_default(),
            url: row.try_get(column("url").as_str())?,
            latitude: row.try_get(column("latitude").as_str())?,
            longitude: row.try_get(column("longitude").as_str())?,
            timezone: row.try_get(column("timezone").as_str())?,
        }))
    }
}

#[derive(Serialize, Clone, Debug)]
struct SessionFullRecord {
    id: i64,
    datetime: DateTime<Utc>,
    duration_mins: i32,
    session_type: SessionType,
    location: Option<SessionLocation>,
    trainer: Option<SessionTrainer>,
    booked: bool,
    waitlist_rank: Option<i64>,
    attended: bool,
    rating: Option<i16>,
    comment: Option<String>,
    booking_count: i64,
    avg_rating: Option<f64>,
    count_rating_all: i64,
    count_rating_5: i64,
    count_rating_4: i64,
    count_rating_3: i64,
    count_rating_2: i64,
    count_rating_1: i64,
    max_booking_count: Option<i64>,
    min_booking_count: i64,
    attended_count: Option<i64>,
    notes: Option<String>,
    cost: i16,
    booking_deadline_duration_mins: i64,
    booking_deadline: DateTime<Utc>
}

impl FromRow<'_, PgRow> for SessionFullRecord {
    fn from_row(row: &PgRow) -> Result<Self, Error> {
        let session_id: i64 = row.try_get("id")?;
        let trainer_id: Option<i64> = row.try_get("trainer_id").ok();
        let trainer: Option<SessionTrainer> = match trainer_id {
            Some(id) => Some(SessionTrainer {
                id,
                name: row.try_get("trainer_name")?,
                // Selected only for a logged-in member (build_session_query)
                email: match row.try_get("trainer_email") {
                    Ok(email) => Some(email),
                    Err(Error::ColumnNotFound(_)) => None,
                    Err(e) => return Err(e)
                },
                url: row.try_get("trainer_url")?,
            }),
            None => None
        };

        let location = SessionLocation::from_row(row, "location_")?;

        let count_rating_5 = row.try_get::<i64, &str>("count_rating_5")?;
        let count_rating_4 = row.try_get::<i64, &str>("count_rating_4")?;
        let count_rating_3 = row.try_get::<i64, &str>("count_rating_3")?;
        let count_rating_2 = row.try_get::<i64, &str>("count_rating_2")?;
        let count_rating_1 = row.try_get::<i64, &str>("count_rating_1")?;
        let count_rating_all = count_rating_1 + count_rating_2 + count_rating_3 + count_rating_4 + count_rating_5;

        let booking_deadline_duration_mins = row.try_get("booking_deadline_mins")?;
        let datetime = row.try_get("datetime")?;
        let booking_deadline = datetime - Duration::minutes(booking_deadline_duration_mins);

        Ok(SessionFullRecord {
            id: session_id,
            datetime,
            duration_mins: row.try_get("duration_mins")?,
            session_type: SessionType{
                id: row.try_get("session_type_id")?,
                name: row.try_get("session_type_name")?,
                requires_trainer: row.try_get("session_type_requires_trainer").ok().unwrap_or(true),
                cost: row.try_get("session_type_cost")?,
                deprecated: row.try_get("session_type_deprecated")?
            },
            location,
            trainer,
            booked: row.try_get("booked").ok().unwrap_or(false),
            waitlist_rank: row.try_get("waitlist_rank").ok(),
            attended: row.try_get("attended").ok().unwrap_or(false),
            rating: row.try_get("rating").ok(),
            comment: row.try_get("comment").ok(),
            booking_count: row.try_get("booking_count")?,
            avg_rating: row.try_get("avg_rating")?,
            count_rating_all, count_rating_5, count_rating_4, count_rating_3, count_rating_2, count_rating_1,
            max_booking_count: row.try_get("max_booking_count").ok(),
            min_booking_count: row.try_get("min_booking_count")?,
            attended_count: row.try_get("attended_count").ok(),
            notes: row.try_get("notes").ok(),
            cost: row.try_get("cost")?,
            booking_deadline_duration_mins,
            booking_deadline
        })
    }
}

#[derive(Deserialize, Debug)]
struct NewSession {
    datetime: DateTime<Utc>,
    duration_mins: i32,
    session_type_id: i32,
    /// The location table entry the session is held at. Its details are
    /// copied onto the session each time it is saved. With neither this nor
    /// location the session has no location.
    location_id: Option<i32>,
    /// Somewhere not in the location table, instead of location_id
    #[serde(default)]
    location: Option<NewSessionLocation>,
    trainer_id: Option<i64>,
    max_bookings: Option<i64>,
    /// The fewest bookings the session should have. Optional so that older
    /// clients can leave it out: a new session then gets the default for its
    /// cost (NewSession::min_bookings_or_default) and an updated one keeps its
    /// current minimum.
    #[serde(default)]
    min_bookings: Option<i64>,
    notes: Option<String>,
    cost: i16,
    booking_deadline_mins: i64
}

/// Where a session is held, when it is not in the location table
#[derive(Deserialize, Debug, Clone)]
struct NewSessionLocation {
    name: String,
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    url: Option<String>,
    latitude: f64,
    longitude: f64,
    /// IANA time zone name, e.g. "Europe/London"
    timezone: String
}

const MAX_LOCATION_NAME_CHARS: usize = 255;
const MAX_LOCATION_ADDRESS_CHARS: usize = 1023;

impl NewSessionLocation {
    /// With text trimmed, and blank optional text left out
    fn normalized(&self) -> Self {
        let optional = |text: &Option<String>| text.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string);
        NewSessionLocation {
            name: self.name.trim().to_string(),
            address: optional(&self.address),
            url: optional(&self.url),
            timezone: self.timezone.trim().to_string(),
            ..*self
        }
    }

    fn validate(&self) -> Result<(), String> {
        let location = self.normalized();
        if location.name.is_empty() || location.name.chars().count() > MAX_LOCATION_NAME_CHARS {
            return Err(format!("The location's name must have 1 to {MAX_LOCATION_NAME_CHARS} characters."));
        }
        if location.address.is_some_and(|a| a.chars().count() > MAX_LOCATION_ADDRESS_CHARS) {
            return Err(format!("The location's address must have at most {MAX_LOCATION_ADDRESS_CHARS} characters."));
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
}

/// The minimum number of bookings for a new paid session that does not give one
const DEFAULT_MIN_BOOKINGS_PAID: i64 = 3;
/// The minimum number of bookings for a new free session that does not give one
const DEFAULT_MIN_BOOKINGS_FREE: i64 = 0;

impl NewSession {
    fn min_bookings_or_default(&self) -> i64 {
        self.min_bookings.unwrap_or(if self.cost > 0 { DEFAULT_MIN_BOOKINGS_PAID } else { DEFAULT_MIN_BOOKINGS_FREE })
    }

    async fn validate(self: &Self, pool: &PgPool) -> Result<(), String> {
        if let Some(min_bookings) = self.min_bookings {
            if min_bookings < 0 {
                return Err("Minimum bookings must not be negative.".to_string());
            }
            if let Some(max_bookings) = self.max_bookings {
                if min_bookings > max_bookings {
                    return Err(format!("Minimum bookings ({min_bookings}) cannot be more than maximum bookings ({max_bookings})."));
                }
            }
        }
        if let Some(location) = &self.location {
            if self.location_id.is_some() {
                return Err("Give either location_id or location, not both.".to_string());
            }
            location.validate()?;
        }
        if let Some(location_id) = self.location_id {
            let exists: bool = query_scalar("SELECT EXISTS (SELECT 1 FROM location WHERE id = $1)")
                .bind(location_id)
                .fetch_one(pool)
                .await
                .map_err(|e| e.to_string())?;
            if !exists {
                return Err(format!("Location not found with id {location_id}"));
            }
        }
        if self.trainer_id.is_none() {
            let session_type: SessionType = SessionType::find_by_id(pool, self.session_type_id)
                .await?
                .ok_or(format!("Session type not found with id {}", self.session_type_id))?;
            if session_type.requires_trainer {
                return Err(format!("Sessions of type '{}' require a trainer.", session_type.name));
            }
        }
        Ok(())
    }
}

/// Inserts a NewSession (bound by bind_new_session). The location's details
/// are copied from the location table entry given by location_id ($10), or
/// else taken from location ($11 to $16): a validated NewSession never has
/// both, so COALESCE picks whichever there is.
const INSERT_SESSION_SQL: &str = "INSERT INTO session (datetime, duration_mins, session_type, trainer, max_booking_count, notes, cost, booking_deadline_mins, min_booking_count,
        location, location_name, location_address, location_url, location_latitude, location_longitude, location_timezone)
    SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9,
        l.id, COALESCE(l.name, $11), COALESCE(l.address, $12), COALESCE(l.url, $13),
        COALESCE(l.latitude, $14), COALESCE(l.longitude, $15), COALESCE(l.timezone, $16)
    FROM (VALUES (1)) AS one LEFT JOIN location AS l ON l.id = $10
    RETURNING id";

/// The custom location's columns, in the order INSERT_SESSION_SQL and
/// update_session take them, all null if there is none
type CustomLocationColumns = (Option<String>, Option<String>, Option<String>, Option<f64>, Option<f64>, Option<String>);

impl NewSession {
    fn custom_location_columns(&self) -> CustomLocationColumns {
        match self.location.as_ref().map(NewSessionLocation::normalized) {
            Some(l) => (Some(l.name), l.address, l.url, Some(l.latitude), Some(l.longitude), Some(l.timezone)),
            None => (None, None, None, None, None, None),
        }
    }
}

fn bind_new_session<'q, O>(
    query: sqlx::query::QueryScalar<'q, Postgres, O, sqlx::postgres::PgArguments>,
    new_session: &'q NewSession
) -> sqlx::query::QueryScalar<'q, Postgres, O, sqlx::postgres::PgArguments> {
    let custom = new_session.custom_location_columns();
    query
        .bind(&new_session.datetime)
        .bind(&new_session.duration_mins)
        .bind(&new_session.session_type_id)
        .bind(&new_session.trainer_id)
        .bind(&new_session.max_bookings)
        .bind(&new_session.notes)
        .bind(&new_session.cost)
        .bind(&new_session.booking_deadline_mins)
        .bind(new_session.min_bookings_or_default())
        .bind(&new_session.location_id)
        .bind(custom.0).bind(custom.1).bind(custom.2).bind(custom.3).bind(custom.4).bind(custom.5)
}

/// The longest period anyone but an admin can list sessions for at once
const MAX_LISTING_DAYS: i64 = 31;

/// Sessions between `from` and `to`. Admins can leave either out; anyone
/// else, including anonymous visitors, must give both, at most
/// MAX_LISTING_DAYS apart.
#[get("/sessions?<from>&<to>&<trainer_id>&<attended>")]
async fn list_sessions(
    pool: &State<PgPool>,
    login: Option<LoginSession>,
    from: Option<String>, to: Option<String>, trainer_id: Option<i64>, attended: bool
) -> Result<Json<Vec<SessionFullRecord>>, ApiError> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::default();
    let is_admin = login.as_ref().map_or(false, |c| c.has_role("admin"));
    let uid: Option<i64> = login.as_ref().map(|c| c.uid);

    if attended && !is_admin {
        return Err(ApiError::new(Status::Forbidden, "attendance data only available to admins".to_string()));
    }
    let from = parse_opt_date(from)?;
    let to = parse_opt_date(to)?;
    if !is_admin {
        match (from, to) {
            (Some(from), Some(to)) if to - from <= Duration::days(MAX_LISTING_DAYS) => {},
            _ => return Err(ApiError::new(Status::UnprocessableEntity,
                format!("from and to are required, at most {MAX_LISTING_DAYS} days apart")))
        }
    }
    build_session_query(uid, from, to, trainer_id, attended, &mut qb)?;
    qb.push(" ORDER BY s.datetime ASC");

    let sessions = qb.build_query_as()
        .fetch_all(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    Ok(Json(sessions))
}

/// One session. Anyone can view it, so that a link to a session's page can
/// be shared; the logged-in member's booking, waitlist place and feedback
/// are included for them.
#[get("/sessions/<session_id>?<attended>")]
async fn get_session(
    pool: &State<PgPool>, login: Option<LoginSession>,
    session_id: i64, attended: bool
) -> Result<Json<SessionFullRecord>, ApiError> {
    if attended && !login.as_ref().map_or(false, |c| c.has_role("admin")) {
        return Err(ApiError::new(Status::Forbidden, "attendance data only available to admins".to_string()));
    }
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::default();
    build_session_query(login.as_ref().map(|c| c.uid), None, None, None, attended, &mut qb)?;
    qb.push(" WHERE s.id = ");
    qb.push_bind(session_id);

    qb.build_query_as()
        .fetch_optional(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::NotFound, format!("session with id {} not found", session_id)))
        .map(|r| Json(r))
}

fn build_session_query(
    booking_person_id: Option<i64>,
    parsed_from: Option<DateTime<FixedOffset>>,
    parsed_to: Option<DateTime<FixedOffset>>,
    trainer_id: Option<i64>,
    show_attended: bool,
    qb: &mut QueryBuilder<Postgres>
) -> Result<(), ApiError> {
    qb.push("SELECT s.id, s.datetime, s.duration_mins, s.notes, s.cost, s.booking_deadline_mins,
        t.id AS session_type_id, t.name AS session_type_name, t.requires_trainer AS session_type_requires_trainer, t.cost AS session_type_cost, t.deprecated AS session_type_deprecated, ");
    qb.push(SessionLocation::select_columns("location_"));
    qb.push(",
        trainer.id AS trainer_id, trainer.name AS trainer_name, trainer.url AS trainer_url,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id) AS booking_count, s.max_booking_count AS max_booking_count, s.min_booking_count,
        (SELECT CAST(AVG(rating) AS FLOAT8) FROM booking WHERE booking.session_id = s.id) AS avg_rating,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id AND rating = 5) AS count_rating_5,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id AND rating = 4) AS count_rating_4,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id AND rating = 3) AS count_rating_3,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id AND rating = 2) AS count_rating_2,
        (SELECT COUNT(*) FROM booking WHERE booking.session_id = s.id AND rating = 1) AS count_rating_1");

    if show_attended {
        qb.push(", (SELECT COUNT(*) from booking WHERE booking.session_id = s.id AND booking.attended = true) AS attended_count");
    }

    if let Some(booking_person_id) = booking_person_id {
        // The trainer's email address is not for anonymous visitors
        qb.push(", trainer.email AS trainer_email");

        qb.push(", CASE WHEN EXISTS (SELECT 1 FROM booking WHERE booking.session_id = s.id AND booking.person_id = ");
        qb.push_bind(booking_person_id);
        qb.push(") THEN true ELSE false END AS booked");

        qb.push(", CASE WHEN EXISTS (SELECT 1 FROM booking WHERE booking.session_id = s.id AND booking.attended = true AND booking.person_id = ");
        qb.push_bind(booking_person_id);
        qb.push(") THEN true ELSE false END AS attended");

        qb.push(", bp.rating, bp.comment");

        qb.push(", (SELECT waitlist_rank FROM (SELECT ROW_NUMBER() OVER (ORDER BY w.id ASC) AS waitlist_rank, person_id, session_id FROM waitlist w WHERE w.session_id = s.id ORDER BY w.id ASC) AS waitlist_sub WHERE waitlist_sub.person_id = ");
        qb.push_bind(booking_person_id);
        qb.push(")");
    }

    qb.push(" FROM session as s \
        INNER JOIN session_type AS t ON s.session_type = t.id \
        LEFT JOIN person AS trainer ON s.trainer = trainer.id");

    if let Some(booking_person_id) = booking_person_id {
        qb.push(" LEFT JOIN LATERAL (SELECT b.rating, b.comment FROM booking AS b WHERE b.session_id = s.id AND b.person_id = ");
        qb.push_bind(booking_person_id);
        qb.push(") AS bp ON 1=1");
    }

    let mut operator: String = " WHERE".to_string();
    if let Some(from) = parsed_from {
        qb.push(operator + " s.datetime >= ");
        qb.push_bind(from);
        operator = " AND".to_string();
    }
    if let Some(to) = parsed_to {
        qb.push(operator + " s.datetime <= ");
        qb.push_bind(to);
        operator = " AND".to_string();
    }
    if let Some(trainer_id) = trainer_id {
        qb.push(operator + " trainer.id = ");
        qb.push_bind(trainer_id);
    }
    Ok(())
}

#[post("/sessions", data="<new_session>")]
async fn create_session(
    pool:  &State<PgPool>,
    login: LoginSession,
    new_session: Json<NewSession>
) -> Result<Created<Json<i64>>, ApiError> {
    // Admins can create any session. Trainers can only create sessions with themselves as the trainer.
    // Nobody else can create sessions.
    if !login.has_role("admin") {
        if login.has_role("trainer") {
            if !Some(login.uid).eq(&new_session.trainer_id) {
                return Err(ApiError::new(Status::Forbidden, "trainers can only create sessions for themselves".to_string()));
            }
        } else {
            return Err(ApiError::new(Status::Forbidden, "only admins or trainers can create sessions".to_string()));
        }
    }

    new_session.validate(pool)
        .await
        .map_err(|e| ApiError::new(Status::BadRequest, e.to_string()))?;

    let id: i64 = bind_new_session(query_scalar(INSERT_SESSION_SQL), &new_session)
        .fetch_one(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    info!("Created session id {}", id);
    Ok(Created::new(format!("/sessions/{}", id)).body(Json(id)))
}

#[post("/sessions/batch", data="<new_sessions>")]
async fn create_sessions_batch(
    pool:  &State<PgPool>,
    login: LoginSession,
    new_sessions: Json<Vec<NewSession>>
) -> Result<Created<Json<Vec<i64>>>, ApiError> {
    if new_sessions.is_empty() {
        return Err(ApiError::new(Status::BadRequest, "at least one session is required".to_string()));
    }

    // Same rules as single creation: admins can create any session, trainers only
    // sessions with themselves as the trainer.
    if !login.has_role("admin") {
        if login.has_role("trainer") {
            if new_sessions.iter().any(|s| !Some(login.uid).eq(&s.trainer_id)) {
                return Err(ApiError::new(Status::Forbidden, "trainers can only create sessions for themselves".to_string()));
            }
        } else {
            return Err(ApiError::new(Status::Forbidden, "only admins or trainers can create sessions".to_string()));
        }
    }

    // Validate every row before inserting anything
    for (index, new_session) in new_sessions.iter().enumerate() {
        new_session.validate(pool)
            .await
            .map_err(|e| ApiError::new(Status::BadRequest, format!("Row {}: {}", index + 1, e)))?;
    }

    // All-or-nothing: insert every session in a single transaction
    let mut tx = pool.begin()
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    let mut ids: Vec<i64> = Vec::with_capacity(new_sessions.len());
    for (index, new_session) in new_sessions.iter().enumerate() {
        let id = bind_new_session(query_scalar(INSERT_SESSION_SQL), new_session)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| ApiError::new(Status::InternalServerError, format!("Row {}: {}", index + 1, e)))?;
        ids.push(id);
    }
    tx.commit()
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    info!("Created {} sessions with ids {:?}", ids.len(), ids);
    Ok(Created::new("/sessions".to_string()).body(Json(ids)))
}

/// Deletes the session, with its bookings, waitlist and attendance records,
/// and refunds the credits members spent on their bookings. Admins can
/// delete any session, trainers only their own.
#[delete("/sessions/<session_id>")]
async fn delete_session(pool: &State<PgPool>, login: LoginSession, session_id: i64) -> Result<NoContent, ApiError> {
    if !login.is_admin() && !login.has_role("trainer") {
        return Err(ApiError::new(Status::Forbidden, "only admins and trainers can delete sessions".to_string()));
    }
    let mut tx = pool.begin().await.map_err(to_internal_server_err)?;

    // Lock the booked members, then the session, in the order that booking
    // takes them, so that a booking made meanwhile can neither deadlock with
    // this nor be added after the refunds and deleted unrefunded
    query("SELECT id FROM person WHERE id IN (SELECT person_id FROM booking WHERE session_id = $1) ORDER BY id FOR UPDATE")
        .bind(session_id)
        .execute(&mut *tx)
        .await
        .map_err(to_internal_server_err)?;
    let mut qb = QueryBuilder::new("SELECT s.datetime, t.name FROM session AS s JOIN session_type AS t ON s.session_type = t.id WHERE s.id = ");
    qb.push_bind(session_id);
    if !login.is_admin() {
        qb.push(" AND s.trainer = ");
        qb.push_bind(login.uid);
    }
    qb.push(" FOR UPDATE OF s");
    let (datetime, session_type): (DateTime<Utc>, String) = qb.build_query_as()
        .fetch_optional(&mut *tx)
        .await
        .map_err(to_internal_server_err)?
        .ok_or_else(|| ApiError::new(Status::NotFound, format!("session id {} not found, or not deletable by current user", session_id)))?;

    // Delete the bookings, giving back the credits spent on them
    let refunds: Vec<(String, String, i64)> = query_as("WITH deleted AS (
                DELETE FROM booking WHERE session_id = $1 RETURNING person_id, credits_used
            ), refunds AS (
                SELECT person_id, SUM(credits_used) AS credits FROM deleted WHERE credits_used > 0 GROUP BY person_id
            )
            UPDATE person AS p SET credits = p.credits + r.credits
            FROM refunds AS r WHERE p.id = r.person_id
            RETURNING p.name, p.email, r.credits")
        .bind(session_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(to_internal_server_err)?;

    query("DELETE FROM session WHERE id = $1")
        .bind(session_id)
        .execute(&mut *tx)
        .await
        .map_err(to_internal_server_err)?;
    tx.commit().await.map_err(to_internal_server_err)?;
    info!("Deleted session id {}, refunding {} member(s)", session_id, refunds.len());

    let originator = Some(login.email);
    let session_detail = format!("session id={}, type={}, datetime={}", session_id, session_type, datetime);
    append_log(pool, &originator, "DELETED SESSION", &session_detail).await?;
    for (name, email, credits) in refunds {
        append_log(pool, &originator, "REFUNDED CREDITS",
            &format!("person={} <{}>, credits_refunded={}, for deleted {}", name, email, credits, session_detail)).await?;
    }

    Ok(NoContent)
}

#[put("/sessions/<session_id>", data="<new_session>")]
async fn update_session(
    pool: &State<PgPool>,
    login: LoginSession,
    session_id: i64,
    new_session: Json<NewSession>
) -> Result<NoContent, ApiError> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("UPDATE session SET datetime = ");
    qb.push_bind(new_session.datetime);

    qb.push(", duration_mins = ");
    qb.push_bind(new_session.duration_mins);

    qb.push(", session_type = ");
    qb.push_bind(new_session.session_type_id);

    // Copies the details of the location table entry, or else takes the
    // custom location's (as INSERT_SESSION_SQL does); with neither they are
    // all set to null
    let custom = new_session.custom_location_columns();
    qb.push(", (location, location_name, location_address, location_url, location_latitude, location_longitude, location_timezone) = \
        (SELECT l.id, COALESCE(l.name, ");
    qb.push_bind(custom.0);
    qb.push("), COALESCE(l.address, ");
    qb.push_bind(custom.1);
    qb.push("), COALESCE(l.url, ");
    qb.push_bind(custom.2);
    qb.push("), COALESCE(l.latitude, ");
    qb.push_bind(custom.3);
    qb.push("), COALESCE(l.longitude, ");
    qb.push_bind(custom.4);
    qb.push("), COALESCE(l.timezone, ");
    qb.push_bind(custom.5);
    qb.push(") FROM (VALUES (1)) AS one LEFT JOIN location AS l ON l.id = ");
    qb.push_bind(new_session.location_id);
    qb.push(")");

    qb.push(", trainer = ");
    qb.push_bind(new_session.trainer_id);

    qb.push(", max_booking_count = ");
    qb.push_bind(new_session.max_bookings);

    if let Some(min_bookings) = new_session.min_bookings {
        qb.push(", min_booking_count = ");
        qb.push_bind(min_bookings);
    }

    qb.push(", cost = ");
    qb.push_bind(new_session.cost);

    qb.push(", booking_deadline_mins = ");
    qb.push_bind(new_session.booking_deadline_mins);

    qb.push(", notes = ");
    qb.push_bind(&new_session.notes);

    qb.push(" WHERE id = ");
    qb.push_bind(session_id);

    if !login.has_role("admin") {
        if login.has_role("trainer") {
            qb.push(" AND trainer = ");
            qb.push_bind(login.uid);
        } else {
            return Err(ApiError::new(Status::NotFound, "only admins and trainers can update sessions".to_string()));
        }
    }
    qb.push(" RETURNING id");

    new_session.validate(pool)
        .await
        .map_err(|e| ApiError::new(Status::BadRequest, e.to_string()))?;

    let id: i64 = qb.build()
        .fetch_optional(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::NotFound, format!("session id {} not found, or not updatable by current user", session_id)))?
        .try_get("id").map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    info!("Updating session id {} with data {:?}", id, new_session);
    Ok(NoContent)
}

#[get("/locations")]
async fn list_locations(pool: &State<PgPool>) -> Result<Json<Vec<LocationPreset>>, ApiError> {
    query_as("SELECT id, name, address, url, latitude, longitude, timezone FROM location")
        .fetch_all(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))
        .map(|v| Json(v))
}

#[get("/session_types?<deprecated>")]
async fn list_session_types(pool: &State<PgPool>, deprecated: Option<bool>) -> Result<Json<Vec<SessionType>>, ApiError> {
    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("SELECT id, name, requires_trainer, cost, deprecated FROM session_type");
    if let Some(deprecated) = deprecated {
        qb.push(" WHERE deprecated = ");
        qb.push_bind(deprecated);
    }
    qb.push(" ORDER BY requires_trainer DESC, name");

    qb.build_query_as()
        .fetch_all(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))
        .map(Json::from)
}

#[cfg(test)]
mod tests {
    use chrono::{Days, Utc};
    use rocket::http::Status;
    use rocket::serde::json::{serde_json, Json};
    use rocket::State;
    use sqlx::{query, query_as, query_scalar, AssertSqlSafe, PgPool, Postgres};
    use crate::{loginsession::{LoginSession, Roles}, sessions::{create_session, create_sessions_batch, delete_session, get_session, list_sessions, update_session, NewSession, NewSessionLocation, SessionLocation, DEFAULT_MIN_BOOKINGS_FREE, DEFAULT_MIN_BOOKINGS_PAID}, users::UserLoginRecord};

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn browse_sessions_not_logged_in(pool: PgPool) {
        query_scalar::<Postgres, i64>("insert into session (datetime, duration_mins, session_type) values ('2025-01-01 00:00:00+0', 60, 1) returning id")
            .fetch_one(&pool)
            .await.unwrap();
        let sessions = list_sessions(State::from(&pool), None, Some("2025-01-01T00:00:00Z".to_string()), Some("2025-01-01T23:59:59Z".to_string()), None, false).await.unwrap();
        assert_eq!(1, sessions.len());
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn get_session_logged_in_or_not(pool: PgPool) {
        let session_id: i64 = query_scalar("SELECT id FROM session").fetch_one(&pool).await.unwrap();
        let member: i64 = query_scalar("SELECT id FROM person WHERE email = 'user2@example.com'").fetch_one(&pool).await.unwrap();
        query("INSERT INTO booking (person_id, session_id, credits_used) VALUES ($1, $2, 0)")
            .bind(member).bind(session_id).execute(&pool).await.unwrap();

        // A visitor sees the session, but not as booked, and no attendance
        // nor the trainer's email address
        let session = get_session(State::from(&pool), None, session_id, false).await.unwrap().0;
        assert_eq!(session_id, session.id);
        let trainer = serde_json::to_value(&session.trainer).unwrap();
        let mut keys: Vec<&String> = trainer.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(vec!["id", "name", "url"], keys);
        assert_eq!(1, session.booking_count);
        assert!(!session.booked);
        let err = get_session(State::from(&pool), None, session_id, true).await.unwrap_err();
        assert_eq!(Status::Forbidden, err.0);

        // The member sees their booking, and the trainer's email address
        let session = get_session(State::from(&pool), Some(create_login(member, "user2", "")), session_id, false).await.unwrap().0;
        assert!(session.booked);
        assert_eq!("user1@example.com", serde_json::to_value(&session.trainer).unwrap()["email"]);

        // The same goes for the session list
        let listed = list_sessions(State::from(&pool), None, Some("2025-01-01T00:00:00Z".to_string()), Some("2025-01-01T23:59:59Z".to_string()), None, false).await.unwrap().0;
        assert!(serde_json::to_value(&listed[0].trainer).unwrap().get("email").is_none());

        let err = get_session(State::from(&pool), None, session_id + 1000, false).await.unwrap_err();
        assert_eq!(Status::NotFound, err.0);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn delete_session_refunds_credits(pool: PgPool) {
        let person = |email: &'static str| {
            let pool = pool.clone();
            async move { query_as::<_, (i64, i16)>("SELECT id, credits FROM person WHERE email = $1").bind(email).fetch_one(&pool).await.unwrap() }
        };
        let session_id: i64 = query_scalar("SELECT id FROM session").fetch_one(&pool).await.unwrap();
        let (session_trainer, _) = person("user1@example.com").await;
        let (other_trainer, _) = person("trainer@example.com").await;
        let (paid, paid_credits) = person("user2@example.com").await;
        let (free, free_credits) = person("admin@example.com").await;
        query("INSERT INTO booking (person_id, session_id, credits_used) VALUES ($1, $3, 1), ($2, $3, 0)")
            .bind(paid).bind(free).bind(session_id).execute(&pool).await.unwrap();
        query("INSERT INTO waitlist (person_id, session_id) VALUES ($1, $2)").bind(other_trainer).bind(session_id).execute(&pool).await.unwrap();

        // Another trainer cannot delete it, and nothing is refunded
        let err = delete_session(State::from(&pool), create_login(other_trainer, "trainer", "trainer"), session_id).await.unwrap_err();
        assert_eq!(Status::NotFound, err.0);
        assert_eq!(paid_credits, person("user2@example.com").await.1);

        // The session's own trainer can; only the credits spent come back
        delete_session(State::from(&pool), create_login(session_trainer, "user1", "trainer"), session_id).await.unwrap();
        assert_eq!(paid_credits + 1, person("user2@example.com").await.1);
        assert_eq!(free_credits, person("admin@example.com").await.1);
        let remaining: i64 = query_scalar("SELECT (SELECT COUNT(*) FROM session) + (SELECT COUNT(*) FROM booking) + (SELECT COUNT(*) FROM waitlist)")
            .fetch_one(&pool).await.unwrap();
        assert_eq!(0, remaining);

        let logged: Vec<(String, String)> = query_as("SELECT type, detail FROM eventlog ORDER BY id").fetch_all(&pool).await.unwrap();
        let session_detail = format!("session id={session_id}, type=HIIT, datetime=2025-01-01 09:00:00 UTC");
        assert_eq!(vec![
            ("DELETED SESSION".to_string(), session_detail.clone()),
            ("REFUNDED CREDITS".to_string(), format!("person=user2 <user2@example.com>, credits_refunded=1, for deleted {session_detail}")),
        ], logged);
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn session_list_range_required_except_for_admins(pool: PgPool) {
        query("insert into session (datetime, duration_mins, session_type) values ('2025-01-01 00:00:00+0', 60, 1), ('2026-01-01 00:00:00+0', 60, 1)")
            .execute(&pool).await.unwrap();
        let date = |s: &str| Some(s.to_string());
        let list = |login: Option<LoginSession>, from: Option<String>, to: Option<String>| {
            let pool = pool.clone();
            async move { list_sessions(State::from(&pool), login, from, to, None, false).await.map(|s| s.0.len()) }
        };
        let member = Some(create_login(1, "member", "member"));
        let admin = Some(create_login(2, "admin", "admin"));

        for login in [None, member] {
            // Missing either end, or longer than allowed
            for (from, to) in [(None, None), (date("2025-01-01T00:00:00Z"), None), (None, date("2025-01-31T00:00:00Z")),
                               (date("2024-12-31T00:00:00Z"), date("2025-02-01T00:00:00Z"))] {
                let err = list(login.clone(), from.clone(), to.clone()).await.unwrap_err();
                assert_eq!(Status::UnprocessableEntity, err.0, "{from:?} to {to:?}");
            }
            // Exactly the longest range allowed
            assert_eq!(Ok(1), list(login.clone(), date("2024-12-31T00:00:00Z"), date("2025-01-31T00:00:00Z")).await);
        }

        // Admins can list everything, e.g. for the sessions report
        assert_eq!(Ok(2), list(admin.clone(), None, None).await);
        assert_eq!(Ok(1), list(admin, date("2025-06-01T00:00:00Z"), None).await);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn session_list_includes_waitlist_rank(pool: PgPool) {
        let user1 = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();

        // Session with no waitlist
        let login = create_login(user1.id, &user1.name, "member");
        let session= list_sessions(
            State::from(&pool),
            Some(login.clone()),
            Some("2025-01-01T00:00:00Z".to_string()),
            Some("2025-01-01T23:59:59Z".to_string()),
            None,
            false
        ).await.unwrap().0.into_iter().next().unwrap();
        assert_eq!(None, session.waitlist_rank, "waitlist rank should be null (not on waitlist)");

        // Add 1 other member and ourselves to the waitlist
        query("INSERT INTO waitlist (person_id, session_id) SELECT p.id, $1 FROM person AS p WHERE p.email = 'user2@example.com'")
            .bind(session.id)
            .execute(&pool).await.unwrap();
        query("INSERT INTO waitlist (person_id, session_id) VALUES ($1, $2)")
            .bind(user1.id)
            .bind(session.id)
            .execute(&pool).await.unwrap();

        // Requery sessions
        let session= list_sessions(
            State::from(&pool),
            Some(login),
            Some("2025-01-01T00:00:00Z".to_string()),
            Some("2025-01-01T23:59:59Z".to_string()),
            None,
            false
        ).await.unwrap().0.into_iter().next().unwrap();
        assert_eq!(Some(2), session.waitlist_rank, "waitlist rank should be 2nd");

    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn session_feedback(pool: PgPool) {
        let user1 = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let user2 = UserLoginRecord::load_by_email(&pool, "user2@example.com").await.unwrap().unwrap();
        let session_id: i64 = query_scalar("SELECT id FROM session")
            .fetch_one(&pool)
            .await.unwrap();
        query("INSERT INTO booking (person_id, session_id, attended, rating, comment) VALUES ($1, $2, true, 3, 'not too bad') RETURNING session_id")
            .bind(user1.id).bind(session_id)
            .fetch_one(&pool)
            .await.unwrap();
        query("INSERT INTO booking (person_id, session_id, attended, rating, comment) VALUES ($1, $2, true, 4, 'pretty good') RETURNING session_id")
            .bind(user2.id).bind(session_id)
            .fetch_one(&pool)
            .await.unwrap();


        let login = create_login(user1.id, &user1.name, "member");
        let session= list_sessions(
            State::from(&pool),
            Some(login.clone()),
            Some("2025-01-01T00:00:00Z".to_string()),
            Some("2025-01-01T23:59:59Z".to_string()),
            None,
            false
        ).await.unwrap().0.into_iter().next().unwrap();
        assert_eq!(Some(3.5), session.avg_rating);
        assert_eq!(0, session.count_rating_1);
        assert_eq!(0, session.count_rating_2);
        assert_eq!(1, session.count_rating_3);
        assert_eq!(1, session.count_rating_4);
        assert_eq!(0, session.count_rating_5);
        assert_eq!(Some(3), session.rating);
        assert_eq!(Some("not too bad".to_string()), session.comment);
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn session_with_booking_deadline(pool: PgPool) {
        query_scalar::<Postgres, i64>("insert into session (datetime, duration_mins, session_type, booking_deadline_mins) values ('2025-01-01 00:00:00+0', 60, 1, 120) returning id")
            .fetch_one(&pool)
            .await.unwrap();
        let sessions = list_sessions(State::from(&pool), None, Some("2025-01-01T00:00:00Z".to_string()), Some("2025-01-01T23:59:59Z".to_string()), None, false).await.unwrap();
        assert_eq!(1, sessions.len());

        let session = sessions.get(0).unwrap();
        assert_eq!("2025-01-01 00:00:00 UTC", session.datetime.to_string());
        assert_eq!(120, session.booking_deadline_duration_mins);
        assert_eq!("2024-12-31 22:00:00 UTC", session.booking_deadline.to_string());
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn batch_create_sessions_as_admin(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = create_login(trainer.id, &trainer.name, "admin");

        let rows = vec![
            new_session_row("2025-06-01T08:00:00Z", 1, Some(trainer.id)),
            new_session_row("2025-06-01T09:00:00Z", 2, Some(trainer.id)),
        ];
        create_sessions_batch(State::from(&pool), login, Json(rows)).await.unwrap();

        let count: i64 = query_scalar("SELECT count(*) FROM session")
            .fetch_one(&pool)
            .await.unwrap();
        assert_eq!(2, count);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn batch_create_rolls_back_on_failure(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = create_login(trainer.id, &trainer.name, "admin");

        // Second row references a session type that doesn't exist; the trainer being
        // set means it passes validation and only fails at insert time.
        let rows = vec![
            new_session_row("2025-06-01T08:00:00Z", 1, Some(trainer.id)),
            new_session_row("2025-06-01T09:00:00Z", 9999, Some(trainer.id)),
        ];
        let err = create_sessions_batch(State::from(&pool), login, Json(rows)).await.unwrap_err();
        assert_eq!(Status::InternalServerError, err.0);
        assert!(err.1.message.starts_with("Row 2:"), "error should name the failing row: {}", err.1.message);

        let count: i64 = query_scalar("SELECT count(*) FROM session")
            .fetch_one(&pool)
            .await.unwrap();
        assert_eq!(0, count, "no sessions should be created when any row fails");
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn batch_create_rejects_empty_list(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = create_login(trainer.id, &trainer.name, "admin");

        let err = create_sessions_batch(State::from(&pool), login, Json(vec![])).await.unwrap_err();
        assert_eq!(Status::BadRequest, err.0);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn batch_create_trainer_only_for_self(pool: PgPool) {
        let user1 = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let user2 = UserLoginRecord::load_by_email(&pool, "user2@example.com").await.unwrap().unwrap();
        let login = create_login(user1.id, &user1.name, "trainer");

        let rows = vec![
            new_session_row("2025-06-01T08:00:00Z", 1, Some(user1.id)),
            new_session_row("2025-06-01T09:00:00Z", 1, Some(user2.id)),
        ];
        let err = create_sessions_batch(State::from(&pool), login, Json(rows)).await.unwrap_err();
        assert_eq!(Status::Forbidden, err.0);

        let count: i64 = query_scalar("SELECT count(*) FROM session")
            .fetch_one(&pool)
            .await.unwrap();
        assert_eq!(0, count);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn min_bookings_default_and_update(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = || create_login(trainer.id, &trainer.name, "admin");
        let min_bookings = |id: i64| {
            let pool = pool.clone();
            async move { query_scalar::<_, i64>("SELECT min_booking_count FROM session WHERE id = $1").bind(id).fetch_one(&pool).await.unwrap() }
        };

        // Left out, a new session gets the default minimum for its cost
        let last_id = || {
            let pool = pool.clone();
            async move { query_scalar::<_, i64>("SELECT MAX(id) FROM session").fetch_one(&pool).await.unwrap() }
        };
        create_session(State::from(&pool), login(), Json(new_session_row("2025-06-01T08:00:00Z", 1, Some(trainer.id)))).await.unwrap();
        assert_eq!(DEFAULT_MIN_BOOKINGS_PAID, min_bookings(last_id().await).await);
        create_sessions_batch(State::from(&pool), login(), Json(vec![
            new_session_row("2025-06-02T08:00:00Z", 1, Some(trainer.id)),
            NewSession { cost: 0, ..new_session_row("2025-06-02T09:00:00Z", 1, Some(trainer.id)) },
        ])).await.unwrap();
        let last = last_id().await;
        assert_eq!(DEFAULT_MIN_BOOKINGS_PAID, min_bookings(last - 1).await);
        assert_eq!(DEFAULT_MIN_BOOKINGS_FREE, min_bookings(last).await);
        create_session(State::from(&pool), login(), Json(NewSession { cost: 0, ..new_session_row("2025-06-02T10:00:00Z", 1, Some(trainer.id)) })).await.unwrap();
        assert_eq!(DEFAULT_MIN_BOOKINGS_FREE, min_bookings(last_id().await).await);

        // Given, it is used
        create_session(State::from(&pool), login(), Json(NewSession { min_bookings: Some(5), ..new_session_row("2025-06-03T08:00:00Z", 1, Some(trainer.id)) })).await.unwrap();
        let given_id = last_id().await;
        assert_eq!(5, min_bookings(given_id).await);

        // An update that leaves it out keeps the current minimum; one that gives it changes it
        update_session(State::from(&pool), login(), given_id, Json(new_session_row("2025-06-03T09:00:00Z", 1, Some(trainer.id)))).await.unwrap();
        assert_eq!(5, min_bookings(given_id).await);
        update_session(State::from(&pool), login(), given_id, Json(NewSession { min_bookings: Some(0), ..new_session_row("2025-06-03T09:00:00Z", 1, Some(trainer.id)) })).await.unwrap();
        assert_eq!(0, min_bookings(given_id).await);

        // The session listing includes it
        let listed = list_sessions(State::from(&pool), Some(login()), None, None, None, false).await.unwrap().0;
        assert_eq!(vec![3, 3, 0, 0, 0], listed.iter().map(|s| s.min_booking_count).collect::<Vec<_>>());
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn min_bookings_validation(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = || create_login(trainer.id, &trainer.name, "admin");
        let row = || new_session_row("2025-06-01T08:00:00Z", 1, Some(trainer.id));

        let err = create_session(State::from(&pool), login(), Json(NewSession { min_bookings: Some(-1), ..row() })).await.unwrap_err();
        assert_eq!(Status::BadRequest, err.0);
        let err = create_session(State::from(&pool), login(), Json(NewSession { min_bookings: Some(4), max_bookings: Some(3), ..row() })).await.unwrap_err();
        assert_eq!(Status::BadRequest, err.0);
        assert_eq!("Minimum bookings (4) cannot be more than maximum bookings (3).", err.1.message);
        create_session(State::from(&pool), login(), Json(NewSession { min_bookings: Some(3), max_bookings: Some(3), ..row() })).await.unwrap();
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn session_keeps_copy_of_location(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = || create_login(trainer.id, &trainer.name, "admin");
        let location_id = |name: &'static str| {
            let pool = pool.clone();
            async move { query_scalar::<_, i32>("SELECT id FROM location WHERE name = $1").bind(name).fetch_one(&pool).await.unwrap() }
        };
        let location_of = |id: i64| {
            let pool = pool.clone();
            async move { get_session(State::from(&pool), None, id, false).await.unwrap().0.location }
        };
        let oak_hill = location_id("Oak Hill Park").await;
        let trent = location_id("Trent Park").await;
        query("UPDATE location SET url = 'https://example.org/oak-hill', timezone = 'Europe/Dublin' WHERE id = $1")
            .bind(oak_hill).execute(&pool).await.unwrap();
        let row = |datetime: &str, location_id: Option<i32>| NewSession { location_id, ..new_session_row(datetime, 1, Some(trainer.id)) };
        let oak_hill_location = SessionLocation {
            id: Some(oak_hill),
            name: "Oak Hill Park".to_string(),
            address: "Oak Hill Park, Parkside Gardens, London EN4 8JP".to_string(),
            url: Some("https://example.org/oak-hill".to_string()),
            latitude: Some(51.6384),
            longitude: Some(-0.1561),
            timezone: "Europe/Dublin".to_string(),
        };

        // Creating a session, singly or in a batch, copies the location's details
        let session_ids = || {
            let pool = pool.clone();
            async move { query_scalar::<_, i64>("SELECT id FROM session ORDER BY id").fetch_all(&pool).await.unwrap() }
        };
        create_session(State::from(&pool), login(), Json(row("2025-06-01T08:00:00Z", Some(oak_hill)))).await.unwrap();
        let id = session_ids().await[0];
        assert_eq!(Some(oak_hill_location.clone()), location_of(id).await);
        create_sessions_batch(State::from(&pool), login(), Json(vec![
            row("2025-06-02T08:00:00Z", Some(trent)),
            row("2025-06-02T09:00:00Z", None),
        ])).await.unwrap();
        let ids = session_ids().await[1..].to_vec();
        assert_eq!(Some("Trent Park".to_string()), location_of(ids[0]).await.map(|l| l.name));
        assert_eq!(None, location_of(ids[1]).await);

        // Changing the location table leaves sessions as they were...
        query("UPDATE location SET name = 'Oak Hill', latitude = NULL, longitude = NULL WHERE id = $1")
            .bind(oak_hill).execute(&pool).await.unwrap();
        assert_eq!(Some(oak_hill_location.clone()), location_of(id).await);

        // ...until they are saved again, which copies the details afresh
        update_session(State::from(&pool), login(), id, Json(row("2025-06-01T08:00:00Z", Some(oak_hill)))).await.unwrap();
        assert_eq!(Some(SessionLocation { name: "Oak Hill".to_string(), latitude: None, longitude: None, ..oak_hill_location.clone() }),
            location_of(id).await);
        update_session(State::from(&pool), login(), id, Json(row("2025-06-01T08:00:00Z", Some(trent)))).await.unwrap();
        assert_eq!(Some("Trent Park".to_string()), location_of(id).await.map(|l| l.name));
        update_session(State::from(&pool), login(), id, Json(row("2025-06-01T08:00:00Z", None))).await.unwrap();
        assert_eq!(None, location_of(id).await);
        let cleared: (Option<i32>, Option<String>, Option<f64>, Option<String>) =
            query_as("SELECT location, location_address, location_latitude, location_timezone FROM session WHERE id = $1")
                .bind(id).fetch_one(&pool).await.unwrap();
        assert_eq!((None, None, None, None), cleared);

        // Deleting a location leaves its sessions with their copy
        query("DELETE FROM location WHERE id = $1").bind(trent).execute(&pool).await.unwrap();
        let location = location_of(ids[0]).await.unwrap();
        assert_eq!((None, "Trent Park", "Europe/London"), (location.id, location.name.as_str(), location.timezone.as_str()));

        // A location that does not exist is refused
        let err = create_session(State::from(&pool), login(), Json(row("2025-06-03T08:00:00Z", Some(trent)))).await.unwrap_err();
        assert_eq!((Status::BadRequest, format!("Location not found with id {trent}")), (err.0, err.1.message));
        let err = update_session(State::from(&pool), login(), ids[1], Json(row("2025-06-03T08:00:00Z", Some(trent)))).await.unwrap_err();
        assert_eq!(Status::BadRequest, err.0);
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql"))]
    async fn session_at_custom_location(pool: PgPool) {
        let trainer = UserLoginRecord::load_by_email(&pool, "user1@example.com").await.unwrap().unwrap();
        let login = || create_login(trainer.id, &trainer.name, "admin");
        let location_of = |id: i64| {
            let pool = pool.clone();
            async move { get_session(State::from(&pool), None, id, false).await.unwrap().0.location }
        };
        let last_id = || {
            let pool = pool.clone();
            async move { query_scalar::<_, i64>("SELECT MAX(id) FROM session").fetch_one(&pool).await.unwrap() }
        };
        let oak_hill: i32 = query_scalar("SELECT id FROM location WHERE name = 'Oak Hill Park'").fetch_one(&pool).await.unwrap();
        let gardens = NewSessionLocation {
            name: " Piccadilly Gardens ".to_string(),
            address: Some("Piccadilly Gardens, Manchester, United Kingdom".to_string()),
            url: Some("  ".to_string()),
            latitude: 53.4809,
            longitude: -2.2369,
            timezone: "Europe/London".to_string(),
        };
        let at = |datetime: &str, location_id: Option<i32>, location: Option<NewSessionLocation>| NewSession {
            location_id, location, ..new_session_row(datetime, 1, Some(trainer.id))
        };
        let gardens_location = SessionLocation {
            id: None,
            name: "Piccadilly Gardens".to_string(),
            address: "Piccadilly Gardens, Manchester, United Kingdom".to_string(),
            url: None,
            latitude: Some(53.4809),
            longitude: Some(-2.2369),
            timezone: "Europe/London".to_string(),
        };

        // Created there, with text trimmed and a blank link left out
        create_session(State::from(&pool), login(), Json(at("2025-06-01T08:00:00Z", None, Some(gardens.clone())))).await.unwrap();
        let id = last_id().await;
        assert_eq!(Some(gardens_location.clone()), location_of(id).await);

        // Moved to a location in the table, and back, by updates
        update_session(State::from(&pool), login(), id, Json(at("2025-06-01T08:00:00Z", Some(oak_hill), None))).await.unwrap();
        assert_eq!(Some((Some(oak_hill), "Oak Hill Park".to_string())), location_of(id).await.map(|l| (l.id, l.name)));
        let elsewhere = NewSessionLocation { name: "Dublin".to_string(), address: None, url: Some("https://example.org/dublin".to_string()),
            latitude: 53.3498, longitude: -6.2603, timezone: "Europe/Dublin".to_string() };
        update_session(State::from(&pool), login(), id, Json(at("2025-06-01T08:00:00Z", None, Some(elsewhere)))).await.unwrap();
        assert_eq!(Some(SessionLocation { id: None, name: "Dublin".to_string(), address: "".to_string(), url: Some("https://example.org/dublin".to_string()),
            latitude: Some(53.3498), longitude: Some(-6.2603), timezone: "Europe/Dublin".to_string() }), location_of(id).await);

        // And in a batch, alongside one at a location in the table
        create_sessions_batch(State::from(&pool), login(), Json(vec![
            at("2025-06-02T08:00:00Z", None, Some(gardens.clone())),
            at("2025-06-02T09:00:00Z", Some(oak_hill), None),
        ])).await.unwrap();
        let last = last_id().await;
        assert_eq!(Some(gardens_location), location_of(last - 1).await);
        assert_eq!(Some(Some(oak_hill)), location_of(last).await.map(|l| l.id));

        // Refused
        for (location_id, location, message) in [
            (Some(oak_hill), Some(gardens.clone()), "Give either location_id or location, not both."),
            (None, Some(NewSessionLocation { name: "  ".to_string(), ..gardens.clone() }), "The location's name must have 1 to 255 characters."),
            (None, Some(NewSessionLocation { name: "x".repeat(256), ..gardens.clone() }), "The location's name must have 1 to 255 characters."),
            (None, Some(NewSessionLocation { address: Some("x".repeat(1024)), ..gardens.clone() }), "The location's address must have at most 1023 characters."),
            (None, Some(NewSessionLocation { url: Some("javascript:alert(1)".to_string()), ..gardens.clone() }),
                "The location's link must be a web address starting http:// or https://, not 'javascript:alert(1)'."),
            (None, Some(NewSessionLocation { latitude: 90.5, ..gardens.clone() }), "The location's latitude must be from -90 to 90, and its longitude from -180 to 180."),
            (None, Some(NewSessionLocation { longitude: f64::NAN, ..gardens.clone() }), "The location's latitude must be from -90 to 90, and its longitude from -180 to 180."),
            (None, Some(NewSessionLocation { timezone: "Europe/Nowhere".to_string(), ..gardens.clone() }), "Unknown time zone 'Europe/Nowhere'."),
        ] {
            let err = create_session(State::from(&pool), login(), Json(at("2025-06-03T08:00:00Z", location_id, location))).await.unwrap_err();
            assert_eq!((Status::BadRequest, message.to_string()), (err.0, err.1.message));
        }
        assert_eq!(last, last_id().await);
    }

    #[test]
    fn custom_location_in_request() {
        let json = r#"{"datetime": "2025-06-01T08:00:00Z", "duration_mins": 60, "session_type_id": 1, "location_id": null,
            "location": {"name": "Piccadilly Gardens", "latitude": 53.4809, "longitude": -2.2369, "timezone": "Europe/London"},
            "trainer_id": null, "max_bookings": null, "notes": null, "cost": 1, "booking_deadline_mins": 0}"#;
        let parsed: NewSession = rocket::serde::json::serde_json::from_str(json).unwrap();
        let location = parsed.location.unwrap();
        assert_eq!(("Piccadilly Gardens", None, None), (location.name.as_str(), location.address, location.url));
    }

    #[sqlx::test(fixtures("../schema.sql", "fixtures/users.sql", "fixtures/sessions.sql"))]
    async fn session_location_constraints(pool: PgPool) {
        let session_id: i64 = query_scalar("SELECT id FROM session").fetch_one(&pool).await.unwrap();
        let update = |set: &'static str| {
            let pool = pool.clone();
            async move { query(AssertSqlSafe(format!("UPDATE session SET {set} WHERE id = $1"))).bind(session_id).execute(&pool).await }
        };
        // Unknown time zones, half a position, and details without a name are refused
        assert!(update("location_timezone = 'Europe/Nowhere'").await.is_err());
        assert!(query("UPDATE location SET timezone = 'Europe/Nowhere'").execute(&pool).await.is_err());
        assert!(update("location_latitude = NULL").await.is_err());
        assert!(update("location_name = NULL").await.is_err());
        assert!(update("location_timezone = NULL").await.is_err());
        update("location_timezone = 'America/New_York', location_latitude = NULL, location_longitude = NULL").await.unwrap();
        update("location = NULL, location_name = NULL, location_address = NULL, location_url = NULL, location_timezone = NULL").await.unwrap();
    }

    #[test]
    fn min_bookings_optional_in_request() {
        let json = r#"{"datetime": "2025-06-01T08:00:00Z", "duration_mins": 60, "session_type_id": 1, "location_id": null,
            "trainer_id": null, "max_bookings": null, "notes": null, "cost": 1, "booking_deadline_mins": 0}"#;
        let parsed: NewSession = rocket::serde::json::serde_json::from_str(json).unwrap();
        assert_eq!(None, parsed.min_bookings);
    }

    fn new_session_row(datetime: &str, session_type_id: i32, trainer_id: Option<i64>) -> NewSession {
        NewSession {
            datetime: datetime.parse().unwrap(),
            duration_mins: 60,
            session_type_id,
            location_id: None,
            location: None,
            trainer_id,
            max_bookings: None,
            min_bookings: None,
            notes: None,
            cost: 1,
            booking_deadline_mins: 0
        }
    }

    fn create_login(uid: i64, name: &str, role: &str) -> LoginSession {
        LoginSession {
            sessionid: "xxx".to_string(),
            uid,
            name: name.to_string(),
            email: format!("{}@example.org", name),
            roles: Roles::parse(role),
            status: None,
            loggedin: None,
            loggedin_from: None,
            expiry: Utc::now().checked_add_days(Days::new(1)).unwrap().fixed_offset()
        }
    }


}