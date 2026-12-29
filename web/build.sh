#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/web}"
cargo build --manifest-path web/Cargo.toml --locked --release --target wasm32-unknown-unknown
out=dist/web
mkdir -p "$out"
wasm-bindgen --target web --no-typescript --out-dir "$out" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/selo_web.wasm"
cp linux/data/icons/hicolor/scalable/apps/io.github.fariszr.Selo.svg "$out/selo.svg"
cp store-assets/google-play/en-US/images/featureGraphic.png "$out/selo-banner.png"
cp docs/assets/android-home.png "$out/"
cp linux/setup.sh "$out/install.sh"
cp -R web/static/. "$out/"

# A branch deployment can go live before its installation guides reach main.
if [ -n "${CF_PAGES_COMMIT_SHA:-}" ] && [ "${CF_PAGES_BRANCH:-}" != main ]; then
    for file in "$out/index.html" "$out/llms.txt"; do
        sed "s|github.com/FarisZR/selo/blob/main/|github.com/FarisZR/selo/blob/$CF_PAGES_COMMIT_SHA/|g" \
            "$file" > "$file.tmp"
        mv "$file.tmp" "$file"
    done
fi

# Browsers can keep Pages assets for four hours after the HTML has changed.
# Give each build matching URLs, including the receiver's lazy imports.
cd "$out"
version=$(cksum index.html font.css style.css downloads.js app.js worker.js selo_web.js selo_web_bg.wasm | cksum | cut -d' ' -f1)
for file in index.html 404.html */index.html vs/*/index.html app.js worker.js selo_web.js; do
    [ -f "$file" ] || continue
    sed -E "s/((font|style)\.css|(downloads|app|worker|selo_web)\.js|selo_web_bg\.wasm)(['\"])/\1?v=$version\4/g" \
        "$file" > "$file.tmp"
    mv "$file.tmp" "$file"
done
