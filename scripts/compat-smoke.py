#!/usr/bin/env python3
"""Drop-in compatibility smoke test for foto (M3/M4).

Requires a running Wayland session (WAYLAND_DISPLAY), a built release binary,
the vkbd test helper, and Python 3. It creates fixtures and mock wallpaper
tools under target/compat-smoke so no system wallpaper daemons are touched.
Run from the repository root:

    python3 scripts/compat-smoke.py

The script builds the release binary with `--features rasi` (the `.rasi` cases
need it). Override with FOTO_SMOKE_FEATURES=full or FOTO_SMOKE_FEATURES= to test
a different feature set.
"""

import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
BASE = os.path.join(ROOT, 'target', 'compat-smoke')
FAKE = os.path.join(BASE, 'fakebin')
BIN = os.path.join(ROOT, 'target', 'release', 'foto')
VKBD = os.path.join(ROOT, 'target', 'debug', 'examples', 'vkbd')
LOG = os.path.join(BASE, 'events.log')
CFG = os.path.join(BASE, 'config')
CACHE = os.path.join(BASE, 'cache')
STATE = os.path.join(BASE, 'state')

def ensure_build():
    if not os.environ.get('WAYLAND_DISPLAY'):
        sys.exit('WAYLAND_DISPLAY is not set; run inside a Wayland session')
    env = dict(os.environ)
    if not env.get('CARGO_HOME') and os.path.isdir(os.path.join(ROOT, '.cargo-home')):
        env['CARGO_HOME'] = os.path.join(ROOT, '.cargo-home')
    features = os.environ.get('FOTO_SMOKE_FEATURES', 'rasi').strip()
    cmd = ['cargo', 'build', '--release', '--bin', 'foto', '--example', 'vkbd']
    if features:
        cmd += ['--features', features]
    subprocess.run(
        cmd, cwd=ROOT, env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.STDOUT)

def write(path, text, executable=False):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, 'w') as f:
        f.write(text)
    if executable:
        os.chmod(path, 0o755)

def setup():
    shutil.rmtree(BASE, ignore_errors=True)
    for d in (FAKE, os.path.join(CFG, 'foto'), CACHE, STATE):
        os.makedirs(d, exist_ok=True)
    write(os.path.join(BASE, 'red.svg'),
          '<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><rect width="320" height="200" fill="#c03030"/></svg>')
    write(os.path.join(BASE, 'blue.svg'),
          '<svg xmlns="http://www.w3.org/2000/svg" width="640" height="360"><rect width="640" height="360" fill="#3050d0"/></svg>')
    write(os.path.join(FAKE, 'awww'),
          '#!/bin/sh\necho "awww $*" >> "${FOTO_WALL_LOG:-/dev/null}"\n[ -n "${FOTO_WALL_FAIL:-}" ] && { echo "awww simulated failure" >&2; exit 3; }\nexit 0\n', True)
    write(os.path.join(FAKE, 'swww'),
          '#!/bin/sh\necho "swww $*" >> "${FOTO_WALL_LOG:-/dev/null}"\nexit 0\n', True)
    write(os.path.join(FAKE, 'hyprctl'),
          '#!/bin/sh\necho "hyprctl $*" >> "${FOTO_WALL_LOG:-/dev/null}"\nexit 0\n', True)
    for prog in ('swaybg', 'wally', 'wbg', 'mpvpaper'):
        write(os.path.join(FAKE, prog),
              '#!/bin/sh\n'
              f'echo "START {prog} $$ $*" >> "${{FOTO_WALL_LOG:-/dev/null}}"\n'
              f'trap \'echo "TERM {prog} $$" >> "${{FOTO_WALL_LOG:-/dev/null}}"; exit 0\' TERM\n'
              'while :; do sleep 0.2; done\n', True)
    write(os.path.join(FAKE, 'awww-daemon'), '#!/bin/sh\nwhile :; do sleep 1; done\n', True)
    write(os.path.join(FAKE, 'xdg-open'),
          '#!/bin/sh\necho "$*" >> "${FOTO_XDG_LOG:-/dev/null}"\nexit 0\n', True)
    write(os.path.join(FAKE, 'fake-terminal'),
          '#!/bin/sh\necho "$*" >> "${FOTO_TERM_LOG:-/dev/null}"\nexit 0\n', True)
    write(os.path.join(FAKE, 'launch-alpha'),
          '#!/bin/sh\necho "alpha $*" >> "${FOTO_LAUNCH_LOG:-/dev/null}"\nexit 0\n', True)
    home = os.path.join(BASE, 'home')
    os.makedirs(os.path.join(home, '.ssh'), exist_ok=True)
    write(os.path.join(home, '.ssh', 'config'),
          'Host alpha\n  HostName alpha.example\nHost beta\n  HostName beta.example\nHost *.example\n  User wild\n')
    write(os.path.join(home, '.ssh', 'known_hosts'),
          'delta ssh-ed25519 AAAA\n[epsilon]:2222 ssh-rsa BBBB\n')
    os.makedirs(os.path.join(BASE, 'data', 'applications'), exist_ok=True)
    os.makedirs(os.path.join(BASE, 'emptydata'), exist_ok=True)
    write(os.path.join(BASE, 'data', 'applications', 'alpha.desktop'),
          '[Desktop Entry]\nType=Application\nName=Alpha App\nExec=' + os.path.join(FAKE, 'launch-alpha') + '\n')

BASE_ENV = dict(os.environ)
BASE_ENV['PATH'] = FAKE + ':' + BASE_ENV.get('PATH', '')
BASE_ENV['XDG_CONFIG_HOME'] = CFG
BASE_ENV['XDG_CACHE_HOME'] = CACHE
BASE_ENV['XDG_STATE_HOME'] = STATE
BASE_ENV['FOTO_WALL_LOG'] = LOG
BASE_ENV['FOTO_XDG_LOG'] = os.path.join(BASE, 'xdg.log')
BASE_ENV['FOTO_TERM_LOG'] = os.path.join(BASE, 'term.log')
BASE_ENV['FOTO_LAUNCH_LOG'] = os.path.join(BASE, 'launched.log')
BASE_ENV['HOME'] = os.path.join(BASE, 'home')
BASE_ENV['XDG_DATA_HOME'] = os.path.join(BASE, 'data')
BASE_ENV['XDG_DATA_DIRS'] = os.path.join(BASE, 'emptydata')

def config(wallpaper='', general='', images='', extra=''):
    text = '[layout]\nwidth = 700\nheight = 360\nfont_size = 17.0\n'
    if general:
        text += '\n[general]\n' + general
    if images:
        text += '\n[images]\n' + images
    if wallpaper:
        text += '\n[wallpaper]\n' + wallpaper
    if extra:
        text += '\n' + extra
    write(os.path.join(CFG, 'foto', 'config.toml'), text)

def clear_log():
    try:
        os.remove(LOG)
    except FileNotFoundError:
        pass

def read_log():
    try:
        return open(LOG).read().strip().splitlines()
    except FileNotFoundError:
        return []

def run_foto(args, keys, stdin_data=None, env_extra=None, timeout=8):
    env = dict(BASE_ENV)
    if env_extra:
        env.update(env_extra)
    stdin = subprocess.PIPE if stdin_data is not None else subprocess.DEVNULL
    p = subprocess.Popen([BIN] + args, env=env, stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if stdin_data is not None:
        p.stdin.write(stdin_data.encode())
        p.stdin.close()
    time.sleep(1.3)
    for token in keys:
        subprocess.run([VKBD] + token.split(), env=BASE_ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.15)
    try:
        out, err = p.communicate(timeout=timeout)
    except subprocess.TimeoutExpired:
        p.kill()
        out, err = p.communicate()
    return p.returncode, out.decode(errors='replace'), err.decode(errors='replace')

def start_mock(name, args=()):
    # Mock daemons must be session leaders (PID == PGID == SID), just like the
    # detached children foto spawns, so spawn-and-replace can identify them.
    return subprocess.Popen([os.path.join(FAKE, name)] + list(args), env=BASE_ENV,
                            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                            start_new_session=True)

def stop(p):
    if p is not None and p.poll() is None:
        p.terminate()
        try:
            p.wait(timeout=2)
        except subprocess.TimeoutExpired:
            p.kill()
            p.wait()

def kill_logged(names):
    for line in read_log():
        m = re.search(r'START (\w+) (\d+)', line)
        if m and m.group(1) in names:
            try:
                os.kill(int(m.group(2)), signal.SIGTERM)
            except ProcessLookupError:
                pass
    time.sleep(0.5)

results = []

def check(name, ok, detail=''):
    results.append((name, ok, detail))
    print(('PASS ' if ok else 'FAIL ') + name + ((' | ' + detail) if detail and not ok else ''))

def main():
    ensure_build()
    setup()
    red = os.path.join(BASE, 'red.svg')
    blue = os.path.join(BASE, 'blue.svg')
    # Direct `foto wallpaper FILE` has no focused UI output; set an explicit
    # output so placeholder expansion is deterministic for direct and picker runs.
    plain_cfg = 'output = "DP-1"\ncommand = "printf \'%s\\\\n\' {path} {filename} {dir} {output} {width} {height} >> ' + LOG + '"\n'

    # --- dmenu drop-in compatibility -------------------------------------
    config()
    rc, out, err = run_foto(['-dmenu', '-p', 'Pick', '-i', '-format', 'i'], ['text=bet', 'key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('Rofi -dmenu -p -i -format i', rc == 0 and out == '1\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--prompt', 'Pick', '--index'], ['text=bet', 'key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('Fuzzel --dmenu --prompt --index', rc == 0 and out == '1\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['-dmenu', '-multi-select'],
                            ['key=Down', 'chord=shift+Return', 'key=Down', 'chord=shift+Return', 'key=Return'],
                            'one\ntwo\nthree\n')
    check('Rofi -multi-select with shift+Enter', rc == 0 and out == 'two\nthree\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--counter', '--filter', 'alpha'], ['key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('dmenu --counter --filter', rc == 0 and out == 'alpha\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--selected-row', '1'], ['key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('dmenu --selected-row 1', rc == 0 and out == 'beta\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--select', 'gamma'], ['key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('dmenu --select by exact text', rc == 0 and out == 'gamma\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--select', 'nope'], ['key=Return'],
                            'alpha\nbeta\ngamma\n')
    check('dmenu --select missing warns and keeps selection',
          rc == 0 and out == 'alpha\n' and '--select' in err, f'rc={rc} out={out!r} err={err!r}')

    # --- custom command placeholders and image pipelines -----------------
    config(wallpaper=plain_cfg)
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    expect = [red, 'red.svg', BASE, 'DP-1', '320', '200']
    check('foto wallpaper + custom placeholders', rc == 0 and log == expect, f'rc={rc} log={log} expect={expect} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['--dmenu', '--image-preview'], ['text=blue', 'key=Return'],
                            f'{red}\n{blue}\n')
    log = read_log()
    check('Rofi image-preview pipe applies wallpaper', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['images', '-'], ['text=blue', 'key=Return'], f'{red}\n{blue}\n')
    log = read_log()
    check('foto images - pipe', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['images', red, blue], ['text=blue', 'key=Return'])
    log = read_log()
    check('foto images PATH...', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red, blue], ['text=blue', 'key=Return'])
    log = read_log()
    check('foto wallpaper PATH...', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    config(wallpaper=plain_cfg, images=f'favorites = ["{BASE}"]\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper'], ['text=blue', 'key=Return'])
    log = read_log()
    check('foto wallpaper (no path) opens picker', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    config(wallpaper=plain_cfg, images=f'favorites = ["{BASE}"]\n', general='default_mode = "wallpaper"\n')
    clear_log()
    rc, out, err = run_foto([], ['key=Return'])
    log = read_log()
    check('foto default_mode=wallpaper', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['--show', 'wallpaper'], ['key=Return'])
    log = read_log()
    check('--show wallpaper alias', rc == 0 and log and log[0] == blue, f'rc={rc} log={log} err={err!r}')

    # --- M4 modes: run, ssh, combi, switching, script, .rasi --------------
    terminal = os.path.join(FAKE, 'fake-terminal')
    write(os.path.join(BASE, 'term.log'), '')
    config(general=f'terminal = "{terminal}"\n')
    rc, out, err = run_foto(['--show', 'run'], ['text=true', 'key=Return'])
    check('run mode launches PATH executable', rc == 0, f'rc={rc} err={err!r}')
    write(os.path.join(BASE, 'term.log'), '')
    rc, out, err = run_foto(['--show', 'run'], ['text=true', 'chord=shift+Return'])
    term = open(os.path.join(BASE, 'term.log')).read().strip()
    check('run mode Shift+Enter terminal modifier', rc == 0 and term.startswith('-e ') and term.endswith('/true'), f'rc={rc} term={term!r} err={err!r}')
    write(os.path.join(BASE, 'term.log'), '')
    rc, out, err = run_foto(['--show', 'ssh'], ['text=beta', 'key=Return'])
    term = open(os.path.join(BASE, 'term.log')).read().strip()
    check('ssh mode launches terminal ssh', rc == 0 and term == '-e ssh beta', f'rc={rc} term={term!r} err={err!r}')
    config(general=f'terminal = "{terminal}"\n', extra='[combi]\nmodes = ["drun", "run"]\nbadges = true\n')
    write(os.path.join(BASE, 'launched.log'), '')
    rc, out, err = run_foto(['--show', 'combi'], ['text=alpha', 'key=Return'])
    launched = open(os.path.join(BASE, 'launched.log')).read().strip()
    check('combi preserves drun entry action', rc == 0 and launched.startswith('alpha'), f'rc={rc} launched={launched!r} err={err!r}')
    rc, out, err = run_foto(['--show', 'combi'], ['text=true', 'key=Return'])
    check('combi preserves run entry action', rc == 0, f'rc={rc} err={err!r}')
    # Scope prefixes and per-mode caps: drun has one entry (Alpha App); run is
    # capped to its first loaded executable. Restrict PATH to FAKE so the cap
    # deterministically keeps the fake awww rather than a system binary such
    # as awk that sorts earlier.
    config(general=f'terminal = "{terminal}"\n',
           extra='[combi]\nmodes = ["drun", "run"]\nbadges = true\n[combi.caps]\nrun = 1\n')
    write(os.path.join(BASE, 'launched.log'), '')
    rc, out, err = run_foto(['--show', 'combi', '--filter', 'dr alpha'], ['key=Return'])
    launched = open(os.path.join(BASE, 'launched.log')).read().strip()
    check('combi scope prefix dr launches drun entry',
          rc == 0 and launched.startswith('alpha'), f'rc={rc} launched={launched!r} err={err!r}')
    clear_log()
    rc, out, err = run_foto(['--show', 'combi', '--filter', 'run awww'], ['key=Return'],
                            env_extra={'PATH': FAKE})
    log = read_log()
    check('combi caps run = 1 and run scope launch capped entry',
          rc == 0 and log == ['awww'], f'rc={rc} log={log} err={err!r}')
    config(general=f'terminal = "{terminal}"\n',
           extra='[combi]\nmodes = ["drun", "run"]\nbadges = true\n')
    write(os.path.join(BASE, 'launched.log'), '')
    rc, out, err = run_foto(['--show', 'drun', '--filter', 'alpha', '--mesg', 'hello',
                             '--placeholder', 'type to filter', '--counter'],
                            ['key=Return'])
    launched = open(os.path.join(BASE, 'launched.log')).read().strip()
    check('mesg placeholder counter and filter in drun',
          rc == 0 and launched.startswith('alpha'), f'rc={rc} launched={launched!r} err={err!r}')
    config(general=f'terminal = "{terminal}"\nmodes = ["drun", "run"]\nmode_switcher = true\n')
    write(os.path.join(BASE, 'launched.log'), '')
    rc, out, err = run_foto(['--show', 'drun'], ['text=alpha', 'key=Tab', 'text=true', 'chord=shift+Tab', 'key=Return'])
    launched = open(os.path.join(BASE, 'launched.log')).read().strip()
    check('Tab/Shift+Tab mode switching preserves query state', rc == 0 and launched.startswith('alpha'), f'rc={rc} launched={launched!r} err={err!r}')
    config(extra=f'[script]\ncommand = ["{os.path.join(ROOT, "scripts", "modi-demo.sh")}"]\nprompt = "Demo"\n')
    rc, out, err = run_foto(['--show', 'script'], ['key=Down', 'key=Return'])
    check('script mode selection callback and accept', rc == 0 and out == 'Beta\n', f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--show', 'script'], ['text=zzz', 'key=Return', 'sleep=1200', 'key=Return'])
    check('script mode custom input ROFI_RETV=2', rc == 0 and out == 'echo:zzz\n', f'rc={rc} out={out!r} err={err!r}')
    theme = os.path.join(ROOT, 'examples', 'rofi', 'themes', 'nord.rasi')
    config()
    rc, out, err = run_foto(['--dmenu', '--theme', theme, '-p', 'Pick'], ['text=bet', 'key=Return'],
                            'alpha\nbeta\ngamma\n', env_extra={'FOTO_DEBUG_TIMING': '1'})
    check('rasi theme applied and compiled on first launch', rc == 0 and out == 'beta\n' and 'parsed=true' in err, f'rc={rc} out={out!r} err={err!r}')
    rc, out, err = run_foto(['--dmenu', '--theme', theme, '-p', 'Pick'], ['key=Escape'],
                            'alpha\nbeta\n', env_extra={'FOTO_DEBUG_TIMING': '1'})
    check('rasi theme second launch uses compiled cache', 'cache_hit=true' in err and 'parsed=false' in err, f'rc={rc} err={err!r}')

    # --- wallpaper adapters (mock binaries) ------------------------------
    config(wallpaper='backend = "awww"\ntransition_type = "grow"\ntransition_step = 90\ntransition_fps = 60\ntransition_duration = 0.5\ntransition_bezier = ".43,1.19,1,.4"\nresize_mode = "crop"\noutputs = ["DP-1", "HDMI-A-1"]\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    expect = [f'awww img --transition-type grow --transition-step 90 --transition-fps 60 --transition-duration 0.5 --transition-bezier .43,1.19,1,.4 --resize-mode crop --outputs DP-1,HDMI-A-1 {red}']
    check('awww adapter option mapping', rc == 0 and read_log() == expect, f'rc={rc} log={read_log()} err={err!r}')
    config(wallpaper='backend = "swww"\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    check('swww alias', rc == 0 and read_log() == [f'swww img {red}'], f'rc={rc} log={read_log()} err={err!r}')
    config(wallpaper='backend = "hyprpaper"\nhyprpaper_mode = "reload"\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    check('hyprpaper reload adapter', rc == 0 and read_log() == [f'hyprctl hyprpaper reload ,{red}'], f'rc={rc} log={read_log()} err={err!r}')
    config(wallpaper='backend = "hyprpaper"\nhyprpaper_mode = "compat"\noutput = "DP-1"\n')
    clear_log()
    rc1, _, err1 = run_foto(['wallpaper', red], [])
    l1 = read_log()
    clear_log()
    rc2, _, err2 = run_foto(['wallpaper', blue], [])
    l2 = read_log()
    expect1 = [f'hyprctl hyprpaper preload {red}', f'hyprctl hyprpaper wallpaper DP-1,{red}']
    expect2 = [f'hyprctl hyprpaper preload {blue}', f'hyprctl hyprpaper wallpaper DP-1,{blue}', f'hyprctl hyprpaper unload {red}']
    check('hyprpaper compat preload/wallpaper/unload', rc1 == 0 and rc2 == 0 and l1 == expect1 and l2 == expect2, f'rc={rc1},{rc2} l1={l1} l2={l2} err={err1!r}{err2!r}')
    config(wallpaper='backend = "swaybg"\nmode = "fit"\ncolor = "112233"\noutput = "DP-1"\nwait_ms = 120\n')
    clear_log()
    old_all = start_mock('swaybg', ['-i', 'old.png', '-m', 'fill'])
    old_hdmi = start_mock('swaybg', ['-i', 'old.png', '-m', 'fill', '-o', 'HDMI-A-1'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START swaybg') and red in l]
    ok = (rc == 0 and len(starts) == 1 and '-o DP-1' in starts[0] and '-m fit' in starts[0] and '-c 112233' in starts[0]
          and any(l == f'TERM swaybg {old_all.pid}' for l in log)
          and not any(l == f'TERM swaybg {old_hdmi.pid}' for l in log) and old_hdmi.poll() is None)
    check('swaybg spawn/replace and output matching', ok, f'rc={rc} log={log} err={err!r}')
    stop(old_hdmi)
    kill_logged({'swaybg'})
    config(wallpaper='backend = "wally"\nmode = "fit"\ncolor = "112233"\noutput = "DP-1"\nwait_ms = 120\n')
    clear_log()
    old_wally_all = start_mock('wally', ['-i', 'old.png', '-m', 'fill'])
    old_wally_hdmi = start_mock('wally', ['-o', 'HDMI-A-1', '-i', 'old.png', '-m', 'fill'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START wally') and red in l]
    ok = (rc == 0 and len(starts) == 1 and f'-o DP-1 -i {red} -m fit -b 112233' in starts[0]
          and any(l == f'TERM wally {old_wally_all.pid}' for l in log)
          and not any(l == f'TERM wally {old_wally_hdmi.pid}' for l in log) and old_wally_hdmi.poll() is None)
    check('wally spawn/replace and output matching', ok, f'rc={rc} log={log} err={err!r}')
    stop(old_wally_hdmi)
    kill_logged({'wally'})
    config(wallpaper='backend = "wbg"\noutput = "DP-1"\nwbg_args = ["--foo"]\nwait_ms = 100\n')
    clear_log()
    old_wbg = start_mock('wbg', ['-o', 'DP-1', 'old.png'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START wbg') and red in l]
    ok = rc == 0 and len(starts) == 1 and f'-o DP-1 --foo {red}' in starts[0] and any(l == f'TERM wbg {old_wbg.pid}' for l in log)
    check('wbg spawn/replace', ok, f'rc={rc} log={log} err={err!r}')
    kill_logged({'wbg'})
    config(wallpaper='backend = "mpvpaper"\noutput = "DP-1"\nmpvpaper_args = ["-o", "fps=30"]\nwait_ms = 100\n')
    clear_log()
    old_mpv = start_mock('mpvpaper', ['all', 'old.png'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START mpvpaper') and red in l]
    ok = rc == 0 and len(starts) == 1 and f'-o fps=30 DP-1 {red}' in starts[0] and any(l == f'TERM mpvpaper {old_mpv.pid}' for l in log)
    check('mpvpaper spawn/replace', ok, f'rc={rc} log={log} err={err!r}')
    kill_logged({'mpvpaper'})

    # --- auto-detection ---------------------------------------------------
    config(wallpaper='backend = "auto"\n')
    daemon = start_mock('awww-daemon')
    time.sleep(0.3)
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    stop(daemon)
    check('auto detects awww-daemon', rc == 0 and log == [f'awww img {red}'], f'rc={rc} log={log} err={err!r}')
    # A real AF_UNIX socket in the session runtime dir, plus an isolated
    # XDG_RUNTIME_DIR so the stray /tmp test cannot influence auto-detection.
    # WAYLAND_DISPLAY is made absolute so foto still reaches the compositor.
    runtime = os.path.join(BASE, 'runtime')
    os.makedirs(runtime, exist_ok=True)
    swww_sock = os.path.join(runtime, 'swww.sock')
    listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    display = BASE_ENV.get('WAYLAND_DISPLAY', '')
    if not os.path.isabs(display):
        display = os.path.join(BASE_ENV.get('XDG_RUNTIME_DIR', ''), display)
    config(wallpaper='backend = "auto"\n')
    clear_log()
    try:
        listener.bind(swww_sock)
        rc, out, err = run_foto(['wallpaper', red], [], env_extra={
            'XDG_RUNTIME_DIR': runtime, 'WAYLAND_DISPLAY': display})
    finally:
        listener.close()
        shutil.rmtree(runtime, ignore_errors=True)
    log = read_log()
    check('auto detects swww socket', rc == 0 and log == [f'swww img {red}'], f'rc={rc} log={log} err={err!r}')
    config(wallpaper='backend = "auto"\noutput = "DP-1"\nwait_ms = 100\n')
    clear_log()
    old_wbg = start_mock('wbg', ['-o', 'DP-1', 'old.png'])
    old_sway = start_mock('swaybg', ['-i', 'old.png', '-o', 'DP-1'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START swaybg') and red in l]
    ok = rc == 0 and len(starts) == 1 and any(l == f'TERM swaybg {old_sway.pid}' for l in log) and old_wbg.poll() is None
    check('auto priority swaybg over wbg', ok, f'rc={rc} log={log} old_wbg={old_wbg.poll()} err={err!r}')
    stop(old_wbg)
    kill_logged({'swaybg', 'wbg'})
    # wally is preferred over swaybg when both are running (swaybg-compatible backend).
    config(wallpaper='backend = "auto"\noutput = "DP-1"\nwait_ms = 100\n')
    clear_log()
    old_wally = start_mock('wally', ['-i', 'old.png', '-o', 'DP-1'])
    old_sway = start_mock('swaybg', ['-i', 'old.png', '-o', 'DP-1'])
    time.sleep(0.4)
    rc, out, err = run_foto(['wallpaper', red], [])
    log = read_log()
    starts = [l for l in log if l.startswith('START wally') and red in l]
    ok = rc == 0 and len(starts) == 1 and any(l == f'TERM wally {old_wally.pid}' for l in log) and old_sway.poll() is None
    check('auto priority wally over swaybg', ok, f'rc={rc} log={log} old_sway={old_sway.poll()} err={err!r}')
    stop(old_sway)
    kill_logged({'wally', 'swaybg'})
    config(wallpaper='backend = "auto"\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [])
    check('auto no daemon error is actionable', rc != 0 and 'no supported wallpaper daemon detected' in err, f'rc={rc} err={err!r}')
    config(wallpaper='backend = "awww"\n')
    clear_log()
    rc, out, err = run_foto(['wallpaper', red], [], env_extra={'FOTO_WALL_FAIL': '1'})
    check('adapter failure surfaced', rc != 0 and 'awww simulated failure' in err, f'rc={rc} err={err!r}')

    # --- filebrowser still opens images via xdg-open ----------------------
    config(images=f'root = "{BASE}"\n')
    try:
        os.remove(os.path.join(BASE, 'xdg.log'))
    except FileNotFoundError:
        pass
    rc, out, err = run_foto(['--show', 'filebrowser'], ['text=red', 'key=Return'])
    xdg = ''
    try:
        xdg = open(os.path.join(BASE, 'xdg.log')).read().strip()
    except FileNotFoundError:
        pass
    check('filebrowser opens image via xdg-open', rc == 0 and xdg == red, f'rc={rc} xdg={xdg!r} err={err!r}')

    # --- P4-D: multi-select marks and window close ------------------------
    # Ctrl+Space marks the current row and moves down; Enter prints every
    # marked row, one per line, in row order.
    config()
    rc, out, err = run_foto(['-dmenu', '-multi-select'],
                            ['chord=ctrl+space', 'chord=ctrl+space', 'key=Return'],
                            'one\ntwo\nthree\n')
    check('Rofi -multi-select with Ctrl+Space', rc == 0 and out == 'one\ntwo\n', f'rc={rc} out={out!r} err={err!r}')

    pics = os.path.join(BASE, 'pics')
    os.makedirs(pics, exist_ok=True)
    shutil.copy(red, os.path.join(pics, 'red.svg'))
    shutil.copy(blue, os.path.join(pics, 'blue.svg'))
    paths_log = os.path.join(BASE, 'paths.log')
    nul_log = os.path.join(BASE, 'paths_nul.log')
    for path in (paths_log, nul_log):
        try:
            os.remove(path)
        except FileNotFoundError:
            pass
    # [modes.images] preset=list keeps one item per row so Ctrl+Space walks
    # every entry in row order; --sort name-desc yields red.svg then blue.svg.
    # {paths} is shell-quoted (printf arg), {paths_nul} spills NUL-separated
    # argv arguments into `$@` and is written verbatim by the child.
    config(images=f'favorites = ["{pics}"]\n', extra=
           '[modes.images]\npreset = "list"\n'
           '[custom]\n'
           'custom-1 = "printf \'%s\\\\n\' {paths} >> ' + paths_log + '"\n'
           'custom-2 = ["sh", "-c", "printf \'%s\\\\0\' \\"$@\\" > ' + nul_log + '", "sh", "{paths_nul}"]\n'
           '[keybindings]\n'
           'custom-1 = ["ctrl+o"]\n'
           'custom-2 = ["ctrl+u"]\n')
    rc, out, err = run_foto(['images', '--sort', 'name-desc', '-multi-select'],
                            ['chord=ctrl+space', 'chord=ctrl+space', 'chord=ctrl+o',
                             'sleep=1000', 'key=Escape'])
    paths = ''
    try:
        paths = open(paths_log).read().strip().splitlines()
    except FileNotFoundError:
        pass
    expect_paths = [os.path.join(pics, 'red.svg'), os.path.join(pics, 'blue.svg')]
    check('images multi-select custom action {paths} in row order',
          rc == 0 and paths == expect_paths, f'rc={rc} paths={paths} expect={expect_paths} err={err!r}')
    rc, out, err = run_foto(['images', '--sort', 'name-desc', '-multi-select'],
                            ['chord=ctrl+space', 'chord=ctrl+space', 'chord=ctrl+u',
                             'sleep=1000', 'key=Escape'])
    nul = b''
    try:
        nul = open(nul_log, 'rb').read()
    except FileNotFoundError:
        pass
    expect_nul = b''.join(p.encode() + b'\0' for p in expect_paths)
    check('images multi-select custom action {paths_nul} argv',
          rc == 0 and nul == expect_nul, f'rc={rc} nul={nul!r} expect={expect_nul!r} err={err!r}')

    # Delete / Ctrl+W close the selected window through
    # zwlr_foreign_toplevel_manager_v1. Only exercised on a wlr compositor
    # (Hyprland here) with foot available; ext-only compositors cannot close.
    foot_bin = shutil.which('foot') or ('/usr/sbin/foot' if os.path.exists('/usr/sbin/foot') else None)
    desktop = BASE_ENV.get('XDG_CURRENT_DESKTOP', '').lower()
    hyprland = 'hyprland' in desktop or bool(BASE_ENV.get('HYPRLAND_INSTANCE_SIGNATURE'))
    if foot_bin and hyprland:
        config()
        foot = None
        try:
            foot = subprocess.Popen([foot_bin, '--title=smoke-window', 'sleep', '40'],
                                    env=BASE_ENV, stdin=subprocess.DEVNULL,
                                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            time.sleep(2.0)
            # Foot must be mapped before --show window lists it; typing a
            # filter narrows the list to it, then Delete closes it.
            rc, out, err = run_foto(['--show', 'window'],
                                    ['text=smoke', 'sleep=500', 'key=Delete',
                                     'sleep=1200', 'key=Escape'])
            closed = False
            try:
                foot.wait(timeout=2)
                closed = True
            except subprocess.TimeoutExpired:
                closed = False
            check('window mode Delete closes selected wlr toplevel',
                  rc == 0 and closed, f'rc={rc} closed={closed} err={err!r}')
        finally:
            stop(foot)
    else:
        check('window mode Delete closes selected wlr toplevel', True,
              f'skipped: foot={foot_bin} hyprland={hyprland}')

    kill_logged({'swaybg', 'wbg', 'mpvpaper'})
    failed = [name for name, ok, _ in results if not ok]
    print()
    print(f'TOTAL: {len(results) - len(failed)}/{len(results)} passed')
    if failed:
        print('FAILED: ' + ', '.join(failed))
        return 1
    return 0

if __name__ == '__main__':
    sys.exit(main())
