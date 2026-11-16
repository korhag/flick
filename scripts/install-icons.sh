#!/usr/bin/env bash
set -euo pipefail

project_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
data_home="${XDG_DATA_HOME:-$HOME/.local/share}"
icon_name=io.github.flick.Viewer
icon_source="$project_dir/assets/icons/hicolor"
icon_target="$data_home/icons/hicolor"
menu_icon="$icon_target/128x128/apps/$icon_name.png"
desktop_entry="$data_home/applications/flick.desktop"

install -Dm644 "$icon_source/scalable/apps/$icon_name.svg" "$icon_target/scalable/apps/$icon_name.svg"
install -Dm644 "$icon_source/symbolic/apps/$icon_name-symbolic.svg" "$icon_target/symbolic/apps/$icon_name-symbolic.svg"
for size in 16 24 32 48 64 128 256 512; do
    relative_path="${size}x${size}/apps/$icon_name.png"
    install -Dm644 "$icon_source/$relative_path" "$icon_target/$relative_path"
done

created_entry=false
if [[ ! -f "$desktop_entry" ]]; then
    install -Dm644 "$project_dir/data/flick.desktop" "$desktop_entry"
    created_entry=true
fi

# A direct PNG path also works when the running launcher has a stale theme index.
desktop-file-edit --set-icon="$menu_icon" "$desktop_entry"
desktop-file-validate "$desktop_entry"

if "$created_entry" && command -v update-desktop-database >/dev/null; then
    update-desktop-database "$data_home/applications"
fi

printf 'Flick menu icon set to %s\n' "$menu_icon"
