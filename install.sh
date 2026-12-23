#!/usr/bin/env sh
set -eu
APP_ID="io.github.kalpurush.DiskSpaceAnalyzer"
BIN="diskspaceanalyzer"

cargo build --release
install -Dm755 "target/release/$BIN" "$HOME/.local/bin/$BIN"

if [ -f "data/$APP_ID.png" ]; then
  install -Dm644 "data/$APP_ID.png"     "$HOME/.local/share/icons/hicolor/512x512/apps/$APP_ID.png"
else
  echo "Warning: data/$APP_ID.png not found. Save the icon there and re-run install.sh." >&2
fi

mkdir -p "$HOME/.local/share/applications"
cat <<EOF > "$HOME/.local/share/applications/$APP_ID.desktop"
[Desktop Entry]
Type=Application
Name=Disk Space Analyzer
Comment=See what is using your disk space
Exec=$HOME/.local/bin/$BIN %f
Icon=$APP_ID
Terminal=false
Categories=System;Utility;GTK;
StartupNotify=true
StartupWMClass=$APP_ID
EOF

update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true
gtk-update-icon-cache -f -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
echo "Installed. Run: $BIN [folder]"
