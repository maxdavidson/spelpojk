; A small tracker. The song is an order list of bars; each bar names one
; 16-row pattern per channel, and each row is a note byte (0 nothing,
; 1 off, n >= 2 note n - 2 from C2) and an instrument byte (0 keeps the
; last). Channel 1 plays the lead with delayed vibrato, channel 2 arpeggiated
; chords that change speaker on every note, channel 3 the bass, channel 4 the
; drums from per-frame noise sequences.

SECTION "Music code", ROM0

MusicInit:
  ld a, $80
  ldh [rNR52], a
  ld a, $77
  ldh [rNR50], a
  ld a, $FF
  ldh [rNR51], a
  xor a
  ldh [rNR10], a
  ld [mTick], a
  ld [mRow], a
  ld [c1On], a
  ld [c2On], a
  ld [c4Seq], a
  ld [c4Seq + 1], a
  ld a, 1
  ld [c1Inst], a
  ld [c2Inst], a
  ld [c3Inst], a
  ld a, $FF
  ld [c3Wave], a
  ld hl, mOrderPtr
  ld a, LOW(SongOrder)
  ld [hl+], a
  ld [hl], HIGH(SongOrder)
  ret

MusicUpdate:
  ld a, [mTick]
  and a
  jr nz, .effects
  call MusicRow
  ld a, SPEED
.effects:
  dec a
  ld [mTick], a
  call FxLead
  call FxArp
  jp FxDrum

MusicRow:
  ld a, [mRow]
  and a
  call z, LoadOrder
  call RowLead
  call RowArp
  call RowBass
  call RowDrum
  ld a, [mRow]
  inc a
  and 15
  ld [mRow], a
  ret

LoadOrder:
  ld hl, mOrderPtr
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  ld a, [hl]
  cp $FF
  jr nz, .ok
  ld hl, SongOrder
.ok:
  ld de, mPat
  ld c, 4
.channel:
  ld a, [hl+]
  push hl
  ld l, a
  ld h, 0
  add hl, hl
  ld a, l
  add LOW(PatternTable)
  ld l, a
  ld a, h
  adc HIGH(PatternTable)
  ld h, a
  ld a, [hl+]
  ld [de], a
  inc de
  ld a, [hl]
  ld [de], a
  inc de
  pop hl
  dec c
  jr nz, .channel
  ld a, l
  ld [mOrderPtr], a
  ld a, h
  ld [mOrderPtr + 1], a
  ret

; hl = a channel's pattern pointer. Returns d = note, e = instrument, and
; advances the pointer.
ReadCell:
  push hl
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  ld d, [hl]
  inc hl
  ld e, [hl]
  inc hl
  ld b, h
  ld c, l
  pop hl
  ld [hl], c
  inc hl
  ld [hl], b
  ret

; a = note -> hl = its frequency register value.
NoteFreq_HL:
  ld l, a
  ld h, 0
  add hl, hl
  ld bc, NoteFreq
  add hl, bc
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  ret

RowLead:
  ld hl, mPat
  call ReadCell
  ld a, e
  and a
  jr z, .keep
  ld [c1Inst], a
.keep:
  ld a, d
  and a
  ret z
  dec a
  jr nz, .note
  ldh [rNR12], a
  ld [c1On], a
  ret
.note:
  dec a
  ld [c1Note], a
  ld a, [c1Inst]
  dec a
  ld c, a
  add a
  add c
  ld c, a
  ld b, 0
  ld hl, Ch1Inst
  add hl, bc
  ld a, [hl+]
  ldh [rNR11], a
  ld a, [hl+]
  ldh [rNR12], a
  ld a, [hl]
  ld [c1Vib], a
  xor a
  ldh [rNR10], a
  ld [c1VibT], a
  inc a
  ld [c1On], a
  ld a, [c1Note]
  call NoteFreq_HL
  ld a, l
  ldh [rNR13], a
  ld a, h
  or $80
  ldh [rNR14], a
  ret

FxLead:
  ld a, [c1On]
  and a
  ret z
  ld a, [c1Vib]
  and a
  ret z
  ld hl, c1VibT
  inc [hl]
  ld a, [hl]
  cp 12
  ret c
  and 7
  ld c, a
  ld b, 0
  ld hl, VibTab
  add hl, bc
  ld b, [hl]
  ld a, [c1Vib]
  ld c, a
  xor a
.scale:
  add b
  dec c
  jr nz, .scale
  ld e, a
  add a
  sbc a
  ld d, a
  ld a, [c1Note]
  call NoteFreq_HL
  add hl, de
  ld a, l
  ldh [rNR13], a
  ld a, h
  and 7
  ldh [rNR14], a
  ret

RowArp:
  ld hl, mPat + 2
  call ReadCell
  ld a, e
  and a
  jr z, .keep
  ld [c2Inst], a
.keep:
  ld a, d
  and a
  ret z
  dec a
  jr nz, .note
  ldh [rNR22], a
  ld [c2On], a
  ret
.note:
  dec a
  ld [c2Note], a
  ld a, [c2Inst]
  dec a
  add a
  add a
  ld c, a
  ld b, 0
  ld hl, Ch2Inst
  add hl, bc
  ld a, [hl+]
  ldh [rNR21], a
  ld a, [hl+]
  ldh [rNR22], a
  ld a, [hl+]
  ld [c2O1], a
  ld a, [hl]
  ld [c2O2], a
  xor a
  ld [c2Arp], a
  inc a
  ld [c2On], a
  ld a, [c2Note]
  call NoteFreq_HL
  ld a, l
  ldh [rNR23], a
  ld a, h
  or $80
  ldh [rNR24], a
  ; Ping-pong the arpeggio between the speakers.
  ld a, [mPan]
  xor 1
  ld [mPan], a
  ld a, $FD
  jr z, .pan
  ld a, $DF
.pan:
  ldh [rNR51], a
  ret

FxArp:
  ld a, [c2On]
  and a
  ret z
  ld hl, c2Arp
  ld a, [hl]
  inc a
  cp 3
  jr c, .step
  xor a
.step:
  ld [hl], a
  and a
  jr z, .add
  dec a
  ld a, [c2O1]
  jr z, .add
  ld a, [c2O2]
.add:
  ld b, a
  ld a, [c2Note]
  add b
  call NoteFreq_HL
  ld a, l
  ldh [rNR23], a
  ld a, h
  ldh [rNR24], a
  ret

RowBass:
  ld hl, mPat + 4
  call ReadCell
  ld a, e
  and a
  jr z, .keep
  ld [c3Inst], a
.keep:
  ld a, d
  and a
  ret z
  dec a
  jr nz, .note
  ldh [rNR30], a
  ret
.note:
  ; The wave channel sounds an octave below the pulse channels' table.
  add 11
  ld [c3Note], a
  ld a, [c3Inst]
  dec a
  ld c, a
  add a
  add c
  ld c, a
  ld b, 0
  ld hl, Ch3Inst
  add hl, bc
  ld a, [hl+]
  ld e, a
  ld a, [hl+]
  ld d, a
  ld a, [hl]
  ldh [rNR32], a
  ld a, [c3Wave]
  cp e
  jr z, .sameWave
  ld a, e
  ld [c3Wave], a
  xor a
  ldh [rNR30], a
  ld hl, WAVE_RAM
  ld b, 16
.wave:
  ld a, [de]
  ld [hl+], a
  inc de
  dec b
  jr nz, .wave
.sameWave:
  ld a, $80
  ldh [rNR30], a
  ld a, [c3Note]
  call NoteFreq_HL
  ld a, l
  ldh [rNR33], a
  ld a, h
  or $80
  ldh [rNR34], a
  ret

RowDrum:
  ld hl, mPat + 6
  call ReadCell
  ld a, d
  and a
  ret z
  ld a, e
  and a
  ret z
  dec a
  add a
  add a
  ld c, a
  ld b, 0
  ld hl, Ch4Inst
  add hl, bc
  ld a, [hl+]
  ldh [rNR42], a
  ld a, [hl+]
  ld e, a
  ld a, [hl+]
  ld d, a
  ld a, [hl]
  bit 0, a
  jr z, .notKick
  ld a, 15
  ldh [hKick], a
.notKick:
  ld a, [hl]
  bit 1, a
  jr z, .notSnare
  ld a, 15
  ldh [hSnare], a
.notSnare:
  ld a, [de]
  ldh [rNR43], a
  ld a, e
  ld [c4Seq], a
  ld a, d
  ld [c4Seq + 1], a
  xor a
  ldh [rNR41], a
  ld a, $80
  ldh [rNR44], a
  ret

FxDrum:
  ld hl, c4Seq
  ld a, [hl+]
  ld h, [hl]
  ld l, a
  or h
  ret z
  ld a, [hl+]
  cp $FF
  jr z, .end
  ldh [rNR43], a
  ld a, l
  ld [c4Seq], a
  ld a, h
  ld [c4Seq + 1], a
  ret
.end:
  xor a
  ld [c4Seq], a
  ld [c4Seq + 1], a
  ret
