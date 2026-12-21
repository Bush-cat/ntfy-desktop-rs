#!/bin/bash
# Builds ntfy-desktop-rs-<version>-<arch>.AppImage from target/release/ntfy-desktop-rs.
# Usage: packaging/appimage/build.sh [version]   (run from the repository root, after `cargo build --release`)
#
# Only the binary and its data files are bundled. Everything it links against (glibc, fontconfig, freetype,
# Wayland/X11, OpenGL) is part of every Linux desktop and must come from the host, so the AppImage runs on any
# distribution with a glibc at least as new as the one it was built on.
set -euo pipefail

name=ntfy-desktop-rs
version=${1:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)}
arch=$(uname -m)
out="$name-$version-$arch.AppImage"
appdir=target/appimage/AppDir

rm -rf "$appdir"
install -Dm755 "target/release/$name" "$appdir/usr/bin/$name"
install -Dm644 "packaging/$name.desktop" "$appdir/usr/share/applications/$name.desktop"
install -Dm644 "packaging/$name.metainfo.xml" "$appdir/usr/share/metainfo/$name.appdata.xml"
install -Dm644 "packaging/icons/$name.svg" "$appdir/usr/share/icons/hicolor/scalable/apps/$name.svg"
install -Dm644 "packaging/icons/$name-symbolic.svg" "$appdir/usr/share/icons/hicolor/scalable/status/$name-symbolic.svg"
install -Dm644 LICENSE "$appdir/usr/share/licenses/$name/LICENSE"
install -Dm644 ui/fonts/LICENSE-Roboto.txt "$appdir/usr/share/licenses/$name/LICENSE-Roboto.txt"

ln -s "usr/share/applications/$name.desktop" "$appdir/$name.desktop"
ln -s "usr/share/icons/hicolor/scalable/apps/$name.svg" "$appdir/$name.svg"
ln -s "$name.svg" "$appdir/.DirIcon"
cat > "$appdir/AppRun" <<EOF
#!/bin/sh
exec "\${APPDIR:-\$(dirname "\$(readlink -f "\$0")")}/usr/bin/$name" "\$@"
EOF
chmod 755 "$appdir/AppRun"

tool=target/appimage/appimagetool
if [ ! -x "$tool" ]; then
  curl -fsSL -o "$tool" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$arch.AppImage"
  chmod 755 "$tool"
fi
ARCH=$arch "$tool" --appimage-extract-and-run --no-appstream "$appdir" "$out"
echo "$out"
