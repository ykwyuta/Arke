"""API and filesystem regression tests; never use real user files."""
import http.client
import json
import io
import zipfile
from pathlib import Path
import tempfile
import threading
import unittest
from http.server import ThreadingHTTPServer

from server import Files, Handler


class FilesTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.files = Files(self.root)
        self.addCleanup(self.files.pool.shutdown)
        (self.root / '日本語.txt').write_text('hello', encoding='utf-8')
        (self.root / 'folder').mkdir()

    def test_confined_paths(self):
        for path in ['/../escape', '/folder/../../escape', '/.arke-web-trash/x', 'C:\\Windows', '/folder/C:secret']:
            with self.subTest(path=path), self.assertRaises(ValueError):
                self.files.path(path)
        for action in ['delete', 'move', 'copy']:
            with self.assertRaises(ValueError):
                self.files.operation(dict(action=action, paths=['/'], destination='/folder'))

    def test_symlinks_and_nested_copy(self):
        (self.root / 'folder' / 'link').symlink_to(self.root.parent, target_is_directory=True)
        with self.assertRaises(ValueError):
            self.files.path('/folder/link')
        with self.assertRaises(ValueError):
            self.files.operation(dict(action='copy', paths=['/folder'], destination='/folder'))
        (self.root / 'target').mkdir()
        with self.assertRaises(ValueError):
            self.files.operation(dict(action='copy', paths=['/folder'], destination='/target'))
        self.assertFalse((self.root / 'target' / 'folder').exists())

    def test_search_hidden_unicode(self):
        (self.root / '.hidden').write_text('hidden')
        (self.root / 'folder' / 'note.md').write_text('note')
        self.assertNotIn('.hidden', [x['name'] for x in self.files.listing('/')['entries']])
        hidden = [x for x in self.files.listing('/', hidden=True)['entries'] if x['name'] == '.hidden'][0]
        self.assertEqual(hidden['path'], '/.hidden')
        self.assertEqual(self.files.listing('/', '*.md', recursive=True)['entries'][0]['path'], '/folder/note.md')
        self.assertEqual(len(self.files.listing('/', '日本語')['entries']), 1)

    def test_copy_move_rename_delete_restore(self):
        self.files.operation(dict(action='copy', paths=['/日本語.txt'], destination='/folder'))
        with self.assertRaises(FileExistsError):
            self.files.operation(dict(action='copy', paths=['/日本語.txt'], destination='/folder'))
        self.files.operation(dict(action='rename', path='/folder/日本語.txt', name='renamed.txt'))
        self.files.operation(dict(action='move', paths=['/folder/renamed.txt'], destination='/'))
        deleted = self.files.operation(dict(action='delete', paths=['/renamed.txt']))
        self.assertFalse((self.root / 'renamed.txt').exists())
        self.files.operation(dict(action='restore', token=deleted['undo']))
        self.assertEqual((self.root / 'renamed.txt').read_text(), 'hello')
        self.assertNotIn('.arke-web-trash', [x['name'] for x in self.files.listing('/', hidden=True)['entries']])

    def test_restore_conflict_keeps_trash(self):
        deleted = self.files.operation(dict(action='delete', paths=['/日本語.txt']))
        (self.root / '日本語.txt').write_text('new')
        with self.assertRaises(FileExistsError):
            self.files.operation(dict(action='restore', token=deleted['undo']))
        self.assertEqual((self.root / '日本語.txt').read_text(), 'new')
        self.assertTrue((self.files.trash / deleted['undo']).exists())


class HttpTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        (self.root / 'file.txt').write_bytes(b'abcdef')
        (self.root / 'active.html').write_text('<script>alert(1)</script>')
        self.server = ThreadingHTTPServer(('127.0.0.1', 0), Handler)
        self.server.files = Files(self.root)
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.server.files.pool.shutdown()
        self.thread.join()
        self.temp.cleanup()

    def request(self, method, path, body=None, headers=None):
        connection = http.client.HTTPConnection('127.0.0.1', self.server.server_port)
        connection.request(method, path, body, headers or {})
        response = connection.getresponse()
        result = response.status, dict(response.getheaders()), response.read()
        connection.close()
        return result

    def test_ui_and_listing(self):
        status, headers, body = self.request('GET', '/')
        self.assertEqual(status, 200)
        self.assertIn(b'Arke Web', body)
        self.assertIn('Content-Security-Policy', headers)
        status, _, body = self.request('GET', '/api/list')
        self.assertEqual(status, 200)
        self.assertEqual(len(json.loads(body)['entries']), 2)

    def test_archive_excludes_trash(self):
        folder = self.root / 'folder'
        folder.mkdir()
        (folder / 'empty').mkdir()
        (folder / 'data.txt').write_text('zip')
        trash = folder / '.arke-web-trash'
        trash.mkdir()
        (trash / 'secret').write_text('deleted')
        status, _, body = self.request('GET', '/api/archive?path=/folder')
        self.assertEqual(status, 200)
        with zipfile.ZipFile(io.BytesIO(body)) as archive:
            self.assertEqual(set(archive.namelist()), {'empty/', 'data.txt'})
            self.assertEqual(archive.read('data.txt'), b'zip')

    def test_range_and_active_preview(self):
        status, headers, body = self.request('GET', '/api/file?path=/file.txt', headers={'Range': 'bytes=1-3'})
        self.assertEqual((status, body), (206, b'bcd'))
        self.assertEqual(headers['Content-Range'], 'bytes 1-3/6')
        status, _, _ = self.request('GET', '/api/file?path=/file.txt', headers={'Range': 'bytes=20-'})
        self.assertEqual(status, 416)
        status, headers, body = self.request('GET', '/api/preview?path=/active.html')
        self.assertEqual(status, 200)
        self.assertIn('application/json', headers['Content-Type'])
        self.assertIn('<script>', json.loads(body)['text'])

    def test_upload_no_overwrite_and_csrf(self):
        url = '/api/upload?path=/uploaded.txt'
        self.assertEqual(self.request('POST', url, b'new')[0], 403)
        headers = {'X-Arke-Request': '1'}
        self.assertEqual(self.request('POST', url, b'new', headers)[0], 201)
        self.assertEqual(self.request('POST', url, b'replace', headers)[0], 400)
        self.assertEqual((self.root / 'uploaded.txt').read_bytes(), b'new')
        self.assertEqual(self.request('POST', url, b'bad', {**headers, 'Sec-Fetch-Site': 'cross-site'})[0], 403)
        self.assertEqual(self.request('POST', '/api/upload?path=/../escape', b'bad', headers)[0], 400)
        self.assertFalse(list(self.root.glob('.arke-upload-*')))


if __name__ == '__main__':
    unittest.main()
