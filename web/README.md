# Arke's Rust server and browser client

The web interface uses Rust on both sides: the same native Arke engines on the server,
and GPUI compiled to WebAssembly in the browser. **Full native feature parity is still in
progress.** The acceptance matrix distinguishes implemented features from remaining work.
The prioritized [remaining-work checklist](REMAINING_WORK.md) records the agreed scope,
known inconsistencies and acceptance criteria. An embedded browser terminal is required;
opening files with the OS default application is out of scope.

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
Preview text selection, layout probes and copy ranges now live in `arke-ui::text_select`,
shared unchanged with the desktop preview. Native conflict planning, operation scheduling,
batch naming and SHA-256 are shared too.

The service uses `RealFs`, Arke query parsing/filtering, native sorting, `SearchService`
(including content search) and the native format text decoder. Jobs call the existing
Windows `fileops` or Linux `file_ops` engine, including its cancellation, conflict protection
and undo records. Office models are shared through `arke-types`; the original Office parsers,
RAW embedded-JPEG extraction, orientation handling and photo metadata stay on the host.
SFTP and WebDAV use the original `arke-remote::Remotes` hub and the platform transport.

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
| Directory | Native filters and eight sort columns, folder totals, image dimensions, directory watches, virtualized details/icons, shared native photo masonry and Miller columns | Entry deltas, complete grouping/column settings and the photo timeline |
| Search | Native recursive/name/content search, export-scoped background index, indexed search, recent queries, native history ranking and live index/journal status | Remaining native search controls |
| Operations | Native copy/move/rename/mkdir/new file/recycle/delete, batch rename, local conflict dialogs, undo/redo, drive queues, pause/cancel, full job history, ZIP creation/extraction, verification and persistent shelf | Remote conflict handling and remaining native operation controls |
| Transfers | Streamed local/remote uploads and downloads; HTTP ranges for local/SFTP/WebDAV files | Directory downloads, drag/drop, upload progress |
| Preview | Selectable native highlighted text, Markdown, DOCX/XLSX/PPTX variants, images/embedded-JPEG RAW, paged PDF, archive listing and browser audio/video controls | Remaining native preview commands/formats, find and full-file text paging |
| Places | Explicit local export, SFTP/WebDAV saved locations, connect/reconnect/disconnect/remove, credentials and observed SSH host-key confirmation | Device support and remaining native connection settings |
| Settings | Persistent theme/view preferences, favorites, sessions, named workspaces and shelf; native properties and SHA-256 | Complete native settings, localization and accessibility checks |
| OS integration | Server uses its host's native file engine | Embedded browser terminal and supported host features with explicit capability negotiation; default-application opening is excluded |

The browser has one top-level GPUI window. Native popup/Quick Look window behavior must
be adapted into that window; the browser backend explicitly refuses a second top-level
window. OS operations act on the server, not on the browser user's computer.

Jobs and undo metadata are kept in memory until restart, at most 256 jobs per process.
Tools → Job history shows every retained job. Clearing it requires no active jobs and
forgets undo/redo metadata while keeping files. Eight bounded workers use the original
physical-drive queue; jobs sharing a drive or remote origin wait their turn.
Directory watch leases expire after 60 seconds without client polling. There are at most 16 retained searches; clients cancel completed/superseded searches.
Local conflicts use the same scan/settle planner as desktop, with explicit keep-both/replace/skip choices and metadata checks before replacement. Folder merges and copy-to-own-folder follow the native rules. Partial native operations retain their undo metadata and report errors.
There is currently no browser terminal; the planned integration is an embedded terminal,
not an external application launcher. Default-application opening is out of scope.
Shell extensions are not currently exposed.

## Office / RAW previews and remote connections

Select a file and press Space or choose Quick Look. Office files are parsed by the desktop
parser, not executed or converted by an external Office process. Document styles, lists and
tables are displayed; spreadsheets have sheet buttons and formatted cells; presentations
have slide navigation. This preserves the native text-oriented preview, not full Office
application rendering. Legacy binary DOC/XLS/PPT and OpenDocument files remain unsupported by the native Office parser.
Native size/row/slide limits still apply (Office file cap: 50 MiB). RAW shows its supported
embedded JPEG, upright, plus available EXIF metadata; it does not develop sensor data.

Choose Connections, enter an SFTP or HTTP(S) WebDAV folder URL and credentials, then Connect.
For a new or changed SSH key, compare the displayed algorithm and SHA256 fingerprint and
explicitly trust it. The browser cannot submit arbitrary trusted key material. Saved locations
can be opened, edited/reconnected, disconnected or removed. An empty password uses the
native saved credential or SSH agent when available. Password fields are masked.

The server stores connection labels/URLs and known hosts under the platform's Arke `web`
state directory. Override it with `--state /private/arke-web`; keep it outside the exported
root. `--ephemeral` disables persistence and credential saving. Connection JSON contains no
passwords; Remember uses Linux Secret Service or Windows Credential Manager on the **server**.
Linux credential saving needs an unlocked Secret Service session. Host-key trust and
connection labels persist independently of credential saving; a restarted server requires
reconnection. Credentials and connection access are shared by all authorized Cloudflare users.

SFTP and WebDAV locations support listing, native filters/name search, previews, file upload/
download, folders, rename, copy and move (including between local and remote locations).
Like the desktop, recursive **content search is unavailable on SFTP/WebDAV**. HTTP WebDAV
requires explicit permission to send unencrypted credentials, except for the native engine's
loopback exception. HTTPS certificate verification stays enabled.

Remote uploads use exclusive SFTP create or WebDAV `If-None-Match: *`; existing files are
not replaced. Downloads stream through bounded buffers. Uploads have the same 64 MiB HTTP
limit as local uploads. Remote previews use the native 32 MiB cache limit. Cross-location
copies spool one file at a time to private temporary storage and do not follow links. Moves
delete each source only after its copy completes. Remote jobs have cancellation/progress
but no undo; cancellation or a failure can leave completed files/folders. Remote deletion
is permanent and the browser asks for confirmation. Local recycle/undo behavior is unchanged.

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
same-origin protections. Additional tests run real loopback SFTP/WebDAV servers, verify
observed-key trust, saved-location reload and credential redaction, remote previews/search,
local/remote file jobs and no-clobber transfers. Office and RAW fixtures verify structured
models, sheet selection, slide order and image orientation.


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


To exercise the new features in Chromium, create a fresh disposable fixture (the command
refuses an existing directory), keep its test servers running, then start Arke with its
printed `root` and a separate temporary `--state` directory:

```sh
cargo run --profile web-dev -p arke-server --example web_fixture -- /tmp/arke-web-fixture
# In another terminal, start arke-server with the printed root, then:
ARKE_WEB_URL=http://127.0.0.1:3000 ARKE_TEST_DAV=http://127.0.0.1:PORT/ ARKE_TEST_SFTP=sftp://127.0.0.1:PORT/ node web/feature-smoke.cjs
```

The fixture contains only generated Office/RAW examples and the test credentials `arke` /
`correct horse`. Never point these fixture servers at user data.

### Additional browser acceptance checks

`web/parity-smoke.cjs` uses the disposable example's `/Parity` folder. It resets that fixture's
view preferences and completed job history, then exercises Markdown/image previews and the
shared native text selection/clipboard, highlighted code, ZIP listing, PDF page controls,
audio seeking/cleanup, properties/SHA-256, new files, conflict choices and tab controls.
Run it only against disposable fixture data, as it creates files and copies them:

```sh
ARKE_WEB_URL=http://127.0.0.1:3000/ node web/parity-smoke.cjs
```

Common file-list shortcuts include Ctrl+L/F (location/search), Ctrl+T/W and Ctrl+Shift+T
(new/close/reopen tab), Ctrl+Shift+D (duplicate tab), Alt+Left/Right/Up (navigation), F5,
F2, Ctrl+A/C/X/V, Ctrl+Z/Y (undo/redo), Shift+Delete and Home/End/PageUp/PageDown.
Grid arrow navigation follows rows, and keyboard selection scrolls into view.
Browser-reserved shortcuts can vary; the visible controls remain available.

The photo wall shares the desktop masonry and keyboard navigation algorithm in `arke-types::photo_layout`.
Thumbnail caching uses the original memory/disk cache, keyed by size and nanosecond modification time.
Search selections use portable full-path identities so same-named results remain independent.

Local visits use the original bounded, decaying `arke-core::frecency` weights and `arke-core::rank` merge.
The View & workspace panel can disable recording/ranking or clear the saved visit history.
If the original `arke-indexd` service is already installed, the server uses its MFT/USN
(Windows) or fanotify journal (Linux) through the original client and index service.
The status says “live journal” only after replay has caught up and live following is active;
without a usable service the native directory walker and watches remain the fallback.
