#!/usr/bin/env sh
# Builds the release tarballs:
#   dist/blackk-ui-<version>-<target>.tar.gz   prebuilt binary + installer
#   dist/blackk-ui-<version>-src.tar.gz       full source tree
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)}"
TARGET="${TARGET:-$(rustc -vV | sed -n 's/^host: //p')}"
DIST="$ROOT/dist"
NAME="blackk-ui-$VERSION-$TARGET"
WORK="$ROOT/target/package/$NAME"

echo "building blackk-ui $VERSION ($TARGET)"
cargo build --release

rm -rf "$WORK"
mkdir -p "$WORK" "$DIST"

install -m755 "target/release/blackk-ui" "$WORK/blackk-ui"
install -m755 packaging/install.sh "$WORK/install.sh"
install -m755 packaging/uninstall.sh "$WORK/uninstall.sh"
mkdir -p "$WORK/packaging"
install -m644 packaging/blackk-ui.service "$WORK/packaging/blackk-ui.service"
for doc in LICENSE README.md README.zh-CN.md README.ja.md README.ko.md README.es.md CHANGELOG.md CONTRIBUTING.md SECURITY.md; do
    [ -f "$doc" ] && cp "$doc" "$WORK/"
done

tar -C "$ROOT/target/package" -czf "$DIST/$NAME.tar.gz" "$NAME"
echo "  -> dist/$NAME.tar.gz"

SOURCE_NAME="blackk-ui-$VERSION"
if command -v git >/dev/null 2>&1 && git -C "$ROOT" rev-parse --git-dir >/dev/null 2>&1; then
    git -C "$ROOT" archive --prefix="$SOURCE_NAME/" -o "$DIST/$SOURCE_NAME-src.tar.gz" HEAD
else
    tar -czf "$DIST/$SOURCE_NAME-src.tar.gz" \
        --exclude target --exclude .git --exclude dist \
        --transform "s#^\.#$SOURCE_NAME#" -C "$ROOT" .
fi
echo "  -> dist/$SOURCE_NAME-src.tar.gz"

echo "done"
