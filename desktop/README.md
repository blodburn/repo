# Rust desktop restoration preview

The intended product is a desktop window, not a terminal. This separate Rust GUI
uses egui/eframe and the existing repo-core parser, object engine, editor buffer,
SQLite journal and exporters. The existing Swift and Win32 release workflows and
root Cargo.lock are deliberately unchanged.

## Run from a checkout

```sh
cargo run --manifest-path desktop/Cargo.toml
cargo test --manifest-path desktop/Cargo.toml
cargo build --release --manifest-path desktop/Cargo.toml
```

Use a copy of an existing project for the first test. Select a project folder.
The central manuscript is editable plain text. The left pane lists recognized
objects; the right pane shows mentions or formatted preview. Ctrl/Cmd+S saves
TXT; edits are journaled first. Recovered text requires explicit confirmation
before replacing TXT. External changes block saving. Existing exports cannot be
overwritten by this preview. Rust desktop instances now use an exclusive SQLite writer lock. The legacy GUI and TUI do not participate, so do not run them on the same project concurrently. Unsaved close offers TXT save, journal-only exit, or cancel.

## Release gates (not yet verified)

- Build and test on Windows x64 and macOS ARM64. Generate and commit the desktop
  Cargo.lock after dependency resolution; repeat with --locked.
- Validate Korean IME composition, installed-font glyphs, cursor and selection
  positions, layout, F6 focus, shortcuts, clipboard and export contents.
- Restore inline formatting, object-registration shortcut, mention navigation,
  deletion insertion and full keyboard parity with the legacy native GUIs.
- Native Swift/Win32 titles and active objects are imported once into Rust tables; native revision records are read separately and never inserted into replay snapshots. Validate with real project copies, alias edge cases, and any other legacy schema.
- Single-writer locking and explicit close/save handling are implemented; test crash recovery, concurrent legacy-editor changes and large manuscripts.
- Compare screenshots and behavior against the prior native desktop releases.
- Package a macOS app bundle and Windows executable; switch release CI only
  after all of the above pass. Keep the old GUI and TUI as rollback paths.

This is a first-stage source change, not a tested release or a claim of full
feature parity. No release artifacts are replaced by this change.
