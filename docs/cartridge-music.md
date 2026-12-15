# Music beyond PlayStation discs

The Music view already handles PlayStation audio: CD audio tracks in
`.cue`/`.bin` images, CD-XA streams, Sony SEQ and Square AKAO sequences, and
original scenes from the `lpsx-scenes` index. **Use my file…** can attach an
Ogg, WAV, MP3, M4A/AAC, FLAC, AIFF or Opus file to any game. What is missing is
music discovery for cartridge systems.

## The technical reality

A cartridge ROM does not contain a separate music track in the way a disc can
contain CD audio. Its music is code that drives a sound chip. A useful audio
file therefore comes from either:

1. A **chip-rip format** that contains the sound program/data (or a save state)
   and is played by an emulator; or
2. Running the original ROM in an emulator and recording its output.

The manager cannot read cartridge audio with the CD/XA/SEQ logic. It needs a
chip-music renderer.

## What can be supported cleanly

The pure-Rust [`game-music-emu`](https://crates.io/crates/game-music-emu/0.5.0)
crate (0.5.0) covers:

| System | Rip formats |
| --- | --- |
| NES | NSF, NSFE |
| SNES | SPC |
| Mega Drive / Genesis | VGM, VGZ, GYM |
| Game Boy / Color | GBS |
| PC Engine | HES |

It can render interleaved 16-bit PCM and exposes track selection, fade, tempo and
voice controls. The facade is MIT; the audio engines are LGPL-2.1-or-later. The
project states that the Rust implementation is usable in commercial games, with
the usual LGPL relinking obligations for redistribution.

This would fit the existing import path: add these extensions to **Use my
file…**, render the chosen track to 22.05 kHz WAV for the game's
`music.wav`/`<stem>-music.wav`, and leave the existing verification and
data-preservation behavior alone.

## GBA and N64

These need much larger backends:

- **GBA:** GSF/miniGSF rips are played by a Game Boy Advance emulator core
  (mGBA or VBA). A Rust binding such as `mgba-sys` exists, but it brings a C
  build and an emulator into the manager.
- **N64:** USF/miniUSF rips require a partial N64 emulator such as
  [lazyusf](https://github.com/kode54/lazyusf). There is no small pure-Rust
  crate for it.
- [vgmstream](https://github.com/vgmstream/vgmstream/blob/master/doc/FORMATS.md)
  also lists GSF and N64 sources, but it is another native dependency to build
  and ship.

Those are possible later, but they are not a small change like the NES/SNES/Mega
Drive path. They must not become a hard dependency for the whole manager.

## Content and licensing

The `lpsx-scenes` index only accepts original music and original backgrounds; it
is not a source of original game soundtracks. Automatically downloading a
commercial game's music from a fan site or video service would raise
copyright/redistribution questions. The safe first step is local, user-supplied
music files, the same way **Use my file…** already behaves. Community scenes can
add original music for cartridge games through the existing index if someone
contributes it.

## Recommendation

1. Add NSF/NSFE, SPC, VGM/VGZ/GYM, GBS and HES support to the existing **Use my
   file…** flow using `game-music-emu`; pick a track and render to the game's
   music file. This is a contained feature and can be tested with the crate's
   licensed format fixtures.
2. Keep GBA/N64 out of the first pass; evaluate an optional mGBA/lazyusf backend
   only if there is demand for those specific formats.
3. Do not host or scrape commercial soundtracks. Keep the source local and
   user-supplied, and keep the existing "never replace the user's music"
   behavior.

## References

- [game-music-emu crate](https://crates.io/crates/game-music-emu/0.5.0)
- [Game Music Emu Rust repository](https://github.com/JayPavlina/Game-Music-Emu-Rust)
- [lpsx-scenes](https://github.com/vcalderondev/lpsx-scenes)
- [vgmstream supported formats](https://github.com/vgmstream/vgmstream/blob/master/doc/FORMATS.md)
- [lazyusf](https://github.com/kode54/lazyusf)
