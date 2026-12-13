# Arke's Rust server and browser client

The web implementation is being migrated from the separate Python/JavaScript file manager
to the same Rust engines and GPUI controls as the native app. **This is an in-progress
migration, not yet full native feature parity.** See the acceptance matrix below.

## Architecture

```
Browser (wasm32-unknown-unknown)           Windows / Linux host
arke-client (GPUI + typed transport) <-- HTTPS --> arke-server (Axum)
        |                                      |      |
     arke-ui                               arke-core  arke-platform
        |                                      |
     arke-types <--------- arke-protocol --------+
```

`arke-ui` no longer depends on the native engine. `FileKind` moved to `arke-types`;
`arke-core::filetype::FileKind` remains a re-export, so desktop callers keep the same type
and imports. Highlighting tokens also moved to `arke-types`, with their original import re-exported. The GPUI browser
backend is the project's pinned `gpui-pre-web = 0.3.14`, in single-threaded mode.

Only `bootstrap.js` loads the generated WASM module; application state, input handlers,
network calls and rendering are Rust. Generated wasm-bindgen JavaScript is runtime glue.
The desktop and browser also share the original multi-selection implementation through
`arke-types::selection`; the native `arke-core::Selection` import remains a type alias.
The protocol has no GPUI types, OS paths, native handles or dependency on `arke-core`.

The service uses `RealFs`, Arke query parsing/filtering, native sorting, `SearchService`
(including content search) and the native format text decoder. Jobs call the existing
Windows `fileops` or Linux `file_ops` engine, including its cancellation, conflict protection
and undo records. These behaviors are not rewritten in the browser or server.

## Build and run

Use the repository's pinned Rust 1.100.0 toolchain. Install the WASM target and the
wasm-bindgen CLI version matching `Cargo.lock`:

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
sh web/build.sh
cargo run --profile web-dev -p arke-server -- --root /srv/files --listen 127.0.0.1:3000 --assets web/dist
```

Windows PowerShell equivalents:

```powershell
cargo build --locked --profile web-dev -p arke-client --target wasm32-unknown-unknown
New-Item -ItemType Directory -Force web/dist
wasm-bindgen --target web --out-dir web/dist target/wasm32-unknown-unknown/web-dev/arke_client.wasm
Copy-Item web/index.html,web/bootstrap.js,web/style.css web/dist/
Copy-Item crates/client/assets/fonts/OFL.txt,THIRD_PARTY_NOTICES.md web/dist/
cargo run --profile web-dev -p arke-server -- --root 'D:\Shared' --listen 127.0.0.1:3000 --assets web/dist
```

`web-dev` optimizes for build time. The server needs an explicit export root; no implicit
whole-machine export is allowed. It runs without a graphical session on the host. Some
native OS features may require a user session when they are connected in later stages.

## Cloudflare

Authentication belongs to Cloudflare Access. The application has **no login, accounts or
JWT verification**. Protect the entire hostname, including `/api/*`, and prevent direct
origin access. Users allowed through Access share read/write privileges, jobs and searches.
Bind to loopback if cloudflared runs on the same host:

```yaml
ingress:
  - hostname: files.example.com
    service: http://127.0.0.1:3000
  - service: http_status:404
```

A dedicated hostname at `/` is required. CORS is disabled; RPC and uploads require a custom
same-origin request header. File downloads are attachments with a sandbox CSP. Uploads
stream to temporary files, have a 64 MiB limit, and publish without overwriting existing
files. Cloudflare plan limits also apply.

Symlinks and junctions are not exported. This is an HTTP export boundary, not an OS sandbox:
local writers must be trusted, especially when replacing directories, creating hard links,
changing mount points or modifying the export concurrently.

## Feature acceptance matrix

Only advertise a feature in the capabilities response once the service connects it.
A compiled dependency alone does not make its features available remotely.

| Area | Current implementation | Required for native parity |
| --- | --- | --- |
| UI | Original GPUI backend, theme, icons, buttons, text inputs; tabs and split panes | Share the native workspace/explorer views and complete command/key bindings |
| Directory | Native listing, sorting, query parser and filtering | Incremental watcher events, full sorting/grouping, columns/photos views |
| Search | Native recursive/name/content search and cancellable snapshots | Index service integration, ranking/history, live index status |
| Operations | Native copy/move/rename/mkdir/recycle/undo, queued jobs, cancellation | Conflict dialogs, batch rename, redo, queue pause, verify, shelf |
| Transfers | Streamed uploads and file downloads with HTTP ranges | Directory downloads, drag/drop, upload progress |
| Preview | Native bounded text decoding | Share native Office/PDF/RAW/archive/media preview pipeline and controls |
| Places | One explicit local export | Remote routing, SFTP/WebDAV, credential/host-key dialogs, devices |
| Settings | Native UI theme in memory | Shared settings/workspaces, persistence, localization and accessibility checks |
| OS integration | Server uses its host's native file engine | Expose supported host features with explicit capability negotiation |

The browser has one top-level GPUI window. Native popup/Quick Look window behavior must
be adapted into that window; the browser backend explicitly refuses a second top-level
window. OS operations act on the server, not on the browser user's computer.

Jobs and undo metadata are kept in memory until restart, at most 256 jobs per process.
There are at most 16 retained searches; clients cancel completed/superseded searches.
Partial native operations retain their undo metadata and report errors. Arbitrary programs,
terminals and shell extensions are not exposed as remotely executable commands.

## Verification

```sh
cargo fmt --all --check
cargo test --locked --profile web-dev -p arke-protocol -p arke-client -p arke-server
cargo test --locked --profile web-dev -p arke-core --lib filetype::tests
cargo build --locked --profile web-dev -p arke-client --target wasm32-unknown-unknown
```

The CI workflow runs native service tests on Windows and Linux and builds the WASM client.
Tests use disposable exports. They cover protocol/version validation, root confinement,
native filtering, UTF-16 previews, native content search, copy/move/rename/undo and HTTP
same-origin protections.


For the optional real-browser smoke test, install Playwright 1.62.1 and Chromium, export a
**disposable** fixture with `Welcome.txt` (containing `Arke`), `Documents/report2.txt` and
`Documents/report10.txt` (containing `needle`), and start the service. Then run:

```sh
ARKE_WEB_URL=http://127.0.0.1:3000 CHROMIUM_PATH=/usr/bin/chromium node web/smoke.cjs
```

The test uploads `Documents/Browser-upload.txt`; use a fresh fixture for each run. It checks
actual GPUI mouse/keyboard input, native sorting, native content search, preview, streamed
upload, browser exceptions and a mobile viewport. It uses the unoptimized development
WASM build; production deployment should use an optimized WASM build.

The Source button links to the fork's source. Set `ARKE_WEB_SOURCE_URL` when building a
modified deployment to point to its corresponding source revision. The font copyright
and OFL license ship at `/OFL.txt` in addition to the source repository.
