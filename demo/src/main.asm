; SPELPOJK - a Game Boy Color demo.
;
; Three parts, 48 bars of music, then it loops:
;   1. A chrome logo rotating about its horizontal axis over copper bars and a
;      parallax starfield. The rotation is per-line SCY: each scanline picks
;      the logo row it shows.
;   2. A plasma made from one static tilemap: each line gets its own SCX and
;      SCY, and 28 palette colours cycle through a 256-step ramp. 8x16 sprites
;      ride a sine wave over it.
;   3. A wobbling logo, a snake of 40 colour-cycled bobs, and a rainbow
;      scroller whose reflection is the same text read back upside down.
;
; The engine: the CPU runs in double speed. Each frame the main loop fills
; per-line tables (SCX, SCY, WX and four colours of BG palette 0) into a back
; buffer; the STAT mode-0 interrupt copies line y+1's entries into the
; registers during line y's HBlank. The window, with a new WX on every line,
; is the curtain between parts.

INCLUDE "data.inc"

; --- Hardware -------------------------------------------------------------------
DEF rP1   EQU $FF00
DEF rIF   EQU $FF0F
DEF rNR10 EQU $FF10
DEF rNR11 EQU $FF11
DEF rNR12 EQU $FF12
DEF rNR13 EQU $FF13
DEF rNR14 EQU $FF14
DEF rNR21 EQU $FF16
DEF rNR22 EQU $FF17
DEF rNR23 EQU $FF18
DEF rNR24 EQU $FF19
DEF rNR30 EQU $FF1A
DEF rNR32 EQU $FF1C
DEF rNR33 EQU $FF1D
DEF rNR34 EQU $FF1E
DEF rNR41 EQU $FF20
DEF rNR42 EQU $FF21
DEF rNR43 EQU $FF22
DEF rNR44 EQU $FF23
DEF rNR50 EQU $FF24
DEF rNR51 EQU $FF25
DEF rNR52 EQU $FF26
DEF WAVE_RAM EQU $FF30
DEF rLCDC EQU $FF40
DEF rSTAT EQU $FF41
DEF rSCY  EQU $FF42
DEF rSCX  EQU $FF43
DEF rLY   EQU $FF44
DEF rDMA  EQU $FF46
DEF rWY   EQU $FF4A
DEF rWX   EQU $FF4B
DEF rKEY1 EQU $FF4D
DEF rVBK  EQU $FF4F
DEF rBCPS EQU $FF68
DEF rBCPD EQU $FF69
DEF rOCPS EQU $FF6A
DEF rOCPD EQU $FF6B
DEF rIE   EQU $FFFF

; --- Layout ---------------------------------------------------------------------
; A line buffer is 11 pages; entry y of each page is for scanline y.
DEF BUF_A EQU $C1
DEF BUF_B EQU $D0
DEF PG_SCX EQU 0
DEF PG_SCY EQU 1
DEF PG_WX  EQU 2
DEF PG_C0  EQU 3              ; colour 0 low, high, colour 1 low, ... colour 3 high

DEF LCDC_LOGO   EQU $B3       ; on, window $9800, window, tiles $8000, BG $9800, 8x8 OBJ
DEF LCDC_PLASMA EQU $BF       ; BG $9C00, 8x16 OBJ
DEF PART_LEN_HI EQU 6         ; a part is $600 = 1536 frames = 16 bars
DEF LOOP_HI     EQU 18        ; the demo is $1200 frames = 48 bars
DEF CURTAIN     EQU 48        ; frames to open or close the curtain
DEF LOGO_PY     EQU 144       ; map pixel row of the logo
DEF BLANK_PY    EQU 176       ; a blank map pixel row
DEF SCROLL_PY   EQU 208       ; the scroller rows
DEF SUB_PY      EQU 224       ; the subtitle rows

; --- Memory ---------------------------------------------------------------------
SECTION "ShadowOAM", WRAM0[$C000]
wShadowOAM: ds 160

SECTION "Vars", WRAM0[$CC00]
wFrame:   ds 2                ; frames since the loop started, wraps at $1200
wLate:    ds 1                ; frames the main loop missed, for tuning
wT:       ds 2                ; frames since the part started
wPart:    ds 1
wHook:    ds 2                ; called in VBlank when a new frame is shown
wAcc:     ds 2
wStep:    ds 2
wFlags:   ds 1
wLight:   ds 1
wHalf:    ds 1
wT3:      ds 1
wP1:      ds 1
wP2:      ds 1
wP3:      ds 1
wDY:      ds 1
wScroll:  ds 1
wTmpX:    ds 1
wTmpTile: ds 1
wBx:      ds 1
wBy:      ds 1
wBz:      ds 1
wColAddr: ds 2
wColTile: ds 1
wBobPal:  ds 2
; Per back buffer (index hBack & 1): what is already in it.
wWxOpen:  ds 2                ; the WX page leaves every line open
wPrefill: ds 2                ; part 3's blank lines are written
wGradKey: ds 2                ; part 3's gradient, as flash level + 1
wPlasPal: ds 56
wBobs:    ds 40 * 3
wStars:   ds 40 * 8

SECTION "Music", WRAM0[$CF00]
mTick:     ds 1
mRow:      ds 1
mOrderPtr: ds 2
mPat:      ds 8
mPan:      ds 1
c1On:      ds 1
c1Inst:    ds 1
c1Note:    ds 1
c1Vib:     ds 1
c1VibT:    ds 1
c2On:      ds 1
c2Inst:    ds 1
c2Note:    ds 1
c2O1:      ds 1
c2O2:      ds 1
c2Arp:     ds 1
c3Inst:    ds 1
c3Note:    ds 1
c3Wave:    ds 1
c4Seq:     ds 2

SECTION "HRAM", HRAM[$FF80]
hOamDma:   ds 10
hStatVec:  ds 3               ; jp to the STAT handler
hBuf:      ds 1               ; high byte of the buffer being shown
hBack:     ds 1               ; high byte of the buffer being filled
hReady:    ds 1               ; the back buffer is complete
hFull:     ds 1               ; the shown frame writes palette 0 per line
hNextLCDC: ds 1
hNextIsr:  ds 2
hNextFull: ds 1
hKick:     ds 1               ; 15 on a kick drum, decays per frame
hSnare:    ds 1
hTmp:      ds 2

; --- Vectors and header ------------------------------------------------------------
SECTION "VBlankVec", ROM0[$40]
  jp VBlankIsr

SECTION "StatVec", ROM0[$48]
  jp hStatVec

SECTION "Entry", ROM0[$100]
  nop
  jp Start

SECTION "Header", ROM0[$104]
  ds $150 - $104, 0

; --- Interrupts -----------------------------------------------------------------------
SECTION "Isr", ROM0

; HBlank of line LY: load line LY+1's palette 0, then its scroll registers.
; Palette RAM is writable until the next line's mode 3, and the palette goes
; first because sprite-heavy lines leave the least time.
IsrFull:
  push af
  push hl
  ldh a, [rLY]
  inc a
  ld l, a
  ldh a, [hBuf]
  add PG_C0
  ld h, a
  ld a, $80
  ldh [rBCPS], a
  REPT 7
    ld a, [hl]
    ldh [rBCPD], a
    inc h
  ENDR
  ld a, [hl]
  ldh [rBCPD], a
  ld a, h
  sub PG_C0 + 7
  ld h, a
  ld a, [hl]
  ldh [rSCX], a
  inc h
  ld a, [hl]
  ldh [rSCY], a
  inc h
  ld a, [hl]
  ldh [rWX], a
  pop hl
  pop af
  reti

; HBlank of line LY: line LY+1's scroll registers only.
IsrScroll:
  push af
  push hl
  ldh a, [rLY]
  inc a
  ld l, a
  ldh a, [hBuf]
  ld h, a
  ld a, [hl]
  ldh [rSCX], a
  inc h
  ld a, [hl]
  ldh [rSCY], a
  inc h
  ld a, [hl]
  ldh [rWX], a
  pop hl
  pop af
  reti

VBlankIsr:
  push af
  push bc
  push de
  push hl
  ldh a, [hReady]
  and a
  jr nz, .swap
  ld hl, wLate
  inc [hl]
  jr .noSwap
.swap:
  ldh a, [hBuf]
  ld b, a
  ldh a, [hBack]
  ldh [hBuf], a
  ld a, b
  ldh [hBack], a
  xor a
  ldh [hReady], a
  ldh a, [hNextLCDC]
  ldh [rLCDC], a
  ldh a, [hNextIsr]
  ldh [hStatVec + 1], a
  ldh a, [hNextIsr + 1]
  ldh [hStatVec + 2], a
  ldh a, [hNextFull]
  ldh [hFull], a
  call hOamDma
  ld hl, wHook
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  call CallHL
.noSwap:
  ; Line 0 has no HBlank before it: load its entries now.
  ldh a, [hBuf]
  ld h, a
  ld l, 0
  ld a, [hl]
  ldh [rSCX], a
  inc h
  ld a, [hl]
  ldh [rSCY], a
  inc h
  ld a, [hl]
  ldh [rWX], a
  inc h
  ldh a, [hFull]
  and a
  jr z, .noPal
  ld a, $80
  ldh [rBCPS], a
  REPT 8
    ld a, [hl]
    ldh [rBCPD], a
    inc h
  ENDR
.noPal:
  ld hl, wFrame
  inc [hl]
  jr nz, .noCarry
  inc hl
  inc [hl]
  ld a, [hl]
  cp LOOP_HI
  jr nz, .noCarry
  xor a
  ld [hl], a
.noCarry:
  ; The rest may overrun line 0's HBlank, so let the STAT interrupt in.
  ei
  call MusicUpdate
  ld hl, hKick
  ld a, [hl]
  and a
  jr z, .k
  dec [hl]
.k:
  inc l
  ld a, [hl]
  and a
  jr z, .s
  dec [hl]
.s:
  pop hl
  pop de
  pop bc
  pop af
  reti

CallHL:
  jp hl

OamDmaCode:
  ld a, HIGH(wShadowOAM)
  ldh [rDMA], a
  ld a, 40
.wait:
  dec a
  jr nz, .wait
  ret
.end:

; --- Start-up -------------------------------------------------------------------------
SECTION "Start", ROM0[$150]
Start:
  di
  ld sp, $E000
  xor a
  ldh [rIE], a
  ldh [rIF], a
  ld a, $30
  ldh [rP1], a
  ld a, 1
  ldh [rKEY1], a
  stop

.waitVBlank:
  ldh a, [rLY]
  cp 144
  jr c, .waitVBlank
  xor a
  ldh [rLCDC], a

  ; WRAM, below the stack.
  ld hl, $C000
  ld bc, $1F00
  xor a
  call MemFill
  ld a, BUF_A
  ldh [hBuf], a
  ld a, BUF_B
  ldh [hBack], a
  ld hl, (BUF_A + PG_WX) << 8
  ld bc, 256
  ld a, 167
  call MemFill
  ld hl, (BUF_B + PG_WX) << 8
  ld bc, 256
  ld a, 167
  call MemFill

  ; VRAM bank 1: map attributes.
  ld a, 1
  ldh [rVBK], a
  ld hl, Attr9800
  ld de, $9800
  ld bc, 1024
  call MemCopy
  ld hl, Attr9C00
  ld de, $9C00
  ld bc, 1024
  call MemCopy
  xor a
  ldh [rVBK], a
  ld hl, TileData
  ld de, $8000
  ld bc, TILE_BYTES
  call MemCopy
  ld hl, Map9800
  ld de, $9800
  ld bc, 1024
  call MemCopy
  ld hl, Map9C00
  ld de, $9C00
  ld bc, 1024
  call MemCopy

  ; BG palettes black; object palettes from the table.
  ld a, $80
  ldh [rBCPS], a
  ld b, 64
  xor a
.bgPal:
  ldh [rBCPD], a
  dec b
  jr nz, .bgPal
  ld a, $80
  ldh [rOCPS], a
  ld hl, ObjPalInit
  ld b, 64
.objPal:
  ld a, [hl+]
  ldh [rOCPD], a
  dec b
  jr nz, .objPal

  ld hl, OamDmaCode
  ld de, hOamDma
  ld bc, OamDmaCode.end - OamDmaCode
  call MemCopy
  ld a, $C3
  ldh [hStatVec], a
  ld a, LOW(IsrScroll)
  ldh [hStatVec + 1], a
  ld a, HIGH(IsrScroll)
  ldh [hStatVec + 2], a
  xor a
  ldh [hReady], a
  ldh [hFull], a
  ldh [hKick], a
  ldh [hSnare], a
  ld a, $FF
  ld [wPart], a
  ld hl, wHook
  ld a, LOW(HookNone)
  ld [hl+], a
  ld [hl], HIGH(HookNone)

  call MusicInit

  xor a
  ldh [rSCX], a
  ldh [rSCY], a
  ldh [rWY], a
  ld a, 167
  ldh [rWX], a
  ld a, $08                   ; STAT interrupt on mode 0
  ldh [rSTAT], a
  ld a, LCDC_LOGO
  ldh [hNextLCDC], a
  ldh [rLCDC], a
  xor a
  ldh [rIF], a
  ld a, $03                   ; VBlank and STAT
  ldh [rIE], a
  ei

MainLoop:
  call Director
  ld a, 1
  ldh [hReady], a
.wait:
  halt
  ldh a, [hReady]
  and a
  jr nz, .wait
  jr MainLoop

; --- Helpers --------------------------------------------------------------------------
SECTION "Helpers", ROM0

; Copy bc bytes from hl to de.
MemCopy:
  ld a, b
  or c
  ret z
.loop:
  ld a, [hl+]
  ld [de], a
  inc de
  dec bc
  ld a, b
  or c
  jr nz, .loop
  ret

; Fill bc bytes at hl with a.
MemFill:
  ld d, a
.loop:
  ld a, b
  or c
  ret z
  ld a, d
  ld [hl+], a
  dec bc
  jr .loop

; Copy 144 bytes from hl to de (e stays within the page). Unrolled: it runs
; twice a frame in parts 1 and 3.
Copy144:
  REPT 144
    ld a, [hl+]
    ld [de], a
    inc e
  ENDR
  ret

; Jump to entry a of the table at hl.
JumpTable:
  add a
  add l
  ld l, a
  adc h
  sub l
  ld h, a
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  jp hl

; Every line shows the blank row, unscrolled.
PrefillBlank:
  ldh a, [hBack]
  ld h, a
  ld l, 0
  ld d, a
  inc d
  ld e, 0
  ld b, BLANK_PY
.loop:
  xor a
  ld [hl+], a
  ld a, b
  ld [de], a
  dec b
  inc e
  ld a, e
  cp 144
  jr nz, .loop
  ret

; Colour 0 from a gradient: hl = its first page (four flash levels of two pages).
Gradient:
  ldh a, [hKick]
  srl a
  srl a
  add a
  add h
  ld h, a
  ld l, 0
  ldh a, [hBack]
  add PG_C0
  ld d, a
  ld e, 0
  call Copy144
  inc h
  ld l, 0
  inc d
  ld e, 0
  jp Copy144

; t*2 >> 3 (the scroller's character index) into hl.
Quarter:
  ld a, [wT + 1]
  ld h, a
  ld a, [wT]
  ld l, a
  srl h
  rr l
  srl h
  rr l
  ret

; --- Director -------------------------------------------------------------------------
SECTION "Director", ROM0

Director:
  ld a, [wFrame]
  ld l, a
  ld a, [wFrame + 1]
  ld b, 0
.part:
  cp PART_LEN_HI
  jr c, .found
  sub PART_LEN_HI
  inc b
  jr .part
.found:
  ld [wT + 1], a
  ld a, l
  ld [wT], a
  ld a, [wT]
  ld c, a
  add a
  add c
  ld [wT3], a
  ld a, [wPart]
  cp b
  jr z, .same
  ld a, b
  ld [wPart], a
  ld hl, PartInits
  call JumpTable
.same:
  call Curtain
  ld a, [wPart]
  ld hl, PartFrames
  jp JumpTable

PartInits:
  dw InitLogo, InitPlasma, InitMain
PartFrames:
  dw FrameLogo, FramePlasma, FrameMain

; WX per line. The curtain edge is v = base + y/8 + wave(y), offset by 64:
; v < 64 covers the line, v >= 224 leaves it open.
Curtain:
  ld a, [wT + 1]
  ld h, a
  ld a, [wT]
  ld l, a
  ld a, h
  and a
  jr nz, .notStart
  ld a, l
  cp CURTAIN
  jr nc, .notStart
  add a
  add a
  add 40
  jr .wave
.notStart:
  ld de, -((PART_LEN_HI << 8) - CURTAIN)
  add hl, de
  jr nc, .open
  ld a, l
  inc a
  add a
  add a
  cpl
  inc a
  add 232
  jr .wave
.open:
  ld hl, wWxOpen
  call BufSlot
  ld a, [hl]
  and a
  ret nz
  ld [hl], 1
  ldh a, [hBack]
  add PG_WX
  ld h, a
  ld l, 0
  ld a, 167
  ld b, 144
.fill:
  ld [hl+], a
  dec b
  jr nz, .fill
  ret
.wave:
  ld c, a
  ld hl, wWxOpen
  call BufSlot
  ld [hl], 0
  ldh a, [hBack]
  add PG_WX
  ld d, a
  ld e, 0
  ld a, [wT]
  add a
  add a
  add a
  ld b, a
  ; 18 groups of 8 lines; the edge leans one pixel per group.
.group:
  ld a, 8
  ldh [hTmp], a
.line:
  ld h, HIGH(Sin6)
  ld l, b
  ld a, [hl]
  add c
  ld l, a
  ld h, HIGH(CurtainWX)
  ld a, [hl]
  ld [de], a
  ld a, b
  add 4
  ld b, a
  inc e
  ldh a, [hTmp]
  dec a
  ldh [hTmp], a
  jr nz, .line
  inc c
  ld a, e
  cp 144
  jr nz, .group
  ret

HookNone:
  ret

; hl = a two-byte table -> hl = the back buffer's entry.
BufSlot:
  ldh a, [hBack]
  and 1
  add l
  ld l, a
  adc h
  sub l
  ld h, a
  ret

; --- Part 1: the rotating logo ---------------------------------------------------------
SECTION "PartLogo", ROM0

InitLogo:
  ld a, LCDC_LOGO
  ldh [hNextLCDC], a
  ld a, LOW(IsrFull)
  ldh [hNextIsr], a
  ld a, HIGH(IsrFull)
  ldh [hNextIsr + 1], a
  ld a, 1
  ldh [hNextFull], a
  ld hl, wHook
  ld a, LOW(HookNone)
  ld [hl+], a
  ld [hl], HIGH(HookNone)
  ld hl, StarInit
  ld de, wStars
  ld bc, 40 * 8
  jp MemCopy

FrameLogo:
  ld hl, Grad1
  call Gradient
  ld c, 0
  call DrawBars
  ld c, 1
  call DrawBars
  call PrefillBlank
  call Subtitle
  call LogoBand
  jp Stars

; Four copper bars on sines, far ones (c = 0) drawn before near ones (c = 1).
DrawBars:
  ld b, 0
.bar:
  ld a, b
  rrca
  rrca
  ld e, a
  ld a, [wT]
  add a
  add e
  ld e, a                     ; phase
  add 64
  ld l, a
  ld h, HIGH(Sin127)
  ld a, [hl]
  rlca
  and 1
  xor 1                       ; 1 when the bar is in front
  cp c
  jr nz, .next
  ld l, e
  ld h, HIGH(Sin56)
  ld a, [hl]
  add 56
  ld e, a                     ; top line
  push bc
  ld a, b
  swap a
  ld l, a
  ld h, HIGH(Bars)
  ldh a, [hBack]
  add PG_C0
  ld d, a
  push de
  ld b, 16
.lo:
  ld a, [hl+]
  ld [de], a
  inc e
  dec b
  jr nz, .lo
  pop de
  inc d
  ld a, l
  add 64 - 16
  ld l, a
  ld b, 16
.hi:
  ld a, [hl+]
  ld [de], a
  inc e
  dec b
  jr nz, .hi
  pop bc
.next:
  inc b
  ld a, b
  cp 4
  jr nz, .bar
  ret

; "GAME BOY COLOR DEMO" under the logo from bar 4, in rainbow colours.
Subtitle:
  ld a, [wT + 1]
  cp 1
  ret c
  jr nz, .show
  ld a, [wT]
  cp $80
  ret c
.show:
  ld e, 124
.line:
  ldh a, [hBack]
  ld d, a
  ld a, 252
  ld [de], a
  inc d
  ld a, SUB_PY - 124
  ld [de], a
  ld a, e
  add a
  add a
  ld l, a
  ld a, [wT]
  add a
  add l
  ld l, a
  ld h, HIGH(Rainbow)
  ld a, d
  add PG_C0 + 2 - PG_SCY
  ld d, a
  ld bc, SHADOW
  call RainbowColours
  inc e
  ld a, e
  cp 140
  jr nz, .line
  ret

; Colours 1-3 for line e at page d (colour 1 low) from the four rainbow
; pages at h, entry l; colour 2 is the shadow in bc.
RainbowColours:
  ld a, [hl]
  ld [de], a
  inc h
  inc d
  ld a, [hl]
  ld [de], a
  inc h
  inc d
  ld a, c
  ld [de], a
  inc d
  ld a, b
  ld [de], a
  inc d
  ld a, [hl]
  ld [de], a
  inc h
  inc d
  ld a, [hl]
  ld [de], a
  ret

; The logo band: the logo rotates about its middle row, so a line at
; distance k from the band's top shows source row k * 32 / band height.
LogoBand:
  ld a, [wT + 1]
  ld h, a
  ld a, [wT]
  ld l, a
  srl h
  rr l
  ld a, l
  add 192
  ld l, a
  ld h, HIGH(FlipTables)
  ld a, [hl]
  and a
  ret z
  ld [wHalf], a
  inc h
  ld a, [hl]
  ld [wStep], a
  inc h
  ld a, [hl]
  ld [wStep + 1], a
  inc h
  ld a, [hl]
  ld [wFlags], a
  and 7
  ld b, a
  ldh a, [hKick]
  cp 11
  jr c, .noFlash
  ld b, 7
.noFlash:
  ld a, b
  swap a
  add a
  ld [wLight], a
  xor a
  ld [wAcc], a
  ld [wAcc + 1], a
  ld a, [wT]
  add a
  ld l, a
  ld h, HIGH(Sin16)
  ld a, [hl]
  add 60
  ld hl, wHalf
  sub [hl]
  ld e, a                     ; first line
  ld a, [hl]
  add a
  ld b, a                     ; lines
.line:
  ld a, [wAcc + 1]
  cp 32
  jr c, .inRange
  ld a, 31
.inRange:
  ld c, a
  ld a, [wFlags]
  bit 7, a
  jr z, .front
  ld a, 31
  sub c
  ld c, a
.front:
  ldh a, [hBack]
  inc a
  ld d, a
  ld a, c
  add LOGO_PY
  sub e
  ld [de], a                  ; SCY
  dec d
  ld a, c
  add a
  add a
  add a
  ld l, a
  ld a, [wT]
  add a
  add a
  add l
  ld l, a
  ld h, HIGH(Sin6)
  ld a, [hl]
  ld [de], a                  ; SCX: the flag wave
  ld a, [wLight]
  or c
  ld l, a
  ld h, HIGH(Chrome)
  ld a, d
  add PG_C0 + 2
  ld d, a
  REPT 5
    ld a, [hl]
    ld [de], a
    inc h
    inc d
  ENDR
  ld a, [hl]
  ld [de], a
  ld hl, wAcc
  ld a, [wStep]
  add [hl]
  ld [hl+], a
  ld a, [wStep + 1]
  adc [hl]
  ld [hl], a
  inc e
  dec b
  jr nz, .line
  ret

; Three layers of stars drift left, behind the logo's colours 1-3.
Stars:
  ld hl, wStars
  ld de, wShadowOAM
  ld c, 40
.star:
  push bc
  ld a, [hl+]
  ld c, a
  ld a, [hl+]
  ld b, a
  ld a, [hl+]
  add 16
  ld [de], a
  inc e
  ld a, [hl]
  sub c
  ld [hl+], a
  ld a, [hl]
  sbc b
  ld [hl+], a
  ld [de], a
  inc e
  ld a, [hl+]
  ld [de], a
  inc e
  ld a, [hl+]
  ld [de], a
  inc e
  inc hl
  pop bc
  dec c
  jr nz, .star
  ret

; --- Part 2: the plasma -----------------------------------------------------------------
SECTION "PartPlasma", ROM0

InitPlasma:
  ld a, LCDC_PLASMA
  ldh [hNextLCDC], a
  ld a, LOW(IsrScroll)
  ldh [hNextIsr], a
  ld a, HIGH(IsrScroll)
  ldh [hNextIsr + 1], a
  xor a
  ldh [hNextFull], a
  ld hl, wHook
  ld a, LOW(HookPlasma)
  ld [hl+], a
  ld [hl], HIGH(HookPlasma)
  ret

FramePlasma:
  ; Phases for the per-line sines.
  ld a, [wT]
  ld c, a
  add a
  ld [wP1], a
  ld a, [wT3]
  cpl
  inc a
  ld [wP2], a
  ld a, c
  ld [wP3], a
  ld a, [wT + 1]
  ld h, a
  ld a, [wT]
  ld l, a
  srl h
  rr l
  ld a, l
  ld [wDY], a
  ldh a, [hBack]
  ld d, a
  ld e, 0
.line:
  ld h, HIGH(Sin32)
  ld a, [wP1]
  ld l, a
  ld b, [hl]
  ld h, HIGH(Sin16)
  ld a, [wP2]
  ld l, a
  ld a, [hl]
  add b
  ld b, a
  ld a, [wT]
  add b
  ld [de], a                  ; SCX
  inc d
  ld h, HIGH(Sin24)
  ld a, [wP3]
  ld l, a
  ld a, [wDY]
  add [hl]
  ld [de], a                  ; SCY
  dec d
  ld hl, wP1
  ld a, [hl]
  add 2
  ld [hl+], a
  ld a, [hl]
  add 5
  ld [hl+], a
  ld a, [hl]
  add 3
  ld [hl], a
  inc e
  ld a, e
  cp 144
  jr nz, .line

  ; 28 colours from the ramp of this third of the part.
  ld a, [wT + 1]
  srl a
  add a
  add HIGH(Ramps)
  ld h, a
  ld a, [wT]
  add a
  ld c, a
  ld de, wPlasPal
  ld b, 28
.colour:
  ld l, c
  ld a, [hl]
  ld [de], a
  inc de
  inc h
  ld a, [hl]
  ld [de], a
  inc de
  dec h
  ld a, c
  add 9
  ld c, a
  dec b
  jr nz, .colour

  ; The sine scroller: 21 sprites, 8 pixels apart.
  call Quarter
  ld de, Text2
  add hl, de
  ld a, [wT]
  add a
  and 7
  ld c, a
  ld de, wShadowOAM
  ld b, 0
.sprite:
  ld a, [hl+]
  push hl
  and a
  jr z, .hide
  add a
  add T_FONT
  ld [wTmpTile], a
  ld a, b
  sub c
  ld [wTmpX], a
  add a
  ld l, a
  ld a, [wT]
  add a
  add a
  add l
  ld l, a
  ld h, HIGH(Sin28)
  ld a, [hl]
  add 60 + 16
  ld [de], a
  inc e
  ld a, [wTmpX]
  add 8
  ld [de], a
  inc e
  ld a, [wTmpTile]
  ld [de], a
  inc e
  ld a, 6
  ld [de], a
  inc e
  jr .nextSprite
.hide:
  xor a
  ld [de], a
  inc e
  inc e
  inc e
  inc e
.nextSprite:
  pop hl
  ld a, b
  add 8
  ld b, a
  cp 21 * 8
  jr nz, .sprite
.clear:
  xor a
  ld [de], a
  ld a, e
  add 4
  ld e, a
  cp 160
  jr nz, .clear
  ret

HookPlasma:
  ld a, $80
  ldh [rBCPS], a
  ld hl, wPlasPal
  ld b, 56
.loop:
  ld a, [hl+]
  ldh [rBCPD], a
  dec b
  jr nz, .loop
  ret

; --- Part 3: logo, bobs and the mirrored scroller ------------------------------------------
SECTION "PartMain", ROM0

InitMain:
  ld a, LCDC_LOGO
  ldh [hNextLCDC], a
  ld a, LOW(IsrFull)
  ldh [hNextIsr], a
  ld a, HIGH(IsrFull)
  ldh [hNextIsr + 1], a
  ld a, 1
  ldh [hNextFull], a
  ld hl, wHook
  ld a, LOW(HookMain)
  ld [hl+], a
  ld [hl], HIGH(HookMain)
  xor a
  ld hl, wPrefill
  ld [hl+], a
  ld [hl+], a
  ld [hl+], a
  ld [hl], a
  ret

FrameMain:
  ; The blank lines and the gradient only change between buffers' first
  ; frames, or with the kick's flash.
  ld hl, wPrefill
  call BufSlot
  ld a, [hl]
  and a
  jr nz, .prefilled
  inc [hl]
  call PrefillBlank
.prefilled:
  ldh a, [hKick]
  srl a
  srl a
  inc a
  ld b, a
  ld hl, wGradKey
  call BufSlot
  ld a, [hl]
  cp b
  jr z, .gradient
  ; While the curtain opens there is no time for the flash.
  and a
  jr z, .newGradient
  ld a, [wT + 1]
  and a
  jr nz, .newGradient
  ld a, [wT]
  cp CURTAIN
  jr c, .gradient
.newGradient:
  ld [hl], b
  ld hl, Grad3
  call Gradient
.gradient:

  ; Logo on lines 8-39 with a sine wobble and a sweeping shine.
  ld e, 8
.logo:
  ldh a, [hBack]
  ld d, a
  ld a, e
  add a
  add a
  ld l, a
  ld a, [wT3]
  add l
  ld l, a
  ld h, HIGH(Sin10)
  ld a, [hl]
  ld [de], a
  inc d
  ld a, LOGO_PY - 8
  ld [de], a
  ld a, e
  sub 8
  ld c, a                     ; row
  add a
  add a
  ld l, a
  ld a, [wT3]
  cpl
  inc a
  add l
  ld l, a
  ld h, HIGH(ShineTab)
  ld b, [hl]
  ldh a, [hKick]
  cp 11
  ld a, b
  jr c, .noFlash
  ld a, 7 << 5
.noFlash:
  or c
  ld l, a
  ld h, HIGH(Chrome)
  ld a, d
  add PG_C0 + 2 - PG_SCY
  ld d, a
  REPT 5
    ld a, [hl]
    ld [de], a
    inc h
    inc d
  ENDR
  ld a, [hl]
  ld [de], a
  inc e
  ld a, e
  cp 40
  jr nz, .logo

  ; The scroller on lines 112-127.
  ld a, [wT]
  add a
  ld [wScroll], a
  ld e, 112
.text:
  ldh a, [hBack]
  ld d, a
  ld a, [wScroll]
  ld [de], a
  inc d
  ld a, SCROLL_PY - 112
  ld [de], a
  ld a, e
  add a
  add a
  ld l, a
  ld a, [wT]
  add a
  add l
  ld l, a
  ld h, HIGH(Rainbow)
  ld a, d
  add PG_C0 + 2 - PG_SCY
  ld d, a
  ld bc, SHADOW
  call RainbowColours
  inc e
  ld a, e
  cp 128
  jr nz, .text

  ; Its reflection on lines 128-143: line y shows the text line 255 - y,
  ; with a ripple in both directions.
.water:
  ldh a, [hBack]
  ld d, a
  ld a, e
  swap a
  ld l, a
  ld a, [wT]
  add a
  add a
  add l
  ld l, a
  ld h, HIGH(Sin2)
  ld b, [hl]
  ld a, e
  cp 132
  jr nc, .ripple
  ld b, 0
.ripple:
  ld a, e
  add a
  cpl
  inc a
  add LOW(SCROLL_PY + 15 + 128)
  add b
  inc d
  ld [de], a                  ; SCY
  dec d
  ld a, e
  ld c, a
  add a
  add c
  add a
  add a
  ld l, a                     ; y * 12
  ld a, [wT3]
  add a
  add l
  ld l, a
  ld h, HIGH(Sin3)
  ld a, [wScroll]
  add [hl]
  ld [de], a                  ; SCX
  ld a, e
  cpl
  add a
  add a
  ld l, a
  ld a, [wT]
  add a
  add l
  ld l, a
  ld h, HIGH(Refl)
  ld a, d
  add PG_C0 + 2
  ld d, a
  ld bc, REFL_SHADOW
  call RainbowColours
  inc e
  ld a, e
  cp 144
  jr nz, .water

  ; The next column of text, written in VBlank by the hook.
  call Quarter
  ld de, 20
  add hl, de
  ld a, l
  and 31
  ld c, a
  ld de, Text3
  add hl, de
  ld a, [hl]
  add a
  add T_FONT
  ld [wColTile], a
  ld hl, $9800 + 26 * 32
  ld b, 0
  add hl, bc
  ld a, l
  ld [wColAddr], a
  ld a, h
  ld [wColAddr + 1], a

  ; Bob palettes: one of 16 hues, changing every 8 frames.
  ld a, [wT]
  srl a
  srl a
  srl a
  and 15
  ld l, a
  ld h, 0
  add hl, hl
  add hl, hl
  add hl, hl
  ld b, h
  ld c, l
  add hl, hl
  add hl, bc                  ; hue * 24
  ld bc, BobPal
  add hl, bc
  ld a, l
  ld [wBobPal], a
  ld a, h
  ld [wBobPal + 1], a
  jp Bobs

; 40 bobs on a 3D Lissajous path. Nearer bobs are bigger and brighter and get
; lower OAM slots, so they are drawn on top.
Bobs:
  ld a, [wT]
  add a
  ld [wBx], a
  ld a, [wT3]
  ld [wBy], a
  ld a, [wT]
  ld [wBz], a
  ld de, wBobs
  ld c, 40
.compute:
  ld a, [wBz]
  ld l, a
  ld h, HIGH(Sin127)
  ld a, [hl]
  add 128
  ld b, 0
  cp 168
  jr nc, .class
  inc b
  cp 88
  jr nc, .class
  inc b
.class:
  ld a, b
  ld [de], a
  inc de
  ld a, [wBy]
  ld l, a
  ld h, HIGH(SinBobY)
  ld a, [hl]
  add 74 + 16 - 4
  ld [de], a
  inc de
  ld a, [wBx]
  ld l, a
  ld h, HIGH(SinBobX)
  ld a, [hl]
  add 84 + 8 - 4
  ld [de], a
  inc de
  ld hl, wBx
  ld a, [hl]
  add 5
  ld [hl+], a
  ld a, [hl]
  add 7
  ld [hl+], a
  ld a, [hl]
  add 6
  ld [hl], a
  dec c
  jr nz, .compute

  ld de, wShadowOAM
  ld c, 0
.pass:
  ld hl, wBobs
  ld b, 40
.bob:
  ld a, [hl+]
  cp c
  jr nz, .skip
  ld a, [hl+]
  ld [de], a
  inc e
  ld a, [hl+]
  ld [de], a
  inc e
  ld a, c
  add T_BOB
  ld [de], a
  inc e
  ld a, c
  ld [de], a
  inc e
  dec b
  jr nz, .bob
  jr .passDone
.skip:
  inc hl
  inc hl
  dec b
  jr nz, .bob
.passDone:
  inc c
  ld a, c
  cp 3
  jr nz, .pass
  ret

HookMain:
  ld a, [wColAddr]
  ld l, a
  ld a, [wColAddr + 1]
  ld h, a
  ld a, [wColTile]
  ld [hl], a
  inc a
  ld bc, 32
  add hl, bc
  ld [hl], a
  ld a, $80
  ldh [rOCPS], a
  ld a, [wBobPal]
  ld l, a
  ld a, [wBobPal + 1]
  ld h, a
  ld b, 24
.pal:
  ld a, [hl+]
  ldh [rOCPD], a
  dec b
  jr nz, .pal
  ret

INCLUDE "music.asm"
INCLUDE "data.asm"
