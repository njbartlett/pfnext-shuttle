use std::ops::Add;

use chrono::{DateTime, Duration, Utc};
use password_auth::{generate_hash, verify_password};
use passwords::PasswordGenerator;
use rocket::http::{Header, Status};
use rocket::response::status::{Accepted, NoContent};
use crate::apierror::ApiError;
use rocket::serde::json::Json;
use rocket::serde::{Deserialize, Serialize};
use rocket::{Route, State};
use sqlx::postgres::PgRow;
use sqlx::{query, query_as, raw_sql, Error, FromRow, PgPool, Postgres, QueryBuilder, Row};
use urlencoding::encode;

use crate::common::{to_internal_server_err, ClientIp};
use crate::config::{AppEnv, Config};
use crate::loginsession::LoginSession;
use crate::notifications::{send_admin_email, send_email, send_email_async};
use crate::whereclause::{like_contains, Operator, WhereClause};

// 8 characters from 0-9 and A-Z less similar-looking characters: about 10^11
// combinations, of which an attacker gets MAX_TEMP_PASSWORD_ATTEMPTS guesses
const PASSWORD_GENERATOR: PasswordGenerator = PasswordGenerator {
    length: 8,
    numbers: true,
    lowercase_letters: false,
    uppercase_letters: true,
    symbols: false,
    spaces: false,
    exclude_similar_characters: true,
    strict: false
};
const MAX_TEMP_PASSWORD_ATTEMPTS: i16 = 5;
const INVALID_LOGIN_MESSAGE: &str = "incorrect username or password";
const NO_RESET_REQUESTED_MESSAGE: &str = "Password reset has not been requested, or it has expired. Please request a new one.";
const TEMP_PASSWORD_MINIMUM_RESEND_WAIT: Duration = Duration::minutes(2);
/// Registration and password reset emails for any one address, per day
const MAX_ACCOUNT_EMAILS_PER_ADDRESS: i64 = 5;
/// Registration and password reset requests from any one client, per hour
const MAX_ACCOUNT_EMAILS_PER_CLIENT: i64 = 10;
const TOO_MANY_EMAILS_MESSAGE: &str = "Too many emails have been requested. Please wait a few minutes and try again.";
const TEMP_PASSWORD_EXPIRY: Duration = Duration::minutes(10);

pub fn routes() -> Vec<Route> {
    routes![
        register_user,
        request_pwd_reset,
        reset_pwd,
        get_user,
        list_users,
        delete_user,
        update_user,
        patch_user,
    ]
}

#[derive(Serialize, FromRow, Clone, Debug)]
pub struct UserLoginRecord {
    pub id: i64,
    pub name: String,
    pub email: String,
    pub phone: Option<String>,
    pub pwd: Option<String>,
    pub roles: String,
    pub credits: i16,
    pub status: Option<String>,
}

impl UserLoginRecord {
    pub async fn load_by_id(pool: &PgPool, user_id: i64) -> Result<Option<UserLoginRecord>, sqlx::Error> {
        query_as("SELECT id, name, email, phone, pwd, roles, credits, status FROM person WHERE id = $1")
            .bind(user_id)
            .fetch_optional(pool)
            .await
    }
    pub async fn load_by_email(pool: &PgPool, user_email: &str) -> Result<Option<UserLoginRecord>, sqlx::Error> {
        query_as("SELECT id, name, email, phone, pwd, roles, credits, status FROM person WHERE LOWER(email) = LOWER($1)")
            .bind(user_email)
            .fetch_optional(pool)
            .await
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    email: String,
    password: String,
}

#[derive(Responder)]
#[response(status = 200, content_type = "application/json")]
struct LoginResponse {
    inner: Json<LoggedInUser>,
    cookie: Header<'static>
}

#[derive(Serialize)]
struct LoggedInUser {
    id: i64,
    name: String,
    email: String,
    roles: Vec<String>,
    access_token: String
}

async fn verify_user_by_id(pool: &PgPool, user_id: i64, password: &str) -> Result<UserLoginRecord, ApiError> {
    let user_record = UserLoginRecord::load_by_id(pool, user_id)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::Unauthorized, INVALID_LOGIN_MESSAGE.to_string()))?;
    verify_user(user_record, password)
}

async fn verify_user_by_email(pool: &PgPool, email: &str, password: &str) -> Result<UserLoginRecord, ApiError> {
    let user_record = UserLoginRecord::load_by_email(pool, email)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::Unauthorized, INVALID_LOGIN_MESSAGE.to_string()))?;
    verify_user(user_record, password)
}

fn verify_user(login_record: UserLoginRecord, password: &str) -> Result<UserLoginRecord, ApiError> {
    let recorded_pwd = login_record.pwd
        .as_ref()
        .ok_or_else(|| ApiError::new(Status::Forbidden, "please reset your password".to_string()))?;
    verify_password(password, &recorded_pwd)
        .map_err(|_| ApiError::new(Status::Unauthorized, INVALID_LOGIN_MESSAGE.to_string()))?;

    Ok(login_record)
}

#[derive(Deserialize)]
struct UpdatePasswordRequest {
    username: String,
    current_password: String,
    new_password: String
}

#[derive(Deserialize)]
struct NewUserRequest {
    name: String,
    email: String,
    phone: Option<String>,
    emergency_name: Option<String>,
    emergency_phone: Option<String>,
    medical_info: Option<String>
}

#[derive(Serialize, FromRow, Debug)]
struct UserUpdated {
    id: i64
}

#[derive(Deserialize)]
struct PasswordResetRequest {
    email: String
}

/// Emails a temporary password to the account with this address. The
/// response is the same whether or not there is one, so that it does not
/// reveal who has an account.
#[post("/request_pwd_reset", data="<reset_request>")]
async fn request_pwd_reset(
    state: &State<PgPool>,
    config: &State<Config>,
    app_env: &State<AppEnv>,
    client_ip: ClientIp,
    reset_request: Json<PasswordResetRequest>
) -> Result<Accepted<String>, ApiError> {
    limit_account_emails(state.inner(), &reset_request.email, client_ip).await?;
    let response = Accepted(format!("If there is an account for {}, a password reset email has been sent to it. Please check your spam folder if it does not arrive!", &reset_request.email));

    let Some(user_record) = UserLoginRecord::load_by_email(state.inner(), &reset_request.email)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))? else {
        info!("Password reset requested for an address with no account");
        return Ok(response);
    };

    // Create temp password and send
    let temp_password = create_temp_password(state.inner(), user_record.id).await?;
    let reset_url_with_params = format!("{}?email={}&temp_pwd={}", config.password_reset_url(), encode(&user_record.email), encode(&temp_password));
    let text = format!(include_str!("reset_email.txt"), &config.inner().branding, temp_password, reset_url_with_params, TEMP_PASSWORD_EXPIRY.num_minutes());
    send_email(config, app_env, &user_record.name, &user_record.email, &format!("Password Reset for {}", &config.inner().branding), &text)
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    Ok(response)
}

/// Refuses a registration or password reset request (429) if it would send
/// too many emails to `email`, or for this client; otherwise records it.
/// Requests are counted whether or not the address has an account, so the
/// refusal does not reveal that either.
async fn limit_account_emails(pool: &PgPool, email: &str, client_ip: ClientIp) -> Result<(), ApiError> {
    let now = Utc::now();
    let client_ip = client_ip.0.map(|ip| ip.to_string());
    let mut tx = pool.begin().await.map_err(to_internal_server_err)?;
    // One request at a time per address, so concurrent ones cannot all pass
    query("SELECT pg_advisory_xact_lock(hashtext('account_email_request:' || LOWER($1)))")
        .bind(email)
        .execute(&mut *tx).await.map_err(to_internal_server_err)?;
    query("DELETE FROM account_email_request WHERE requested < $1")
        .bind(now - Duration::days(1))
        .execute(&mut *tx).await.map_err(to_internal_server_err)?;

    let (for_address, recent_for_address, for_client): (i64, i64, i64) = query_as("SELECT
            (SELECT count(*) FROM account_email_request WHERE email = LOWER($1)),
            (SELECT count(*) FROM account_email_request WHERE email = LOWER($1) AND requested > $2),
            (SELECT count(*) FROM account_email_request WHERE client_ip = $3 AND requested > $4)")
        .bind(email)
        .bind(now - TEMP_PASSWORD_MINIMUM_RESEND_WAIT)
        .bind(&client_ip)
        .bind(now - Duration::hours(1))
        .fetch_one(&mut *tx).await.map_err(to_internal_server_err)?;
    if for_address >= MAX_ACCOUNT_EMAILS_PER_ADDRESS || recent_for_address > 0 || for_client >= MAX_ACCOUNT_EMAILS_PER_CLIENT {
        info!("Refused account email request: {for_address} for the address today, {recent_for_address} in the last {} minutes, {for_client} from client {client_ip:?} in the last hour",
            TEMP_PASSWORD_MINIMUM_RESEND_WAIT.num_minutes());
        return Err(ApiError::new(Status::TooManyRequests, TOO_MANY_EMAILS_MESSAGE.to_string()));
    }

    query("INSERT INTO account_email_request (email, client_ip, requested) VALUES (LOWER($1), $2, $3)")
        .bind(email)
        .bind(&client_ip)
        .bind(now)
        .execute(&mut *tx).await.map_err(to_internal_server_err)?;
    tx.commit().await.map_err(to_internal_server_err)
}

/// Creates an account and emails it a temporary password. If the address
/// already has an account, its owner is emailed to say so instead; the
/// response is the same either way, so that it does not reveal who has an
/// account.
#[post("/register_user", data="<new_user>")]
async fn register_user(
    state: &State<PgPool>,
    config: &State<Config>,
    app_env: &State<AppEnv>,
    client_ip: ClientIp,
    new_user: Json<NewUserRequest>
) -> Result<Accepted<String>, ApiError> {
    limit_account_emails(state.inner(), &new_user.email, client_ip).await?;
    let response = Accepted(format!("New user instructions email sent to {}. Please check your spam folder if not received!", &new_user.email));

    let existing_user_record = UserLoginRecord::load_by_email(state.inner(), &new_user.email)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    if let Some(existing) = existing_user_record {
        info!("Registration requested for the existing account of user id {}", existing.id);
        let text = format!(include_str!("existing_account_email.txt"), &config.branding, config.login_url(), config.password_reset_url());
        send_email_async(config, app_env, &existing.name, &existing.email, &format!("Your Account with {}", &config.branding), &text)
            .await
            .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
        return Ok(response);
    }

    // Create user record with null password (must use password reset)
    let user_updated: UserUpdated = query_as("INSERT INTO person (name, email, phone, emergency_name, emergency_phone, medical_info, credits, roles) VALUES ($1, $2, $3, $4, $5, $6, 1, '') RETURNING id")
        .bind(&new_user.name)
        .bind(&new_user.email)
        .bind(&new_user.phone)
        .bind(&new_user.emergency_name)
        .bind(&new_user.emergency_phone)
        .bind(&new_user.medical_info)
        .fetch_one(state.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    info!("Created new user id {} for {}", user_updated.id, &new_user.email);

    // Create temp password and send to email
    let temp_password = create_temp_password(state.inner(), user_updated.id).await?;
    let reset_url_with_params = format!("{}?email={}&temp_pwd={}", config.password_reset_url(), encode(&new_user.email), encode(&temp_password));
    let text = format!(include_str!("register_email.txt"), &config.branding, temp_password, reset_url_with_params, TEMP_PASSWORD_EXPIRY.num_minutes());
    send_email_async(config, app_env, &new_user.name, &new_user.email, &format!("New User Registration for {}", &config.branding), &text)
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    // Send notification email to admin
    let text = format!(include_str!("register_notify_email.txt"),
        &new_user.name,
        &new_user.email,
        &new_user.phone.as_ref().unwrap_or(&"<unspecified>".to_string()),
        &new_user.emergency_name.as_ref().unwrap_or(&"<unspecified>".to_string()),
        &new_user.emergency_phone.as_ref().unwrap_or(&"<unspecified>".to_string()),
        &new_user.medical_info.as_ref().unwrap_or(&"None provided".to_string())
    );
    send_admin_email(config, app_env, &format!("New User Registration for {}", &config.branding), &text)
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    Ok(response)
}

async fn create_temp_password(pool: &PgPool, user_id: i64) -> Result<String, ApiError> {
    // Generate a temp password and expiry time
    let temp_password = PASSWORD_GENERATOR.generate_one()
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    let temp_password_hash = generate_hash(&temp_password);
    let now = Utc::now();
    let expiry_time = Utc::now().add(TEMP_PASSWORD_EXPIRY);

    // Insert or update record in temp_passwords
    let user_updated: UserUpdated = query_as(
        "INSERT INTO temp_password (person_id, pwd, sent, expiry) \
            VALUES ($1, $2, $3, $4) \
            ON CONFLICT (person_id) DO UPDATE SET pwd = $5, sent = $6, expiry = $7, attempts = 0 \
            RETURNING person_id AS id")
        .bind(user_id)
        .bind(&temp_password_hash)
        .bind(&now)
        .bind(&expiry_time)
        .bind(&temp_password_hash)
        .bind(&now)
        .bind(&expiry_time)
        .fetch_one(pool)
        .await
        .map_err(|e| ApiError::new(Status::BadRequest, e.to_string()))?;
    info!("Created temporary password for user with id {}", user_updated.id);

    // Since we are here, delete expired temp passwords
    let _ = raw_sql("DELETE FROM temp_password WHERE expiry < now()")
        .execute(pool)
        .await
        .inspect_err(|e| error!("Failed to clean temporary passwords table: {}", e));

    Ok(temp_password)
}


#[derive(Deserialize)]
struct UserPasswordReset {
    email: String,
    temp_password: String,
    new_password: String
}

#[derive(FromRow)]
struct TempPasswordRecord {
    pwd: String,
    expiry: DateTime<Utc>
}

#[post("/reset_pwd", data="<user_pwd_reset>")]
async fn reset_pwd(
    state: &State<PgPool>,
    config: &State<Config>,
    app_env: &State<AppEnv>,
    user_pwd_reset: Json<UserPasswordReset>
) -> Result<Accepted<String>, ApiError> {
    verify_suitable_password(&user_pwd_reset.new_password, &user_pwd_reset.temp_password)?;

    // Get the user; an unknown address gets the same answer as one with no
    // reset requested, so that it does not reveal who has an account
    let user_record = UserLoginRecord::load_by_email(state.inner(), &user_pwd_reset.email)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::Forbidden, NO_RESET_REQUESTED_MESSAGE.to_string()))?;

    // Get the temporary password record, counting this guess against it in the same
    // statement so that concurrent guesses cannot exceed the limit
    let temp_pwd_record: TempPasswordRecord = query_as("UPDATE temp_password SET attempts = attempts + 1 \
            WHERE person_id = $1 AND attempts < $2 \
            RETURNING pwd, expiry")
        .bind(&user_record.id)
        .bind(MAX_TEMP_PASSWORD_ATTEMPTS)
        .fetch_optional(state.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or_else(|| ApiError::new(Status::Forbidden, NO_RESET_REQUESTED_MESSAGE.to_string()))?;
    if temp_pwd_record.expiry.lt(&Utc::now()) {
        return Err(ApiError::new(Status::Forbidden, "Password reset has expired.".to_string()))
    }
    // Generated temporary passwords are upper case; accept them typed in either case
    let temp_password = user_pwd_reset.temp_password.trim().to_uppercase();
    verify_password(&temp_password, &temp_pwd_record.pwd)
        .map_err(|_e| ApiError::new(Status::Forbidden, INVALID_LOGIN_MESSAGE.to_string()))?;

    // Update the user's main password
    let updated_user: UserUpdated = query_as("UPDATE person SET pwd = $1 WHERE id = $2 RETURNING id")
        .bind(generate_hash(&user_pwd_reset.new_password))
        .bind(user_record.id)
        .fetch_one(state.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;
    info!("Updated password for user id {}", updated_user.id);

    // Log out all existing sessions, which may belong to whoever knew the old password
    let _ = query("DELETE FROM loginsession WHERE uid = $1")
        .bind(user_record.id)
        .execute(state.inner())
        .await
        .map(|r| info!("Deleted {} login session(s) for user id {}", r.rows_affected(), user_record.id))
        .inspect_err(|e| error!("Failed to delete login sessions for user id {}: {}", user_record.id, e));

    // Clean up the temporary password record
    let _ = query_as("DELETE FROM temp_password WHERE person_id = $1 RETURNING person_id AS id")
        .bind(&user_record.id)
        .fetch_one(state.inner())
        .await
        .map(|user_updated: UserUpdated| info!("Deleted temporary password for user {}", user_updated.id))
        .inspect_err(|e| error!("Failed to delete temporary password for user {}: {}", &user_record.email, e));

    // Send acknowledgement email
    let text = format!(include_str!("post_reset_email.txt"), &user_record.name, &user_record.email, config.site_host());
    let _ = send_email(config, app_env, &user_record.name, &user_record.email, &format!("Password Changed for {}", &config.branding), &text);

    Ok(Accepted(format!("Updated password for user with email {}", &user_record.email)))
}

#[derive(Serialize, Debug, PartialEq)]
struct UserListingEntry {
    id: i64,
    name: String,
    email: String,
    phone: Option<String>,
    emergency_name: Option<String>,
    emergency_phone: Option<String>,
    medical_info: Option<String>,
    roles: Vec<String>,
    credits: i16,
    pwd_defined: bool,
    status: Option<String>,
    created_at: DateTime<Utc>,
}

impl FromRow<'_, PgRow> for UserListingEntry {
    fn from_row(row: &PgRow) -> Result<Self, Error> {
        Ok(UserListingEntry {
            id: row.try_get("id")?,
            name: row.try_get("name")?,
            email: row.try_get("email")?,
            phone: row.try_get("phone").ok(),
            emergency_name: row.try_get("emergency_name").ok(),
            emergency_phone: row.try_get("emergency_phone").ok(),
            medical_info: row.try_get("medical_info").ok(),
            roles: parse_roles(row.try_get("roles")?),
            credits: row.try_get("credits")?,
            pwd_defined: row.try_get("pwd_defined")?,
            status: row.try_get("status").ok(),
            created_at: row.try_get("created_at")?,
        })
    }
}

/// Optional search criteria for the user listing. Text criteria are case-insensitive
/// "contains" matches; blank criteria are ignored.
#[derive(Default, Debug)]
struct UserSearch {
    user_id: Option<i64>,
    name: Option<String>,
    email: Option<String>
}

/// Trim a search term, treating a blank term as "no filter"
fn search_term(term: Option<String>) -> Option<String> {
    term.map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

async fn query_users(pool: &PgPool, search: UserSearch) -> Result<Vec<UserListingEntry>, ApiError> {
    let mut qb: QueryBuilder<Postgres> = Default::default();
    qb.push("SELECT id, name, email, phone, emergency_name, emergency_phone, medical_info, roles, credits, status, created_at, \
            (CASE WHEN pwd IS NULL THEN false ELSE true END) AS pwd_defined \
            FROM person");

    WhereClause::init()
        .opt_append_to(&mut qb, "id", Operator::Equal, search.user_id)
        .opt_append_to(&mut qb, "name", Operator::ILike, search_term(search.name).map(|t| like_contains(&t)))
        .opt_append_to(&mut qb, "email", Operator::ILike, search_term(search.email).map(|t| like_contains(&t)));
    qb.push(" ORDER BY name");

    qb.build_query_as()
        .fetch_all(pool)
        .await
        .map_err(|e| {
            error!("Failed to fetch user listing: {}", e);
            ApiError::new(Status::InternalServerError, e.to_string())
        })
}

#[get("/users/<user_id>")]
async fn get_user(
    pool: &State<PgPool>,
    login: LoginSession,
    user_id: i64
) -> Result<Json<UserListingEntry>, ApiError> {
    if !login.is_admin() && login.uid != user_id {
        return Err(ApiError::new(Status::Forbidden, "cannot view user record for other users".to_string()));
    }
    let res = query_users(pool.inner(), UserSearch { user_id: Some(user_id), ..Default::default() })
        .await?
        .into_iter().next()
        .ok_or(ApiError::new(Status::NotFound, format!("no user found for id {}", user_id)))?;
    Ok(Json(res))
}

/// A user as listed for a trainer: just enough to pick them, e.g. to book
/// them onto a session or record their attendance
#[derive(Serialize, Debug, PartialEq)]
struct UserSummary {
    id: i64,
    name: String,
    email: String
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(untagged)]
enum UserListing {
    Full(UserListingEntry),
    Summary(UserSummary)
}

/// List users, optionally restricted by name and/or email (case-insensitive "contains"
/// matches) and/or an exact role. All criteria are combined with AND.
///
/// Admins get full records. Trainers get every user, but only as summaries,
/// not their contact, emergency or medical details. Anyone else gets only
/// their own record.
#[get("/users/list?<name>&<email>&<role>")]
async fn list_users(
    pool: &State<PgPool>,
    login: LoginSession,
    name: Option<String>,
    email: Option<String>,
    role: Option<String>
) -> Result<Json<Vec<UserListing>>, ApiError> {
    let summarize = !login.is_admin() && login.has_role("trainer");
    let users = find_users(pool.inner(), &login, name, email, role).await?;
    Ok(Json(users.into_iter()
        .map(|u| if summarize {
            UserListing::Summary(UserSummary { id: u.id, name: u.name, email: u.email })
        } else {
            UserListing::Full(u)
        })
        .collect()))
}

/// The full records of the users `login` may list (see `list_users`) that
/// match the criteria
async fn find_users(
    pool: &PgPool,
    login: &LoginSession,
    name: Option<String>,
    email: Option<String>,
    role: Option<String>
) -> Result<Vec<UserListingEntry>, ApiError> {
    // If the user is not admin or trainer, list only returns the user
    let user_id = if login.is_admin() || login.has_role("trainer") {
        None
    } else {
        Some(login.uid)
    };

    let mut users = query_users(pool, UserSearch { user_id, name, email }).await?;
    if let Some(filter_role) = search_term(role) {
        users = users.into_iter()
            .filter(|u| u.roles.contains(&filter_role))
            .collect();
    }
    Ok(users)
}

#[derive(Deserialize)]
struct UserDeletionRequest {
    password: Option<String>
}

#[delete("/users/<user_id>", data="<deletion>")]
async fn delete_user(
    state: &State<PgPool>,
    config: &State<Config>,
    app_env: &State<AppEnv>,
    login: LoginSession,
    user_id: i64,
    deletion: Json<UserDeletionRequest>
) -> Result<NoContent, ApiError> {
    // Load the user record
    let mut login_record = UserLoginRecord::load_by_id(state.inner(), user_id)
        .await.map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?
        .ok_or(ApiError::new(Status::NotFound, format!("user id not found: {}", user_id)))?;

    if user_id == login.uid {
        // If this is the current user, require correct password even if the user is an admin
        let password = deletion.password.as_ref().ok_or(ApiError::new(Status::Forbidden, "password is required to delete profile".to_string()))?;
        login_record = verify_user(login_record, password)?;
    } else {
        // Not the current user, only admins can perform
        if !login.is_admin() {
            return Err(ApiError::new(Status::Forbidden, "admin role required".to_string()));
        }
    }

    // Actually delete the data. Related records in bookings are removed by DELETE CASCADE
    query("DELETE FROM person WHERE id = $1 RETURNING id")
        .bind(user_id)
        .execute(state.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    // Send an email to the user confirming their account has been deleted
    let text = format!(include_str!("post_delete_profile_email.txt"), &login_record.email, config.site_host());
    let _ = send_email(config, app_env, &login_record.name, &login_record.email, &format!("User Profile Deleted for {}", &config.branding), &text);

    Ok(NoContent)
}

#[derive(Deserialize, Debug)]
struct UserUpdate {
    name: String,
    email: String,
    phone: Option<String>,
    emergency_name: Option<String>,
    emergency_phone: Option<String>,
    medical_info: Option<String>,
    roles: Vec<String>,
    credits: i32,
    status: Option<String>,
}

#[put("/users/<user_id>", data="<update>")]
async fn update_user(
    state: &State<PgPool>,
    login: LoginSession,
    user_id: i64,
    update: Json<UserUpdate>
) -> Result<Accepted<String>, ApiError> {
    // Sets roles, credits and status, so admins only, even for their own
    // record; members change their own details with PATCH
    if !login.is_admin() {
        return Err(ApiError::new(Status::Forbidden, "admin role required".to_string()));
    }

    let roles_str = &update.roles.join(",");
    let _: UserLoginRecord = query_as("UPDATE person SET name = $1, email = $2, phone = $3, emergency_name = $4, emergency_phone = $5, medical_info = $6, roles = $7, credits = $8, status = $9 WHERE id = $10 RETURNING id, name, email, phone, pwd, roles, credits, status")
        .bind(&update.name)
        .bind(&update.email)
        .bind(&update.phone)
        .bind(&update.emergency_name)
        .bind(&update.emergency_phone)
        .bind(&update.medical_info)
        .bind(roles_str)
        .bind(&update.credits)
        .bind(&update.status)
        .bind(user_id)
        .fetch_one(state.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    Ok(Accepted(String::from("user updated")))
}

#[derive(Deserialize, Debug)]
struct UserPatch {
    name: Option<String>,
    phone: Option<String>,
    emergency_name: Option<String>,
    emergency_phone: Option<String>,
    medical_info: Option<String>
}
#[patch("/users/<user_id>", data="<patch>")]
async fn patch_user(
    pool: &State<PgPool>,
    login: LoginSession,
    user_id: i64,
    patch: Json<UserPatch>
) -> Result<Accepted<String>, ApiError> {
    if login.uid != user_id && !login.is_admin() {
        return Err(ApiError::new(Status::Forbidden, "cannot edit user record for other users".to_string()));
    }

    let mut qb: QueryBuilder<Postgres> = QueryBuilder::new("UPDATE person");
    let mut operator = " SET ";
    if let Some(name) = &patch.name {
        qb.push(operator);
        qb.push("name = ");
        qb.push_bind(name);
        operator = ", ";
    }
    if let Some(phone) = &patch.phone {
        qb.push(operator);
        qb.push("phone = ");
        qb.push_bind(phone);
        operator = ", ";
    }
    if let Some(emergency_name) = &patch.emergency_name {
        qb.push(operator);
        qb.push("emergency_name = ");
        qb.push_bind(emergency_name);
        operator = ", ";
    }
    if let Some(emergency_phone) = &patch.emergency_phone {
        qb.push(operator);
        qb.push("emergency_phone = ");
        qb.push_bind(emergency_phone);
        operator = ", ";
    }
    if let Some(medical_info) = &patch.medical_info {
        qb.push(operator);
        qb.push("medical_info = ");
        qb.push_bind(medical_info);
        operator = ", ";
    }
    qb.push(" WHERE id = ");
    qb.push_bind(user_id);
    qb.push(" RETURNING id");

    if " SET ".eq(operator) {
        // No fields were set, don't execute the SQL
        return Ok(Accepted(String::from("no changes to user data")));
    }

    qb.build()
        .execute(pool.inner())
        .await
        .map_err(|e| ApiError::new(Status::InternalServerError, e.to_string()))?;

    Ok(Accepted(String::from("user updated")))
}

fn verify_suitable_password(new_password: &str, current_password: &str) -> Result<(), ApiError> {
    // Check suitability of new password
    if new_password.eq(current_password) {
        return Err(ApiError::new(Status::Forbidden, "new password cannot be the same as the current password".to_string()));
    }
    if new_password.chars().count() < 8 {
        return Err(ApiError::new(Status::Forbidden, "new password must be at least 8 characters in length".to_string()));
    }
    Ok(())
}

fn parse_roles(roles_str: &str) -> Vec<String> {
    let parsed_roles = roles_str
        .split(",")
        .map(|s| s.to_string())
        .collect::<Vec<_>>();

    if vec![String::from("")].eq(&parsed_roles) {
        Vec::new()
    } else {
        parsed_roles
    }
}

#[cfg(test)]
mod tests {
    use chrono::{Days, Utc};
    use rocket::http::Status;
    use rocket::State;
    use crate::apierror::ApiError;
    use sqlx::{query, query_as, Column, Executor, FromRow, PgPool, Row};
    use crate::users::{find_users, get_user, list_users, UserListing};
    use crate::loginsession::{LoginSession, Roles};

    const DEFAULT_PASSWORD: &str = "password";
    const DEFAULT_PASSWORD_HASH: Option<&str> = Some("$argon2id$v=19$m=19456,t=2,p=1$X6SS0kJdO6uW3snBe7t1hA$gcYt1rDiSi+f1Rh0tQK+xzgF6ou7zzEbY/2XW33z3YE");

    #[derive(FromRow)]
    struct BigintRecord {
        id: i64
    }
    async fn create_person(pool: &PgPool, email: &str, pwd: Option<&str>, roles: &str, credits: i32) -> i64 {
        let member_id: BigintRecord = query_as("insert into person (name, email, pwd, roles, credits) values ('Test User', $1, $2, $3, $4) returning id")
            .bind(email)
            .bind(pwd)
            .bind(roles)
            .bind(credits)
            .fetch_one(pool)
            .await.unwrap();
        member_id.id
    }

    async fn create_named_person(pool: &PgPool, name: &str, email: &str, roles: &str) -> i64 {
        let member_id: BigintRecord = query_as("insert into person (name, email, roles, credits) values ($1, $2, $3, 0) returning id")
            .bind(name)
            .bind(email)
            .bind(roles)
            .fetch_one(pool)
            .await.unwrap();
        member_id.id
    }

    fn create_login(uid: i64, name: &str, role: &str) -> LoginSession {
        LoginSession {
            sessionid: "xxx".to_string(),
            uid,
            name: name.to_string(),
            email: format!("{}@example.com", name),
            roles: Roles::parse(role),
            status: None,
            loggedin: None, loggedin_from: None,
            expiry: Utc::now().checked_add_days(Days::new(1)).unwrap().fixed_offset()
        }
    }

    #[sqlx::test]
    async fn verify_user_by_email(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();

        let person_id = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let verify_result = crate::users::verify_user_by_email(&pool, "joe@example.com", DEFAULT_PASSWORD).await.unwrap();
        assert_eq!(person_id, verify_result.id);
    }

    #[sqlx::test]
    async fn verify_user_by_id(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();

        let person_id = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let verify_result = crate::users::verify_user_by_id(&pool, person_id, DEFAULT_PASSWORD).await.unwrap();
        assert_eq!("joe@example.com", verify_result.email);
    }

    #[sqlx::test]
    async fn verify_user_by_id_incorrect_pwd(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();

        let person_id = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let verify_result = crate::users::verify_user_by_id(&pool, person_id, "wrong").await;
        assert_eq!(ApiError::new(Status::Unauthorized, "incorrect username or password".to_string()), verify_result.err().unwrap());
    }

    #[sqlx::test]
    async fn get_users(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let pid1 = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let pid2 = create_person(&pool, "bob@example.com", Option::None, "member", 0).await;

        let login = create_login(-1, "admin", "admin");
        assert_eq!("joe@example.com", get_user(State::from(&pool), login.clone(), pid1).await.unwrap().email);
        assert_eq!("bob@example.com", get_user(State::from(&pool), login.clone(), pid2).await.unwrap().email);
        assert_eq!(Err(ApiError::new(Status::NotFound, "no user found for id -1".to_string())), get_user(State::from(&pool), login.clone(), -1).await);
    }

    #[sqlx::test]
    async fn new_person_is_created_now(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let before = Utc::now();
        let pid = create_person(&pool, "joe@example.com", None, "member", 0).await;
        let after = Utc::now();

        let created_at = get_user(State::from(&pool), create_login(-1, "admin", "admin"), pid).await.unwrap().created_at;
        // The database clock may be a little off the test's
        assert!(created_at > before - chrono::Duration::seconds(5) && created_at < after + chrono::Duration::seconds(5), "{created_at}");
    }

    #[sqlx::test]
    async fn list_users_admin(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_person(&pool, "joe@example.com", None, "member", 0).await;
        create_person(&pool, "bob@example.com", None, "member", 0).await;

        let result = find_users(&pool, &create_login(-1, "admin", "admin"), None, None, None).await.unwrap();

        assert_eq!(2, result.len());
    }

    #[sqlx::test]
    async fn list_users_trainer_gets_summaries(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let trainer = create_named_person(&pool, "Tina Trainer", "tina@example.com", "member,trainer").await;
        let member = create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member").await;
        query("UPDATE person SET phone = '0123', emergency_name = 'Jane', emergency_phone = '0456', medical_info = 'asthma' WHERE id = $1")
            .bind(member).execute(&pool).await.unwrap();

        let as_json = |listing: Vec<UserListing>| rocket::serde::json::serde_json::to_value(listing).unwrap();

        // Trainers get everyone, but only enough to pick them
        let listing = list_users(State::from(&pool), create_login(trainer, "Tina Trainer", "member,trainer"), None, None, None).await.unwrap().0;
        assert_eq!(rocket::serde::json::serde_json::json!([
            { "id": member, "name": "Joe Bloggs", "email": "joe@example.com" },
            { "id": trainer, "name": "Tina Trainer", "email": "tina@example.com" }
        ]), as_json(listing));

        // Admins, including admins who are also trainers, get full records
        for roles in ["admin", "admin,trainer"] {
            let listing = as_json(list_users(State::from(&pool), create_login(-1, "admin", roles), None, None, None).await.unwrap().0);
            assert_eq!("asthma", listing[0]["medical_info"], "{roles}");
            assert_eq!("0456", listing[0]["emergency_phone"], "{roles}");
        }

        // Members get only their own full record
        let listing = as_json(list_users(State::from(&pool), create_login(member, "Joe Bloggs", "member"), None, None, None).await.unwrap().0);
        assert_eq!(1, listing.as_array().unwrap().len());
        assert_eq!("asthma", listing[0]["medical_info"]);
    }

    #[sqlx::test]
    async fn list_users_nonadmin(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let user1 = create_person(&pool, "joe@example.com", None, "member", 0).await;
        let user2 = create_person(&pool, "bob@example.com", None, "member", 0).await;

        let result = find_users(&pool, &create_login(user1, "user1§", "member"), None, None, None).await.unwrap();
        assert_eq!(1, result.len());
        assert_eq!("joe@example.com", result[0].email);
    }

    #[sqlx::test]
    async fn list_users_nonadmin_search_other_user(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let user1 = create_person(&pool, "joe@example.com", None, "member", 0).await;
        create_person(&pool, "bob@example.com", None, "member", 0).await;

        // A non-admin searching for someone else still only ever sees themselves (here: nobody)
        let result = find_users(&pool, &create_login(user1, "user1", "member"), None, Some("bob".to_string()), None).await.unwrap();
        assert_eq!(0, result.len());
    }

    #[sqlx::test]
    async fn list_users_filter_by_name(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member").await;
        create_named_person(&pool, "Bob Jones", "bob@example.com", "member").await;
        create_named_person(&pool, "Mary O'Brien", "mary@example.com", "member").await;

        let admin = create_login(-1, "admin", "admin");

        // Case-insensitive substring match, surrounding whitespace ignored
        let result = find_users(&pool, &admin, Some("  jo  ".to_string()), None, None).await.unwrap();
        assert_eq!(vec!["Bob Jones", "Joe Bloggs"], result.iter().map(|u| u.name.as_str()).collect::<Vec<_>>());

        let result = find_users(&pool, &admin, Some("o'b".to_string()), None, None).await.unwrap();
        assert_eq!(vec!["Mary O'Brien"], result.iter().map(|u| u.name.as_str()).collect::<Vec<_>>());

        // A blank name is the same as no filter
        let result = find_users(&pool, &admin, Some("   ".to_string()), None, None).await.unwrap();
        assert_eq!(3, result.len());

        // Pattern metacharacters are matched literally, not as wildcards
        let result = find_users(&pool, &admin, Some("%".to_string()), None, None).await.unwrap();
        assert_eq!(0, result.len());
        let result = find_users(&pool, &admin, Some("_".to_string()), None, None).await.unwrap();
        assert_eq!(0, result.len());
    }

    #[sqlx::test]
    async fn list_users_filter_by_email(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member").await;
        create_named_person(&pool, "Bob Jones", "bob@example.org", "member").await;

        let admin = create_login(-1, "admin", "admin");

        let result = find_users(&pool, &admin, None, Some("EXAMPLE.ORG".to_string()), None).await.unwrap();
        assert_eq!(vec!["bob@example.org"], result.iter().map(|u| u.email.as_str()).collect::<Vec<_>>());

        let result = find_users(&pool, &admin, None, Some("@example".to_string()), None).await.unwrap();
        assert_eq!(2, result.len());

        let result = find_users(&pool, &admin, None, Some("nobody".to_string()), None).await.unwrap();
        assert_eq!(0, result.len());
    }

    #[sqlx::test]
    async fn list_users_filter_by_role(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member,trainer").await;
        create_named_person(&pool, "Bob Jones", "bob@example.com", "member").await;
        create_named_person(&pool, "Tina Trainer", "tina@example.com", "trainer-assistant").await;

        let admin = create_login(-1, "admin", "admin");

        // Role is an exact match on one of the person's roles
        let result = find_users(&pool, &admin, None, None, Some("trainer".to_string())).await.unwrap();
        assert_eq!(vec!["Joe Bloggs"], result.iter().map(|u| u.name.as_str()).collect::<Vec<_>>());

        // Blank role is ignored
        let result = find_users(&pool, &admin, None, None, Some("".to_string())).await.unwrap();
        assert_eq!(3, result.len());
    }

    #[sqlx::test]
    async fn list_users_filters_combined(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member,trainer").await;
        create_named_person(&pool, "Joe Jones", "jj@example.com", "member").await;
        create_named_person(&pool, "Bob Jones", "bob@example.com", "trainer").await;

        let admin = create_login(-1, "admin", "admin");

        // All criteria must match
        let result = find_users(&pool, &admin, Some("joe".to_string()), Some("example.com".to_string()), Some("trainer".to_string())).await.unwrap();
        assert_eq!(vec!["Joe Bloggs"], result.iter().map(|u| u.name.as_str()).collect::<Vec<_>>());

        let result = find_users(&pool, &admin, Some("jones".to_string()), Some("jj".to_string()), None).await.unwrap();
        assert_eq!(vec!["Joe Jones"], result.iter().map(|u| u.name.as_str()).collect::<Vec<_>>());
    }

    #[sqlx::test]
    async fn update_user_status(pool: PgPool) {
        use rocket::serde::json::Json;
        use crate::users::{update_user, UserUpdate};

        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let pid = create_named_person(&pool, "Joe Bloggs", "joe@example.com", "member").await;
        let admin = create_login(-1, "admin", "admin");

        let update = |status: Option<&str>| Json(UserUpdate {
            name: "Joe Bloggs".to_string(),
            email: "joe@example.com".to_string(),
            phone: None, emergency_name: None, emergency_phone: None, medical_info: None,
            roles: vec!["member".to_string()],
            credits: 0,
            status: status.map(|s| s.to_string())
        });

        assert_eq!(None, get_user(State::from(&pool), admin.clone(), pid).await.unwrap().status);

        update_user(State::from(&pool), admin.clone(), pid, update(Some("green"))).await.unwrap();
        assert_eq!(Some("green".to_string()), get_user(State::from(&pool), admin.clone(), pid).await.unwrap().status);

        // Status can be cleared again ("None")
        update_user(State::from(&pool), admin.clone(), pid, update(None)).await.unwrap();
        assert_eq!(None, get_user(State::from(&pool), admin.clone(), pid).await.unwrap().status);
    }

    fn forbidden(result: Result<impl std::fmt::Debug, ApiError>) -> bool {
        matches!(result, Err(ApiError(status, _)) if status == Status::Forbidden)
    }

    #[sqlx::test]
    async fn get_user_is_limited_to_self_unless_admin(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_named_person(&pool, "Joe", "joe@example.com", "member").await;
        let bob = create_named_person(&pool, "Bob", "bob@example.com", "member").await;
        let joe_login = create_login(joe, "Joe", "member");

        assert_eq!("joe@example.com", get_user(State::from(&pool), joe_login.clone(), joe).await.unwrap().email);
        assert!(forbidden(get_user(State::from(&pool), joe_login, bob).await));
        assert_eq!("bob@example.com", get_user(State::from(&pool), create_login(-1, "admin", "admin"), bob).await.unwrap().email);
    }

    #[sqlx::test]
    async fn put_user_is_admin_only(pool: PgPool) {
        use rocket::serde::json::Json;
        use crate::users::{update_user, UserUpdate};

        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_named_person(&pool, "Joe", "joe@example.com", "member").await;
        let bob = create_named_person(&pool, "Bob", "bob@example.com", "member").await;
        let admin_id = create_named_person(&pool, "Admin", "admin@example.com", "admin").await;
        let joe_login = create_login(joe, "Joe", "member");
        let admin = create_login(admin_id, "Admin", "admin");

        let update = |name: &str, email: &str, roles: &[&str], credits: i32| Json(UserUpdate {
            name: name.to_string(),
            email: email.to_string(),
            phone: None, emergency_name: None, emergency_phone: None, medical_info: None,
            roles: roles.iter().map(|r| r.to_string()).collect(),
            credits,
            status: None
        });

        // A member can neither promote themselves nor change anyone else
        assert!(forbidden(update_user(State::from(&pool), joe_login.clone(), joe, update("Joe", "joe@example.com", &["admin"], 100)).await));
        assert!(forbidden(update_user(State::from(&pool), joe_login.clone(), bob, update("Bob", "bob@example.com", &["member"], 100)).await));
        let joe_record = get_user(State::from(&pool), admin.clone(), joe).await.unwrap().into_inner();
        assert_eq!((vec!["member".to_string()], 0), (joe_record.roles, joe_record.credits));
        assert_eq!(0, get_user(State::from(&pool), admin.clone(), bob).await.unwrap().credits);

        // Admins can edit anyone, themselves included
        update_user(State::from(&pool), admin.clone(), bob, update("Bob", "bob@example.com", &["member"], 3)).await.unwrap();
        assert_eq!(3, get_user(State::from(&pool), admin.clone(), bob).await.unwrap().credits);
        update_user(State::from(&pool), admin.clone(), admin_id, update("Admin Renamed", "admin@example.com", &["admin"], 0)).await.unwrap();
        assert_eq!("Admin Renamed", get_user(State::from(&pool), admin.clone(), admin_id).await.unwrap().name);
    }

    #[sqlx::test]
    async fn patch_user_is_limited_to_self_unless_admin(pool: PgPool) {
        use rocket::serde::json::Json;
        use crate::users::{patch_user, UserPatch};

        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_named_person(&pool, "Joe", "joe@example.com", "member").await;
        let bob = create_named_person(&pool, "Bob", "bob@example.com", "member").await;
        let admin_id = create_named_person(&pool, "Admin", "admin@example.com", "admin").await;
        let joe_login = create_login(joe, "Joe", "member");
        let admin = create_login(admin_id, "Admin", "admin");
        let rename = |name: &str| Json(UserPatch {
            name: Some(name.to_string()), phone: None, emergency_name: None, emergency_phone: None, medical_info: None
        });
        let name_of = |id: i64| {
            let pool = pool.clone();
            let admin = admin.clone();
            async move { get_user(State::from(&pool), admin, id).await.unwrap().into_inner().name }
        };

        patch_user(State::from(&pool), joe_login.clone(), joe, rename("Joseph")).await.unwrap();
        assert_eq!("Joseph", name_of(joe).await);

        assert!(forbidden(patch_user(State::from(&pool), joe_login, bob, rename("Hacked")).await));
        assert_eq!("Bob", name_of(bob).await);

        patch_user(State::from(&pool), admin.clone(), bob, rename("Robert")).await.unwrap();
        assert_eq!("Robert", name_of(bob).await);
        patch_user(State::from(&pool), admin.clone(), admin_id, rename("Administrator")).await.unwrap();
        assert_eq!("Administrator", name_of(admin_id).await);
    }

    #[sqlx::test]
    async fn created_at_cannot_be_changed(pool: PgPool) {
        use rocket::serde::json::{from_str, Json};
        use crate::users::{patch_user, update_user, UserPatch, UserUpdate};

        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_named_person(&pool, "Joe", "joe@example.com", "member").await;
        let admin = create_login(-1, "admin", "admin");
        let created_at = get_user(State::from(&pool), admin.clone(), joe).await.unwrap().created_at;

        // Request bodies naming created_at, from the member and from an admin
        let patch: UserPatch = from_str(r#"{"name": "Joseph", "created_at": "2000-01-01T00:00:00Z"}"#).unwrap();
        patch_user(State::from(&pool), create_login(joe, "Joe", "member"), joe, Json(patch)).await.unwrap();
        let update: UserUpdate = from_str(r#"{"name": "Joe", "email": "joe@example.com", "roles": ["member"], "credits": 0,
            "created_at": "2000-01-01T00:00:00Z"}"#).unwrap();
        update_user(State::from(&pool), admin.clone(), joe, Json(update)).await.unwrap();

        let record = get_user(State::from(&pool), admin, joe).await.unwrap();
        assert_eq!("Joe", record.name);
        assert_eq!(created_at, record.created_at);
    }

    #[sqlx::test]
    async fn list_users_with_pwd_defined_as_admin(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        create_person(&pool, "bob@example.com", None, "member", 0).await;

        let result = find_users(&pool, &create_login(-1, "admin", "admin"), None, None, None).await.unwrap();

        assert_eq!(2, result.len());
        assert_eq!(true, result.get(0).unwrap().pwd_defined);
        assert_eq!(false, result.get(1).unwrap().pwd_defined);
    }


    #[test]
    fn reset_request_ignores_client_supplied_urls() {
        // Clients may still send the old URL fields; they are accepted and ignored
        let request: crate::users::PasswordResetRequest = rocket::serde::json::from_str(
            r#"{"email": "joe@example.com", "website_url": "evil.example", "reset_url": "https://evil.example/reset"}"#).unwrap();
        assert_eq!("joe@example.com", request.email);
    }

    #[sqlx::test]
    async fn reset_email_links_to_configured_site(pool: PgPool) {
        use rocket::serde::json::{from_str, Json};
        use crate::config::{AppEnv, Config};
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let config = Config::load().unwrap();

        let request: crate::users::PasswordResetRequest = from_str(
            r#"{"email": "joe@example.com", "reset_url": "https://evil.example/reset"}"#).unwrap();
        crate::users::request_pwd_reset(State::from(&pool), State::from(&config), State::from(&AppEnv::default()), crate::common::ClientIp(None), Json(request)).await.unwrap();

        let sent = crate::notifications::get_sent_messages();
        let body = &sent.last().expect("reset email should be sent").2;
        assert!(body.contains(&format!("{}?email=joe%40example.com&temp_pwd=", config.password_reset_url())), "{body}");
        assert!(!body.contains("evil.example"), "{body}");
    }

    fn client(ip: &str) -> crate::common::ClientIp {
        crate::common::ClientIp(Some(ip.parse().unwrap()))
    }

    /// The response message to a password reset request
    async fn request_reset(pool: &PgPool, email: &str, ip: &str) -> Result<String, ApiError> {
        use rocket::serde::json::Json;
        use crate::config::{AppEnv, Config};
        let request = crate::users::PasswordResetRequest { email: email.to_string() };
        crate::users::request_pwd_reset(State::from(pool), State::from(&Config::load().unwrap()), State::from(&AppEnv::default()), client(ip), Json(request))
            .await
            .map(|accepted| accepted.0)
    }

    /// The response message to a registration
    async fn register(pool: &PgPool, email: &str, ip: &str) -> Result<String, ApiError> {
        use rocket::serde::json::Json;
        use crate::config::{AppEnv, Config};
        let request = crate::users::NewUserRequest {
            name: "New User".to_string(), email: email.to_string(),
            phone: None, emergency_name: None, emergency_phone: None, medical_info: None
        };
        crate::users::register_user(State::from(pool), State::from(&Config::load().unwrap()), State::from(&AppEnv::default()), client(ip), Json(request))
            .await
            .map(|accepted| accepted.0)
    }

    /// (recipient, subject) of the emails sent so far
    fn sent_emails() -> Vec<(String, String)> {
        crate::notifications::get_sent_messages().into_iter().map(|(to, subject, _)| (to, subject)).collect()
    }

    #[sqlx::test]
    async fn account_emails_do_not_reveal_who_is_registered(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        create_person(&pool, "bob@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let without = |message: String, email: &str| message.replace(email, "<email>");

        // Password reset: the same answer, but only an account gets an email
        let registered = request_reset(&pool, "joe@example.com", "203.0.113.1").await.unwrap();
        let unregistered = request_reset(&pool, "nobody@example.com", "203.0.113.1").await.unwrap();
        assert_eq!(without(registered, "joe@example.com"), without(unregistered, "nobody@example.com"));
        assert_eq!(vec!["joe@example.com"], sent_emails().iter().map(|(to, _)| to.as_str()).collect::<Vec<_>>());

        // Registration: an existing account's owner is told so, and nothing is created
        let existing = register(&pool, "bob@example.com", "203.0.113.1").await.unwrap();
        let new = register(&pool, "new@example.com", "203.0.113.1").await.unwrap();
        assert_eq!(without(existing, "bob@example.com"), without(new, "new@example.com"));
        let emails = sent_emails();
        assert_eq!("bob@example.com", emails[1].0);
        assert!(emails[1].1.starts_with("Your Account with"), "{emails:?}");
        assert!(crate::notifications::get_sent_messages()[1].2.contains("You already have an account"));
        assert_eq!("new@example.com", emails[2].0);
        let people: i64 = query("SELECT count(*) FROM person").fetch_one(&pool).await.unwrap().get(0);
        assert_eq!(3, people);

        // Resetting with an unknown address is refused like one with no reset requested
        let unknown = reset_pwd(&pool, "nobody@example.com", "ABCDEFGH").await.unwrap_err();
        let not_requested = reset_pwd(&pool, "bob@example.com", "ABCDEFGH").await.unwrap_err();
        assert_eq!(not_requested, unknown);
        assert_eq!(Status::Forbidden, unknown.0);
    }

    #[sqlx::test]
    async fn account_emails_are_limited(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let too_many = Status::TooManyRequests;
        let requested_ago = |email: &'static str, hours: i64, count: usize| {
            let pool = pool.clone();
            async move {
                for _ in 0..count {
                    query("INSERT INTO account_email_request (email, client_ip, requested) VALUES ($1, '198.51.100.1', now() - make_interval(hours => $2::int))")
                        .bind(email).bind(hours).execute(&pool).await.unwrap();
                }
            }
        };

        // A second request for an address within two minutes, registered or not,
        // and whatever the case of the address
        for email in ["joe@example.com", "nobody@example.com"] {
            request_reset(&pool, email, "203.0.113.1").await.unwrap();
            assert_eq!(too_many, request_reset(&pool, &email.to_uppercase(), "203.0.113.2").await.unwrap_err().0, "{email}");
            assert_eq!(too_many, register(&pool, email, "203.0.113.3").await.unwrap_err().0, "{email}");
        }

        // Five a day for an address; older requests no longer count
        requested_ago("daily@example.com", 3, 5).await;
        assert_eq!(too_many, request_reset(&pool, "daily@example.com", "203.0.113.4").await.unwrap_err().0);
        requested_ago("yesterday@example.com", 25, 5).await;
        request_reset(&pool, "yesterday@example.com", "203.0.113.4").await.unwrap();

        // Ten an hour from a client
        for i in 0..10 {
            request_reset(&pool, &format!("user{i}@example.com"), "203.0.113.5").await.unwrap();
        }
        assert_eq!(too_many, request_reset(&pool, "user10@example.com", "203.0.113.5").await.unwrap_err().0);
        request_reset(&pool, "user10@example.com", "203.0.113.6").await.unwrap();

        // Only joe's reset was sent
        assert_eq!(vec!["joe@example.com"], sent_emails().iter().map(|(to, _)| to.as_str()).collect::<Vec<_>>());
    }

    async fn reset_pwd(pool: &PgPool, email: &str, temp_password: &str) -> Result<(), ApiError> {
        use rocket::serde::json::Json;
        use crate::config::{AppEnv, Config};
        let request = crate::users::UserPasswordReset {
            email: email.to_string(),
            temp_password: temp_password.to_string(),
            new_password: "new password".to_string()
        };
        crate::users::reset_pwd(State::from(pool), State::from(&Config::load().unwrap()), State::from(&AppEnv::default()), Json(request))
            .await
            .map(|_| ())
    }

    #[sqlx::test]
    async fn temp_password_is_discarded_after_too_many_guesses(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let temp_password = crate::users::create_temp_password(&pool, joe).await.unwrap();
        assert_eq!(8, temp_password.len());

        for _ in 0..crate::users::MAX_TEMP_PASSWORD_ATTEMPTS {
            let err = reset_pwd(&pool, "joe@example.com", "WRONGPWD").await.unwrap_err();
            assert_eq!(Status::Forbidden, err.0);
        }

        // Even the right temporary password is now refused
        let err = reset_pwd(&pool, "joe@example.com", &temp_password).await.unwrap_err();
        assert_eq!(Status::Forbidden, err.0);
    }

    #[sqlx::test]
    async fn password_reset_logs_out_existing_sessions(pool: PgPool) {
        pool.execute(include_str!("../schema.sql")).await.unwrap();
        let joe = create_person(&pool, "joe@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        let bob = create_person(&pool, "bob@example.com", DEFAULT_PASSWORD_HASH, "member", 0).await;
        for (id, uid) in [("joe1", joe), ("joe2", joe), ("bob1", bob)] {
            query("INSERT INTO loginsession (id, uid, expiry) VALUES ($1, $2, now() + interval '1 day')")
                .bind(id).bind(uid).execute(&pool).await.unwrap();
        }
        let temp_password = crate::users::create_temp_password(&pool, joe).await.unwrap();

        // Lower case is accepted for the (upper case) temporary password
        reset_pwd(&pool, "joe@example.com", &temp_password.to_lowercase()).await.unwrap();

        let remaining: Vec<String> = query("SELECT id FROM loginsession ORDER BY id")
            .fetch_all(&pool).await.unwrap()
            .iter().map(|r| r.get("id")).collect();
        assert_eq!(vec!["bob1".to_string()], remaining);
    }
}