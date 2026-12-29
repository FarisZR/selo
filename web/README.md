# Selo Web

[getselo.app](https://getselo.app/) suggests an installer for the current
device. **Other devices** switches the download and the example in the
encryption diagram. The picker takes its order, icons and beta labels
from the installation guides. macOS and iOS stay in beta even after
their installers ship.

Choose **Receive files** or visit [the receiver](https://getselo.app/#receive)
to start a one-time transfer. Opening the homepage alone never starts a
relay connection, downloads WebAssembly or takes the receiver lock.

**Every browser transfer uses an iroh relay**, even on the same Wi-Fi.
Both devices need internet access. If the relay is down, the transfer waits.
If it limits traffic, the transfer slows down. The file travels encrypted
between the sender and a WebAssembly worker in the browser. The site host
doesn't receive the transfer.

## Build

Use Rust, Clang with WebAssembly support, and the wasm-bindgen CLI matching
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

The `getselo` project uses Direct Upload. Publish `dist/web` to the
`main` production branch after building. Other branch names create
previews. Git pushes don't publish the site. Include the Pages configuration
files in the output so that the download list runs on Cloudflare.

Only `/downloads.json` runs a Pages Function. It checks the latest public
GitHub release and the Google Play listing, then caches the result for
15 minutes. Browser-side detection picks the matching button. Keep the
fallback signed APK link in `static/index.html` current for static hosts
and release lookup failures. Update the filenames in `static/_worker.js`
if packaging changes. Test the Share extension with the first iPhone IPA
before removing the preview notice.

## Screenshots and artwork

`static/lake.svg` is a five-colour vector trace of the original lake
illustration. The mesh shows it as a sample document on the iPad.
The hero uses the Android and Mac captures with a sample PDF transfer,
message and notifications drawn over them. Everything on a screen is
sized in that device's own points (`--pt` for the Mac, `--dp` for the phone),
so it stays in proportion. The notifications use the apps' real wording.
`roboto.woff2` only has the letters of the Android one. The animation runs
entirely in CSS. It never reads the clipboard or starts a transfer. Pause
it with the control between the devices, or use reduced motion for a still view.

The device frames and transfer paths are CSS and SVG. Select a transfer
example to trace it. The Linux section switches between GNOME and KDE
Plasma. Both controls work without JavaScript.

The build copies the Android and GNOME images from `docs/assets`.
The KDE screenshot is from `docs/assets/kde-plasma.png` at `f755b38`.
The iPhone screens are `Devices.png` and `OneTime.png` from the iOS
simulator at `0338c91`. The Mac screen is `transfers.png` from the
macOS 26 screenshot run at `9c16e43`. Use demo data for new captures.
`static/mesh.png` is the 1200 × 630 link preview of the device group.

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
