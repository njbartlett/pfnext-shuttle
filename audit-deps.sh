#!/usr/bin/env bash
# Scans the project's dependencies for published security advisories.
#
# Every lockfile in the repository is checked against the public advisory
# databases:
#   Cargo.lock                Rust backend      RustSec, via cargo-audit
#   package-lock.json         web/ and shared   GitHub Advisory DB, via npm audit
#   mobile/package-lock.json  mobile app        GitHub Advisory DB, via npm audit
#
# Only the lockfiles are read, so nothing needs to be built or installed
# first. The native mobile dependencies (CocoaPods, Gradle) are not scanned.
#
# Needs cargo-audit, which is not installed with Rust:
#   cargo install cargo-audit --locked
#
# Usage: ./audit-deps.sh [--prod] [--no-mobile]
#   --prod       ignore npm devDependencies (build and test tools)
#   --no-mobile  skip the experimental mobile app
#
# Exit status: 0 when no advisories are found, 1 when any are found,
# 2 when a scan could not be completed (missing tool, no network, ...).
set -euo pipefail

# The script lives in the repository root; that is also where the scheduled
# job's image (audit.Dockerfile) puts it, without a .git directory
cd "$(dirname "$0")"

npm_args=(--package-lock-only --json)
scan_mobile=true
for arg in "$@"; do
    case "$arg" in
        --prod) npm_args+=(--omit=dev) ;;
        --no-mobile) scan_mobile=false ;;
        -h|--help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
        *) echo "Unknown option: $arg (try --help)" >&2; exit 2 ;;
    esac
done

found=0
failed=0
errlog="$(mktemp)"
trap 'rm -f "$errlog"' EXIT

# Reads a cargo-audit or npm-audit JSON report on stdin, prints its findings
# and exits 0 (clean), 1 (advisories found) or 2 (unreadable or an error report)
report() {
    node -e '
        const kind = process.argv[1];
        let input = "";
        process.stdin.on("data", d => input += d).on("end", () => {
            let r;
            try { r = JSON.parse(input); } catch { process.exit(2); }
            if (r.error) {
                console.log(`  error: ${r.error.summary || r.error.code || JSON.stringify(r.error)}`);
                process.exit(2);
            }
            if (kind === "cargo") {
                const vulns = r.vulnerabilities?.list ?? [];
                for (const v of vulns) {
                    const a = v.advisory, p = v.package;
                    const fix = v.versions?.patched?.length ? `upgrade to ${v.versions.patched.join(" or ")}` : "no fixed release";
                    console.log(`  ${a.id}  ${p.name} ${p.version}: ${a.title}`);
                    console.log(`      ${fix}; https://rustsec.org/advisories/${a.id}`);
                }
                const notes = Object.entries(r.warnings ?? {})
                    .filter(([, list]) => list.length)
                    .map(([kind, list]) => `${list.length} ${kind} (${[...new Set(list.map(w => w.package.name))].join(", ")})`);
                if (notes.length) console.log(`  warnings, not counted as vulnerabilities: ${notes.join("; ")}`);
                console.log(vulns.length ? `  ${vulns.length} vulnerabilities` : "  no vulnerabilities");
                process.exit(vulns.length ? 1 : 0);
            } else {
                const pkgs = Object.values(r.vulnerabilities ?? {});
                const order = ["critical", "high", "moderate", "low", "info"];
                pkgs.sort((a, b) => order.indexOf(a.severity) - order.indexOf(b.severity) || a.name.localeCompare(b.name));
                for (const p of pkgs) {
                    const own = p.via.filter(v => typeof v === "object");
                    const why = own.length
                        ? own.map(v => `${v.title} ${v.url}`).join("\n      ")
                        : `through ${p.via.join(", ")}`;
                    const f = p.fixAvailable;
                    const fix = f === true ? "npm audit fix"
                        : f ? `${f.name}@${f.version}${f.isSemVerMajor ? " (major upgrade)" : ""}`
                        : "no fix available";
                    console.log(`  ${p.severity.padEnd(8)} ${p.name}${p.isDirect ? " (direct)" : ""}  fix: ${fix}`);
                    console.log(`      ${why}`);
                }
                const m = r.metadata?.vulnerabilities ?? {};
                const counts = order.filter(s => m[s]).map(s => `${m[s]} ${s}`).join(", ");
                console.log(pkgs.length ? `  ${pkgs.length} vulnerable packages: ${counts}` : "  no vulnerabilities");
                process.exit(pkgs.length ? 1 : 0);
            }
        });
    ' "$1"
}

# Records the result of one scan; $1 is report()'s exit status
tally() {
    case "$1" in
        0) ;;
        1) found=1 ;;
        *) failed=1
           if [[ -s "$errlog" ]]; then sed 's/^/  /' "$errlog" | grep -v 'npm notice' || true; fi ;;
    esac
}

echo "== Rust (Cargo.lock)"
# The job's image has the cargo-audit binary but not cargo, so call the
# binary directly when cargo is missing
cargo_audit=(cargo audit)
if ! command -v cargo >/dev/null; then cargo_audit=(cargo-audit audit); fi
if "${cargo_audit[@]}" --version >/dev/null 2>&1; then
    status=0
    "${cargo_audit[@]}" --json 2>"$errlog" | report cargo || status=$?
    tally "$status"
else
    echo "  cargo-audit is not installed: cargo install cargo-audit --locked"
    failed=1
fi

npm_scan() {
    local dir="$1"
    echo
    echo "== npm ($dir/package-lock.json)"
    local status=0
    (cd "$dir" && npm audit "${npm_args[@]}" 2>"$errlog") | report npm || status=$?
    tally "$status"
}

npm_scan .
if $scan_mobile; then
    npm_scan mobile
fi

echo
if (( failed )); then
    echo "Some scans did not complete; see above."
    exit 2
elif (( found )); then
    echo "Advisories found; see above."
    exit 1
fi
echo "No known vulnerabilities."
