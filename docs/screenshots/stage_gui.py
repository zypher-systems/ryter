#!/usr/bin/env python3
"""Stage the README's screenshots of the window: python3 docs/screenshots/stage_gui.py

The same project and scripted session as stage.py, in the real `ryter-gui`
(a debug build: only that has the RYTER_GUI_DRIVE hook that presses the
page's buttons). It runs inside a virtual KWin of its own at 1440x900, so
nothing opens on your desktop, and `spectacle` takes each shot of that
virtual screen. Nothing is sent anywhere; no key is used.

    cargo build -p ryter-cli -p ryter-gui && python3 docs/screenshots/stage_gui.py

Retake them whenever the window changes.
"""
import argparse
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
sys.dont_write_bytecode = True  # importing stage.py leaves no __pycache__ in docs/
sys.path.insert(0, str(HERE))
from stage import FIRST, SECOND, stage  # noqa: E402

W, H = 1440, 900

# Run by the window 2.5 s after its page loads. Step i runs at 0.5 + i * GAP s.
GAP = 12.0
DRIVE = """(function () {
  const $ = (id) => document.getElementById(id);
  const say = (t) => { const i = $("input"); i.value = t; i.dispatchEvent(new Event("input", { bubbles: true })); $("send-btn").click(); };
  const theme = (t) => { try { localStorage.setItem("ryter-theme", t); } catch (_) {} applyTheme(t); };
  const steps = [
    () => { theme("dark"); say(%(first)r); },
    () => { theme("light"); setMode("plan", false); say(%(second)r); },
  ];
  steps.forEach((f, i) => setTimeout(() => { try { f(); } catch (e) { toast("STEP " + (i + 1) + " FAILED: " + e); } }, 500 + i * %(gap)d));
})();
""" % {'first': FIRST, 'second': SECOND, 'gap': int(GAP * 1000)}

# (name, seconds after the first message is sent)
SHOTS = [('window', 8.0), ('window-plan', GAP + 6.0)]


def shot(out, name):
    p = out / f'{name}.png'
    p.unlink(missing_ok=True)
    subprocess.run(['spectacle', '-b', '-n', '-f', '-o', str(p)], timeout=30, check=False)
    if not p.exists():
        sys.exit(f'spectacle took no {p.name}')
    w, h = struct.unpack('>II', p.read_bytes()[16:24])
    if (w, h) != (W, H):
        p.unlink()
        sys.exit(f'{p.name} was {w}x{h}, not the virtual screen: discarded')
    print(p)


def inside(args):
    """Run in the virtual KWin: the window, the drive, the shots."""
    out = Path(args.out)
    work = Path(tempfile.mkdtemp(prefix='ryter-gui-shots-'))
    provider, fx = stage(work, args.binary)
    drive = work / 'drive.js'
    drive.write_text(DRIVE)
    gui = None
    try:
        env = dict(fx.env)
        for k in ('WAYLAND_DISPLAY', 'DISPLAY', 'XDG_RUNTIME_DIR', 'DBUS_SESSION_BUS_ADDRESS'):
            if os.environ.get(k):
                env[k] = os.environ[k]
        env['XDG_SESSION_TYPE'] = 'wayland'
        env['RYTER_GUI_DRIVE'] = str(drive)
        log = open(work / 'gui.log', 'w')
        gui = subprocess.Popen([args.gui, str(fx.project)], cwd=fx.project, env=env,
                               stdout=log, stderr=subprocess.STDOUT)
        # The first message's request starts the clock.
        deadline = time.time() + 60
        while not provider.requests and time.time() < deadline:
            if gui.poll() is not None:
                sys.exit('the window closed: ' + (work / 'gui.log').read_text()[-2000:])
            time.sleep(0.05)
        if not provider.requests:
            sys.exit('the window never sent the first message: ' + (work / 'gui.log').read_text()[-2000:])
        t0 = time.time()
        for name, at in SHOTS:
            time.sleep(max(0.0, t0 + at - time.time()))
            shot(out, name)
        print('models asked:', ' '.join(r.get('model', '?') for r in provider.requests))
        if provider.errors:
            sys.exit(f'the provider saw errors: {provider.errors}')
    finally:
        if gui:
            gui.terminate()
            try:
                gui.wait(timeout=10)
            except subprocess.TimeoutExpired:
                gui.kill()
        provider.__exit__(None, None, None)
        shutil.rmtree(work, ignore_errors=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--binary', default=str(ROOT / 'target' / 'debug' / 'ryter'))
    ap.add_argument('--gui', default=str(ROOT / 'target' / 'debug' / 'ryter-gui'))
    ap.add_argument('--out', default=str(HERE), help='where the PNGs go (default: beside this script)')
    ap.add_argument('--inside', action='store_true', help=argparse.SUPPRESS)
    args = ap.parse_args()
    args.out = str(Path(args.out).resolve())
    Path(args.out).mkdir(parents=True, exist_ok=True)
    if args.inside:
        return inside(args)
    for tool in ('dbus-run-session', 'kwin_wayland', 'spectacle'):
        if not shutil.which(tool):
            sys.exit(f'{tool} is needed')
    me = ' '.join(f"'{a}'" for a in [sys.executable, str(Path(__file__).resolve()), '--inside',
                                       '--binary', args.binary, '--gui', args.gui, '--out', args.out])
    # The virtual compositor runs the inner script and ends with it.
    r = subprocess.run(['dbus-run-session', '--', 'kwin_wayland', '--virtual', '--width', str(W),
                        '--height', str(H), '--exit-with-session', me], timeout=240)
    sys.exit(r.returncode)


if __name__ == '__main__':
    main()
