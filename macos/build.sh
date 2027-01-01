#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export MACOSX_DEPLOYMENT_TARGET=14.0
mode=${1:-debug}
app=build/Selo.app
arch=$(uname -m)
arches=("$arch")
flags=(-whole-module-optimization -I build -L build -lselo_ffi
       -Xlinker -rpath -Xlinker @executable_path/../Frameworks)
gui=()
sign=(-fs -)
copy_rust_symbols() {
    local directory=$1 cpu=$2 name=libselo_ffi.dylib.dSYM
    if [[ ! -d $directory/$name ]]; then directory=$directory/deps; fi
    ditto "$directory/$name" "build/dSYMs/$cpu/Frameworks/$name"
}

if [[ $mode == distribution ]]; then
    : "${DEVELOPER_ID:?Set the Developer ID Application identity}" "${TEAM_ID:?Set the Apple team ID}"
    [[ $TEAM_ID =~ ^[A-Z0-9]{10}$ ]] || exit 1
    sign=(-fs "$DEVELOPER_ID" --timestamp --options runtime)
fi
case "$mode" in
    universal|distribution)
        key=$(cat sparkle.pub)
        [[ $key =~ ^[A-Za-z0-9+/]{43}=$ ]] || { echo "Invalid Sparkle public key." >&2; exit 1; }
        ./sparkle.sh
        flags+=(-g -D SELO_CRASH_REPORTS ../ios/App/Crash{Reports,Envelope}.swift)
        gui+=(-F build/sparkle -framework Sparkle -D SPARKLE)
        arches=(arm64 x86_64)
        rm -rf build/dSYMs
        mkdir -p build/dSYMs/{arm64,x86_64}/{MacOS,Helpers,Frameworks}
        unset SELO_NATIVE_BUILT
        ./native.sh release
        target=${CARGO_TARGET_DIR:-../target}
        copy_rust_symbols "$target/release" "$arch"
        flags+=(-O)
        if [[ $arch == arm64 ]]; then other=x86_64; else other=aarch64; fi
        cargo build --manifest-path ../Cargo.toml --locked --release --config 'profile.release.strip="none"' \
            --config 'profile.release.debug="line-tables-only"' --config 'profile.release.split-debuginfo="packed"' \
            --target "$other-apple-darwin" -p selo-ffi --lib --features desktop-cli
        lib="$target/$other-apple-darwin/release/libselo_ffi.dylib"
        copy_rust_symbols "${lib%/*}" "${other/aarch64/arm64}"
        cp "$lib" build/other.dylib
        install_name_tool -id @rpath/libselo_ffi.dylib build/other.dylib
        lipo -create build/libselo_ffi.dylib build/other.dylib -output build/universal.dylib
        mv build/universal.dylib build/libselo_ffi.dylib
        ;;
    release) ./native.sh release; flags+=(-O) ;;
    debug) ./native.sh ;;
    screenshots) ./native.sh; app=build/Gallery.app; gui+=(-D SCREENSHOTS Tests/Gallery.swift) ;;
    *) echo 'Usage: macos/build.sh [debug|release|screenshots|universal|distribution]' >&2; exit 2 ;;
esac
bundle="$app/Contents"
rm -rf "$app"
mkdir -p "$bundle"/{MacOS,Frameworks,Resources}
info="$bundle/Info.plist"
cp Info.plist "$info"
python3 ../locales/build.py apple "$bundle/Resources"
if [[ $mode == screenshots ]]; then
    plutil -replace CFBundleIdentifier -string io.github.fariszr.Selo.Gallery "$info"
    for name in CFBundleDocumentTypes CFBundleURLTypes NSServices; do plutil -remove "$name" "$info"; done
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml)
plutil -insert CFBundleShortVersionString -string "${version%%[-+]*}" "$info"
plutil -insert CFBundleVersion -string "${version%%[-+]*}" "$info"
echo 'let signingRequirement = ""' > build/Signing.swift
if [[ $mode == distribution ]]; then
    echo "let signingRequirement = \"anchor apple generic and certificate leaf[subject.OU] = \\\"$TEAM_ID\\\" and \"" > build/Signing.swift
fi
if [[ $mode == universal || $mode == distribution ]]; then
    plutil -insert SUFeedURL -string 'https://github.com/FarisZR/selo/releases/latest/download/appcast.xml' "$info"
    plutil -insert SUPublicEDKey -string "$key" "$info"
    for name in SURequireSignedFeed SURequireFeedBundleIdentifier SUVerifyUpdateBeforeExtraction \
                SUEnableAutomaticChecks SUAutomaticallyUpdate; do
        plutil -insert "$name" -bool YES "$info"
    done
    # Keep requiring a signed feed even after a prolonged verification failure.
    plutil -insert SUSignedFeedFailureExpirationInterval -integer 0 "$info"
    plutil -insert SUAllowsPackageUpdates -bool NO "$info"
    framework="$bundle/Frameworks/Sparkle.framework"
    ditto build/sparkle/Sparkle.framework "$framework"
    cp build/sparkle/LICENSE "$bundle/Resources/Sparkle-LICENSE"
    # This app runs outside the sandbox, so Sparkle uses its standalone helpers.
    rm -rf "$framework"/{XPCServices,Versions/B/XPCServices}
    updaterSign=("${sign[@]}")
    if [[ $mode == universal ]]; then updaterSign+=(--options runtime); fi
    for item in Autoupdate Updater.app; do
        codesign "${updaterSign[@]}" "$framework/Versions/B/$item"
    done
    codesign "${sign[@]}" "$framework"
    cp ../ios/App/PrivacyInfo.xcprivacy "$bundle/Resources/"
    strip -S build/libselo_ffi.dylib
fi
echo "let buildVersion = \"$version\"" >> build/Signing.swift
cp build/libselo_ffi.dylib "$bundle/Frameworks/"
codesign "${sign[@]}" "$bundle/Frameworks/libselo_ffi.dylib"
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

compile() {
    local dest=$1 cpu helper name key
    shift
    local slices=()
    if [[ ( $mode == universal || $mode == distribution ) && $dest == */Helpers/* ]]; then
        # MetricKit associates each executable with its bundle ID and version.
        name=${dest##*/}
        helper=build/$name.plist
        rm -f "$helper"
        plutil -create xml1 "$helper"
        plutil -insert CFBundleExecutable -string "$name" "$helper"
        if [[ $name == selo ]]; then name=cli; else name=agent; fi
        plutil -insert CFBundleIdentifier -string "io.github.fariszr.Selo.$name" "$helper"
        for key in CFBundleVersion CFBundleShortVersionString; do
            plutil -insert "$key" -string "${version%%[-+]*}" "$helper"
        done
        set -- -Xlinker -sectcreate -Xlinker __TEXT -Xlinker __info_plist -Xlinker "$helper" "$@"
    fi
    for cpu in "${arches[@]}"; do
        swiftc "${flags[@]}" -target "$cpu-apple-macosx14.0" build/SeloEngine.swift Events.swift \
            AgentAPI.swift Peer.swift XPC.swift build/Signing.swift "$@" -o "build/$cpu.bin"
        if [[ $mode == universal || $mode == distribution ]]; then
            # Keep MacOS/Selo and Helpers/selo separate on case-insensitive volumes.
            mv "build/$cpu.bin.dSYM" "build/dSYMs/$cpu/${dest#"$bundle"/}.dSYM"
            strip -S "build/$cpu.bin"
        fi
        slices+=("build/$cpu.bin")
    done
    lipo -create "${slices[@]}" -output "$dest"
    chmod +x "$dest"
}
if [[ $mode != screenshots ]]; then
    mkdir -p "$bundle"/{Helpers,Library/LaunchAgents}
    cp io.github.fariszr.Selo.agent.plist "$bundle/Library/LaunchAgents/"
    compile "$bundle/Helpers/selo-agent" -D SELO_HELPER Agent.swift Battery.swift
    compile "$bundle/Helpers/selo" -D SELO_HELPER build/SeloCLI.swift CLI.swift CommandMain.swift
    codesign "${sign[@]}" -i io.github.fariszr.Selo.agent "$bundle/Helpers/selo-agent"
    codesign "${sign[@]}" -i io.github.fariszr.Selo.cli "$bundle/Helpers/selo"
fi
compile "$bundle/MacOS/Selo" ${gui[@]+"${gui[@]}"} App/*.swift ../ios/Shared/Status.swift ../locales/Strings.swift
codesign "${sign[@]}" --entitlements Selo.entitlements "$app"
codesign --verify --deep --strict "$app"
if [[ $mode != screenshots ]]; then
    swiftc -target "$arch-apple-macosx14.0" Peer.swift build/Signing.swift Tests/CheckPeers.swift -o build/CheckPeers
    build/CheckPeers "$app"
fi
if [[ $mode == distribution ]]; then
    codesign -dv "$app" 2>&1 | grep -Fx "TeamIdentifier=$TEAM_ID"
fi
echo "$app"
