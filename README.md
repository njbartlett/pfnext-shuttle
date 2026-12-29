# pfnext

The booking and membership system for the Another Level Community Fitness
website (https://anotherlevelfitness.uk). Members book and cancel training
sessions, join waiting lists, pay with credits, log activities against
challenges, vote in polls and read the blog. Trainers take attendance, and
admins manage sessions, members, posts and polls.

> **Note: the mobile app (`mobile/`) is still experimental and has not been
> released to any users.** The website is the only production client. The
> mobile app is kept building against the same API, but it gets no deployment
> or release process, and a change to it never needs to ship.

## Architecture at a glance

| Part | Where | Stack |
|---|---|---|
| Backend / API | `src/` | Rust (edition 2024), [Rocket 0.5](https://rocket.rs), sqlx, PostgreSQL |
| Website | `web/` | Vue 3 + TypeScript single-page app, built with Vite, Bootstrap 5 |
| Shared client code | `packages/shared/` | Framework-independent TypeScript: API client, types, services (`@pfnext/shared`) |
| Mobile app (experimental) | `mobile/` | Capacitor 7 + Ionic Vue |

One Rocket binary does everything in production:

- It serves the built website from `web/dist/`. A page path with no matching
  file returns the SPA shell (`src/templates.rs`).
- It serves the JSON API twice: at `/api`, which the website uses, and at
  `/api/v1`, a **frozen contract** for the mobile app, which cannot be updated
  at the same time as the server. Both mounts use the same route list
  (`src/main.rs`), so a breaking change to a route also breaks `/api/v1`.
- On every startup it applies `schema.sql` to the database. All statements use
  `CREATE ... IF NOT EXISTS`.
- It stores uploaded blog images in a DigitalOcean Spaces bucket through the S3
  API (`src/s3.rs`).

Production runs the Docker image built by the `Dockerfile` on DigitalOcean App
Platform. The code takes the client's IP address from App Platform's
`do-connecting-ip` header (`src/common.rs`).

The repository is called `pfnext-shuttle` because the project started on
[Shuttle](https://shuttle.rs). It moved to plain Rocket + Docker in commit
`add1ad3`. `Secrets.toml` and `.shuttle/` are left over from Shuttle.

### Backend modules (`src/`)

| Module | Responsibility |
|---|---|
| `main.rs` | Startup: config, DB pool, schema import, CORS, route mounting. Also dispatches to the scheduled job below |
| `config.rs` | `Config.toml` (non-secret settings) and `AppEnv` (secrets from the environment) |
| `loginsession.rs` | Login, logout, session cookies (website) and bearer tokens (mobile), roles |
| `users.rs` | Registration, profiles, password reset, member admin |
| `sessions.rs` | Training sessions and session types |
| `locations.rs` | The location table, the places sessions are usually held: listing them, and the admins' changes, which can also change the upcoming sessions there |
| `bookings.rs` | Bookings, cancellations, waiting lists, credits, attendance, ratings |
| `activities.rs` | Activity logging and challenges |
| `polls.rs` | Polls and votes |
| `blog.rs` | Blog posts API, post pages with Open Graph tags, image uploads |
| `weather.rs` | `GET /api/sessions/<id>/forecast`: MET Norway forecasts for where a session is held, from the coordinates it keeps, cached in memory only. `GET /api/locations/<id>/forecast` gives the same for a location in the table, for older clients |
| `places.rs` | `GET /api/places/search` and `/api/places/reverse`: finding places by name or at a point on the map, for admins and trainers choosing where a session is held, from OpenStreetMap's Nominatim. At most one request a second for the whole site, cached in memory for a day |
| `notifications.rs` | Sending email over SMTP. Email bodies are the `src/*_email.txt` templates |
| `transaction_log.rs`, `unauthorized_log.rs` | Audit and security logging |
| `backup.rs` | `GET /api/backup`, a JSON dump of the core tables (admin only) |
| `min_bookings_job.rs` | `pfnext check-min-bookings`, the scheduled check for sessions short of their minimum bookings |
| `s3.rs` | Object storage (DigitalOcean Spaces) |
| `templates.rs` | Static file serving and the SPA fallback |
| `testcommon.rs`, `mock_chrono.rs`, `fixtures/` | Test helpers and SQL fixtures |

### Roles

A person's `roles` column holds a comma-separated list of roles: `admin`,
`trainer`, `editor` and `member`. Editors and admins can write blog posts.
Trainers take attendance for their own sessions. Admins can do everything.

## Getting started

### Prerequisites

- **Rust**: a recent stable toolchain. The Docker build pins 1.98.0.
- **Node.js 22**, the version the Docker build uses.
- **PostgreSQL 14 or later.** Running it in Docker is easiest. `docker.txt`
  has the command used to create a container called `postgres-test`. In short:

  ```sh
  docker run --name postgres-test -e POSTGRES_PASSWORD=postgres -e POSTGRES_DB=pfnext \
    -p 17559:5432 -d postgres:14
  ```

### Configuration

Settings come from two places:

1. **`Config.toml`** (committed) holds non-secret settings: branding, SMTP
   host and port, email sender and reply-to addresses, admin notification
   recipients, time zone (`Europe/London`) and `site_url`. Set the `SITE_URL`
   environment variable to override `site_url` locally, so that links in emails
   point at your machine.
2. **Environment variables**, which hold the secrets. Rocket loads a
   **git-ignored `.env`** file in the repo root at startup. The server will not
   start unless all of these are set:

   | Variable | Purpose |
   |---|---|
   | `DATABASE_URL` | e.g. `postgres://postgres:postgres@localhost:17559/pfnext` |
   | `ROCKET_SECRET_KEY` | Signs private cookies. Generate with `openssl rand -base64 32` |
   | `ACCESS_TOKEN_KEY`, `REFRESH_TOKEN_KEY` | Sign the mobile app's bearer tokens |
   | `SMTP_USERNAME`, `SMTP_PASSWORD` | Outgoing mail. Use dummy values if you don't need to send email |
   | `CORS_ALLOWED` | Comma-separated list of allowed origins. An entry that starts with `^` is a regex. The site's own origin must be on the list (see `build_cors` in `src/main.rs`). For local work: `^https?://localhost(:\d+)?$` |
   | `S3_BUCKET`, `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` | DigitalOcean Spaces bucket for blog images (`AWS_REGION` is a Spaces region such as `lon1`) |

   These are optional:

   | Variable | Purpose |
   |---|---|
   | `COOKIE_SECURE` | Defaults to `true`. Set it to `false` when you serve over plain HTTP from a host other than `localhost` |
   | `ROCKET_ADDRESS`, `ROCKET_PORT` | Where the server listens. The default is `127.0.0.1:8000` |
   | `RUST_LOG` | Log level, e.g. `info` |
   | `WEATHER_FAKE` | `true` serves made-up weather forecasts instead of fetching them from MET Norway. Use it for local development; the end-to-end tests always do |
   | `PLACES_FAKE` | `true` serves made-up places instead of asking OpenStreetMap's Nominatim. The end-to-end tests always do; local development can use the real service, within its one-request-a-second limit |

   Ask an existing maintainer for working development values. Never commit
   real secrets.

### Run it

```sh
npm install          # installs web/ and packages/shared (npm workspaces)
npm run build        # builds the website into web/dist/; Rocket serves it from there
cargo run            # starts Rocket on http://localhost:8000 and applies schema.sql
```

If you are working on the front end, run the Vite dev server alongside
`cargo run` to get hot reload:

```sh
npm run dev          # http://localhost:5173; proxies /api and /blog/blobs to :8000
```

A new database has no users. To get some, load the fixture accounts in
`src/fixtures/users.sql` into your **development** database:
`admin@example.com`, `trainer@example.com`, `user1@example.com` and
`user2@example.com`, all with the password `password`. Alternatively, register
through the site and set your `roles` column by hand.

## Testing

| Suite | Command | Needs |
|---|---|---|
| Rust unit and integration tests | `cargo test` | Postgres reachable through `DATABASE_URL`. `#[sqlx::test]` creates a throwaway database for each test |
| TypeScript unit and component tests (Vitest) | `npm test` | Nothing. All API calls are mocked |
| Type checking | `npm run typecheck` | Nothing |
| End-to-end tests (Playwright) | `npm run test:e2e` | Postgres plus a Rust toolchain. Playwright builds and starts Rocket itself on port 8010 against a `pfnext_test` database, which it recreates from `schema.sql` and `src/fixtures/` on every run |

The first end-to-end run needs browsers installed: `npx playwright install
chromium`. The reset script refuses to touch any database whose name does not
end in `_test`, so it cannot wipe your development data.

[web/README.md](web/README.md) explains the front-end test layers, the mocking
helpers and how to iterate quickly on the end-to-end tests.

**There is no CI.** The GitHub Actions workflow was removed in commit
`3f3f343`, so run the suites yourself before you push.

## Database changes

There is no migration framework. Rocket runs `schema.sql` on every startup:

- **New tables, indexes and seed rows** go in `schema.sql` and must not fail
  when they run again (`CREATE TABLE IF NOT EXISTS`, `INSERT ... ON CONFLICT DO
  NOTHING`, and so on).
- **Changes to existing tables** (new columns, changed defaults, backfills) go
  in `schema.sql`, so that fresh databases and tests get them, **and** in
  `migration.sql`. Run `migration.sql` by hand against production once, then
  clear it in a later commit.

Tests and the end-to-end suite always start from `schema.sql`. A migration that
exists only in `migration.sql` is never tested.

## Deployment

```sh
docker build -t pfnext .
docker run --env-file .env -p 8000:8000 pfnext
```

The image is built in three stages: the Rust release binary, the Vite build of
the website (`web/dist`), and a slim Debian runtime that also contains
`schema.sql` and `Config.toml`. The process must start in
the directory that holds those files, because the server reads them from the
working directory. `mobile/` is excluded from the image (`.dockerignore`).

In production the secrets are set as environment variables in the hosting
platform. `docker.env` is a local example of that set of variables, and it is
git-ignored.

## Dependency audit

`./audit-deps.sh` checks `Cargo.lock`, `package-lock.json` and
`mobile/package-lock.json` against the RustSec and GitHub advisory databases.
It needs `cargo install cargo-audit --locked`. Run `./audit-deps.sh --help` for
the options and exit codes.

In production, a scheduled App Platform job runs it once a week and emails the
report to `email_admin_notifications` (`audit-mail.sh`). The job's image is
built from `audit.Dockerfile`, and the job needs the same `SMTP_USERNAME` and
`SMTP_PASSWORD` as the server. To try it locally without sending email:

```sh
docker build -f audit.Dockerfile -t pfnext-audit . && docker run --rm pfnext-audit --dry-run
```

## Minimum bookings check

Every session has a minimum number of bookings (`session.min_booking_count`,
0 for none). Twice a day, at 09:00 and 21:00 London time, a scheduled App
Platform job runs the server binary as `pfnext check-min-bookings`. The job
emails the admins (`email_admin_notifications`) one digest of all the sessions
with fewer bookings than their minimum, and each trainer one email listing
their own. If no session is short, it sends nothing.

A run checks sessions from the start of the hour it runs in, London time, up
to a cut-off that depends on whether it runs before or after noon:

| Run starts | Checks sessions starting |
|---|---|
| Before 12:00 | From the start of the hour until midnight the same day |
| From 12:00 | From the start of the hour until 12:00 the next day |

With runs at 09:00 and 21:00, the 09:00 run checks 09:00 to midnight and the
21:00 run checks 21:00 to 12:00 the next day. A session between 21:00 and 12:00
is therefore reported by both runs, and one between 12:00 and 21:00 by the
09:00 run only.

You can move the runs without changing the code, as long as there is one in
each half of the day. A morning run always checks from before noon, where the
previous run stopped. A later run always checks from before midnight. So no
session is missed, however early or late a run starts, including across clock
changes. A run that starts late enough to cross noon or midnight still checks
from the hour it starts, so sessions between the usual time and the actual
start are not reported.

The job is a component of the same app, built from the same `Dockerfile`:

```yaml
jobs:
- name: check-min-bookings
  kind: SCHEDULED
  dockerfile_path: Dockerfile
  # Overrides the image's entrypoint, so it must name the binary
  run_command: /app/pfnext check-min-bookings
  schedule:
    cron: "0 9,21 * * *"
    time_zone: Europe/London
  # Needs only these: DATABASE_URL, SMTP_USERNAME, SMTP_PASSWORD
```

It exits with a non-zero status if it cannot check the sessions or any email
fails to send, so App Platform shows the run as failed. To see what it would
send without sending anything (only `DATABASE_URL` is needed):

```sh
cargo run -- check-min-bookings --dry-run
```

Separately, when a member cancels their own booking and that takes a future
session from its minimum to below it, the server emails the admins and the
trainer straight away.

## Mobile app (experimental)

**The mobile app has not been deployed to any users.** It is a second client of
the same backend. It calls `/api/v1` with a bearer token (log in with
`"client": "mobile"`) and keeps the token in the platform keychain or keystore.

The app is **not** part of the npm workspace. Capacitor's native projects
hard-code paths under `mobile/node_modules/...`, so `mobile/` keeps its own
`node_modules` and links `packages/shared` as a `file:` dependency. Run
`npm install` inside `mobile/` separately.

Without a `mobile/.env`, the app talks to **production**. To point it at your
local backend, set `VITE_API_BASE_URL` (for example
`http://localhost:8000/api/v1`) in `mobile/.env`. Copy it from
`mobile/.env.example`. Android Studio, Xcode, CocoaPods and
troubleshooting are covered in [mobile/README.md](mobile/README.md).

The mobile app is experimental, but `/api/v1` is still treated as frozen.
Avoid breaking changes to existing API routes. Add new fields or routes
instead.

## Repository layout

```
src/                 Rust backend (see the module table above)
  fixtures/          SQL fixtures shared by the Rust tests and the e2e tests
  *_email.txt        Email templates
schema.sql           Database schema, applied at every startup
migration.sql        One-off changes to run by hand against production
Config.toml          Non-secret server configuration
Dockerfile           Production image
web/                 Website SPA; see web/README.md
packages/shared/     TypeScript shared by web/ and mobile/
mobile/              Experimental Capacitor app; see mobile/README.md
```

## Conventions

- Views never call `fetch` directly. API calls go through the typed service
  modules in `packages/shared/src` (`users`, `sessions`, `bookingService`,
  `polls`, `posts`, `activities`, `admin`).
- Page URLs keep their historical `.html` form (`/sessions.html`), so
  bookmarks and links in old emails still work. Don't rename them.
- Put tests next to the code they test: `#[cfg(test)]` modules in the Rust
  files, and `*.test.ts` files beside TypeScript modules.
- Dates and times are in the club's time zone (`Europe/London`). The TS unit
  tests run with `TZ=UTC`, and Playwright runs the browser as `Europe/London`
  with the `en-GB` locale.
