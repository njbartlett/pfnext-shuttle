#!/usr/bin/env bash
# Archives the project sources into ~/Downloads/<project>-YYYY-MM-DD.zip.
#
# "Sources" are the files git knows about as they are in the working tree:
# tracked files (including uncommitted edits) and new files that are not
# git-ignored. Ignored files are left out, so secrets (.env, docker.env,
# Secrets.toml) and build output (target/, node_modules/, web/dist/) are never
# archived. Everything sits under a top-level <project>/ folder in the zip.
#
# Usage: ./archive-sources.sh
set -euo pipefail

repo_root="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
project="$(basename "$repo_root")"
dest_dir="$HOME/Downloads"
stamp="$(date +%Y-%m-%d)"

# Never overwrite an earlier archive: a second run on the same day adds the time
out="$dest_dir/$project-$stamp.zip"
if [[ -e "$out" ]]; then
    out="$dest_dir/$project-$stamp-$(date +%H%M%S).zip"
fi

mkdir -p "$dest_dir"
cd "$repo_root"

# Tracked and untracked-but-not-ignored files, skipping tracked files that
# have been deleted in the working tree; paths are prefixed with the project
# folder and zipped from the parent directory
git ls-files -z --cached --others --exclude-standard \
    | while IFS= read -r -d '' path; do
        if [[ -e "$path" || -L "$path" ]]; then
            printf '%s/%s\n' "$project" "$path"
        fi
    done \
    | sort -u \
    | (cd .. && zip -q -y "$out" -@)

count="$(zipinfo -1 "$out" | wc -l | tr -d ' ')"
echo "Archived $count files to $out"
