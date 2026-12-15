//! The scheduled job that warns about sessions short of their minimum
//! bookings. It runs as `pfnext check-min-bookings`, from the same image as
//! the server, twice a day: once in the morning and once in the afternoon or
//! evening, in the club's time zone (see the README for the App Platform job).
//!
//! A run checks the sessions from the start of the hour it runs in (local
//! time) until midnight that day if it runs in the morning, or until 12:00 the
//! next day if it runs from noon. With one run in each half of the day, every
//! session is checked at least once whenever exactly the runs start, including
//! across clock changes: a morning run checks on from before noon, where the
//! previous run stopped, and a later run checks on from before midnight.

use std::collections::BTreeMap;
use std::env;
use std::process::ExitCode;

use chrono::{DateTime, Days, NaiveDate, TimeDelta, TimeZone, Timelike, Utc};
use chrono_tz::Tz;
use sqlx::postgres::PgPoolOptions;
use sqlx::{query_as, FromRow, PgPool};

use crate::config::{AppEnv, Config};
use crate::notifications::{send_admin_email_async, send_email_async};

/// The command-line argument that runs this job instead of the server
pub const COMMAND: &str = "check-min-bookings";

/// Runs the job with the arguments after COMMAND and returns the exit status:
/// success once every warning has been sent (or there were none), failure if
/// the check could not be made or any email could not be sent.
pub async fn main(args: &[String]) -> ExitCode {
    let dry_run = match args {
        [] => false,
        [flag] if flag == "--dry-run" => true,
        _ => {
            eprintln!("Usage: pfnext {COMMAND} [--dry-run]");
            return ExitCode::from(2);
        }
    };
    match run(dry_run).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("Minimum bookings check failed: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(dry_run: bool) -> Result<(), String> {
    let config = Config::load().map_err(|e| e.to_string())?;
    let timezone = config.get_timezone().map_err(|e| e.to_string())?;
    // A dry run prints the emails, so it needs no SMTP settings
    let app_env = if dry_run { None } else { Some(AppEnv::new_for_job_from_env()?) };
    let database_url = match &app_env {
        Some(app_env) => app_env.database_url.clone(),
        None => env::var("DATABASE_URL").map_err(|e| format!("{e}: DATABASE_URL"))?,
    };
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&database_url)
        .await
        .map_err(|e| format!("failed to connect to the database: {e}"))?;

    let window = CheckWindow::for_run_at(&timezone, Utc::now());
    let delivery = match &app_env {
        Some(app_env) => Delivery::Send(app_env),
        None => Delivery::Print,
    };
    check_and_notify(&pool, &config, &delivery, &window).await
}

/// The sessions one run checks: those starting from `start` up to, but not
/// including, `end`
#[derive(Debug, PartialEq)]
struct CheckWindow {
    start: DateTime<Tz>,
    end: DateTime<Tz>,
}

impl CheckWindow {
    /// The window checked by a run at `now`: from the start of the current
    /// hour (local time) until midnight tonight in the morning, or until 12:00
    /// tomorrow from noon
    fn for_run_at(timezone: &Tz, now: DateTime<Utc>) -> CheckWindow {
        let local_now = now.with_timezone(timezone);
        // Subtracting the time into the hour, rather than setting the local
        // time to the hour, is exact even in the hour repeated when the clocks go back
        let into_hour = TimeDelta::minutes(local_now.minute().into())
            + TimeDelta::seconds(local_now.second().into())
            + TimeDelta::nanoseconds(local_now.nanosecond().into());
        let start = local_now - into_hour;
        let tomorrow = local_now.date_naive() + Days::new(1);
        let end = if local_now.hour() < 12 { local_time(timezone, tomorrow, 0) } else { local_time(timezone, tomorrow, 12) };
        CheckWindow { start, end }
    }
}

/// `hour`:00 on `date` in `timezone`. Midnight and noon are never skipped or
/// repeated by a clock change in the club's time zone.
fn local_time(timezone: &Tz, date: NaiveDate, hour: u32) -> DateTime<Tz> {
    timezone.from_local_datetime(&date.and_hms_opt(hour, 0, 0).unwrap())
        .earliest()
        .unwrap_or_else(|| panic!("{hour}:00 on {date} does not exist in {timezone}"))
}

/// A session that has fewer bookings than its minimum
#[derive(FromRow, Debug)]
struct ShortSession {
    id: i64,
    datetime: DateTime<Utc>,
    session_type_name: String,
    location_name: Option<String>,
    trainer_name: Option<String>,
    trainer_email: Option<String>,
    booking_count: i64,
    min_booking_count: i64,
}

async fn find_short_sessions(pool: &PgPool, window: &CheckWindow) -> Result<Vec<ShortSession>, sqlx::Error> {
    query_as("SELECT * FROM (
            SELECT s.id, s.datetime, st.name AS session_type_name, l.name AS location_name,
                p.name AS trainer_name, p.email AS trainer_email, s.min_booking_count,
                (SELECT COUNT(*) FROM booking AS b WHERE b.session_id = s.id) AS booking_count
            FROM session AS s
            JOIN session_type AS st ON s.session_type = st.id
            LEFT JOIN location AS l ON s.location = l.id
            LEFT JOIN person AS p ON s.trainer = p.id
            WHERE s.datetime >= $1 AND s.datetime < $2 AND s.min_booking_count > 0
        ) AS sessions
        WHERE booking_count < min_booking_count
        ORDER BY datetime, id")
        .bind(window.start.with_timezone(&Utc))
        .bind(window.end.with_timezone(&Utc))
        .fetch_all(pool)
        .await
}

/// How the job's emails are delivered
enum Delivery<'a> {
    Send(&'a AppEnv),
    /// Printed to standard output instead, for a dry run
    Print,
}

/// Sends the admins one digest of every short session in the window, and each
/// trainer one email listing their own short sessions. Sends nothing if there
/// are none.
async fn check_and_notify(pool: &PgPool, config: &Config, delivery: &Delivery<'_>, window: &CheckWindow) -> Result<(), String> {
    let window_text = format!("{} to {}", format_time(&window.start), format_time(&window.end));
    let sessions = find_short_sessions(pool, window).await
        .map_err(|e| format!("failed to find sessions: {e}"))?;
    if sessions.is_empty() {
        info!("No sessions from {window_text} are below their minimum bookings");
        return Ok(());
    }
    info!("{} session(s) from {window_text} are below their minimum bookings", sessions.len());
    let timezone = window.start.timezone();
    let mut failures = Vec::new();

    let subject = format!("Sessions below minimum bookings: {window_text}");
    let text = format!(include_str!("min_bookings_digest_email.txt"),
        window_text,
        sessions.iter().map(|s| describe(config, &timezone, s, true)).collect::<Vec<_>>().join("\n\n"));
    if let Err(e) = deliver(config, delivery, None, &subject, &text).await {
        failures.push(format!("admins: {e}"));
    }

    let mut by_trainer: BTreeMap<(&str, &str), Vec<&ShortSession>> = BTreeMap::new();
    for session in &sessions {
        if let (Some(name), Some(email)) = (&session.trainer_name, &session.trainer_email) {
            by_trainer.entry((email.as_str(), name.as_str())).or_default().push(session);
        }
    }
    for ((email, name), trainer_sessions) in by_trainer {
        let subject = format!("Your sessions below minimum bookings: {window_text}");
        let text = format!(include_str!("min_bookings_trainer_email.txt"),
            name,
            window_text,
            trainer_sessions.iter().map(|s| describe(config, &timezone, s, false)).collect::<Vec<_>>().join("\n\n"));
        if let Err(e) = deliver(config, delivery, Some((name, email)), &subject, &text).await {
            failures.push(format!("trainer {email}: {e}"));
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!("failed to send email to {}", failures.join("; ")))
    }
}

/// Sends to the trainer `to` (name, email), or to the admins if None
async fn deliver(config: &Config, delivery: &Delivery<'_>, to: Option<(&str, &str)>, subject: &str, text: &str) -> Result<(), String> {
    match delivery {
        Delivery::Send(app_env) => match to {
            Some((name, email)) => send_email_async(config, app_env, name, email, subject, text).await,
            None => send_admin_email_async(config, app_env, subject, text).await,
        }.map_err(|e| e.to_string()),
        Delivery::Print => {
            let to = match to {
                Some((name, email)) => format!("{name} <{email}>"),
                None => config.email_admin_notifications.join(", "),
            };
            println!("To: {to}\nSubject: {subject}\n\n{text}\n");
            Ok(())
        }
    }
}

fn format_time(datetime: &DateTime<Tz>) -> String {
    datetime.format("%A %-d %B %Y %H:%M").to_string()
}

/// One session's entry in a warning email
fn describe(config: &Config, timezone: &Tz, session: &ShortSession, with_trainer: bool) -> String {
    let datetime = session.datetime.with_timezone(timezone);
    let trainer = if with_trainer {
        format!(", trainer {}", session.trainer_name.as_deref().unwrap_or("none"))
    } else {
        String::new()
    };
    format!("- {} at {} on {} at {}{}: {} booked, minimum {}\n  {}/attendance.html?id={}",
        session.session_type_name,
        session.location_name.as_deref().unwrap_or("N/A"),
        datetime.format("%A %-d %B"),
        datetime.format("%H:%M"),
        trainer,
        session.booking_count,
        session.min_booking_count,
        config.site_url,
        session.id)
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, Utc};
    use chrono_tz::Europe::London;
    use sqlx::{query, query_scalar, PgPool};

    use super::{check_and_notify, CheckWindow, Delivery};
    use crate::config::{AppEnv, Config};
    use crate::notifications;

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn window(start: &str, end: &str) -> CheckWindow {
        CheckWindow { start: utc(start).with_timezone(&London), end: utc(end).with_timezone(&London) }
    }

    #[test]
    fn morning_run_checks_until_midnight_and_later_run_until_noon_tomorrow() {
        // In winter London is on UTC
        for (now, expected) in [
            ("2026-12-16T00:00:00Z", window("2026-12-16T00:00:00Z", "2026-12-17T00:00:00Z")),
            ("2026-12-16T09:00:00Z", window("2026-12-16T09:00:00Z", "2026-12-17T00:00:00Z")),
            ("2026-12-16T09:04:30Z", window("2026-12-16T09:00:00Z", "2026-12-17T00:00:00Z")),
            ("2026-12-16T11:59:59Z", window("2026-12-16T11:00:00Z", "2026-12-17T00:00:00Z")),
            ("2026-12-16T12:00:00Z", window("2026-12-16T12:00:00Z", "2026-12-17T12:00:00Z")),
            ("2026-12-16T20:58:00Z", window("2026-12-16T20:00:00Z", "2026-12-17T12:00:00Z")),
            ("2026-12-16T21:10:00Z", window("2026-12-16T21:00:00Z", "2026-12-17T12:00:00Z")),
            ("2026-12-16T23:59:59Z", window("2026-12-16T23:00:00Z", "2026-12-17T12:00:00Z")),
        ] {
            assert_eq!(expected, CheckWindow::for_run_at(&London, utc(now)), "run at {now}");
        }
    }

    #[test]
    fn window_follows_london_time_in_summer() {
        // 08:58 BST rounds down to 08:00 BST; midnight BST is 23:00 UTC
        assert_eq!(window("2026-07-01T07:00:00Z", "2026-07-01T23:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-07-01T07:58:00Z")));
        // 21:03 BST rounds down to 21:00 BST; noon BST is 11:00 UTC
        assert_eq!(window("2026-07-01T20:00:00Z", "2026-07-02T11:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-07-01T20:03:00Z")));
    }

    #[test]
    fn window_across_clock_changes() {
        // Clocks go back at 02:00 BST on 25 October 2026, so 01:00-02:00 happens twice
        assert_eq!(window("2026-10-24T20:00:00Z", "2026-10-25T12:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-10-24T20:00:00Z")));
        assert_eq!(window("2026-10-25T00:00:00Z", "2026-10-26T00:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-10-25T00:30:00Z")), "first 01:30, BST");
        assert_eq!(window("2026-10-25T01:00:00Z", "2026-10-26T00:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-10-25T01:30:00Z")), "second 01:30, GMT");
        // Clocks go forward at 01:00 GMT on 29 March 2026
        assert_eq!(window("2026-03-28T21:00:00Z", "2026-03-29T11:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-03-28T21:00:00Z")));
        assert_eq!(window("2026-03-29T08:00:00Z", "2026-03-29T23:00:00Z"),
            CheckWindow::for_run_at(&London, utc("2026-03-29T08:00:00Z")));
    }

    #[test]
    fn consecutive_runs_leave_no_gap() {
        // Runs at 9am and 9pm London time, some early or late, over both clock changes
        for (first_day, days) in [("2026-03-25", 10), ("2026-10-21", 10), ("2026-12-14", 3)] {
            let first_day: chrono::NaiveDate = first_day.parse().unwrap();
            let mut previous: Option<CheckWindow> = None;
            for day in 0..days {
                let date = first_day + chrono::Days::new(day);
                // One morning and one later run each day, at varying times
                let i = day as usize % 3;
                for (hour, minute) in [[(9, 0), (8, 40), (11, 50)][i], [(21, 0), (23, 30), (12, 5)][i]] {
                    let run = chrono::TimeZone::from_local_datetime(&London, &date.and_hms_opt(hour, minute, 0).unwrap()).unwrap();
                    let window = CheckWindow::for_run_at(&London, run.with_timezone(&Utc));
                    if let Some(previous) = &previous {
                        assert!(window.start <= previous.end, "gap between {previous:?} and {window:?}");
                    }
                    previous = Some(window);
                }
            }
        }
    }

    async fn create_person(pool: &PgPool, name: &str) -> i64 {
        query_scalar("INSERT INTO person (name, email, roles) VALUES ($1, $2, 'member') RETURNING id")
            .bind(name).bind(format!("{}@example.org", name.to_lowercase()))
            .fetch_one(pool).await.unwrap()
    }

    async fn create_session(pool: &PgPool, datetime: &str, trainer_id: Option<i64>, min_bookings: i64, bookings: &[i64]) -> i64 {
        let id: i64 = query_scalar("INSERT INTO session (datetime, duration_mins, session_type, location, trainer, min_booking_count)
                VALUES ($1, 60, (SELECT id FROM session_type WHERE name = 'HIIT'), (SELECT id FROM location WHERE name = 'Oak Hill Park'), $2, $3) RETURNING id")
            .bind(utc(datetime)).bind(trainer_id).bind(min_bookings)
            .fetch_one(pool).await.unwrap();
        for person_id in bookings {
            query("INSERT INTO booking (person_id, session_id) VALUES ($1, $2)").bind(person_id).bind(id).execute(pool).await.unwrap();
        }
        id
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn digest_to_admins_and_each_trainer(pool: PgPool) {
        let alice = create_person(&pool, "Alice").await;
        let bob = create_person(&pool, "Bob").await;
        let members = [create_person(&pool, "M1").await, create_person(&pool, "M2").await, create_person(&pool, "M3").await];

        // Short of its minimum, at the very start of the window
        let first = create_session(&pool, "2026-12-16T12:00:00Z", Some(alice), 3, &members[..2]).await;
        // No bookings at all, no trainer
        let untrained = create_session(&pool, "2026-12-16T15:00:00Z", None, 1, &[]).await;
        // Alice's second short session
        let second = create_session(&pool, "2026-12-16T18:30:00Z", Some(alice), 2, &members[..1]).await;
        // Bob's, just before the end of the window
        let bobs = create_session(&pool, "2026-12-16T23:59:00Z", Some(bob), 3, &[]).await;
        // Not reported: minimum met, no minimum, or outside the window
        create_session(&pool, "2026-12-16T13:00:00Z", Some(bob), 3, &members).await;
        create_session(&pool, "2026-12-16T14:00:00Z", Some(bob), 0, &[]).await;
        create_session(&pool, "2026-12-16T08:59:00Z", Some(bob), 3, &[]).await;
        create_session(&pool, "2026-12-17T00:00:00Z", Some(bob), 3, &[]).await;

        let config = Config::load().unwrap();
        let app_env = AppEnv::default();
        let window = CheckWindow::for_run_at(&London, utc("2026-12-16T09:03:00Z"));
        check_and_notify(&pool, &config, &Delivery::Send(&app_env), &window).await.unwrap();

        let url = |id: i64| format!("{}/attendance.html?id={id}", config.site_url);
        let window_text = "Wednesday 16 December 2026 09:00 to Thursday 17 December 2026 00:00";
        let sent = notifications::get_sent_messages();
        assert_eq!(3, sent.len(), "{sent:#?}");

        assert_eq!(config.email_admin_notifications.join(", "), sent[0].0);
        assert_eq!(format!("Sessions below minimum bookings: {window_text}"), sent[0].1);
        assert_eq!(format!("These sessions from {window_text} have fewer bookings than their minimum:\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 12:00, trainer Alice: 2 booked, minimum 3\n  {}\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 15:00, trainer none: 0 booked, minimum 1\n  {}\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 18:30, trainer Alice: 1 booked, minimum 2\n  {}\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 23:59, trainer Bob: 0 booked, minimum 3\n  {}",
            url(first), url(untrained), url(second), url(bobs)), sent[0].2);

        assert_eq!("alice@example.org", sent[1].0);
        assert_eq!(format!("Your sessions below minimum bookings: {window_text}"), sent[1].1);
        assert_eq!(format!("Dear Alice,\n\nThese sessions of yours from {window_text} have fewer bookings than their minimum:\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 12:00: 2 booked, minimum 3\n  {}\n\n\
            - HIIT at Oak Hill Park on Wednesday 16 December at 18:30: 1 booked, minimum 2\n  {}",
            url(first), url(second)), sent[1].2);

        assert_eq!("bob@example.org", sent[2].0);
        assert!(sent[2].2.contains(&format!("at 23:59: 0 booked, minimum 3\n  {}", url(bobs))), "{}", sent[2].2);
    }

    #[sqlx::test(fixtures("../schema.sql"))]
    async fn nothing_sent_when_no_session_is_short(pool: PgPool) {
        let alice = create_person(&pool, "Alice").await;
        let member = create_person(&pool, "M1").await;
        create_session(&pool, "2026-12-16T13:00:00Z", Some(alice), 1, &[member]).await;

        let window = CheckWindow::for_run_at(&London, utc("2026-12-16T09:00:00Z"));
        check_and_notify(&pool, &Config::load().unwrap(), &Delivery::Send(&AppEnv::default()), &window).await.unwrap();
        assert!(notifications::get_sent_messages().is_empty());
    }
}
