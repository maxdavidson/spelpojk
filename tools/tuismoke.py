"""Dev-only TUI smoke test: run the debugger under a sized pty, poke keys."""
import fcntl
import os
import pty
import select
import struct
import sys
import termios
import time

ROM = sys.argv[1] if len(sys.argv) > 1 else 'roms-local/Tetris.gb'
COLS, ROWS = (220, 60) if __import__("os").environ.get("WIDE") else (80, 24)


def set_size(fd):
  fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack('HHHH', ROWS, COLS, 0, 0))


pid, fd = pty.fork()
if pid == 0:
  os.execvp(
    './target/debug/tui', ['./target/debug/tui', ROM],
  )
set_size(fd)
os.environ['TERM'] = 'xterm-256color'

out = b''


def drain(seconds):
  global out
  end = time.time() + seconds
  while time.time() < end:
    r, _, _ = select.select([fd], [], [], 0.1)
    if r:
      try:
        out += os.read(fd, 65536)
      except OSError:
        break


def send(keys):
  os.write(fd, keys.encode())
  drain(0.5)


drain(1.5)  # boot + run a few frames
send('	')  # Tab to ppu view
send('	')  # Tab to apu view
send('	')  # Tab to cart view
send('p')  # pause
send('n')  # step one frame
send('s')  # step one instruction
send('\x1b[24~')  # F12 screenshot
send('p')  # resume
send('v')  # turbo on
drain(1.5)
send('v')  # turbo off
drain(1.0)
send('q')  # quit
drain(1.0)

_, status = os.waitpid(pid, 0)
print('exit:', os.waitstatus_to_exitcode(status))
print('bytes:', len(out))
for needle in [b'framebuffer', b'cpu/ppu', b'RUN', b'HALT', b'PC ', b'LCDC']:
  print(f'{needle!r}: {out.count(needle)}')
open('/tmp/tui_smoke_raw.bin', 'wb').write(out)
