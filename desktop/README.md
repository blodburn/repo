# Rust desktop restoration preview

The intended product is a desktop window, not a terminal. This separate Rust GUI
uses egui/eframe and the existing repo-core parser, object engine, editor buffer,
SQLite journal and exporters. The existing Swift and Win32 release workflows and
root Cargo.lock are deliberately unchanged.

## Run from a checkout

```sh
cargo run --locked --manifest-path desktop/Cargo.toml
cargo test --locked --manifest-path desktop/Cargo.toml
cargo build --release --locked --manifest-path desktop/Cargo.toml
```

Use a copy of an existing project for the first test. Select a project folder.
The central manuscript is editable plain text. The left pane lists recognized
objects; the right pane shows mentions or formatted preview. Ctrl/Cmd+S saves
TXT; edits are journaled first. Recovered text requires explicit confirmation
before replacing TXT. External changes block saving. Existing exports cannot be
overwritten by this preview. Rust desktop instances now use an exclusive SQLite writer lock. The legacy GUI and TUI do not participate, so do not run them on the same project concurrently. Unsaved close offers TXT save, journal-only exit, or cancel.

## Native GUI smoke in Linux CI

The smoke build opens the real eframe window on an X11 virtual display. It
creates a disposable legacy-schema project, sends synthetic IME events to the
editor widget, saves with the same shortcut, exports through the GUI command
path, and reopens the saved project. It does not automate native file pickers
or an operating system keyboard layout.

```sh
cargo build --locked --manifest-path desktop/Cargo.toml --features gui-smoke
xvfb-run -a desktop/target/debug/repo-desktop --gui-smoke /tmp/repo-new-smoke-project
python3 desktop/scripts/check_gui_smoke.py /tmp/repo-new-smoke-project
```

The destination must not exist. The verification needs Poppler
(`pdfinfo` and `pdftotext`).

## Korean IME acceptance (Windows x64 and macOS ARM64)

Use the OS Korean keyboard with a disposable project. Type Korean next to an
emoji, then select existing Korean text and start composing over it. Cancel
composition: the selection's original text must remain after reopening the
project. Repeat and commit using the native candidate UI: the committed text
must appear exactly once inside the selection without an added newline.
Undo should remove one committed edit, not individual predictions. Confirm
save, copy/paste and shortcuts still work after the IME session. A widget and
SQLite regression covers synthetic commit and cancellation; only a native
IME run can verify candidate placement and OS keyboard delivery.

## Release gates (not yet verified)

- Build and test the locked GUI on Windows x64 and macOS ARM64.
- Validate Korean IME composition, installed-font glyphs, cursor and selection
  positions, layout, F6 focus, shortcuts, clipboard and export contents.
- Restore inline formatting, object-registration shortcut, mention navigation,
  deletion insertion and full keyboard parity with the legacy native GUIs.
- Native Swift/Win32 titles and active objects are imported once into Rust tables; native revision records are read separately and never inserted into replay snapshots. Validate with real project copies, alias edge cases, and any other legacy schema.
- Single-writer locking and explicit close/save handling are implemented; test crash recovery, concurrent legacy-editor changes and large manuscripts.
- Compare screenshots and behavior against the prior native desktop releases.
- Package a macOS app bundle and Windows executable; switch release CI only
  after all of the above pass. Keep the old GUI and TUI as rollback paths.

This is a preview, not a tested release or a claim of full
feature parity. No release artifacts are replaced by this change.
