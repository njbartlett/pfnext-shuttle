#[cfg(test)]
use std::cell::RefCell;

use mail_send::mail_builder::headers::address::Address;
use mail_send::mail_builder::MessageBuilder;
#[cfg(not(test))]
use mail_send::{SmtpClientBuilder, Credentials};
#[cfg(not(test))]
use mail_send::smtp::message::{IntoMessage, Message};

use crate::config::{AppEnv, Config};

/// Select ring as the process-wide rustls crypto provider. Must be called before
/// any email is sent: the build enables both the ring (mail-send) and aws-lc-rs
/// (AWS SDK) rustls providers, and with no default installed rustls panics when
/// mail-send builds its TLS config in SmtpClientBuilder::new. Safe to call again.
pub fn install_crypto_provider() {
    // Err only means a provider is already installed
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn send_email<'a>(
    config: &'a Config,
    app_env: &AppEnv,
    to_name: &'a str,
    to_email: &'a str,
    subject: &'a str,
    text: &'a str
) -> Result<(), mail_send::Error> {
    let mb = build_message(config, to_name, to_email, subject, text);
    internal_send_email_fire_forget(mb, config, app_env)
}

pub async fn send_email_async<'a>(
    config: &'a Config,
    app_env: &AppEnv,
    to_name: &'a str,
    to_email: &'a str,
    subject: &'a str,
    text: &'a str
) -> Result<(), mail_send::Error> {
    let mb = build_message(config, to_name, to_email, subject, text);
    internal_send_email_async(mb, config, app_env).await
}

pub fn send_admin_email(
    config: &Config,
    app_env: &AppEnv,
    subject: &str,
    text: &str
) -> Result<(), mail_send::Error> {
    let mb = build_admin_message(config, subject, text);
    internal_send_email_fire_forget(mb, config, app_env)
}

/// Like send_admin_email, but returns only once the message has been sent,
/// for callers such as scheduled jobs that exit straight afterwards
pub async fn send_admin_email_async(
    config: &Config,
    app_env: &AppEnv,
    subject: &str,
    text: &str
) -> Result<(), mail_send::Error> {
    let mb = build_admin_message(config, subject, text);
    internal_send_email_async(mb, config, app_env).await
}

fn build_admin_message<'a>(config: &'a Config, subject: &'a str, text: &'a str) -> MessageBuilder<'a> {
    MessageBuilder::new()
        .from(Address::new_address(Some(&config.email_sender_name), &config.email_sender_address))
        .reply_to(Address::new_address(Some(&config.email_replyto_name), &config.email_replyto_address))
        .to(config.email_admin_notifications.iter().map(|s| s.as_str()).collect::<Vec<&str>>())
        .subject(subject)
        .text_body(text)
}

fn build_message<'a>(
    config: &'a Config,
    to_name: &'a str,
    to_email: &'a str,
    subject: &'a str,
    text: &'a str
) -> MessageBuilder<'a> {
    MessageBuilder::new()
        .from(Address::new_address(Some(&config.email_sender_name), &config.email_sender_address))
        .reply_to(Address::new_address(Some(&config.email_replyto_name), &config.email_replyto_address))
        .to(Address::new_address(Some(to_name), to_email))
        .subject(subject)
        .text_body(text)
}

#[cfg(not(test))]
fn internal_send_email_fire_forget<'a>(
    mb: MessageBuilder<'a>,
    config: &Config,
    app_env: &AppEnv
) -> Result<(), mail_send::Error> {
    let message = mb.into_message()?;
    let client_builder = SmtpClientBuilder::new(config.smtp_host.to_string(), config.smtp_port)
        .implicit_tls(false)
        .credentials(Credentials::new(app_env.smtp_username.to_string(), app_env.smtp_password.to_string()));

    info!("Spawning task to send email");
    tokio::spawn(async move {
        internal_send_message(message, client_builder).await
    });
    info!("Spawned task to send email");

    Ok(())
}

#[cfg(not(test))]
async fn internal_send_email_async<'a>(
    mb: MessageBuilder<'a>,
    config: &Config,
    app_env: &AppEnv

) -> Result<(), mail_send::Error> {
    let message = mb.into_message()?;
    let client_builder = SmtpClientBuilder::new(config.smtp_host.to_string(), config.smtp_port)
        .implicit_tls(false)
        .credentials(Credentials::new(app_env.smtp_username.to_string(), app_env.smtp_password.to_string()));

    internal_send_message(message, client_builder).await?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    static MOCK_SENT_MESSAGES: RefCell<Vec<(String, String, String)>> = RefCell::new(Vec::new());
}
#[cfg(test)]
pub fn get_sent_messages() -> Vec<(String, String, String)> {
    MOCK_SENT_MESSAGES.with_borrow(|vec| vec.clone())
}

#[cfg(test)]
fn internal_send_email_fire_forget<'a>(mb: MessageBuilder<'a>, _: &Config, _: &AppEnv) -> Result<(), mail_send::Error> {
    save_to_sent_messages(mb);
    Ok(())
}
#[cfg(test)]
async fn internal_send_email_async<'a>(
    mb: MessageBuilder<'a>,
    _config: &Config,
    _app_env: &AppEnv

) -> Result<(), mail_send::Error> {
    save_to_sent_messages(mb);
    Ok(())
}

#[cfg(test)]
fn save_to_sent_messages(mb: MessageBuilder<'_>) {
    use mail_send::mail_builder::{headers::HeaderType, mime::BodyPart};

    let to_header = &mb.headers.iter()
        .filter(|h| h.0.eq("To"))
        .next()
        .unwrap().1;
    // A list of addresses (e.g. the admin notifications) is joined with ", "
    fn emails(address: &mail_send::mail_builder::headers::address::Address<'_>) -> String {
        use mail_send::mail_builder::headers::address::Address;
        match address {
            Address::Address(a) => a.email.to_string(),
            Address::Group(g) => g.addresses.iter().map(emails).collect::<Vec<_>>().join(", "),
            Address::List(l) => l.iter().map(emails).collect::<Vec<_>>().join(", "),
        }
    }
    let to = match to_header {
        HeaderType::Address(a) => emails(a),
        _ => "<<missing to address>>".to_string()
    };

    let subject_header = &mb.headers.iter()
        .filter(|h| h.0.eq("Subject"))
        .next()
        .unwrap().1;
    let subject = match subject_header {
        HeaderType::Text(t) => t.text.to_string(),
        _ => "<<missing subject>>".to_string()
    };
    
    let text = mb.text_body.as_ref().map(|m| &m.contents)
        .and_then(|bp| match bp {
            BodyPart::Text(t) => Some(t.to_string()),
            _ => None
        })
        .unwrap_or("<<missing text>>".to_string());
    MOCK_SENT_MESSAGES.with_borrow_mut(|vec| vec.push((to, subject, text)));

}

#[cfg(not(test))]
async fn internal_send_message<'a>(
    message: Message<'a>,
    client_builder: SmtpClientBuilder<String>
) -> Result<(), mail_send::Error> {
    info!("Connecting to SMTP server...");
    let mut client = client_builder
        .connect()
        .await?;
    info!("Connected to SMTP server, sending message...");
    client.send(message).await?;
    info!("Sent message over SMTP");
    
    Ok(())
}

#[cfg(test)]
mod tests {
    use mail_send::SmtpClientBuilder;

    use super::install_crypto_provider;

    #[test]
    fn smtp_client_builder_does_not_panic_once_crypto_provider_installed() {
        install_crypto_provider();
        // Calling it again must also be harmless
        install_crypto_provider();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
        // This panicked in production when both ring and aws-lc-rs were enabled
        let _builder = SmtpClientBuilder::new("smtp.example.com".to_string(), 587);
    }
}
