#!/usr/bin/env python3
"""Arke's optional, dependency-free browser file manager (Python 3.11+)."""
from __future__ import annotations

import argparse
import fnmatch
import json
import mimetypes
import os
import re
import shutil
import threading
import time
import tempfile
import zipfile
import uuid
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path, PurePosixPath
from urllib.parse import parse_qs, quote, urlsplit

STATIC = Path(__file__).with_name('static')
TRASH = '.arke-web-trash'
MAX_JSON = 1024 * 1024
MAX_UPLOAD = 2 * 1024**3


class Files:
    """Confine browser paths to one explicitly exported directory."""

    def __init__(self, root: Path):
        self.root = root.resolve(strict=True)
        if not self.root.is_dir():
            raise ValueError('Root must be a directory')
        self.lock = threading.RLock()
        self.pool = ThreadPoolExecutor(max_workers=2, thread_name_prefix='arke-web')
        self.jobs = {}
        self.jobs_lock = threading.Lock()
        self.trash = self.root / TRASH

    def path(self, value: str, *, root_ok=True) -> Path:
        if not isinstance(value, str) or '\\' in value or '\x00' in value:
            raise ValueError('Invalid path')
        parts = PurePosixPath('/' + value).parts[1:]
        if '..' in parts or TRASH in parts or any(':' in p for p in parts):
            raise ValueError('Path is outside the shared folder')
        candidate = self.root.joinpath(*parts)
        # Symlinks are deliberately not followed, even when their target is inside the root.
        current = self.root
        for part in parts:
            current /= part
            if current.is_symlink() or (hasattr(current, 'is_junction') and current.is_junction()):
                raise ValueError('Symbolic links and junctions are not exported')
        if not candidate.resolve().is_relative_to(self.root):
            raise ValueError('Path is outside the shared folder')
        if not root_ok and candidate == self.root:
            raise ValueError('The shared root cannot be changed')
        return candidate

    def virtual(self, path: Path) -> str:
        relative = path.relative_to(self.root).as_posix()
        return '/' if relative == '.' else '/' + relative

    def entry(self, path: Path):
        stat = path.stat()
        return dict(name=path.name, path=self.virtual(path), directory=path.is_dir(),
                    size=stat.st_size, modified=stat.st_mtime,
                    type='Folder' if path.is_dir() else (path.suffix[1:].upper() or 'File'))

    def listing(self, value, query='', recursive=False, hidden=False):
        base = self.path(value)
        entries = []
        truncated = False
        scanned = 0
        def walk(folder):
            nonlocal scanned, truncated
            with os.scandir(folder) as children:
                for child in children:
                    scanned += 1
                    if scanned > 100000 or len(entries) >= 5000:
                        truncated = True
                        return
                    if child.name == TRASH or (not hidden and child.name.startswith('.')) or child.is_symlink():
                        continue
                    p = self.path(self.virtual(Path(child.path)))
                    if not query or query.casefold() in child.name.casefold() or fnmatch.fnmatch(child.name.casefold(), query.casefold()):
                        try:
                            entries.append(self.entry(p))
                        except OSError:
                            continue
                    if recursive and query and child.is_dir(follow_symlinks=False):
                        try:
                            walk(p)
                        except PermissionError:
                            continue
                    if truncated:
                        return
        walk(base)
        entries.sort(key=lambda x: (not x['directory'], x['name'].casefold()))
        return dict(path=self.virtual(base), entries=entries, truncated=truncated)

    def validate_tree(self, source):
        if not source.is_dir() and not source.is_file():
            raise ValueError('Only regular files and folders are supported')
        if source.is_dir():
            for folder, dirs, files in os.walk(source, followlinks=False):
                for name in dirs + files:
                    child = self.path(self.virtual(Path(folder) / name))
                    if not child.is_dir() and not child.is_file():
                        raise ValueError('Only regular files and folders are supported')

    def operation(self, data):
        action = data['action']
        with self.lock:
            if action == 'mkdir':
                target = self.path(data['target'], root_ok=False)
                target.mkdir()
                return {}
            if action == 'rename':
                source = self.path(data['path'], root_ok=False)
                name = data['name']
                if not name or name in ('.', '..') or '/' in name or '\\' in name:
                    raise ValueError('Enter a single file name')
                target = self.path(self.virtual(source.parent / name), root_ok=False)
                if target.exists():
                    raise FileExistsError('The destination already exists')
                source.rename(target)
                return {}
            if action == 'restore':
                token = data['token']
                if not re.fullmatch('[0-9a-f]{32}', token):
                    raise ValueError('Invalid restore token')
                container = self.trash / token
                manifest = json.loads((container / 'manifest.json').read_text('utf-8'))
                targets = [self.path(item['path'], root_ok=False) for item in manifest]
                if any(p.exists() for p in targets):
                    raise FileExistsError('Restore destination already exists')
                for item, target in zip(manifest, targets):
                    target.parent.mkdir(parents=True, exist_ok=True)
                    shutil.move(str(container / item['id']), target)
                shutil.rmtree(container)
                return {}
            sources = [self.path(p, root_ok=False) for p in data['paths']]
            if not sources or len(sources) > 1000 or len(set(sources)) != len(sources):
                raise ValueError('Select between 1 and 1000 distinct items')
            for source in sources:
                if not source.exists():
                    raise FileNotFoundError(source.name)
                if any(source != other and source.is_relative_to(other) for other in sources):
                    raise ValueError('Select a folder or its children, not both')
            if action == 'delete':
                token = uuid.uuid4().hex
                container = self.trash / token
                container.mkdir(parents=True)
                manifest = [dict(path=self.virtual(p), id=str(i)) for i, p in enumerate(sources)]
                (container / 'manifest.json').write_text(json.dumps(manifest), 'utf-8')
                moved = []
                try:
                    for item, source in zip(manifest, sources):
                        shutil.move(str(source), container / item['id'])
                        moved.append((item, source))
                except OSError:
                    for item, source in reversed(moved):
                        shutil.move(str(container / item['id']), source)
                    shutil.rmtree(container)
                    raise
                return dict(undo=token)
            if action not in ('copy', 'move'):
                raise ValueError('Unknown operation')
            destination = self.path(data['destination'])
            if not destination.is_dir():
                raise ValueError('Destination must be a folder')
            targets = [self.path(self.virtual(destination / p.name), root_ok=False) for p in sources]
            if len(set(targets)) != len(targets):
                raise ValueError('Selected items have conflicting names')
            for source, target in zip(sources, targets):
                if target.exists():
                    raise FileExistsError(f'{target.name} already exists')
                if target.is_relative_to(source):
                    raise ValueError('Cannot put a folder inside itself')
                self.validate_tree(source)
            for source, target in zip(sources, targets):
                if action == 'move':
                    shutil.move(str(source), target)
                elif source.is_dir():
                    shutil.copytree(source, target)
                else:
                    shutil.copy2(source, target)
            return {}

    def submit(self, data):
        token = uuid.uuid4().hex
        with self.jobs_lock:
            if sum(j['state'] in ('queued', 'running') for j in self.jobs.values()) >= 32:
                raise ValueError('Operation queue is full')
            self.jobs = {k: v for k, v in self.jobs.items() if time.time() - v['created'] < 86400}
            self.jobs[token] = dict(id=token, action=data.get('action'), state='queued', created=time.time())
        def run():
            self.jobs[token]['state'] = 'running'
            try:
                self.jobs[token].update(result=self.operation(data), state='done')
            except (OSError, ValueError, KeyError, TypeError) as error:
                self.jobs[token].update(state='failed', error=str(error))
        self.pool.submit(run)
        return dict(id=token)


class Handler(BaseHTTPRequestHandler):
    server_version = 'ArkeWeb/1'

    @property
    def files(self):
        return self.server.files

    def log_message(self, *_):
        # Do not log user paths or query strings.
        pass

    def headers_common(self):
        self.send_header('X-Content-Type-Options', 'nosniff')
        self.send_header('Referrer-Policy', 'no-referrer')
        self.send_header('Cache-Control', 'no-store')
        self.send_header('Content-Security-Policy', "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob:; media-src 'self' blob:; frame-src 'self' blob:; object-src 'none'; base-uri 'none'; frame-ancestors 'self'")

    def reply(self, status, body, mime='application/json; charset=utf-8'):
        if not isinstance(body, bytes):
            body = json.dumps(body, ensure_ascii=False).encode()
        self.send_response(status)
        self.headers_common()
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        try:
            self.get()
        except (OSError, ValueError, KeyError, TypeError) as error:
            self.reply(400, dict(error=str(error)))

    def get(self):
        url = urlsplit(self.path)
        args = {k: v[-1] for k, v in parse_qs(url.query).items()}
        if url.path == '/api/list':
            self.reply(200, self.files.listing(args.get('path', '/'), args.get('q', ''), args.get('recursive') == '1', args.get('hidden') == '1'))
        elif url.path == '/api/jobs':
            self.reply(200, dict(jobs=list(self.files.jobs.values())))
        elif url.path == '/api/trash':
            entries = []
            if self.files.trash.exists():
                for container in self.files.trash.iterdir():
                    manifest = container / 'manifest.json'
                    if manifest.is_file() and not container.is_symlink():
                        entries.append(dict(token=container.name, items=json.loads(manifest.read_text('utf-8'))))
            self.reply(200, dict(entries=entries))
        elif url.path == '/api/archive':
            folder = self.files.path(args['path'])
            if not folder.is_dir():
                raise ValueError('Expected a folder')
            with tempfile.TemporaryDirectory(prefix='arke-web-') as temporary:
                archive = Path(temporary) / ((folder.name or 'files') + '.zip')
                with zipfile.ZipFile(archive, 'w', compression=zipfile.ZIP_STORED) as output:
                    for current, dirs, names in os.walk(folder, followlinks=False):
                        dirs[:] = [name for name in dirs if name != TRASH]
                        for name in dirs + names:
                            path = self.files.path(self.files.virtual(Path(current) / name))
                            if not path.is_dir() and not path.is_file():
                                raise ValueError('Only regular files and folders are supported')
                            output.write(path, path.relative_to(folder).as_posix())
                self.send_file(archive)
        elif url.path in ('/api/file', '/api/preview'):
            path = self.files.path(args['path'], root_ok=False)
            self.send_file(path, preview=url.path == '/api/preview')
        elif url.path in ('/', '/app.js', '/style.css'):
            name = {'/': 'index.html', '/app.js': 'app.js', '/style.css': 'style.css'}[url.path]
            self.reply(200, (STATIC / name).read_bytes(), mimetypes.guess_type(name)[0] + '; charset=utf-8')
        else:
            self.reply(404, dict(error='Not found'))

    def send_file(self, path, preview=False):
        if not path.is_file():
            raise ValueError('Only regular files can be downloaded')
        with path.open('rb') as stream:
            size = os.fstat(stream.fileno()).st_size
            mime = mimetypes.guess_type(path.name)[0] or 'application/octet-stream'
            # HTML, SVG and other active documents must never execute on the app origin.
            safe = mime in ('image/png', 'image/jpeg', 'image/gif', 'image/webp', 'image/bmp', 'application/pdf') or mime.startswith(('audio/', 'video/'))
            if preview and not safe:
                sample = stream.read(1024 * 1024)
                if b'\x00' in sample:
                    raise ValueError('No text preview available; download this file to open it')
                self.reply(200, dict(text=sample.decode('utf-8', errors='replace'), truncated=size > len(sample)))
                return
            start, end = 0, size - 1
            range_header = self.headers.get('Range')
            partial = False
            if range_header:
                match = re.fullmatch(r'bytes=(\d*)-(\d*)', range_header)
                if not match or not any(match.groups()):
                    self.reply(416, dict(error='Invalid byte range'))
                    return
                a, b = match.groups()
                start, end = (int(a), min(int(b), end) if b else end) if a else (max(0, size - int(b)), end)
                if start > end or start >= size:
                    self.send_response(416)
                    self.send_header('Content-Range', f'bytes */{size}')
                    self.send_header('Content-Length', '0')
                    self.end_headers()
                    return
                partial = True
            self.send_response(206 if partial else 200)
            self.headers_common()
            self.send_header('Content-Security-Policy', "sandbox; default-src 'none'")
            self.send_header('Content-Type', mime if preview and safe else 'application/octet-stream')
            disposition = 'inline' if preview and safe else 'attachment'
            self.send_header('Content-Disposition', f"{disposition}; filename*=UTF-8''{quote(path.name)}")
            self.send_header('Accept-Ranges', 'bytes')
            self.send_header('Content-Length', str(max(0, end - start + 1)))
            if partial:
                self.send_header('Content-Range', f'bytes {start}-{end}/{size}')
            self.end_headers()
            stream.seek(start)
            remaining = end - start + 1
            while remaining > 0:
                block = stream.read(min(256 * 1024, remaining))
                if not block:
                    break
                self.wfile.write(block)
                remaining -= len(block)

    def do_POST(self):
        try:
            # A custom header forces cross-origin browsers to preflight; no CORS is enabled.
            if self.headers.get('X-Arke-Request') != '1' or self.headers.get('Sec-Fetch-Site') == 'cross-site':
                self.reply(403, dict(error='Same-origin requests only'))
                return
            self.connection.settimeout(120)
            length = int(self.headers.get('Content-Length', '-1'))
            url = urlsplit(self.path)
            if url.path == '/api/upload':
                if length < 0 or length > MAX_UPLOAD:
                    raise ValueError('Upload limit is 2 GiB per file')
                args = parse_qs(url.query)
                target = self.files.path(args['path'][0], root_ok=False)
                temporary = target.parent / ('.arke-upload-' + uuid.uuid4().hex)
                try:
                    with temporary.open('xb') as stream:
                        remaining = length
                        while remaining:
                            block = self.rfile.read(min(256 * 1024, remaining))
                            if not block:
                                raise ValueError('Incomplete upload')
                            stream.write(block)
                            remaining -= len(block)
                    with self.files.lock:
                        self.files.path(args['path'][0], root_ok=False)
                        # Hard link publishes a complete upload atomically without overwriting.
                        os.link(temporary, target)
                finally:
                    temporary.unlink(missing_ok=True)
                self.reply(201, {})
            elif url.path == '/api/operations':
                if length < 0 or length > MAX_JSON:
                    raise ValueError('Request too large')
                data = json.loads(self.rfile.read(length))
                if not isinstance(data, dict):
                    raise ValueError('Expected an object')
                self.reply(202, self.files.submit(data))
            else:
                self.reply(404, dict(error='Not found'))
        except (OSError, ValueError, KeyError, TypeError) as error:
            self.close_connection = True
            self.reply(400, dict(error=str(error)))


def serve(root, host='127.0.0.1', port=3000):
    server = ThreadingHTTPServer((host, port), Handler)
    server.files = Files(Path(root))
    try:
        print(f'Arke Web: http://{host}:{server.server_port} (root: {server.files.root})', flush=True)
        server.serve_forever()
    finally:
        server.server_close()
        server.files.pool.shutdown()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', required=True, help='Directory to export')
    parser.add_argument('--host', default='127.0.0.1')
    parser.add_argument('--port', type=int, default=3000)
    options = parser.parse_args()
    serve(options.root, options.host, options.port)
