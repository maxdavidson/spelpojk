"""Dev-only scripted-run driver: builds long --press lists without shell pain."""
import subprocess
import sys

ROM = sys.argv[1]
FRAMES = sys.argv[2]
EVERY = sys.argv[3]
PREFIX = sys.argv[4]
# Remaining args: BTN@FROM-TO
presses = []
for spec in sys.argv[5:]:
  presses.append('--press=' + spec)

cmd = ['./target/debug/screenshot', ROM, FRAMES, EVERY, PREFIX] + presses
print('presses:', lenpresses := len(presses))
r = subprocess.run(cmd, capture_output=True, text=True)
print(r.stdout[-500:] if r.stdout else '')
print(r.stderr[-2000:] if r.stderr else '')
print('exit:', r.returncode)
