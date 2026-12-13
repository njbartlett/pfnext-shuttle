#!/usr/bin/env bash
# Runs audit-deps.sh and emails its report. This is the entry point of the
# scheduled dependency-audit job on App Platform (see audit.Dockerfile).
#
# The SMTP host, port and sender address come from Config.toml, the same as
# the server's own email, and the report goes to email_admin_notifications.
# The server's SMTP credentials must be set in SMTP_USERNAME and SMTP_PASSWORD.
#
# The subject says whether advisories were found, and a report is sent after
# every run, so a missing email means the job itself did not run.
#
# Usage: ./audit-mail.sh [--dry-run]
#   --dry-run  print the email instead of sending it (no SMTP settings needed)
#
# Exit status: 0 when the email was sent (whatever the audit found), and
# non-zero when it could not be sent.
set -euo pipefail
cd "$(dirname "$0")"

dry_run=false
if [[ "${1:-}" == "--dry-run" ]]; then dry_run=true; fi

# Reads a top-level `key = 'value'` or `key = 123` setting from Config.toml
config() {
    sed -n -E "s/^$1[[:space:]]*=[[:space:]]*(['\"]([^'\"]*)['\"]|([0-9]+))[[:space:]]*$/\2\3/p" Config.toml | head -n 1
}
smtp_host="$(config smtp_host)"
smtp_port="$(config smtp_port)"
sender="$(config email_sender_address)"
# email_admin_notifications = ["a@example.com", "b@example.com"], on one line
recipients=()
while IFS= read -r r; do recipients+=("$r"); done < <(
    sed -n -E 's/^email_admin_notifications[[:space:]]*=[[:space:]]*\[(.*)\][[:space:]]*$/\1/p' Config.toml \
        | grep -oE "[^\"', ]+@[^\"', ]+"
)
if (( ${#recipients[@]} == 0 )); then
    echo "No recipients: email_admin_notifications is missing from Config.toml" >&2
    exit 1
fi
to="$(IFS=,; echo "${recipients[*]}" | sed 's/,/, /g')"

status=0
report="$(./audit-deps.sh 2>&1)" || status=$?
case "$status" in
    0) result="no known vulnerabilities" ;;
    1) result="advisories found" ;;
    *) result="scan incomplete" ;;
esac

message="From: Dependency audit <$sender>
To: $to
Subject: pfnext dependency audit: $result
Date: $(date -R)
MIME-Version: 1.0
Content-Type: text/plain; charset=utf-8

Dependency audit run on $(date -u '+%Y-%m-%d %H:%M UTC').

$report
"

if $dry_run; then
    printf '%s' "$message"
    exit 0
fi

: "${SMTP_USERNAME:?SMTP_USERNAME is not set}"
: "${SMTP_PASSWORD:?SMTP_PASSWORD is not set}"

rcpt_args=()
for r in "${recipients[@]}"; do rcpt_args+=(--mail-rcpt "$r"); done

# --ssl-reqd: upgrade to TLS with STARTTLS and refuse to send in the clear.
# The credentials go through a config file on stdin, so they never appear in
# the process list. Backslashes and quotes are escaped for curl's config syntax.
curl_quote() { printf '%s' "$1" | sed 's/[\\"]/\\&/g'; }
printf 'user = "%s:%s"\n' "$(curl_quote "$SMTP_USERNAME")" "$(curl_quote "$SMTP_PASSWORD")" \
    | curl --silent --show-error --fail --ssl-reqd --crlf \
        --url "smtp://$smtp_host:$smtp_port" \
        --config - \
        --mail-from "$sender" "${rcpt_args[@]}" \
        --upload-file <(printf '%s' "$message")

echo "Sent \"$result\" report to $to"
