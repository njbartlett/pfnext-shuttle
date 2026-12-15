-- User tables
CREATE TABLE IF NOT EXISTS person (
    id bigserial PRIMARY KEY,
    name text NOT NULL,
    email text NOT NULL UNIQUE,
    phone text,
    emergency_name text,
    emergency_phone text,
    medical_info text,
    pwd text,
    roles text,
    status text,
    credits int2 DEFAULT 0 NOT NULL CHECK (credits >= 0),
    url text NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);
CREATE TABLE IF NOT EXISTS temp_password (
    person_id bigint UNIQUE NOT NULL REFERENCES person ON DELETE CASCADE,
    pwd text NOT NULL,
    sent timestamp with time zone NOT NULL,
    expiry timestamp with time zone NOT NULL
);
-- Guesses made against the temporary password; it is discarded after too many
ALTER TABLE temp_password ADD COLUMN IF NOT EXISTS attempts int2 NOT NULL DEFAULT 0;
-- Recent failed logins, for throttling password guessing
CREATE TABLE IF NOT EXISTS failed_login (
    email text NOT NULL,
    attempted timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS failed_login_email_idx ON failed_login (email, attempted);
-- Requests for registration and password reset emails, kept for a day to
-- limit how many are sent to any one address or for any one client
CREATE TABLE IF NOT EXISTS account_email_request (
    email text NOT NULL,
    client_ip text NULL,
    requested timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS account_email_request_email_idx ON account_email_request (email, requested);
CREATE INDEX IF NOT EXISTS account_email_request_ip_idx ON account_email_request (client_ip, requested);
CREATE TABLE IF NOT EXISTS loginsession (
    id text PRIMARY KEY,
    uid bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    expiry timestamptz NOT NULL,
    loggedin timestamptz,
    loggedin_from text
);

-- location table and data

CREATE TABLE IF NOT EXISTS location (
    id serial PRIMARY KEY,
    name varchar(255) UNIQUE NOT NULL,
    address varchar(1023),
    url text NULL
);
-- Where the location is, for weather forecasts, in decimal degrees (WGS 84)
-- to at most 4 decimal places (MET Norway's limit). A location without both
-- has no forecast. Set them directly in the database; the seed rows below
-- only apply to a new database.
ALTER TABLE location ADD COLUMN IF NOT EXISTS latitude float8 NULL CHECK (latitude BETWEEN -90 AND 90);
ALTER TABLE location ADD COLUMN IF NOT EXISTS longitude float8 NULL CHECK (longitude BETWEEN -180 AND 180);
INSERT INTO location
    (name, address, latitude, longitude)
VALUES
    ('Oak Hill Park', 'Oak Hill Park, Parkside Gardens, London EN4 8JP', 51.6384, -0.1561),
    ('Trent Park', 'Trent Park, London EN4 0PS', 51.6582, -0.1459)
ON CONFLICT DO NOTHING;

-- Sessions and bookings

CREATE TABLE IF NOT EXISTS session_type (
	id serial4 NOT NULL,
	name varchar(255) NOT NULL,
	requires_trainer bool DEFAULT true NULL,
	cost int2 DEFAULT 0 NULL,
	deprecated bool DEFAULT false,
	url text NULL,
	CONSTRAINT session_type_cost_check CHECK (cost >= 0),
	CONSTRAINT session_type_name_key UNIQUE (name),
	CONSTRAINT session_type_pkey PRIMARY KEY (id)
);
INSERT INTO session_type
    (name, cost)
VALUES
    ('HIIT', 1),
    ('Strong', 1),
    ('On The Move', 1)
ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS session (
	id bigserial PRIMARY KEY,
	datetime timestamptz NOT NULL,
	duration_mins int4 NOT NULL,
	session_type int4 NOT NULL REFERENCES session_type,
	location int4 NULL REFERENCES location,
	trainer int8 NULL REFERENCES person,
	max_booking_count int8 NULL,
	notes text NULL,
	cost int2 DEFAULT 0 NOT NULL CHECK ((cost >= 0)),
    booking_deadline_mins int8 DEFAULT 0
);

-- The fewest bookings a session should have; 0 means no minimum. The API
-- gives a new session a default that depends on its cost (see sessions.rs).
ALTER TABLE session ADD COLUMN IF NOT EXISTS min_booking_count int8 NOT NULL DEFAULT 0 CHECK (min_booking_count >= 0);

CREATE TABLE IF NOT EXISTS booking (
    person_id bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    session_id bigint NOT NULL REFERENCES session ON DELETE CASCADE,
    attended bool DEFAULT false NOT NULL,
	credits_used int2 DEFAULT 0 NULL CHECK (credits_used >= 0),
    booked_timestamp timestamptz,
    rating int2 NULL CHECK (rating >= 1),
    comment text NULL,
    PRIMARY KEY (person_id, session_id)
);

CREATE TABLE IF NOT EXISTS waitlist (
    id bigserial PRIMARY KEY,
    person_id bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    session_id bigint NOT NULL REFERENCES session ON DELETE CASCADE,
    CONSTRAINT waitlist_booking_unique UNIQUE (person_id, session_id)
);

-- Event Log

CREATE TABLE IF NOT EXISTS eventlog (
    id bigserial PRIMARY KEY,
    datetime timestamptz NOT NULL,
    person text NOT NULL,
    type text NOT NULL,
    detail text NOT NULL DEFAULT ''
);

-- Challenges and activities against challenges

CREATE TABLE IF NOT EXISTS activity_type (
    id serial PRIMARY KEY,
    name text NOT NULL UNIQUE,
    units text NOT NULL,
    step_size real NOT NULL
);

INSERT INTO activity_type
    (name, units, step_size)
VALUES
    ('Hiking', 'km', 0.01),
    ('Running', 'km', 0.01),
    ('Cycling', 'km', 0.01),
    ('Swimming', 'm', 1),
    ('Burpees', 'reps', 1),
    ('Steps', 'steps', 1)
ON CONFLICT DO NOTHING;

CREATE TABLE IF NOT EXISTS challenge (
    id bigserial PRIMARY KEY,
    name text NOT NULL UNIQUE,
    description text,
    start date NOT NULL,
    finish date NOT NULL,
    activity_type int NOT NULL REFERENCES activity_type,
    goal real NULL,
    individual_goal real NULL,
    daily_goal real NULL
);

CREATE TABLE IF NOT EXISTS activity (
    id bigserial PRIMARY KEY,
    person_id bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    challenge_id bigint REFERENCES challenge,
    activity_type int NOT NULL REFERENCES activity_type,
    date date NOT NULL,
    amount real NOT NULL
);

-- Blog posts

CREATE TABLE IF NOT EXISTS post (
    id bigserial PRIMARY KEY,
    title text NOT NULL UNIQUE,
    author_id bigint NOT NULL REFERENCES person,
    created_at timestamptz NOT NULL,
    last_editor_id bigint NOT NULL REFERENCES person,
    last_edited_at timestamptz NOT NULL,
    published_at timestamptz,
    content text NOT NULL
);

-- When each member first read each post; anonymous reads are not recorded
CREATE TABLE IF NOT EXISTS post_read (
    person_id bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    post_id bigint NOT NULL REFERENCES post ON DELETE CASCADE,
    read_at timestamptz NOT NULL,
    PRIMARY KEY (person_id, post_id)
);
CREATE INDEX IF NOT EXISTS post_read_post_id_idx ON post_read (post_id);

CREATE TABLE IF NOT EXISTS poll (
    id bigserial PRIMARY KEY,
    question text NOT NULL,
    limit_per_person int2 DEFAULT 1 NOT NULL,
    open bool DEFAULT true NOT NULL,
    description text NULL
);

CREATE TABLE IF NOT EXISTS vote (
    id bigserial PRIMARY KEY,
    person_id bigint NOT NULL REFERENCES person ON DELETE CASCADE,
    poll_id bigint NOT NULL REFERENCES poll ON DELETE CASCADE,
    value text NOT NULL
);
