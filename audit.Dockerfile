# Image for the scheduled dependency-audit job on App Platform: runs
# audit-deps.sh against the lockfiles and emails the report (audit-mail.sh).
# Nothing is built; only the lockfiles and manifests are copied in.

# cargo-audit is built from source because Rust does not ship it
FROM rust:1.98.0 AS cargo-audit
RUN cargo install cargo-audit --locked --version 0.23.0

# The same Debian release as the rust image, so the binary's glibc matches.
# Node runs npm audit and formats the reports; curl sends the email.
FROM node:22-trixie-slim
RUN apt-get update \
    && apt-get -y install --no-install-recommends curl ca-certificates \
    && rm -rf /var/lib/apt/lists/*
COPY --from=cargo-audit /usr/local/cargo/bin/cargo-audit /usr/local/bin/cargo-audit
WORKDIR /audit
COPY audit-deps.sh audit-mail.sh Config.toml Cargo.toml Cargo.lock package.json package-lock.json ./
COPY web/package.json web/
COPY packages/shared/package.json packages/shared/
COPY mobile/package.json mobile/package-lock.json mobile/
ENTRYPOINT ["./audit-mail.sh"]
