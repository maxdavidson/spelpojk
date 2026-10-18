; Frame-check test ROM. Every frame the background takes one of the four Game
; Boy shades (frame & 3), and a 16-bit frame counter is drawn in the top two rows
; of the screen: row 0 holds the low byte, row 1 the high byte, bit 0 leftmost.
;
; A counter cell is tile 1 when its bit is 1 and tile 0 (the background) when it
; is 0. Tile 1 is drawn in a contrast shade, which differs from the background
; shade in every frame, so each cell can be read from a recording or a frame.
; Build with build-flip-rom.sh.

DEF rLCDC EQU $FF40
DEF rLY   EQU $FF44
DEF rBGP  EQU $FF47

SECTION "Counter", WRAM0
wCounter: ds 2

SECTION "Entry", ROM0[$0100]
  nop
  jp Start

; The header (logo, title, checksum) is filled in by rgbfix.
SECTION "Header", ROM0[$0104]
  ds $150 - $0104

SECTION "Main", ROM0[$0150]
Start:
  xor a
  ldh [rLCDC], a          ; LCD off, so VRAM can be written
  ld [wCounter], a
  ld [wCounter + 1], a

  ; Tile 0: blank, at $8000.
  ld hl, $8000
  ld b, 16
  xor a
.blank:
  ld [hl+], a
  dec b
  jr nz, .blank

  ; Tile 1: colour 1 in every pixel, at $8010.
  ld b, 8
.solid:
  ld a, $FF
  ld [hl+], a
  xor a
  ld [hl+], a
  dec b
  jr nz, .solid

  ; Fill the 32x32 background map with tile 0.
  ld hl, $9800
  ld c, 4
.page:
  ld b, 0
.fill:
  xor a
  ld [hl+], a
  dec b
  jr nz, .fill
  dec c
  jr nz, .page

  ld a, $91               ; LCD on, background on, tile data at $8000
  ldh [rLCDC], a

.frame:
  ldh a, [rLY]            ; start of VBlank
  cp 144
  jr nz, .frame

  call Increment
  call Update

.wait_end:                ; wait until VBlank ends, so each frame updates once
  ldh a, [rLY]
  cp 144
  jr z, .wait_end
  jr .frame

; Add one to the 16-bit counter.
Increment:
  ld a, [wCounter]
  inc a
  ld [wCounter], a
  ret nz
  ld a, [wCounter + 1]
  inc a
  ld [wCounter + 1], a
  ret

; Draw the counter into rows 0 and 1, then set the palette for this frame.
Update:
  ld hl, $9800
  ld a, [wCounter]
  call WriteByte
  ld hl, $9820
  ld a, [wCounter + 1]
  call WriteByte

  ; Background shade s = frame & 3. Contrast c = white on a black background,
  ; black otherwise. BGP index 0 is the background, index 1 the counter cells.
  ld a, [wCounter]
  and 3
  ld b, a
  ld a, b
  cp 3
  ld a, 3
  jr nz, .contrast
  xor a
.contrast:
  sla a
  sla a
  or b
  ldh [rBGP], a
  ret

; Write the eight bits of A at HL, bit 0 first: tile 1 for a 1, tile 0 for a 0.
; HL advances by 8.
WriteByte:
  ld c, 8
.bit:
  rrca                    ; carry = the next bit
  ld b, a
  ld a, 0
  adc a, 0                ; A = carry
  ld [hl+], a
  ld a, b
  dec c
  jr nz, .bit
  ret
