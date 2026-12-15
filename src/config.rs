use std::env;
use std::fmt::{Display, Formatter};

use chrono_tz::Tz;

use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct ConfigError {
    message: String
}
impl ConfigError {
    pub(crate) fn new(message: String) -> Self {ConfigError{message}}
}
impl Display for ConfigError {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "configuration error: {}", self.message)
    }
}

#[derive(Serialize, Deserialize, Debug)]
pub(crate) struct Config {
    pub(crate) branding: String,
    pub(crate) smtp_host: String,
    pub(crate) smtp_port: u16,
    pub(crate) email_sender_name: String,
    pub(crate) email_sender_address: String,
    pub(crate) email_replyto_name: String,
    pub(crate) email_replyto_address: String,
    pub(crate) email_admin_notifications: Vec<String>,
    pub(crate) timezone_name: String,
    /// The website's public origin, e.g. https://example.org. Links in emails
    /// are built from this, never from values supplied by the client.
    /// Overridden by the SITE_URL environment variable (e.g. for local development).
    pub(crate) site_url: String
}

impl Default for Config {
    fn default() -> Self {
        panic!("No default config")
    }
}

impl Config {
    pub(crate) fn load() -> Result<Config, ConfigError> {
        let mut config_path = env::current_dir()
            .map_err(|e| ConfigError::new(format!("failed to get current directory: {}", e)))?;
        config_path.push("Config.toml");
        info!("Loading config from path {}", &config_path.display());
        let mut config: Self = confy::load_path(config_path).map_err(|e| ConfigError::new(e.to_string()))?;
        if let Ok(site_url) = env::var("SITE_URL") {
            config.site_url = site_url;
        }
        config.site_url = config.site_url.trim_end_matches('/').to_string();

        // Validate
        config.get_timezone()?;
        if !(config.site_url.starts_with("https://") || config.site_url.starts_with("http://")) {
            return Err(ConfigError::new(format!("site_url must be an http(s) URL: {}", config.site_url)));
        }

        Ok(config)
    }

    /// The website's password reset page
    pub(crate) fn password_reset_url(&self) -> String {
        format!("{}/passwordreset.html", self.site_url)
    }

    /// The website's login page
    pub fn login_url(&self) -> String {
        format!("{}/login.html", self.site_url)
    }

    /// The website's host name, for naming the site in emails
    pub(crate) fn site_host(&self) -> &str {
        self.site_url.split_once("://").map(|(_, host)| host).unwrap_or(&self.site_url)
    }

    pub(crate) fn get_timezone(&self) -> Result<Tz, ConfigError> {
        self.timezone_name.as_str().parse().map_err(|e| ConfigError::new(format!("invalid timezone: {}", e)))
    }
}

#[derive(Deserialize)]
pub(crate) struct AppEnv {
    pub(crate) database_url: String,
    pub(crate) access_token_key: String,
    pub(crate) refresh_token_key: String,
    pub(crate) smtp_username: String,
    pub(crate) smtp_password: String,
    pub(crate) cookie_secure: bool,
    pub(crate) cors_allowed: String,
    pub(crate) _rocket_secret_key: String,
}

impl Drop for AppEnv {
    fn drop(&mut self) {
        self.access_token_key.zeroize();
        self.refresh_token_key.zeroize();
        self.smtp_username.zeroize();
        self.smtp_password.zeroize();
    }
}

impl AppEnv {
    pub(crate) fn new_from_env() -> Result<AppEnv, String> {
        Ok(Self {
            database_url: field_from_env("DATABASE_URL")?,
            access_token_key: field_from_env("ACCESS_TOKEN_KEY")?,
            refresh_token_key: field_from_env("REFRESH_TOKEN_KEY")?,
            smtp_username: field_from_env("SMTP_USERNAME")?,
            smtp_password: field_from_env("SMTP_PASSWORD")?,
            cookie_secure: env::var("COOKIE_SECURE").map(|v| v != "false").unwrap_or(true),
            cors_allowed: field_from_env("CORS_ALLOWED")?,
            _rocket_secret_key: field_from_env("ROCKET_SECRET_KEY")?,
        })
    }

    /// The environment for a scheduled job, which needs only the database and
    /// email settings; the server's other secrets are left empty
    pub(crate) fn new_for_job_from_env() -> Result<AppEnv, String> {
        Ok(Self {
            database_url: field_from_env("DATABASE_URL")?,
            access_token_key: String::new(),
            refresh_token_key: String::new(),
            smtp_username: field_from_env("SMTP_USERNAME")?,
            smtp_password: field_from_env("SMTP_PASSWORD")?,
            cookie_secure: true,
            cors_allowed: String::new(),
            _rocket_secret_key: String::new(),
        })
    }
}
#[cfg(test)]
impl Default for AppEnv {
    fn default() -> Self {
        Self { database_url: Default::default(), access_token_key: Default::default(), refresh_token_key: Default::default(), smtp_username: Default::default(), smtp_password: Default::default(), cookie_secure: true, cors_allowed: Default::default(), _rocket_secret_key: Default::default() }
    }
}

fn field_from_env(field_name: &str) -> Result<String, String> {
    env::var(field_name).map_err(|e| format!("{}: {}", e, field_name))
}

#[cfg(test)]
mod tests {
    use crate::Config;

    #[test]
    fn test_load() {
        let config = Config::load().unwrap();
        assert_eq!("Another Level", config.branding);
    }
}