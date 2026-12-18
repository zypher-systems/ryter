#!/usr/bin/env python3
"""Install from signed loopback fixtures; never writes to the user's install dir."""
import base64
import hashlib
import http.server
import io
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import threading
import unittest

ROOT = Path(__file__).resolve().parents[1]
OPENSSL = os.environ.get('RYTER_INSTALL_OPENSSL', 'openssl')


class Installer(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='ryter-install-')
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.downloads = self.root / 'downloads'
        self.downloads.mkdir()
        self.install = self.root / 'bin'
        self.install.mkdir()
        self.existing = self.install / 'ryter'
        self.existing.write_text('old installation')
        self.key = self.root / 'fixture-key.pem'
        self.command('genpkey', '-algorithm', 'ED25519', '-out', str(self.key))
        self.public = self.command('pkey', '-in', str(self.key), '-pubout').stdout
        original = (ROOT / 'install.sh').read_text()
        production_key = (ROOT / 'release/ryter-release.pub.pem').read_text()
        self.assertEqual(original.count(production_key), 1, 'installer and updater must pin the same key')
        # The test copy trusts only this temporary key. Production has no runtime
        # public-key override and never receives the fixture private key.
        self.script = self.root / 'install.sh'
        self.script.write_text(original.replace(production_key, self.public))
        cpu = {'arm64':'aarch64', 'aarch64':'aarch64', 'amd64':'x86_64', 'x86_64':'x86_64'}[platform.machine().lower()]
        target = cpu + ('-apple-darwin' if platform.system() == 'Darwin' else '-unknown-linux-musl')
        self.member = f'ryter-{target}/ryter'
        self.asset = self.downloads / f'ryter-{target}.tar.gz'
        self.archive()
        self.sign()

        class Handler(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *_args):
                pass

        directory = str(self.downloads)
        self.server = http.server.ThreadingHTTPServer(('127.0.0.1', 0),
            lambda *args, **kwargs: Handler(*args, directory=directory, **kwargs))
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()
        self.addCleanup(self.close_server)

    def close_server(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=10)

    def command(self, *args):
        return subprocess.run([OPENSSL, *args], check=True, capture_output=True, text=True, timeout=10)

    def archive(self, *, linked=False):
        with tarfile.open(self.asset, 'w:gz') as archive:
            info = tarfile.TarInfo(self.member)
            info.mode = 0o755
            if linked:
                info.type = tarfile.SYMTYPE
                info.linkname = '../../outside'
                archive.addfile(info)
            else:
                data = b'#!/bin/sh\nprintf "ryter 0.11.0\\n"\n'
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))

    def sign(self, *extra):
        sums = self.downloads / 'SHA256SUMS'
        sums.write_text(''.join(hashlib.sha256(a.read_bytes()).hexdigest() + '  ' + a.name + '\n'
                                for a in (self.asset, *extra)))
        signature = self.root / 'sig.bin'
        self.command('pkeyutl', '-sign', '-inkey', str(self.key), '-rawin', '-in', str(sums), '-out', str(signature))
        (self.downloads / 'SHA256SUMS.sig').write_bytes(base64.b64encode(signature.read_bytes()))

    def install_fixture(self, **extra):
        env = {'PATH':os.environ.get('PATH', ''), 'HOME':str(self.root),
               'RYTER_INSTALL_DIR':str(self.install),
               'RYTER_INSTALL_OPENSSL':OPENSSL,
               'RYTER_DOWNLOAD_URL':f'http://127.0.0.1:{self.server.server_port}',
               'TMPDIR':str(self.root), **extra}
        return subprocess.run(['sh', str(self.script)], env=env, capture_output=True, text=True, timeout=20)

    def refused(self):
        result = self.install_fixture()
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertEqual(self.existing.read_text(), 'old installation')
        self.assertEqual(list(self.install.glob('.ryter.*')), [])
        return result

    def test_signed_install_and_staging_symlink_is_preserved(self):
        outside = self.root / 'outside'
        outside.write_text('keep')
        link = self.install / '.ryter.new'
        link.symlink_to(outside)
        result = self.install_fixture()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('installed ryter 0.11.0', result.stdout)
        self.assertEqual(outside.read_text(), 'keep')
        self.assertTrue(link.is_symlink())
        self.assertEqual(subprocess.check_output([str(self.existing), '--version'], text=True), 'ryter 0.11.0\n')

    def test_modified_archive_fails_checksum_before_install(self):
        with self.asset.open('ab') as stream:
            stream.write(b'changed')
        self.assertIn('checksum mismatch', self.refused().stderr)

    def test_modified_checksums_cannot_authorize_modified_archive(self):
        with self.asset.open('ab') as stream:
            stream.write(b'changed')
        (self.downloads / 'SHA256SUMS').write_text(hashlib.sha256(self.asset.read_bytes()).hexdigest() + '  ' + self.asset.name + '\n')
        self.assertIn('signature verification failed', self.refused().stderr)

    def test_bad_or_missing_signature_preserves_existing_install(self):
        signature = self.downloads / 'SHA256SUMS.sig'
        signature.write_bytes(base64.b64encode(b'0' * 64))
        self.assertIn('signature verification failed', self.refused().stderr)
        signature.unlink()
        self.assertIn('no signature', self.refused().stderr)

    def test_signed_link_is_not_installed(self):
        self.archive(linked=True)
        self.sign()
        self.refused()



GUI = 'ryter-gui-x86_64-unknown-linux-gnu'
DESKTOP = 'systems.zypher.ryter.desktop'


@unittest.skipUnless(platform.system() == 'Linux' and platform.machine() in ('x86_64', 'amd64'),
                     'the window is built for Linux on x86_64 only')
class Window(Installer):
    """The window (ryter-gui) installed beside ryter, from its own archive."""

    def setUp(self):
        super().setUp()
        self.gui = self.downloads / f'{GUI}.tar.gz'
        self.gui_archive()
        self.sign(self.gui)
        self.share = self.root / '.local/share'

    def gui_archive(self, version='0.11.0'):
        entry = (ROOT / 'crates/ryter-gui/desktop' / DESKTOP).read_bytes()
        files = {
            'ryter-gui': (f'#!/bin/sh\nprintf "ryter-gui {version}\\n"\n'.encode(), 0o755),
            DESKTOP: (entry, 0o644),
            'systems.zypher.ryter.png': (b'png', 0o644),
        }
        with tarfile.open(self.gui, 'w:gz') as archive:
            for name, (data, mode) in files.items():
                info = tarfile.TarInfo(f'{GUI}/{name}')
                info.mode = mode
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))

    def test_both_programs_and_the_menu_entry_are_installed(self):
        result = self.install_fixture()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('installed ryter-gui 0.11.0', result.stdout)
        self.assertEqual(subprocess.check_output([str(self.install / 'ryter-gui'), '--version'], text=True),
                         'ryter-gui 0.11.0\n')
        entry = (self.share / 'applications' / DESKTOP).read_text()
        self.assertIn(f'Exec="{self.install}/ryter-gui" %f\n', entry)
        self.assertIn('Icon=systems.zypher.ryter\n', entry)
        self.assertTrue((self.share / 'icons/hicolor/256x256/apps/systems.zypher.ryter.png').is_file())
        self.assertEqual(sorted(p.name for p in self.install.iterdir()), ['ryter', 'ryter-gui'])

    def install_fixture(self, **extra):
        # A desktop session, unless a test takes it away.
        return super().install_fixture(**{'WAYLAND_DISPLAY': 'wayland-0', **extra})

    def test_the_generated_entry_is_valid(self):
        validate = shutil.which('desktop-file-validate')
        if validate is None:
            self.skipTest('desktop-file-validate is not installed')
        self.assertEqual(self.install_fixture().returncode, 0)
        result = subprocess.run([validate, str(self.share / 'applications' / DESKTOP)],
                                capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_no_desktop_means_the_tui_alone(self):
        result = self.install_fixture(WAYLAND_DISPLAY='')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('no desktop session here', result.stdout)
        self.assertFalse((self.install / 'ryter-gui').exists())
        # Asked for, it comes anyway.
        result = self.install_fixture(WAYLAND_DISPLAY='', RYTER_GUI='1')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((self.install / 'ryter-gui').exists())
        # And a window already there is updated without a desktop.
        self.gui_archive('0.12.0')
        self.sign(self.gui)
        result = self.install_fixture(WAYLAND_DISPLAY='')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('installed ryter-gui 0.12.0', result.stdout)

    def test_an_odd_install_folder_gets_no_menu_entry(self):
        odd = self.root / 'a$b'
        result = self.install_fixture(RYTER_INSTALL_DIR=str(odd))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue((odd / 'ryter-gui').exists())
        self.assertIn('no menu entry', result.stderr)
        self.assertNotIn('applications menu', result.stdout)
        self.assertFalse((self.share / 'applications' / DESKTOP).exists())

    def test_tui_only_when_asked(self):
        result = self.install_fixture(RYTER_GUI='0')
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse((self.install / 'ryter-gui').exists())
        self.assertFalse((self.share / 'applications' / DESKTOP).exists())

    def test_the_choice_is_remembered_for_updates(self):
        settings = self.root / '.ryter/settings.toml'
        # No settings yet: the file holds just the key.
        self.assertEqual(self.install_fixture(RYTER_GUI='0').returncode, 0)
        self.assertEqual(settings.read_text(), 'update_window = "never"\n')
        # Turned down, auto doesn't add it either.
        result = self.install_fixture()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('the window is turned down', result.stdout)
        self.assertFalse((self.install / 'ryter-gui').exists())
        # A saved file: the key replaced where it is, the rest kept.
        settings.write_text('schema = 1\nupdate_window = "never"\nupdate = "notify"\n\n[ui]\ntheme = "dark"\n')
        self.assertEqual(self.install_fixture(RYTER_GUI='1').returncode, 0)
        self.assertEqual(settings.read_text(),
                         'schema = 1\nupdate_window = "auto"\nupdate = "notify"\n\n[ui]\ntheme = "dark"\n')
        self.assertTrue((self.install / 'ryter-gui').exists())
        # No key yet: it goes before the first table, never after it.
        settings.write_text('schema = 1\n\n[ui]\nupdate_window = "x"\n')
        self.assertEqual(self.install_fixture(RYTER_GUI='0').returncode, 0)
        self.assertEqual(settings.read_text(),
                         'schema = 1\n\nupdate_window = "never"\n[ui]\nupdate_window = "x"\n')
        self.assertEqual(list(settings.parent.glob('.settings.*')), [])
        # A linked settings file stays a link, and what it points at changes.
        kept = self.root / 'dotfiles-settings.toml'
        kept.write_text('schema = 1\n')
        settings.unlink()
        settings.symlink_to(kept)
        self.assertEqual(self.install_fixture(RYTER_GUI='1').returncode, 0)
        self.assertTrue(settings.is_symlink())
        self.assertEqual(kept.read_text(), 'schema = 1\nupdate_window = "auto"\n')
        self.assertEqual(list(settings.parent.glob('.settings.*')), [])
        # Where RYTER_HOME says.
        home = self.root / 'elsewhere'
        self.assertEqual(self.install_fixture(RYTER_GUI='0', RYTER_HOME=str(home)).returncode, 0)
        self.assertEqual((home / 'settings.toml').read_text(), 'update_window = "never"\n')

    def test_a_release_without_the_window(self):
        self.gui.unlink()
        self.sign()
        result = self.install_fixture()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn('installing the TUI alone', result.stdout)
        self.assertFalse((self.install / 'ryter-gui').exists())
        # Asked for, it's refused, and ryter stays as it was.
        self.existing.write_text('old installation')
        self.assertIn('has no window', self.refused_with(RYTER_GUI='1').stderr)

    def test_a_modified_window_archive_installs_nothing(self):
        with self.gui.open('ab') as stream:
            stream.write(b'changed')
        self.assertIn(f'checksum mismatch for {GUI}.tar.gz', self.refused_with().stderr)
        self.assertFalse((self.install / 'ryter-gui').exists())

    def test_a_bad_setting_is_refused(self):
        self.assertIn('RYTER_GUI is auto, 1 or 0', self.refused_with(RYTER_GUI='yes').stderr)

    def refused_with(self, **extra):
        result = self.install_fixture(**extra)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertEqual(self.existing.read_text(), 'old installation')
        self.assertEqual(list(self.install.glob('.ryter.*')), [])
        return result


if __name__ == '__main__':
    if shutil.which(OPENSSL) is None:
        raise SystemExit('Tests require OpenSSL 3+; set RYTER_INSTALL_OPENSSL to its executable.')
    unittest.main(verbosity=2)
