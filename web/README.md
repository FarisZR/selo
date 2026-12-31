# Selo Web

[getselo.app](https://getselo.app/) is Selo's landing page. It shows the
apps and what paired devices do together, and suggests an installer for the
current device. Under **Other devices**, choose **Web** to receive files in
this browser or pick another installer. The picker takes the installer order
and icons from the download list. The iPhone and iPad app is marked as a beta.

You can also choose **Receive files** or visit [the receiver](https://getselo.app/#receive)
to start a one-time transfer. Opening the homepage alone never starts a
relay connection, downloads WebAssembly or takes the receiver lock.

**Every browser transfer uses an iroh relay**, even on the same Wi-Fi.
Both devices need internet access. If the relay is down, the transfer waits.
If it limits traffic, the transfer slows down. The file travels encrypted
between the sender and a WebAssembly worker in the browser. The site host
doesn't receive the transfer.

## Build

Use Rust, Clang with WebAssembly support, curl, OpenSSL and the wasm-bindgen CLI matching
`web/Cargo.lock`. Run from the repository root.

```sh
rustup target add wasm32-unknown-unknown
version=$(cargo tree --manifest-path web/Cargo.toml --locked --target wasm32-unknown-unknown -p wasm-bindgen --depth 0 --prefix none)
cargo install wasm-bindgen-cli --locked --version "${version#wasm-bindgen v}"
./web/build.sh
python3 -m http.server 8000 --bind 127.0.0.1 --directory dist/web
```

Open <http://127.0.0.1:8000>. To host the site, serve the contents of
`dist/web/` on a dedicated HTTPS origin. Serve `.wasm` as `application/wasm`
and enable compression. Keep the JavaScript and Wasm files from the same
build together.

## Cloudflare Pages

The `getselo` project builds from GitHub with `web/pages.sh`, which installs
the tools missing from Cloudflare's build image. Matching pushes to `main`
publish getselo.app. All other branches get a preview, and Cloudflare posts
the link on the pull request.

Pages watches `web/*`, `linux/setup.sh`, the root `Cargo.toml` and the three
images copied by [the build script](build.sh) from outside `web/`. Keep the
build watch paths in sync when adding or moving inputs. Update the wasm-bindgen
version and checksum in `web/pages.sh` when `web/Cargo.lock` changes it.

The build copies [the Linux and macOS installer](../linux/setup.sh) to
[getselo.app/install.sh](https://getselo.app/install.sh).
Linux uses APT, DNF or Homebrew for the CLI and
Flatpak for the app. On macOS, the script opens the DMG download unless
the user requests `--cli`. Branch builds link to the guides at their commit.

Only `/downloads.json` runs a Pages Function. It checks the latest public
GitHub release and caches the result for 15 minutes. The Android section
always links to both Google Play and the GitHub APK. Static hosts and
failed lookups link to GitHub Releases. **Download for Mac** downloads
`Selo-macOS.dmg` directly. If the latest release has no DMG, the button
opens the macOS section to show availability.
The iPhone guide uses the sideloadable IPA without the Share extension. If filenames change,
update `static/_worker.js` and run `node --test tests/downloads.mjs` from
the repository root.

## Screenshots and artwork

The hero uses the Android and Mac captures with a sample PDF transfer,
message and notifications drawn over them. Everything on a screen is
sized in that device's own points (`--pt` for the Mac, `--dp` for the phone),
so it stays in proportion. The notifications use the apps' real wording.
`roboto.woff2` only has the letters of the Android one. The animation runs
entirely in CSS. It never reads the clipboard or starts a transfer. Pause
it with the control between the devices, or use reduced motion for a still view.

The terminal on the Linux monitor shows the same transfer as the app beside
it. Select it to open the [Terminal tab](https://getselo.app/#cli). Both
examples are static HTML. Keep their output in sync with the
[shared CLI](../crates/commands/src/).

Every screenshot shows the real app with demo data:

- `android-devices.webp` and `android-ringing.webp`: v0.9.0 on an Android 16
  emulator, paired with three `selo` daemons
- `tablet-receiving.webp`: v0.9.0 on an Android 16 Pixel Tablet emulator,
  receiving a sample transfer from a paired `selo` daemon
- `iphone-devices.webp`, `iphone-sending.webp` and `sharing.webp`: the iOS
  simulator screenshot run
- `mac-*.webp`: `transfers.png` from `macos/screenshots.sh`, once on a drawn
  wallpaper. The hero uses an older `mac-transfers.png`.
- `windows-*.webp`, `call.webp` and `battery.webp`: v0.9.0 on a Windows
  runner with sample devices
- `linux-devices.webp`: cropped from `docs/assets/linux-app.png`
- `linux-gnome.webp` and `linux-kde.webp`: the v0.9.0 extension, widget and
  file manager menus in Fedora containers, with sample devices. GNOME allows
  one open menu at a time, so its picture joins two captures of one screen.

Browsers keep images for four hours, so give a changed image a new name.
The build copies the [Play feature graphic](../store-assets/google-play/en-US/images/featureGraphic.png)
to `selo-banner.png` for link previews. The README uses the same banner.
The favicon, site and Mac app use the [Linux icon](../linux/data/icons/hicolor/scalable/apps/io.github.fariszr.Selo.svg).
The desktop switch works without JavaScript. The hero's Android image comes
from `docs/assets`.

The platform marks are served locally. See [icon credits](static/icons-credits.json)
for sources and licenses. Product names and logos are trademarks of their owners.

## Receive files

1. Select **Receive files** in one tab with browser storage enabled.
2. Open **One-time transfer** (`selo-once/1`) in the sending app. Choose
   the files and scan the laptop screen with your phone. Earlier Android
   versions scan first. On macOS or Linux, paste the link from this page
   into Selo. On a Mac, choose **Send** first.
3. Keep the tab open, then download the files
   individually. Select **Clear files and receive again** to remove the
   browser copy, especially on a shared computer.

Anyone with the code can send one transfer within ten minutes. The browser
stores partial files and temporary receiver credentials in site storage.
Only the original sender can resume the same transfer. Reopen the receiver
in the same browser profile within 24 hours to continue. Completion removes
the credentials. Selo clears any remaining files when the receiver next opens after
the 24-hour window. Browser storage limits apply. Each transfer can contain
up to 1,000 files.

The receiver on getselo.app reports unexpected failures by default.
Clear **Share error reports** to opt out. The browser only loads the
self-hosted Sentry bundle after a failure. The build checks its pinned
checksum. Update the version, checksum and license together.

## Check

The receiver has its own Cargo workspace. Its tests exercise the link format,
resume offsets and one-time handshake over loopback.

```sh
cd web
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

To test in a browser, copy the link and run
`selo send-once "$link" file.bin notes.txt` with a compatible Selo daemon.
Reload the page during the transfer, wait for the sender to reconnect,
then download and compare both files. Clearing the files should give you
a new code.
