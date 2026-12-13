# Arke Web

A standalone browser interface for files on the server. The native Rust/GPUI application
and its build remain unchanged. Python **3.11 or later** is the only runtime dependency;
there is no npm build, database, telemetry, or application authentication.

## Run

```sh
python3 web/server.py --root /srv/files --host 127.0.0.1 --port 3000
```

Open `http://127.0.0.1:3000`. `--root` is required: only this directory is exported.
On Windows, for example, use `--root "D:\\Shared"`. Run as an ordinary user with access
only to the files you intend to share. The Japanese interface works with Unicode names.

## Cloudflare Tunnel / Access

Point your existing Cloudflare Tunnel at `http://127.0.0.1:3000`. For example, the
relevant part of an existing tunnel configuration is:

```yaml
ingress:
  - hostname: files.example.com
    service: http://127.0.0.1:3000
  - service: http_status:404
```

Protect that hostname with your Cloudflare Access policy before publishing it. Access
must cover **all routes including `/api/*`**. No login, JWT verification, or user accounts
are implemented here, as authentication belongs to Cloudflare. Everyone granted access
has the same read/write privileges. Bind to loopback when cloudflared is on the same
host; restrict origin access if the tunnel runs elsewhere. Use a dedicated hostname at
`/`; deployment under a URL subpath is not supported. No CORS headers are enabled.

Cloudflare's plan-specific request-size and timeout limits also apply to uploads and
ZIP downloads. The app accepts up to 2 GiB per upload; use smaller files when the proxy
limit is lower. A ZIP is prepared in the OS temporary directory before downloading, so
large folders require temporary disk space and may exceed the proxy timeout.

## Browser functions

- Tabs, two independent panes, back/forward/up navigation and editable paths.
- Details and grid views; sorting by name, size, type or modification time.
- Name substring and wildcard search, optionally recursive; hidden files toggle.
- Multiple selection with Ctrl/Cmd-click, Shift-click and Ctrl/Cmd+A.
- Folder creation, rename, copy/cut/paste, queued operations and status reporting.
- Upload multiple files using the picker or drag and drop. Existing files are never overwritten.
- File download and folder ZIP download (including empty directories).
- Quick Look with Space: text/code/Markdown as plain text, images, PDF, browser-supported
  audio/video with byte ranges. HTML and SVG are shown as text, never executed.
- Delete to an app-specific trash, undo and restore across server restarts.
- Bookmarks, tabs and theme saved in this browser's local storage.
- Responsive layout and Japanese labels; keyboard shortcuts are available in the sidebar.

## Differences from the native app

This is a separate file manager using the server filesystem, not a remote display or an
HTTP wrapper around `arke-core`. Native search syntax/MFT indexes, content search,
archive browsing/extraction, Office/RAW previews, photo timelines, network connection
management (SFTP/WebDAV/phones), shell integration, file watching, batch rename, shelf,
operation pause/cancel and general undo/redo are not implemented. Network shares can be
mounted on the server and exported as a root. Refresh reloads external changes.

Search returns at most 5,000 results and examines at most 100,000 entries per request;
the interface reports truncation. Text previews are limited to 1 MiB. Copy/move jobs are
processed by two workers and serialize filesystem mutations; their status lasts until
restart or for up to 24 hours. A multi-file copy/move can partially complete on disk errors;
the job reports failure and does not roll back completed copies/moves. Job status is
shared by all users, and no per-user isolation is provided.

Deleted files are stored inside `ROOT/.arke-web-trash` with restore metadata. This is
separate from the operating system recycle bin, excluded from browsing/search/ZIPs and
never automatically emptied. Back it up with the shared folder, or remove it manually
on the server to permanently discard its contents. Restore refuses existing destinations.

Symlinks and junctions are intentionally unsupported, including links within the root.
Serve a dedicated directory owned by a trusted OS user: this HTTP boundary does not
sandbox other local processes that can concurrently replace directories, mount filesystems,
create hard links, or edit trash metadata. Access control of local writers remains an OS concern.
Avoid serving device files, sockets, FIFOs, or directories containing secrets.

## Verification

```sh
python3 -m unittest discover -s web -v
node --check web/static/app.js
```

Optional browser smoke test (requires Playwright and Chromium): start the server against
a **disposable** root with `Documents/Welcome.md` and `Project notes.txt`, then run:

```sh
ARKE_WEB_URL=http://127.0.0.1:3000 CHROMIUM_PATH=/usr/bin/chromium node web/test_browser.cjs
```

It copies and renames `Documents/Welcome.md` in the root, tests deletion/restoration,
and uploads `Browser-upload.txt`, so use a fresh fixture for each run.
