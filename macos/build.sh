#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
flags=(-whole-module-optimization -target "$(uname -m)-apple-macosx14.0" -I build -L build -lselo_ffi
       -Xlinker -rpath -Xlinker @executable_path/../Frameworks)
app=build/Selo.app
case ${1:-debug} in
    release) ./native.sh release; flags+=(-O) ;;
    debug) ./native.sh ;;
    screenshots) ./native.sh; app=build/Gallery.app; flags+=(-D SCREENSHOTS Tests/Gallery.swift) ;;
    *) echo 'Usage: macos/build.sh [debug|release|screenshots]' >&2; exit 2 ;;
esac
bundle="$app/Contents"
mkdir -p "$bundle"/{MacOS,Frameworks,Resources}
cp Info.plist "$bundle/"
if [[ ${1:-} = screenshots ]]; then
    plutil -replace CFBundleIdentifier -string io.github.fariszr.Selo.Gallery "$bundle/Info.plist"
    for key in CFBundleDocumentTypes CFBundleURLTypes NSServices; do plutil -remove "$key" "$bundle/Info.plist"; done
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml)
plutil -insert CFBundleShortVersionString -string "$version" "$bundle/Info.plist"
plutil -insert CFBundleVersion -string "$version" "$bundle/Info.plist"
cp build/libselo_ffi.dylib "$bundle/Frameworks/"
icons=build/Selo.iconset
mkdir -p "$icons"
for size in 16 32 128 256 512; do
    for scale in 1 2; do
        pixels=$((size * scale))
        suffix=""
        if [[ $scale = 2 ]]; then suffix="@2x"; fi
        sips -s format png -z "$pixels" "$pixels" ../linux/data/icons/hicolor/scalable/apps/io.github.fariszr.Selo.svg \
            --out "$icons/icon_${size}x${size}$suffix.png" >/dev/null
    done
done
iconutil -c icns "$icons" -o "$bundle/Resources/Selo.icns"
swiftc "${flags[@]}" build/SeloEngine.swift Events.swift App/*.swift -o "$bundle/MacOS/Selo"
codesign -fs - "$app"
codesign --verify --deep --strict "$app"
echo "$app"
