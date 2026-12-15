# Rust desktop restoration preview

The intended product is a desktop window, not a terminal. This separate Rust GUI
uses egui/eframe and the existing repo-core parser, object engine, editor buffer,
SQLite journal and exporters. The existing Swift and Win32 release workflows and
root Cargo.lock are deliberately unchanged.

## Run from a checkout

```sh
cargo desktop
cargo desktop-test
cargo desktop-build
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
cargo desktop-smoke-build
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

## Verified preview and remaining cutover gates

- Windows x64 and macOS GitHub Actions test the locked desktop crate, build release binaries, and upload preview EXE / app bundle plus SHA-256 checksums. macOS uses ad-hoc signing, not notarization. The macOS bundle contains the runner architecture, not a universal binary.
- Linux CI opens the actual eframe window with a disposable legacy-schema project and verifies synthetic Korean IME, save/reopen, and DOCX/HWPX/PDF/TXT exports. The separate PDF regression checks all 90 Korean lines across three pages and excludes author notes.
- The Rust UI includes inline manuscript styling, object-registration shortcuts, mention navigation, deleted-text recovery, and write locking. Full legacy parity and real project copies still need an acceptance pass, especially native OS Korean IME, clipboard and picker behavior, aliases, crash recovery and large manuscripts.
- The existing GitHub release workflow is unchanged. Do not replace the native release artifacts until the Windows and macOS acceptance checks pass and distribution architecture/signing requirements are agreed.

## Markdown and shared A4 view

- Select **MD 열기** to edit a standalone UTF-8 .md or .markdown file.
  The default view renders headings, common emphasis, links, lists, quotes,
  simple pipe tables and fenced/indented code. Click a rendered line or cell
  to edit its Markdown source inline, then Apply. Markdown source mode exposes
  the full document, including cross-page selections and complex syntax.
- **MD 이어 붙이기** appends B to A with a blank-line boundary. B is not
  modified. Save explicitly to update A; undo/redo is available. External
  changes to A prevent saving. Markdown does not use the scenario database.
- Code blocks recognize backtick/tilde fences, language labels and common
  keywords, comments, strings and numbers. Code is never executed.
- Scenario and Markdown use the same A4-style page cards, margins and numbering.
  For scenario, click a page or use previous/next to activate its editor.
  Select continuous editing for cross-page selection. Page boundaries are visual
  only and do not add characters to the source.
- This is an initial block-editing subset, not complete CommonMark/GFM or a
  Word-compatible WYSIWYG editor. Pagination estimates wrapped rows; exact
  print-layout parity, full rich editing, Markdown images, nested markup,
  relative link rebasing and native IME acceptance remain to be validated.

## Print / PDF

Ctrl/Cmd+P or **인쇄 / PDF** opens the same print preview in either editor.
The preview is generated from the print layout (A4, margins, page numbers,
optional color) and uses the same row positions as the exported PDF.
Preview font metrics can differ from the PDF viewer's Korean CID font.
Select **PDF 저장** to create a new PDF or **PDF 저장 후 열기 / 인쇄** to
create it and open the OS default PDF viewer. Choose the printer, range,
and copies in that viewer. An optional **기본 프린터 전송** action requires confirmation and an explicit new PDF path. On macOS/Linux, the generated PDF is submitted through the system lp command; on Windows, the registered PDF print association handles the request. No job is sent automatically on ordinary save. The native printer selection dialog is not embedded; select a different printer in the PDF viewer.
The PDF path must be new; existing files, including source documents, are
never overwritten. Scenario author notes are excluded; Markdown code
(including // comments) is retained. Basic headings and code background are
included; tables use text columns, and advanced inline formatting is limited.
Markdown files remain independent of the scenario journal. Print and editor
page counts may differ because print removes syntax markers and scenario
notes and uses PDF font metrics. Embedded font and native print dialog
support are not implemented. An optional page range exports only the chosen pages and renumbers them from 1. Physical print submission still requires platform acceptance testing.

## Drag and drop Markdown

Drop one local `.md` or `.markdown` file onto the window. With no MD open, it opens directly unless the scenario has unsaved edits. With an MD open, choose open as a new document or append to the current document. Unsaved content blocks replacement; unsupported and unreadable paths show an error. Multiple drops are rejected explicitly. Native Windows drag/drop is enabled; regression tests inject a dropped-file event. Physical Explorer/Finder drag and drop still needs native acceptance testing.

## Direct visual editing and page margins

The visual Markdown mode uses editable visible text, not a source-edit popup.
Select text and use the formatting toolbar; source syntax is serialized behind
the editor. GFM-style pipe tables are grouped into bordered rows and aligned,
editable cells. Long text and oversized table rows are fragmented at grapheme
boundaries for A4 page flow. The top page-margin menu offers Normal, Narrow, Moderate, Wide, and the previous 20 mm preset, with paper thumbnails. It also sets top/bottom/left/right
independently (5–60 mm; default Normal 25.4 mm). Both scenario and Markdown editing use
fixed A4 sheets and the configured body rectangle; printing uses those margins.
Select an available installed system font and display size in Markdown mode.
The font preference is for the visual editor, not a font embedded in .md or PDF.
Settings are currently session-local. Complex nested Markdown, cross-block
selection, image layout, true Word-compatible rich editing and exact screen/PDF
layout parity still require further work. Native drag/drop still needs acceptance.

## Visual Markdown keyboard controls

Arrow keys navigate across visible wrapped rows, paragraphs, table cells and page boundaries. Ctrl/Cmd+Z undoes document edits; Ctrl/Cmd+U, Ctrl/Cmd+Y or Ctrl/Cmd+Shift+Z redoes them. Enter splits a paragraph, leaves headings for normal body text, continues lists/quotes and indented code, and advances between table cells. Insert toggles INS/OVR; OVR replaces whole graphemes in the current editable field only, without overwriting structural boundaries. Native Korean composition is filtered until commit. Shift+arrow selects visible text across paragraphs and pages. Copy/Cut and single-line replacement use the shared selection; Backspace/Delete join ordinary adjacent paragraphs. Multi-cell deletion clears selected cell contents without removing table delimiters. Cross-table/code-structure replacement and multiline replacement of multi-paragraph selections are guarded.

## Shared visual editor for scenario and Markdown

Scenario and Markdown now use the same visual page editor by default. The scenario adapter hides scene/dialogue/description/narration/note wrappers and displays explicit object names while retaining their original syntax and category in the existing TXT/SQLite persistence path. Scenario toolbar buttons change paragraph type. The source view remains available for compatibility and recovery. Direction keys, Insert and document history work through the shared visual surface. The common engine now supports cross-paragraph keyboard selection and ordinary paragraph joins in both modes. Mouse drag selection across visible fields and multiline paste for ordinary paragraphs have been added; autoscroll drag and complex structured selection, arbitrary rich formatting persisted in Markdown are not implemented; native IME and real-project acceptance remain required.

## Table editing and print geometry

Both visual modes support pipe tables, editable cells, a Table menu for inserting tables and rows/columns, column alignment, and dragging header dividers. Column widths are session-only and shared with print preview and PDF. Table operations preserve cell markup but normalize the table delimiters. Horizontal cell merge and split use a hidden `<!--repo-colspan:N-->` annotation and preserve all cell text. Other Markdown readers display the underlying unmerged grid; vertical merges are not implemented. Column insertion/deletion is disabled while any row is merged to protect the structure. Ctrl/Cmd+A selects the document's visible fields. Complex structured replacement remains guarded. Printed table boxes and text use the same column widths, but PDF line wrapping uses conservative font metrics rather than exact on-screen metrics.

## Writing room appearance

The default native window opens in a quiet writing mode with a warm gray-brown workspace, softly aged A4 paper, brown-black ink and subdued controls. Scenario object/detail panels can be restored with the information-panel button or F6. File, edit and view commands remain available in compact menus. The visual editor defaults to an installed serif family when available, with Korean fallback; existing font and margin controls remain. Paper styling and grain are display-only; PDF retains white paper and existing geometry. No font files are packaged.

Screenplay typography defaults to uniform 12 pt typewriter-style text using installed Courier Prime Bold, Courier New Bold, Liberation Mono Bold or Courier New, with Korean coding/serif fallback where available. The font menu allows switching to this stack in Markdown too. Exact scanned typeface is not identified, and PDF continues to use the existing CID text engine rather than the screen font.
