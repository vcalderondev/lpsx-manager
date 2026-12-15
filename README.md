# LPSX Manager

LPSX Manager manages USB libraries for the PlayStation Classic. The native Rust
application lives here. The browser administrator and the public API live in
`lpsx-web` and are available at [lpsx.dev](https://lpsx.dev/).

## Native Rust development build

The interface uses egui with eframe, and Rust handles disk operations and
communication with the public LPSX services. Cargo builds the app independently
of the web repository.

```sh
cargo run --locked
cargo test --locked
```

Open the root folder of an LPSX USB library. The app reads current and legacy
system layouts, lists titles by platform, and highlights missing game files.
Search by title, serial, or publisher. Choose a game to edit its information,
select local cover art, or search the online catalog for metadata and covers.
Choose individual fields or **Select all** before copying them into the editor.

- **Save to USB** writes the edited information while preserving unrelated INI
  entries. Cover writes use PNG and the filename expected by the console.
- **Reload** reads the selected library again. Use **Close** before removing it.
- **Updates** looks up the latest console release and verifies its manifest when
  a checksum is available.

The Rust build is a development preview. Project Eris libraries with a
`regional.db` can be browsed. Use the web manager to edit the affected games
so their database entries stay synchronized. Installation and incremental
updates, migration, library repair, bulk tools, scenes and music, and the other
workflows tracked by the workspace parity matrix are pending.

## Current public downloads

The [download page](https://lpsx.dev/downloads) lists the current Windows and
Linux releases. These builds are from the previous desktop implementation.

## Source layout

- `src/app.rs` contains the native screens and background work.
- `src/library.rs` reads the USB layouts and verifies file writes.
- `src/services.rs` retrieves public metadata, covers, and release manifests.
- `assets/` contains the LPSX mark and Outfit font. The font license is kept
  alongside the font.

LPSX Manager is distributed under [GPL-3.0](LICENSE).
