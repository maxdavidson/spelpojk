"""Dev-only TUI smoke test: run the debugger under a sized pty, poke keys."""
import fcntl
import os
import pty
import re
import select
import struct
import sys
import termios
import time

ROM = sys.argv[1] if len(sys.argv) > 1 else 'roms-local/Tetris.gb'
COLS, ROWS = (220, 60) if __import__("os").environ.get("WIDE") else (80, 24)
if os.environ.get('COLS'):
  COLS = int(os.environ['COLS'])
if os.environ.get('ROWS'):
  ROWS = int(os.environ['ROWS'])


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


def screen(raw, rows, cols):
  """Replay the byte stream onto a grid; ratatui diffs are absolute."""
  text = raw.decode('utf-8', 'replace')
  grid = [[' '] * cols for _ in range(rows)]
  bgs = [[None] * cols for _ in range(rows)]
  row = col = 0
  bg = None
  i = 0
  while i < len(text):
    ch = text[i]
    if ch == '\x1b':
      m = re.match(r'\x1b\[([0-9;?]*)([a-zA-Z])', text[i:])
      m_deco = re.match(r'\x1b[()][AB0]', text[i:])
      if m:
        args, cmd = m.group(1), m.group(2)
        nums = []
        for n in re.split(r'[;]', args.lstrip('?')):
          if n.isdigit():
            nums.append(int(n))
        if not nums and cmd in ('H', 'f'):
          nums = [1]
        if cmd == 'H' or cmd == 'f':
          row = (nums[0] if len(nums) > 0 else 1) - 1
          col = (nums[1] if len(nums) > 1 else 1) - 1
        elif cmd == 'J' and (not nums or nums[0] in (0, 2)):
          if not nums or nums[0] == 2:
            grid = [[' '] * cols for _ in range(rows)]
            bgs = [[None] * cols for _ in range(rows)]
        elif cmd == 'K':
          for c in range(col, cols):
            grid[row][c] = ' '
            bgs[row][c] = None
        elif cmd == 'm':
          # Track background color so colour strips can be reported.
          if not nums or nums == [0]:
            bg = None
          else:
            j = 0
            while j < len(nums):
              if nums[j] == 48 and j + 2 < len(nums) and nums[j + 1] == 5:
                bg = nums[j + 2]
                j += 3
              elif nums[j] == 49:
                bg = None
                j += 1
              else:
                j += 1
        elif cmd == '?h' or cmd == '?l':
          pass
        i += m.end()
      elif m_deco:
        i += m_deco.end()
      elif text[i:i + 2] == '\x1b=':
        i += 2
      else:
        i += 1
    elif ch == '\r':
      col = 0
      i += 1
    elif ch == '\n':
      row = min(row + 1, rows - 1)
      col = 0
      i += 1
    else:
      if 0 <= row < rows and 0 <= col < cols:
        grid[row][col] = ch
        bgs[row][col] = bg
      col += 1
      if col >= cols:
        col = 0
        row = min(row + 1, rows - 1)
      i += 1
  return [''.join(r).rstrip() for r in grid], bgs


drain(1.5)  # boot + run a few frames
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

# Bounded wait: a shutdown that hangs (e.g. the terminal side never
# seeing the quit flag) must fail the smoke, not block forever.
deadline = time.time() + 10
while True:
  done, status = os.waitpid(pid, os.WNOHANG)
  if done == pid:
    print('exit:', os.waitstatus_to_exitcode(status))
    break
  if time.time() > deadline:
    print('FAIL: process did not exit after quit (shutdown hang)')
    os.kill(pid, 9)
    os.waitpid(pid, 0)
    sys.exit(1)
  time.sleep(0.1)
print('bytes:', len(out))
for needle in [b'framebuffer', b'cpu/ppu', b'RUN', b'HALT', b'PC ', b'LCDC']:
  print(f'{needle!r}: {out.count(needle)}')
open('/tmp/tui_smoke_raw.bin', 'wb').write(out)
final, bgs = screen(out, ROWS, COLS)
open('/tmp/tui_smoke_screen.txt', 'w').write('\n'.join(final))
print('---- final screen ----')
for i, line in enumerate(final):
  print(f'{i:2d}| {line}')

# Palette rows: report the colour runs behind each swatch cell so a
# terminal-only view can still prove the strips carry real shades.
print('---- palette swatches (row: colour x cells) ----')
for r in range(ROWS):
  cells = [r * 0 + c for c in range(COLS) if bgs[r][c] is not None]
  if len(cells) >= 8:
    runs = []
    for c in cells:
      if not runs or runs[-1][0] != bgs[r][c]:
        runs.append([bgs[r][c], 1])
      else:
        runs[-1][1] += 1
    label = final[r][40:46].strip() or final[r][:4].strip()
    print(f'{r:2d} {label:>4}: ' + ' '.join(f'{c}x{n}' for c, n in runs))
