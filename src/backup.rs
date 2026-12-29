use chrono::{DateTime, Utc};
use rocket::{http::Status, Route};
use crate::apierror::ApiError;
use rocket::serde::json::Json;
use rocket::State;
use serde::Serialize;
use sqlx::{query_as, FromRow, PgPool};

use crate::loginsession::LoginSession;

pub fn routes() -> Vec<Route> {
    routes![backup_all]
}

#[derive(FromRow, Serialize, Debug)]
struct PersonRow {
    id: i64,
    name: String,
    email: String,
    phone: Option<String>,
    pwd: Option<String>,
    roles: Option<String>,
    credits: i16
}

#[derive(FromRow, Serialize, Debug)]
struct SessionTypeRow {
    id: i32,
    name: String,
    requires_trainer: bool,
    cost: i16,
    deprecated: bool
}

#[derive(FromRow, Serialize, Debug)]
struct LocationRow {
    id: i32,
    name: String,
    address: String,
    url: Option<String>,
    latitude: Option<f64>,
    longitude: Option<f64>,
    timezone: String
}

#[derive(FromRow, Serialize, Debug)]
struct SessionRow {
    id: i64,
    datetime: DateTime<Utc>,
    duration_mins: i32,
    session_type_name: String,
    location_name: Option<String>,
    location_address: Option<String>,
    location_url: Option<String>,
    location_latitude: Option<f64>,
    location_longitude: Option<f64>,
    location_timezone: Option<String>,
    trainer_email: Option<String>,
    max_booking_count: Option<i64>,
    notes: Option<String>,
    cost: i16
}

#[derive(FromRow, Serialize, Debug)]
struct BookingRow {
    person_email: String,
    session_datetime: DateTime<Utc>,
    session_location_name: Option<String>,
    session_trainer_email: Option<String>
}

#[derive(Serialize, Debug)]
struct AllTables {
    session_type: Vec<SessionTypeRow>,
    location: Vec<LocationRow>,
    person: Vec<PersonRow>,
    session: Vec<SessionRow>,
    booking: Vec<BookingRow>
}

#[get("/backup")]
async fn backup_all(pool: &State<PgPool>, login: LoginSession) -> Result<Json<AllTables>, ApiError> {
    if !login.is_admin() {
        return Err(ApiError::new(Status::Forbidden, "admin role required".to_string()));
    }
    Ok(Json(AllTables{
        session_type: session_type_table(pool).await?,
        location: location_table(pool).await?,
        person: person_table(pool).await?,
        session: session_table(pool).await?,
        booking: booking_table(pool).await?
    }))
}


async fn person_table(pool: &PgPool) -> Result<Vec<PersonRow>, ApiError> {
    query_as("SELECT * FROM person")
        .fetch_all(pool)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, format!("person: {}", e)))
}

async fn session_type_table(pool: &PgPool) -> Result<Vec<SessionTypeRow>, ApiError> {
    query_as("SELECT * FROM session_type")
        .fetch_all(pool)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, format!("session_type: {}", e)))
}

async fn location_table(pool: &PgPool) -> Result<Vec<LocationRow>, ApiError> {
    query_as("SELECT * FROM location")
        .fetch_all(pool)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, format!("location: {}", e)))
}

async fn session_table(pool: &PgPool) -> Result<Vec<SessionRow>, ApiError> {
    query_as("SELECT s.id, s.datetime, s.duration_mins, s.max_booking_count AS max_booking_count, s.notes AS notes, s.cost AS cost, st.name AS session_type_name, \
                s.location_name, s.location_address, s.location_url, s.location_latitude, s.location_longitude, s.location_timezone, t.email AS trainer_email \
            FROM session AS s \
            JOIN session_type AS st ON s.session_type = st.id \
            LEFT JOIN person AS t ON s.trainer = t.id")
        .fetch_all(pool)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, format!("session: {}", e)))
}

async fn booking_table(pool: &PgPool) -> Result<Vec<BookingRow>, ApiError> {
    query_as("SELECT p.email AS person_email, s.datetime AS session_datetime, s.location_name AS session_location_name, t.email AS session_trainer_email \
            FROM booking as b \
            JOIN person AS p ON b.person_id = p.id \
            JOIN session AS s ON b.session_id = s.id \
            LEFT JOIN person AS t ON s.trainer = t.id")
        .fetch_all(pool)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, format!("booking: {}", e)))
}

#[cfg(test)]
mod tests {
    use chrono::{Days, Utc};
    use rocket::serde::json::serde_json;
    use rocket::State;
    use sqlx::{query, Executor, PgPool, Row};

    use crate::loginsession::{LoginSession, Roles};

    fn create_login(name: &str, role: &str) -> LoginSession {
        LoginSession {
            sessionid: "xxx".to_string(),
            uid: 0,
            name: name.to_string(),
            email: format!("{}@example.com", name),
            roles: Roles::parse(role),
            status: None,
            loggedin: None,
            loggedin_from: None,
            expiry: Utc::now().checked_add_days(Days::new(1)).unwrap().fixed_offset()
        }
    }

    #[sqlx::test]
    async fn backup_all(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();

        let person_id: i64 = query("INSERT INTO person (name, email, phone, pwd, roles, credits) VALUES ('Mr Test', 'test@example.com', '0111', '', 'member', 0) RETURNING id")
            .fetch_one(&pool)
            .await.unwrap()
            .try_get("id").unwrap();
        let session_type_id: i32 = query("SELECT id FROM session_type WHERE name = 'HIIT'")
            .fetch_one(&pool)
            .await.unwrap()
            .try_get("id").unwrap();
        let location_id: i32 = query("SELECT id FROM location WHERE name = 'Oak Hill Park'")
            .fetch_one(&pool)
            .await.unwrap()
            .try_get("id").unwrap();
        let session_id: i64 = query("INSERT INTO session (datetime, duration_mins, session_type, location, location_name, location_address, location_latitude, location_longitude, location_timezone, trainer, max_booking_count, notes, cost) \
                SELECT '2024-01-01 08:00:00Z', 60, $1, l.id, l.name, l.address, l.latitude, l.longitude, l.timezone, null, null, null, 1 FROM location AS l WHERE l.id = $2 RETURNING id")
            .bind(session_type_id)
            .bind(location_id)
            .fetch_one(&pool)
            .await.unwrap()
            .try_get("id").unwrap();
        let _booking_session_id: i64 = query("INSERT INTO booking (person_id, session_id, credits_used) VALUES ($1, $2, 1) RETURNING session_id AS id")
            .bind(person_id)
            .bind(session_id)
            .fetch_one(&pool)
            .await.unwrap()
            .try_get("id").unwrap();

        let backup_result = crate::backup::backup_all(State::from(&pool), create_login("admin", "admin")).await.unwrap().into_inner();

        assert_eq!("{\"session_type\":[{\"id\":1,\"name\":\"HIIT\",\"requires_trainer\":true,\"cost\":1,\"deprecated\":false},{\"id\":2,\"name\":\"Strong\",\"requires_trainer\":true,\"cost\":1,\"deprecated\":false},{\"id\":3,\"name\":\"On The Move\",\"requires_trainer\":true,\"cost\":1,\"deprecated\":false}],\"location\":[{\"id\":1,\"name\":\"Oak Hill Park\",\"address\":\"Oak Hill Park, Parkside Gardens, London EN4 8JP\",\"url\":null,\"latitude\":51.6384,\"longitude\":-0.1561,\"timezone\":\"Europe/London\"},{\"id\":2,\"name\":\"Trent Park\",\"address\":\"Trent Park, London EN4 0PS\",\"url\":null,\"latitude\":51.6582,\"longitude\":-0.1459,\"timezone\":\"Europe/London\"}],\"person\":[{\"id\":1,\"name\":\"Mr Test\",\"email\":\"test@example.com\",\"phone\":\"0111\",\"pwd\":\"\",\"roles\":\"member\",\"credits\":0}],\"session\":[{\"id\":1,\"datetime\":\"2024-01-01T08:00:00Z\",\"duration_mins\":60,\"session_type_name\":\"HIIT\",\"location_name\":\"Oak Hill Park\",\"location_address\":\"Oak Hill Park, Parkside Gardens, London EN4 8JP\",\"location_url\":null,\"location_latitude\":51.6384,\"location_longitude\":-0.1561,\"location_timezone\":\"Europe/London\",\"trainer_email\":null,\"max_booking_count\":null,\"notes\":null,\"cost\":1}],\"booking\":[{\"person_email\":\"test@example.com\",\"session_datetime\":\"2024-01-01T08:00:00Z\",\"session_location_name\":\"Oak Hill Park\",\"session_trainer_email\":null}]}", serde_json::to_string(&backup_result).unwrap());
    }

}