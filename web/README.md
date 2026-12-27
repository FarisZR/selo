# Selo Web

Selo's landing page includes an experimental, receive-only client for a
laptop. Send files with **One-time transfer** (`selo-once/1`) on Android
or Linux (v0.6.0 or later), or with the macOS app. The iPhone preview
supports paired transfers only.

**Every browser transfer uses an iroh relay**, even on the same Wi-Fi.
Both devices need internet access. If the relay is down, the transfer waits.
If it limits traffic, the transfer slows down. The file travels encrypted
between the sender and a WebAssembly worker in the browser. The site host
only serves static files.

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

## Receive files

1. Open the site in one tab with browser storage enabled.
2. Open **One-time transfer** in Selo on the sending device. On Android,
   tap **Scan code** and scan the laptop screen. On macOS or Linux, paste
   the link from this page into Selo. On a Mac, choose **Send** first.
3. Choose the files to send. Keep the tab open, then download the files
   individually. Select **Clear files and receive again** to remove the
   browser copy, especially on a shared computer.

Anyone with the code can send one transfer within ten minutes. The browser
stores partial files and temporary receiver credentials in site storage.
Only the original sender can resume the same transfer. Reopen the same site
in the same browser profile within 24 hours to continue. Completion removes
the credentials. Selo clears any remaining files on the next visit after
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
