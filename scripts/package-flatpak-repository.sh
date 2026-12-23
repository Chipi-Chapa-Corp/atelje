#!/usr/bin/env bash
set -euo pipefail

readonly branch='stable'
readonly repo_url='https://chipi-chapa-corp.github.io/atelje/flatpak'
readonly bundle_path="${1:-dist/atelje-linux-x64.flatpak}"
readonly pages_root="${2:-dist/flatpak-pages}"
readonly repo_dir="${pages_root}/flatpak"

if [[ ! -f "$bundle_path" ]]; then
  echo "Flatpak bundle not found: $bundle_path" >&2
  exit 1
fi

mkdir -p "$pages_root"
if [[ ! -f "$repo_dir/config" ]]; then
  ostree init --repo="$repo_dir" --mode=archive-z2
fi

flatpak build-import-bundle --update-appstream "$repo_dir" "$bundle_path"
flatpak build-update-repo \
  --title='Atelje' \
  --comment='Stable releases of Atelje' \
  --description='Stable Flatpak releases of Atelje, a native photo gallery, burst culling table, and local-AI darkroom' \
  --homepage='https://github.com/Chipi-Chapa-Corp/atelje' \
  --icon="${repo_url}/atelje.png" \
  --default-branch="$branch" \
  --generate-static-deltas \
  "$repo_dir"

cp build/atelje.flatpakrepo build/atelje.flatpakref "$repo_dir/"
cp build/icon.png "$repo_dir/atelje.png"
touch "$pages_root/.nojekyll"
