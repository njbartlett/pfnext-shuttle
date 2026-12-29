// main.rs
#[macro_use]
extern crate rocket;

use std::env;
use std::fs::read_to_string;
use std::path::Path;
use std::process::ExitCode;

use dotenvy::dotenv;

use log::info;

use rocket::http::{Method, Status};
use rocket::{Build, Request, Rocket, Route};
use rocket_cors::{AllowedHeaders, AllowedOrigins, CorsOptions};

use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, Executor};


use crate::apierror::ApiError;
use crate::config::{AppEnv, Config};
use crate::loginsession::AuthenticationError;

mod activities;
mod apierror;
mod backup;
mod blog;
mod bookings;
mod common;
mod config;
mod geoip;
mod transaction_log;
mod unauthorized_log;
mod locations;
mod loginsession;
mod min_bookings_job;
#[cfg(test)]
mod mock_chrono;
mod notifications;
mod password_hashing;
mod places;
mod polls;
mod s3;
mod sessions;
mod templates;
#[cfg(test)]
mod testcommon;
mod users;
mod weather;
mod whereclause;

#[catch(401)]
fn api_unauthorized(request: &Request) -> ApiError {
    let auth_error = request.local_cache::<Option<AuthenticationError>, _>(|| None);
    match auth_error {
        Some(err) => match err {
            AuthenticationError::MissingSession => ApiError::new(
                Status::Unauthorized,
                "Your login session has expired".to_string(),
            ),
            AuthenticationError::MissingDatabase => ApiError::new(
                Status::InternalServerError,
                "Failed to validate session".to_string(),
            ),
            AuthenticationError::DatabaseError(err) => {
                ApiError::new(Status::InternalServerError, err.to_string())
            }
        },
        None => ApiError::new(
            Status::InternalServerError,
            "Failed to authenticate user".to_string(),
        ),
    }
}

#[catch(404)]
fn api_notfound(_: &Request) -> ApiError {
    ApiError::new(Status::NotFound, "not found".to_string())
}

/// With no arguments, runs the server. `pfnext check-min-bookings` instead
/// runs the scheduled minimum bookings check and exits (min_bookings_job.rs).
#[rocket::main]
async fn main() -> ExitCode {
    dotenv().ok();
    env_logger::init();
    notifications::install_crypto_provider();

    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => match build_rocket().await.launch().await {
            Ok(_) => ExitCode::SUCCESS,
            Err(e) => {
                error!("Server failed: {}", e);
                ExitCode::FAILURE
            }
        },
        Some(min_bookings_job::COMMAND) => min_bookings_job::main(&args[1..]).await,
        Some(other) => {
            eprintln!("Unknown command: {other}\nUsage: pfnext [{}]", min_bookings_job::COMMAND);
            ExitCode::from(2)
        }
    }
}

async fn build_rocket() -> Rocket<Build> {
    // Load config
    let config = Config::load().expect("Failed to load config properties");
    info!("Loaded configuration: {:?}", config);
    let app_env = AppEnv::new_from_env().expect("Failed to load application environment");
    info!("Loaded application environment");
    let s3_store = s3::S3Store::new_from_env().await.expect("Failed to configure S3 storage");

    // Start DB connection pool
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&app_env.database_url)
        .await
        .expect("Failed to create pool");

    // Import Schema
    let schema_path = Path::new("schema.sql");
    let schema = read_to_string(schema_path)
        .map_err(|e| format!("Failed to open DB schema file {:?}: {}", schema_path, e))
        .unwrap();
    info!("Loaded schema from {:?}", schema_path);
    // Safe: schema.sql ships with the server; it is not user input
    pool.execute(AssertSqlSafe(schema)).await
        .map_err(|e| format!("Failed to import DB schema: {}", e))
        .unwrap();
    info!("Imported schema into database.");

    // Configure CORS for non-same-origin clients (e.g. the mobile app's
    // capacitor://localhost and http://localhost origins), from the
    // comma-separated CORS_ALLOWED environment variable
    let cors = build_cors(&app_env.cors_allowed);

    let api_routes = vec![
        activities::routes(),
        bookings::routes(),
        loginsession::routes(),
        sessions::routes(),
        locations::routes(),
        users::routes(),
        transaction_log::routes(),
        backup::routes(),
        polls::routes(),
        blog::api_routes(),
        weather::routes(),
        places::routes(),
    ].into_iter().flatten().collect::<Vec<Route>>();

    // WEATHER_FAKE=true makes up forecasts rather than asking MET Norway
    let weather = weather::Weather::new(&config, env::var("WEATHER_FAKE").is_ok_and(|v| v == "true"));
    // PLACES_FAKE=true makes up places rather than asking OpenStreetMap's Nominatim
    let places = places::Places::new(&config, env::var("PLACES_FAKE").is_ok_and(|v| v == "true"));

    // Configure Rocket
    rocket::custom(common::rocket_figment())
        .manage(config)
        .manage(app_env)
        .manage(pool)
        .manage(s3_store)
        .manage(geoip::GeoIp::new())
        .manage(weather)
        .manage(places)
        .attach(cors)
        // Logs requests whose login session could not be authenticated
        .attach(unauthorized_log::UnauthorizedLogger)
        // The single-page app (web/dist); page paths with no file fall back
        // to the SPA shell, and blog post pages get their Open Graph tags
        .mount("/", crate::templates::routes())
        .mount("/", blog::page_routes())
        // The "/api" catchers also cover the longer "/api/v1" prefix
        .register("/api", catchers![api_unauthorized, api_notfound])
        // Unversioned mount consumed by the website; "/api/v1" is the frozen
        // contract for mobile clients, which cannot be updated in lockstep
        .mount("/api", api_routes.clone())
        .mount("/api/v1", api_routes)
}

fn build_cors(cors_allowed: &str) -> rocket_cors::Cors {
    // CORS_ALLOWED entries (comma-separated, so no commas within an entry):
    //  - starting with "^": a regex matched against the whole Origin, e.g.
    //    ^https?://localhost(:\d+)?$ for the local dev server on any port.
    //    Browsers send an Origin header on all POST/PUT/PATCH/DELETE requests,
    //    including same-origin ones, so the site's own origin must be allowed
    //    or logins and bookings from the website itself get rejected.
    //  - http(s) origins: matched exactly.
    //  - other schemes (e.g. capacitor://localhost on iOS): "opaque" to the URL
    //    parser and rejected by rocket_cors in the exact list, so matched via an
    //    escaped regex instead.
    let entries: Vec<&str> = cors_allowed
        .split(',')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let (regex, exact): (Vec<&str>, Vec<&str>) = entries.iter()
        .partition(|o| o.starts_with('^') || !(o.starts_with("http://") || o.starts_with("https://")));
    let regex_patterns: Vec<String> = regex.iter()
        .map(|o| if o.starts_with('^') {
            o.to_string()
        } else {
            format!("^{}$", o.replace('.', "\\."))
        })
        .collect();
    CorsOptions {
        allowed_origins: AllowedOrigins::some(&exact, &regex_patterns),
        allowed_methods: [Method::Get, Method::Post, Method::Put, Method::Patch, Method::Delete, Method::Options]
            .into_iter().map(From::from).collect(),
        allowed_headers: AllowedHeaders::some(&["Authorization", "Content-Type", "Accept"]),
        allow_credentials: true,
        ..Default::default()
    }
    .to_cors()
    .expect("Failed to build CORS fairing")
}

#[cfg(test)]
mod tests {
    use super::build_cors;

    #[test]
    fn test_build_cors_accepts_mixed_entries() {
        // Exact http(s) origins, an opaque scheme, and a raw regex must all build
        build_cors("https://anotherlevelfitness.uk, capacitor://localhost, ^https?://localhost(:\\d+)?$");
        build_cors("");
    }
}
