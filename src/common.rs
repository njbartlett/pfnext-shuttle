use std::fmt::Display;
use std::net::IpAddr;

use chrono::{DateTime, FixedOffset, NaiveDate};
use result::OptionResultExt;
use rocket::figment::Figment;
use rocket::http::Status;
use rocket::Request;
use crate::apierror::ApiError;

pub fn parse_opt_date(str: Option<String>) -> Result<Option<DateTime<FixedOffset>>, ApiError> {
    str.map(|s| DateTime::parse_from_rfc3339(&s))
        .invert()
        .map_err(|e| ApiError::new(Status::UnprocessableEntity, e.to_string()))
}

pub fn parse_opt_naive_date(str: Option<String>, fmt: &str)  -> Result<Option<NaiveDate>, ApiError> {
    str.map(|s| NaiveDate::parse_from_str(&s, fmt))
        .invert()
        .map_err(|e| ApiError::new(Status::UnprocessableEntity, e.to_string()))
}

pub fn to_internal_server_err<D: Display>(err: D) -> ApiError {
    warn!("Internal Server Error: {err}");
    ApiError::new(Status::InternalServerError, err.to_string())
}
/// The header DigitalOcean App Platform puts the client's IP address in,
/// overwriting any value the client sent. (It strips X-Real-IP, and appends
/// to X-Forwarded-For, whose first entry the client controls.)
pub const CLIENT_IP_HEADER: &str = "do-connecting-ip";

/// Rocket's configuration (Rocket.toml and ROCKET_ variables), taking the
/// client's IP address from CLIENT_IP_HEADER
pub fn rocket_figment() -> Figment {
    rocket::Config::figment().merge(("ip_header", CLIENT_IP_HEADER))
}

/// The client's IP address: from the configured IP header when the platform
/// sent it, otherwise the connection's address (e.g. in local development).
/// Never from X-Forwarded-For or X-Real-IP, which clients can set.
pub fn client_ip(request: &Request<'_>) -> Option<IpAddr> {
    request.real_ip()
        .or_else(|| request.remote().map(|addr| addr.ip()))
        .map(|ip| ip.to_canonical())
}

/// Request guard for the client's IP address (see `client_ip`), if known
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClientIp(pub Option<IpAddr>);

#[rocket::async_trait]
impl<'r> rocket::request::FromRequest<'r> for ClientIp {
    type Error = std::convert::Infallible;

    async fn from_request(request: &'r Request<'_>) -> rocket::request::Outcome<Self, Self::Error> {
        rocket::request::Outcome::Success(ClientIp(client_ip(request)))
    }
}
