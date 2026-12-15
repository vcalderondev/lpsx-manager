# LPSX Manager

LPSX Manager manages USB libraries for the PlayStation Classic. The native Rust
application lives here. The browser administrator and the public API live in
`lpsx-web` and are available at [lpsx.dev](https://lpsx.dev/).

## Native Rust development build

The interface uses egui with eframe, and Rust handles disk operations and
communication with the public LPSX services. Cargo builds the app independently
of the web repository. Its visual language is a native desktop interpretation of
the LPSX guidelines, not a copy of the website: a black canvas, white type,
glass surfaces, quiet platform tabs with an accent underline, one accent,
Outfit, Font Awesome icons and the LPSX mark in the sidebar. Cover cards float
with soft shadows and follow each platform's retail box proportions (tall NES
boxes, wide SNES and N64 boxes, square PSX and handheld covers), matching the
console's shelf; the selected game uses the same art in the editor.
The interface is assembled from shared [`src/ui.rs`](src/ui.rs) components so
every screen uses the same buttons, pills, tabs, chips, cards and headers. The
sidebar has a scrollable body and a footer pinned to the bottom with lpsx.dev, a
PayPal Donate button and vcalderon.dev. The sidebar has two destinations:
**Library**, the home for browsing and editing games, and **Tools**, a single hub
for Library check, Bulk autocomplete, Backup, Migrate and Update LPSX. The
manager reopens the last stick on launch; a path passed to the command still
wins.

```sh
cargo run --locked
cargo run --locked -- /path/to/stick   # open a stick right away
cargo test --locked
```

Open the root folder of an LPSX USB library. The app reads current and legacy
system layouts, lists titles by platform, and highlights missing game files.
The library starts in **All**: a compact list of every game across the stick,
with its platform, and search by title, serial and publisher covers the whole
library. The platform tabs filter that same search; choosing one shows its cover
grid. Choose a game to edit its information,
select local cover art, or search the online catalog for metadata, covers,
logos and backgrounds. The selected game opens in **Details** and **Artwork**
tabs with a metadata summary always visible in the header. Artwork shows
previews of every image already on the stick — cover, background, disc/cartridge
and logo — and a placeholder where one is missing. Online lookup and USB files
stay collapsed until needed.
Choose individual fields or **Select all** before copying them into the editor.
The platform tabs, toolbar and grid are virtualized: the app only paints rows
that are on screen and loads cover thumbnails for visible cards on worker
threads with a bounded cache, so platforms with thousands of games stay
responsive while sorting, resizing and opening the editor. Sorting, gap filters
and the visible-game cache are shared by the library and its editor.

- **Save to USB** writes the edited information while preserving unrelated INI
  entries. Cover writes use PNG and the filename expected by the console.
- **Add game** first asks which platform on the stick it belongs to, then copies
  the selected disc or ROM files into that folder and writes the matching
  `Game.ini`. Choosing an app platform imports a homebrew folder and writes
  `app.ini` with a guessed `Exec=`. **Remove game** deletes the selected game and
  its files without touching other games.
- **Set cover**, **Set background**, **Set disc / cartridge** and **Set logo**
  write each image at the size and format LPSX expects. Project Eris libraries
  keep `regional.db` in sync when their game information changes.
- **Library check** finds loose or misplaced disc files, missing `Game.ini` files,
  mismatched `Discs=` values, missing `.cue` tracks and ROMs in subfolders, then
  offers a verified repair for each issue it can fix.
- **Bulk autocomplete** applies only certain matches to games missing information
  or covers. Existing data is kept, and results that need review are reported.
- **Backup** copies the stick to a folder on the computer, optionally including
  game images. Every copied file is verified and the stick is only read.
- **Migrate** detects Project Eris, BleemSync, AutoBleem and RetroBoot, shows a
  plan, makes a backup, and copies PlayStation games and ROMs into the LPSX
  layout without overwriting existing destinations. PlayStation memory cards are
  converted to `.srm`, RetroArch saves and system files are copied, and other
  frontends' save states and options that cannot be carried safely are reported.
  Playlist labels and box art feed the migrated ROMs; foreign cores and AutoBleem
  apps are listed as skipped rather than copied. Portable RetroArch settings,
  per-core options and remaps are merged into LPSX's configuration.
- **Library → Music** is the music mode inside the library. It reads the lpsx-scenes index, matches scenes by serial or title, and
  installs their files under `scene/` (or `<stem>-scene/`) with the MIDI rendered
  into `music.wav`. CD audio tracks of `.cue`/`.bin` disc images are written as
  22.05 kHz stereo `music.wav`. CD-XA audio inside the disc's data track is found
  through the ISO file system, demultiplexed and decoded from ADPCM to PCM.
  Sony SEQ and Square AKAO scores found on the disc are converted to MIDI and
  rendered with LPSX's synthesizer.
  Existing `music.ogg` and `music.wav` files are never replaced by those
  sources. **Use my file…** imports an Ogg, WAV, MP3, M4A/AAC, FLAC, AIFF or Opus of
  the user's own for any game and removes the other music format. Music results
  can be filtered by status and are virtualized as well. The mode opens on
  **Has music** when there is installed music, otherwise on **Available**,
  otherwise on **All**.
- **Reload** reads the selected library again. Use **Close** before removing it.
- **Update LPSX** is one update and install panel: it checks the latest release,
  verifies its manifest, and installs or updates the stick. The release, a
  progress bar and a copyable debug log of verification and write stages stay in
  the same panel. Saves, settings, games and edited configuration files are
  preserved.

The Rust build is a development preview. The workflows tracked by the workspace
parity matrix are implemented; packaging and a public native release remain.

## Public builds

There are no public native builds yet. The previous desktop manager is retired.

## Source layout

- `src/app.rs` contains the native screens and background work.
- `src/theme.rs` holds the native palette, glass tokens, fonts and control styling.
- `src/ui.rs` holds the reusable buttons, icons, tabs, chips, cards and headers.
- `src/thumbs.rs` decodes visible covers and editor artwork previews asynchronously and keeps a bounded cache.
- `src/library.rs` reads the USB layouts and verifies file writes.
- `src/ops.rs` adds, removes and edits games and their artwork.
- `src/images.rs` converts artwork to the formats the console reads.
- `src/eris.rs` keeps Project Eris' `regional.db` in sync.
- `src/health.rs` checks a library and applies verified repairs.
- `src/autofill.rs` matches games and fills empty information and covers.
- `src/backup.rs` copies and verifies a backup of the stick.
- `src/migrate.rs` detects other frontends and applies a migration plan.
- `src/music.rs` matches scenes and installs their files and music.
- `src/disc_audio.rs` reads CD audio tracks from cue sheets and disc images.
- `src/audio_decode.rs` decodes the user's own compressed audio files to PCM.
- `src/xa_audio.rs` finds and decodes CD-XA audio in the data track.
- `src/seq.rs` turns Sony SEQ and Square AKAO scores into MIDI.
- `src/synth.rs` renders scene MIDI into the WAV the dashboard plays.
- `src/update.rs` installs and updates LPSX from published releases.
- `src/services.rs` retrieves public metadata, covers, and release manifests.
- `assets/` contains the LPSX mark and app icon, Outfit regular, medium, semibold
  and bold fonts, Font Awesome Free icon fonts and their licenses.

LPSX Manager is distributed under [GPL-3.0](LICENSE).
